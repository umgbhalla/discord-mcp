//! Keeps a gateway session open, as the web app does while it's open: zlib
//! transport compression, the web app's capabilities, heartbeats, resume
//! after drops, and a fresh identify when Discord ends the session. It
//! connects on the first tool call and stays until `discord_disconnect`, a
//! token change, or exit. Events feed [`live::Live`].
//! <https://docs.discord.food/gateway/using-gateway>

mod live;
mod writer;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use flate2::{Decompress, FlushDecompress};
use rsa::rand_core::{OsRng, RngCore};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};
use wreq::ws::{
    WebSocket,
    message::{CloseCode, CloseFrame, Message},
};

use self::live::Live;
pub use self::live::{FoundUser, Unread};
use crate::{
    credentials::Credentials,
    gateway_protocol::{
        CloseAction, GatewaySession, Heartbeats, Sequence, close_action, reconnect_delay,
    },
    inbox::Inbox,
    transport::{GatewayRateLimit, Transport},
};

const QUERY: &str = "/?encoding=json&v=9&compress=zlib-stream";
/// Capability flags the web client identifies with (as yapfast and
/// mautrix-discord use them).
const CAPABILITIES: u64 = 1_734_653;
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const READY_TIMEOUT: Duration = Duration::from_secs(20);

mod op {
    pub const DISPATCH: u64 = 0;
    pub const HEARTBEAT: u64 = 1;
    pub const IDENTIFY: u64 = 2;
    pub const REQUEST_GUILD_MEMBERS: u64 = 8;
    pub const RESUME: u64 = 6;
    pub const RECONNECT: u64 = 7;
    pub const INVALID_SESSION: u64 = 9;
    pub const HELLO: u64 = 10;
    pub const HEARTBEAT_ACK: u64 = 11;
}

/// Inputs watched by the connection task.
struct Wants {
    token: watch::Receiver<Option<String>>,
    online: watch::Receiver<(bool, u64)>,
    commands: mpsc::Receiver<Value>,
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Connect again after a backoff, resuming if the session allows.
    Reconnect,
    /// Discord asked to reconnect: do it right away.
    ReconnectNow,
    /// Retrying soon won't help: wait the longest backoff.
    Throttled,
    /// The token changed or the user went offline: close without backoff.
    Stopped,
    /// Discord rejected the token.
    Closed(u16),
    Halt(String),
}

#[derive(Debug, thiserror::Error)]
#[error("gateway closed with code {0}")]
struct Closed(u16);

#[derive(Debug, thiserror::Error)]
#[error("malformed Gateway payload")]
struct Malformed;

pub(crate) struct Gateway {
    live: Live,
    inbox: Arc<Inbox>,
    online: watch::Sender<(bool, u64)>,
    commands: Mutex<Option<mpsc::Receiver<Value>>>,
}

impl Gateway {
    pub fn new(inbox: Arc<Inbox>) -> Self {
        let (live, commands) = Live::new();
        Self {
            live,
            inbox,
            online: watch::Sender::new((false, 0)),
            commands: Mutex::new(Some(commands)),
        }
    }

    pub fn start(self: &Arc<Self>, transport: Arc<Transport>, credentials: Arc<Credentials>) {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(commands) = commands {
            let wants = Wants {
                token: credentials.subscribe(),
                online: self.online.subscribe(),
                commands,
            };
            tokio::spawn(self.clone().run(transport, credentials, wants));
        }
    }

    pub fn credentials_changed(&self) {
        self.live.reset();
        self.inbox.disconnected();
    }

    pub fn set_online(&self, online: bool) {
        self.online.send_if_modified(|(current, epoch)| {
            if *current == online {
                return false;
            }
            *current = online;
            if !online {
                *epoch += 1;
                self.live.disconnected();
                self.inbox.disconnected();
            }
            true
        });
    }

    pub fn guild_of(&self, channel_id: &str) -> Option<String> {
        self.live
            .is_ready()
            .then(|| self.live.guild_of(channel_id))
            .flatten()
    }

    pub async fn unread(&self, include_muted: bool) -> Result<Vec<Unread>> {
        self.live.wait_ready(READY_TIMEOUT).await?;
        Ok(self.live.unread(include_muted))
    }

    pub async fn find_users(&self, query: &str, guild_id: Option<&str>) -> Result<Vec<FoundUser>> {
        self.live.wait_ready(READY_TIMEOUT).await?;
        let mut users = self.live.find_known_users(query);
        if let Some(guild_id) = guild_id {
            for member in self.live.query_members(guild_id, query).await? {
                if !users.iter().any(|user| user.id == member.id) {
                    users.push(member);
                }
            }
        }
        Ok(users)
    }

    /// Names role and channel mentions, with a short wait after connecting.
    pub async fn resolve_mentions(&self, texts: Vec<&mut String>) {
        if !texts.iter().any(|t| t.contains("<@&") || t.contains("<#")) {
            return;
        }
        if !self.live.is_ready() && self.live.wait_ready(Duration::from_secs(5)).await.is_err() {
            return;
        }
        for text in texts {
            *text = self.live.resolve_mentions(text);
        }
    }

    async fn run(
        self: Arc<Self>,
        transport: Arc<Transport>,
        credentials: Arc<Credentials>,
        mut wants: Wants,
    ) {
        let mut session = GatewaySession::default();
        let mut previous = None;
        let mut failures = 0u32;
        let mut blocked = false;
        let mut writer = None;
        loop {
            wants.token.borrow_and_update();
            let (online, epoch) = *wants.online.borrow_and_update();
            let (generation, token) = credentials.snapshot();
            if previous != Some((generation, epoch)) {
                previous = Some((generation, epoch));
                session = GatewaySession::default();
                writer = None;
                failures = 0;
                blocked = false;
                self.live.reset();
                if token.is_none() {
                    self.live.reject();
                }
                self.inbox.disconnected();
            }
            let Some(token) = token.filter(|_| online && !blocked) else {
                tokio::select! {
                    _ = wants.token.changed() => (),
                    _ = wants.online.changed() => (),
                }
                continue;
            };
            let started = Instant::now();
            let result = connect(
                &transport,
                &credentials,
                (&self.live, &self.inbox),
                &token,
                &mut session,
                &mut writer,
                &mut wants,
                (generation, epoch),
            )
            .await;
            self.inbox.disconnected();
            self.live.disconnected();
            let end = match result {
                Ok(end) => end,
                Err(e) if e.is::<Closed>() => End::Closed(e.downcast_ref::<Closed>().unwrap().0),
                Err(e) if e.is::<Malformed>() => {
                    tracing::warn!(target: "discord_mcp::gateway", "discarding malformed Gateway stream: {e:#}");
                    session = GatewaySession::default();
                    End::Reconnect
                }
                Err(e) if e.is::<GatewayRateLimit>() => End::Halt(e.to_string()),
                Err(e) => {
                    tracing::warn!(target: "discord_mcp::gateway", "gateway connection failed: {e:#}");
                    End::Reconnect
                }
            };
            let end = match end {
                End::Closed(code) => match close_action(code) {
                    CloseAction::Resume => End::Reconnect,
                    CloseAction::Throttle => End::Throttled,
                    CloseAction::Identify => {
                        session = GatewaySession::default();
                        End::Reconnect
                    }
                    CloseAction::RejectCredential => {
                        credentials.reject_generation(generation);
                        continue;
                    }
                    CloseAction::Stop => {
                        End::Halt(format!("Discord closed the Gateway with code {code}"))
                    }
                },
                other => other,
            };
            if started.elapsed() >= MAX_BACKOFF {
                failures = 0;
            }
            let delay = match end {
                End::Halt(reason) => {
                    tracing::warn!(target: "discord_mcp::gateway", "{reason}");
                    self.live.fail(reason);
                    writer = None;
                    blocked = true;
                    continue;
                }
                End::Stopped => continue,
                End::ReconnectNow if failures == 0 => Duration::ZERO,
                End::Reconnect | End::ReconnectNow => reconnect_delay(failures, jitter()),
                End::Throttled => MAX_BACKOFF,
                End::Closed(_) => unreachable!(),
            };
            failures = failures.saturating_add(1);
            tokio::select! {
                () = tokio::time::sleep(delay) => (),
                _ = wants.token.changed() => (),
                _ = wants.online.changed() => (),
            }
        }
    }
}

impl Wants {
    async fn stopped(&mut self, credentials: &Credentials, key: (u64, u64)) {
        loop {
            let (online, epoch) = *self.online.borrow_and_update();
            self.token.borrow_and_update();
            if !online || epoch != key.1 || credentials.with_generation(key.0, || ()).is_none() {
                return;
            }
            tokio::select! {
                _ = self.token.changed() => (),
                _ = self.online.changed() => (),
            }
        }
    }
}

#[expect(clippy::too_many_arguments)]
async fn connect(
    transport: &Transport,
    credentials: &Credentials,
    (live, inbox): (&Live, &Inbox),
    token: &str,
    session: &mut GatewaySession,
    writer: &mut Option<writer::Writer>,
    wants: &mut Wants,
    key: (u64, u64),
) -> Result<End> {
    let open = async {
        let origin = match session.resume_origin() {
            Some(origin) => origin,
            None => transport.gateway_origin().await?,
        };
        transport.websocket(&format!("{origin}{QUERY}")).await
    };
    let ws = tokio::select! {
        biased;
        () = wants.stopped(credentials, key) => return Ok(End::Stopped),
        result = tokio::time::timeout(READY_TIMEOUT, open) => result.context("Gateway connection timed out")??,
    };
    let mut connection = Connection {
        ws,
        inflater: Inflater::new(),
        transport,
        credentials,
        live,
        inbox,
        token: token.to_owned(),
        generation: key.0,
        sent: VecDeque::new(),
    };
    let interval = tokio::select! {
        biased;
        () = wants.stopped(credentials, key) => return Ok(connection.stop(1000).await),
        result = tokio::time::timeout(READY_TIMEOUT, connection.hello()) => result.context("Gateway HELLO timed out")??,
    };
    if session.resume_origin().is_none() {
        live.reset();
    }
    connection.identify_or_resume(session).await?;
    connection.run(session, writer, wants, interval, key).await
}

trait GatewaySocket {
    async fn send(&mut self, message: Message) -> Result<()>;
    async fn recv(&mut self) -> Option<Result<Message>>;
}

impl GatewaySocket for WebSocket {
    async fn send(&mut self, message: Message) -> Result<()> {
        Ok(Self::send(self, message).await?)
    }

    async fn recv(&mut self) -> Option<Result<Message>> {
        Self::recv(self)
            .await
            .map(|result| result.map_err(Into::into))
    }
}

struct Connection<'a, S> {
    ws: S,
    inflater: Inflater,
    transport: &'a Transport,
    credentials: &'a Credentials,
    live: &'a Live,
    inbox: &'a Inbox,
    token: String,
    generation: u64,
    sent: VecDeque<Instant>,
}

impl<S: GatewaySocket> Connection<'_, S> {
    async fn hello(&mut self) -> Result<Duration> {
        let hello = loop {
            if let Some(payload) = self.read().await? {
                break payload;
            }
        };
        if hello["op"] != op::HELLO {
            bail!("unexpected Gateway opcode before HELLO: {}", hello["op"]);
        }
        let interval = hello["d"]["heartbeat_interval"]
            .as_u64()
            .filter(|ms| *ms > 0)
            .context("HELLO needs a positive heartbeat interval")?;
        Ok(Duration::from_millis(interval))
    }

    async fn identify_or_resume(&mut self, session: &mut GatewaySession) -> Result<()> {
        if let Some(data) = session.resume_payload(&self.token) {
            return self.send(op::RESUME, data).await;
        }
        *session = GatewaySession::default();
        let identify = json!({
            "token": self.token,
            "capabilities": CAPABILITIES,
            "properties": self.transport.gateway_properties().await,
            // "unknown" lets Discord apply the user's saved status.
            "presence": { "status": "unknown", "since": 0, "activities": [], "afk": false },
            "compress": false,
            "client_state": { "guild_versions": {} },
        });
        self.send(op::IDENTIFY, identify).await
    }

    async fn run(
        &mut self,
        session: &mut GatewaySession,
        writer: &mut Option<writer::Writer>,
        wants: &mut Wants,
        interval: Duration,
        key: (u64, u64),
    ) -> Result<End> {
        let start = Instant::now();
        start
            .checked_add(interval)
            .context("unusable Gateway heartbeat interval")?;
        let mut beats =
            Heartbeats::new(interval, jitter()).context("invalid heartbeat interval")?;
        let mut identify_at = None;
        let mut invalid = 0u32;
        let mut handshake_deadline = Instant::now() + READY_TIMEOUT;
        loop {
            let (online, epoch) = *wants.online.borrow_and_update();
            wants.token.borrow_and_update();
            if !online || epoch != key.1 || self.credentials.with_generation(key.0, || ()).is_none()
            {
                return Ok(self.stop(1000).await);
            }
            self.expire_sent();
            let can_send = self.live.is_ready() && self.sent.len() < 118;
            tokio::select! {
                biased;
                _ = wants.token.changed() => (),
                _ = wants.online.changed() => (),
                () = tokio::time::sleep_until(start + beats.deadline()) => {
                    if beats.expired(start.elapsed()) {
                        self.close(4000).await;
                        return Ok(End::Reconnect);
                    }
                    self.send(op::HEARTBEAT, json!(session.sequence())).await?;
                    beats.sent(start.elapsed(), true);
                }
                () = tokio::time::sleep_until(identify_at.unwrap_or(handshake_deadline)), if identify_at.is_some() => {
                    self.identify_or_resume(session).await?;
                    identify_at = None;
                    handshake_deadline = Instant::now() + READY_TIMEOUT;
                }
                () = tokio::time::sleep_until(handshake_deadline), if identify_at.is_none() && !self.live.is_ready() => {
                    self.close(4000).await;
                    return Ok(End::Reconnect);
                }
                Some(command) = wants.commands.recv(), if can_send => {
                    if self.live.pending(&command) {
                        self.send(op::REQUEST_GUILD_MEMBERS, command["d"].clone()).await?;
                    }
                }
                payload = self.read() => {
                    let Some(payload) = payload? else { continue };
                    match payload["op"].as_u64() {
                        Some(op::HEARTBEAT_ACK) => {
                            if let Some(rtt) = beats.acknowledge(start.elapsed()) {
                                tracing::debug!(target: "discord_mcp::gateway", latency_ms = %rtt.as_millis(), "Gateway heartbeat acknowledged");
                            }
                        }
                        Some(op::HEARTBEAT) => {
                            self.send(op::HEARTBEAT, json!(session.sequence())).await?;
                            beats.sent(start.elapsed(), false);
                        }
                        Some(op::RECONNECT) => {
                            self.close(4000).await;
                            return Ok(End::ReconnectNow);
                        }
                        Some(op::INVALID_SESSION) => {
                            self.live.disconnected();
                            self.inbox.disconnected();
                            let resumable = payload["d"].as_bool().context("INVALID_SESSION needs a boolean")?;
                            let was_resuming = session.resume_origin().is_some();
                            session.invalid_session(resumable);
                            if was_resuming {
                                self.close(4000).await;
                                return Ok(End::Reconnect);
                            }
                            invalid = invalid.saturating_add(1);
                            let wait = reconnect_delay(invalid, jitter()).max(Duration::from_secs(1));
                            identify_at = Some(Instant::now() + wait);
                        }
                        Some(op::DISPATCH) => {
                            let end = {
                                let wanted = wants.online.borrow();
                                if *wanted == (true, key.1) { self.dispatch(&payload, session, writer)? } else { Some(End::Stopped) }
                            };
                            if let Some(end) = end {
                                self.close(4000).await;
                                return Ok(end);
                            }
                            if self.live.is_ready() { invalid = 0; }
                            // Allow a long replay while contiguous dispatches keep arriving.
                            handshake_deadline = Instant::now() + READY_TIMEOUT;
                        }
                        _ => (),
                    }
                }
            }
        }
    }

    fn dispatch(
        &mut self,
        payload: &Value,
        session: &mut GatewaySession,
        writer: &mut Option<writer::Writer>,
    ) -> Result<Option<End>> {
        let event = payload["t"]
            .as_str()
            .context("dispatch needs an event name")
            .context(Malformed)?;
        let seq = payload["s"]
            .as_u64()
            .context("dispatch needs a sequence")
            .context(Malformed)?;
        let data = &payload["d"];
        if event == "READY" {
            if session.replayed_ready(data, seq) {
                return Ok(None);
            }
            let account = data["user"]["id"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|id| *id != 0)
                .context("READY needs an account ID")?;
            if writer.as_ref().is_none_or(|w| w.account() != account) {
                *writer = match writer::Writer::claim(account) {
                    Ok(lease) => Some(lease),
                    Err(e) => return Ok(Some(End::Halt(e.to_string()))),
                };
            }
            if let Some(refreshed) = data["auth_token"]
                .as_str()
                .filter(|s| !s.is_empty() && *s != self.token)
                && self
                    .credentials
                    .refresh(self.generation, &self.token, refreshed)
            {
                refreshed.clone_into(&mut self.token);
            }
        }
        let Some(lease) = writer.as_ref() else {
            return Ok(Some(End::Reconnect));
        };
        let outcome = self.credentials.with_generation(self.generation, || {
            session.dispatch(
                event,
                data,
                seq,
                self.generation,
                lease.generation(),
                |_| {
                    let ops = self.live.handle(event, data);
                    self.inbox.dispatch(Some(seq), &ops);
                    if event == "RESUMED" {
                        self.inbox.resumed();
                    }
                    if matches!(event, "READY" | "RESUMED") {
                        self.live.mark_ready();
                    }
                    Ok::<_, anyhow::Error>(())
                },
            )
        });
        match outcome.transpose()? {
            None => Ok(Some(End::Stopped)),
            Some(Sequence::Gap) => {
                *session = GatewaySession::default();
                Ok(Some(End::Reconnect))
            }
            Some(Sequence::Apply | Sequence::Duplicate) => Ok(None),
        }
    }

    async fn close(&mut self, code: u16) {
        let frame = CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        };
        let _ =
            tokio::time::timeout(Duration::from_secs(1), self.ws.send(Message::close(frame))).await;
    }

    async fn stop(&mut self, code: u16) -> End {
        self.close(code).await;
        End::Stopped
    }

    fn expire_sent(&mut self) {
        while self
            .sent
            .front()
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(60))
        {
            self.sent.pop_front();
        }
    }

    async fn send(&mut self, op: u64, data: Value) -> Result<()> {
        self.expire_sent();
        if self.sent.len() >= 120 {
            return Err(Closed(4008).into());
        }
        self.sent.push_back(Instant::now());
        tracing::debug!(target: "discord_mcp::gateway", "send op {op}");
        let payload = json!({ "op": op, "d": data });
        self.ws.send(Message::text(payload.to_string())).await?;
        Ok(())
    }

    /// The next payload, or `None` while a compressed one is still arriving.
    async fn read(&mut self) -> Result<Option<Value>> {
        match self.ws.recv().await {
            Some(Ok(Message::Binary(bytes))) => {
                match self.inflater.push(&bytes).context(Malformed)? {
                    Some(json) => Ok(Some(serde_json::from_slice(&json).context(Malformed)?)),
                    None => Ok(None),
                }
            }
            Some(Ok(Message::Text(text))) => Ok(Some(
                serde_json::from_str(text.as_str()).context(Malformed)?,
            )),
            Some(Ok(Message::Close(frame))) => {
                Err(Closed(frame.map_or(1005, |f| f.code.into())).into())
            }
            Some(Ok(_)) => Ok(None),
            Some(Err(e)) => Err(e).context("gateway read failed"),
            None => Err(Closed(1006).into()),
        }
    }
}

/// zlib-stream transport compression: one zlib context for the whole
/// connection; each payload ends with a sync flush marker.
struct Inflater {
    zlib: Decompress,
    pending: Vec<u8>,
}

impl Inflater {
    const MAX_COMPRESSED: usize = 32 * 1024 * 1024;
    const MAX_DECOMPRESSED: usize = 128 * 1024 * 1024;
    const SYNC_FLUSH: [u8; 4] = [0, 0, 0xff, 0xff];

    fn new() -> Self {
        Self {
            zlib: Decompress::new(true),
            pending: Vec::new(),
        }
    }

    fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>> {
        if frame.len() > Self::MAX_COMPRESSED - self.pending.len() {
            bail!("Gateway compressed payload exceeds 32 MiB");
        }
        self.pending.extend_from_slice(frame);
        if !self.pending.ends_with(&Self::SYNC_FLUSH) {
            return Ok(None);
        }
        let mut out = Vec::new();
        let mut buffer = [0; 8192];
        let mut input = self.pending.as_slice();
        loop {
            let (before_in, before_out) = (self.zlib.total_in(), self.zlib.total_out());
            self.zlib
                .decompress(input, &mut buffer, FlushDecompress::Sync)?;
            let consumed = usize::try_from(self.zlib.total_in() - before_in)?;
            let produced = usize::try_from(self.zlib.total_out() - before_out)?;
            if produced > Self::MAX_DECOMPRESSED - out.len() {
                bail!("Gateway decompressed payload exceeds 128 MiB");
            }
            out.extend_from_slice(&buffer[..produced]);
            input = &input[consumed..];
            if input.is_empty() && produced < buffer.len() {
                break;
            }
            if consumed == 0 && produced == 0 {
                bail!("invalid Gateway zlib stream");
            }
        }
        self.pending.clear();
        Ok(Some(out))
    }
}

/// Uniform in [0, 1).
fn jitter() -> f64 {
    f64::from(OsRng.next_u32()) / (f64::from(u32::MAX) + 1.0)
}

#[cfg(test)]
mod tests {
    use flate2::{Compress, Compression, FlushCompress};

    use super::*;
    use crate::gateway_protocol::SessionCheckpoint;

    #[derive(Default)]
    struct FixtureSocket {
        events: VecDeque<Value>,
        sent: Vec<Value>,
        closes: Vec<u16>,
    }

    impl GatewaySocket for FixtureSocket {
        async fn send(&mut self, message: Message) -> Result<()> {
            match message {
                Message::Text(text) => self.sent.push(serde_json::from_str(text.as_str())?),
                Message::Close(Some(close)) => self.closes.push(close.code.into()),
                _ => (),
            }
            Ok(())
        }

        async fn recv(&mut self) -> Option<Result<Message>> {
            match self.events.pop_front() {
                Some(event) => Some(Ok(Message::text(event.to_string()))),
                None => std::future::pending().await,
            }
        }
    }

    #[tokio::test]
    async fn socket_resumes_replays_and_detects_a_missing_ack() {
        let credentials = Credentials::fixture("fixture");
        let transport = Transport::new().unwrap();
        let inbox = Inbox::new();
        let (live, commands) = Live::new();
        let (online, wanted) = watch::channel((true, 0));
        let mut wants = Wants {
            token: credentials.subscribe(),
            online: wanted,
            commands,
        };
        let mut connection = Connection {
            ws: FixtureSocket::default(),
            inflater: Inflater::new(),
            transport: &transport,
            credentials: &credentials,
            live: &live,
            inbox: &inbox,
            token: "fixture".to_owned(),
            generation: 0,
            sent: VecDeque::new(),
        };
        let mut session = GatewaySession::default();
        let mut writer = None;
        connection.ws.events.extend([
            json!({"op":0,"t":"READY","s":9,"d":{"user":{"id":"123421"},"session_id":"s","resume_gateway_url":"wss://gateway.discord.gg"}}),
            json!({"op":7,"d":null}),
        ]);
        let interval = Duration::from_secs(30);
        assert_eq!(
            connection
                .run(&mut session, &mut writer, &mut wants, interval, (0, 0))
                .await
                .unwrap(),
            End::ReconnectNow
        );
        assert_eq!(connection.ws.closes, [4000]);
        live.disconnected();
        let disk = serde_json::to_vec(session.checkpoint().unwrap()).unwrap();
        let saved: SessionCheckpoint = serde_json::from_slice(&disk).unwrap();
        let mut session =
            GatewaySession::restore(saved, 123_421, 0, writer.as_ref().unwrap().generation())
                .unwrap();
        connection.identify_or_resume(&mut session).await.unwrap();
        assert_eq!(
            connection.ws.sent.last().unwrap(),
            &json!({"op":6,"d":{"session_id":"s","seq":9,"token":"fixture"}})
        );
        connection.ws.events.extend([
            json!({"op":0,"t":"MESSAGE_CREATE","s":9,"d":{}}),
            json!({"op":0,"t":"RESUMED","s":10,"d":{}}),
            json!({"op":1,"d":null}),
        ]);
        let end = tokio::time::timeout(
            Duration::from_secs(2),
            connection.run(
                &mut session,
                &mut writer,
                &mut wants,
                Duration::from_millis(10),
                (0, 0),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(end, End::Reconnect);
        assert_eq!(connection.ws.closes.last(), Some(&4000));
        assert!(connection.ws.sent.contains(&json!({"op":1,"d":10})));
        connection.ws.events.push_back(json!({"op":9,"d":true}));
        assert_eq!(
            connection
                .run(&mut session, &mut writer, &mut wants, interval, (0, 0))
                .await
                .unwrap(),
            End::Reconnect
        );
        assert_eq!(session.sequence(), Some(10));
        connection.ws.events.push_back(json!({"op":9,"d":false}));
        assert_eq!(
            connection
                .run(&mut session, &mut writer, &mut wants, interval, (0, 0))
                .await
                .unwrap(),
            End::Reconnect
        );
        assert!(session.resume_payload("fixture").is_none());
        drop(online);
    }

    /// Payloads share one zlib context and may arrive split across frames.
    #[test]
    fn inflates_zlib_stream_across_frames() {
        let mut zlib = Compress::new(Compression::default(), true);
        let mut frame = |payload: &str| {
            let mut out = Vec::with_capacity(payload.len() + 64);
            zlib.compress_vec(payload.as_bytes(), &mut out, FlushCompress::Sync)
                .unwrap();
            out
        };
        let (hello, ack) = (frame(r#"{"op":10}"#), frame(r#"{"op":11}"#));
        let mut inflater = Inflater::new();
        assert_eq!(inflater.push(&hello).unwrap().unwrap(), br#"{"op":10}"#);
        let (first, second) = ack.split_at(ack.len() / 2);
        assert!(inflater.push(first).unwrap().is_none());
        assert_eq!(inflater.push(second).unwrap().unwrap(), br#"{"op":11}"#);
    }
}
