//! Supervises the native account socket. Dispatches update live reads and the
//! optional inbox. A credential change fences the previous writer and starts
//! a separate session. A reconnect can replay from the last accepted sequence.
//! <https://docs.discord.food/gateway/using-gateway>

mod compression;
mod live;
mod members;
pub use members::MemberFilter;
mod writer;
pub use writer::data_dir;

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use self::compression::{CompressionMode, Inflater};
use anyhow::{Context, Result};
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
        ConnectionEnd as End, GatewaySession, GatewaySupervisor, Heartbeats, Recovery, Sequence,
    },
    inbox::Inbox,
    transport::{GatewayRateLimit, Transport},
};

/// Capability flags the web client identifies with (as yapfast and
/// mautrix-discord use them).
const CAPABILITIES: u64 = 1_734_653;
fn configured_seconds(name: &str, default: u32) -> Result<std::num::NonZeroU32> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .with_context(|| format!("{name} must be a positive number of seconds")),
        Err(std::env::VarError::NotPresent) => Ok(std::num::NonZeroU32::new(default).unwrap()),
        Err(error) => Err(error).with_context(|| format!("invalid {name}")),
    }
}

fn ready_timeout() -> Result<Duration> {
    Ok(Duration::from_secs(u64::from(
        configured_seconds("DISCORD_MCP_GATEWAY_TIMEOUT_SECS", 20)?.get(),
    )))
}

fn large_threshold(value: Option<&str>) -> Result<Option<u8>> {
    value
        .map(|text| {
            text.parse::<u8>()
                .ok()
                .filter(|n| (25..=250).contains(n))
                .context("DISCORD_MCP_GATEWAY_LARGE_THRESHOLD expects 25 to 250 members")
        })
        .transpose()
}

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

#[derive(Debug, thiserror::Error)]
#[error("gateway closed with code {0}")]
struct Closed(u16);

#[derive(Debug, thiserror::Error)]
#[error("malformed Gateway payload")]
struct Malformed;

#[derive(Debug, thiserror::Error)]
#[error("Gateway requested a reconnect before HELLO")]
struct ReconnectRequested;

pub(crate) struct Gateway {
    live: Live,
    inbox: Arc<Inbox>,
    online: watch::Sender<(bool, u64)>,
    commands: Mutex<Option<mpsc::Receiver<Value>>>,
    shutdown: AtomicBool,
}

impl Gateway {
    pub fn new(inbox: Arc<Inbox>) -> Self {
        let (live, commands) = Live::new();
        Self {
            live,
            inbox,
            online: watch::Sender::new((false, 0)),
            commands: Mutex::new(Some(commands)),
            shutdown: AtomicBool::new(false),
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

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.online.send_modify(|(online, epoch)| {
            *online = false;
            *epoch += 1;
        });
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
            .when_ready(|_| self.live.guild_of(channel_id))
            .ok()
            .flatten()
    }

    pub async fn unread(&self, include_muted: bool) -> Result<Vec<Unread>> {
        self.live.wait_ready(ready_timeout()?).await?;
        self.live.when_ready(|_| self.live.unread(include_muted))
    }

    pub async fn find_users(&self, query: &str, guild_id: Option<&str>) -> Result<Vec<FoundUser>> {
        self.live.wait_ready(ready_timeout()?).await?;
        let (epoch, mut users) = self
            .live
            .when_ready(|epoch| (epoch, self.live.find_known_users(query)))?;
        if let Some(guild_id) = guild_id {
            for member in self.live.query_members(guild_id, query).await? {
                if !users.iter().any(|user| user.id == member.id) {
                    users.push(member);
                }
            }
        }
        self.live
            .when_ready(|now| (now == epoch).then_some(users))?
            .context("Discord session changed during the member search")
    }

    async fn member_chunks(
        &self,
        guilds: &[&str],
        filter: MemberFilter<'_>,
        presences: bool,
    ) -> Result<Vec<Value>> {
        self.live.wait_ready(ready_timeout()?).await?;
        self.live.member_chunks(guilds, filter, presences).await
    }

    /// Names role and channel mentions, with a short wait after connecting.
    pub async fn resolve_mentions(&self, texts: Vec<&mut String>) {
        if !texts.iter().any(|t| t.contains("<@&") || t.contains("<#")) {
            return;
        }
        let Ok(seconds) = configured_seconds("DISCORD_MCP_MENTION_WAIT_SECS", 5) else {
            return;
        };
        if !self.live.is_ready()
            && self
                .live
                .wait_ready(Duration::from_secs(u64::from(seconds.get())))
                .await
                .is_err()
        {
            return;
        }
        let _ = self.live.when_ready(|_| {
            for text in texts {
                *text = self.live.resolve_mentions(text);
            }
        });
    }

    async fn run(
        self: Arc<Self>,
        transport: Arc<Transport>,
        credentials: Arc<Credentials>,
        mut wants: Wants,
    ) {
        let maximum = match configured_seconds("DISCORD_MCP_GATEWAY_MAX_BACKOFF_SECS", 60) {
            Ok(value) => value,
            Err(e) => {
                self.live.fail(e.to_string());
                return;
            }
        };
        let mut session = GatewaySession::default();
        let mut supervisor = GatewaySupervisor::new(maximum);
        let mut previous = None;
        let mut blocked = false;
        let mut writer = None;
        loop {
            // Observe shutdown after registering the current watch version.
            wants.token.borrow_and_update();
            let (online, epoch) = *wants.online.borrow_and_update();
            if self.shutdown.load(Ordering::Acquire) {
                return;
            }
            let (generation, token) = credentials.snapshot();
            if previous != Some((generation, epoch)) {
                previous = Some((generation, epoch));
                session = GatewaySession::default();
                supervisor = GatewaySupervisor::new(maximum);
                writer = None;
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
                (&mut session, &mut supervisor),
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
                Err(e) if e.is::<ReconnectRequested>() => End::ReconnectNow,
                Err(e) if e.is::<Malformed>() => {
                    tracing::warn!(target: "discord_mcp::gateway", "discarding malformed Gateway stream: {e:#}");
                    End::Malformed
                }
                Err(e) if e.is::<GatewayRateLimit>() => End::Halt(e.to_string()),
                Err(e) => {
                    tracing::warn!(target: "discord_mcp::gateway", "gateway connection failed: {e:#}");
                    End::Reconnect
                }
            };
            let delay =
                match supervisor.disconnected(&mut session, end, started.elapsed(), jitter()) {
                    Recovery::RetryAfter(delay) => delay,
                    Recovery::Stopped => continue,
                    Recovery::RejectCredential => {
                        credentials.reject_generation(generation);
                        continue;
                    }
                    Recovery::Halt(reason) => {
                        tracing::warn!(target: "discord_mcp::gateway", "{reason}");
                        self.live.fail(reason);
                        writer = None;
                        blocked = true;
                        continue;
                    }
                };
            tokio::select! {
                () = tokio::time::sleep(delay) => (),
                _ = wants.token.changed() => (),
                _ = wants.online.changed() => (),
            }
        }
    }
}

impl crate::Discord {
    /// Returns nonce-matched Guild Members Chunk objects, including presences
    /// and missing IDs when Discord supplies them.
    pub async fn request_guild_members(
        &self,
        guilds: &[&str],
        filter: MemberFilter<'_>,
        presences: bool,
    ) -> Result<Vec<Value>> {
        self.credentials
            .read_for_login(async {
                self.connect_gateway()?;
                self.gateway.member_chunks(guilds, filter, presences).await
            })
            .await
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
    (session, supervisor): (&mut GatewaySession, &mut GatewaySupervisor),
    writer: &mut Option<writer::Writer>,
    wants: &mut Wants,
    key: (u64, u64),
) -> Result<End> {
    let timeout = match ready_timeout() {
        Ok(value) => value,
        Err(e) => return Ok(End::Halt(e.to_string())),
    };
    let compression = match CompressionMode::configured() {
        Ok(mode) => mode,
        Err(e) => return Ok(End::Halt(e.to_string())),
    };
    let threshold = match std::env::var("DISCORD_MCP_GATEWAY_LARGE_THRESHOLD") {
        Ok(value) => match large_threshold(Some(&value)) {
            Ok(value) => value,
            Err(e) => return Ok(End::Halt(e.to_string())),
        },
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => {
            return Ok(End::Halt(
                "invalid DISCORD_MCP_GATEWAY_LARGE_THRESHOLD".into(),
            ));
        }
    };
    let open = async {
        let origin = match session.resume_origin() {
            Some(origin) => origin,
            None => transport.gateway_origin().await?,
        };
        transport
            .websocket(&format!("{origin}{}", compression.query()))
            .await
    };
    let ws = tokio::select! {
        biased;
        () = wants.stopped(credentials, key) => return Ok(End::Stopped),
        result = tokio::time::timeout(timeout, open) => result.context("Gateway connection timed out")??,
    };
    let mut connection = Connection {
        ws,
        inflater: Inflater::new(),
        compression,
        transport,
        credentials,
        live,
        inbox,
        token: token.to_owned(),
        generation: key.0,
        timeout,
        threshold,
        sent: VecDeque::new(),
        supervisor,
    };
    let timing = tokio::select! {
        biased;
        () = wants.stopped(credentials, key) => return Ok(connection.stop(1000).await),
        result = tokio::time::timeout(timeout, connection.hello()) => result.context("Gateway HELLO timed out")??,
    };
    if session.resume_origin().is_none() {
        live.reset();
    }
    tokio::select! {
        biased;
        () = wants.stopped(credentials, key) => return Ok(connection.stop(1000).await),
        result = tokio::time::timeout(timeout, connection.identify_or_resume(session)) =>
            result.context("Gateway handshake timed out")??,
    }
    connection.run(session, writer, wants, timing, key).await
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
    compression: CompressionMode,
    transport: &'a Transport,
    credentials: &'a Credentials,
    live: &'a Live,
    inbox: &'a Inbox,
    token: String,
    generation: u64,
    timeout: Duration,
    threshold: Option<u8>,
    sent: VecDeque<Instant>,
    supervisor: &'a mut GatewaySupervisor,
}

impl<S: GatewaySocket> Connection<'_, S> {
    async fn hello(&mut self) -> Result<(Instant, Duration)> {
        let hello = loop {
            if let Some(payload) = self.read().await? {
                break payload;
            }
        };
        if hello["op"] == op::RECONNECT {
            self.close(4000).await;
            return Err(ReconnectRequested.into());
        }
        if hello["op"] != op::HELLO {
            return Err(anyhow::anyhow!("expected Gateway HELLO").context(Malformed));
        }
        let interval = hello["d"]["heartbeat_interval"]
            .as_u64()
            .filter(|ms| *ms > 0)
            .context("HELLO needs a positive heartbeat interval")
            .context(Malformed)?;
        Ok((Instant::now(), Duration::from_millis(interval)))
    }

    async fn identify_or_resume(&mut self, session: &mut GatewaySession) -> Result<()> {
        if let Some(data) = session.resume_payload(&self.token) {
            return self.send(op::RESUME, data).await;
        }
        *session = GatewaySession::default();
        let mut identify = json!({
            "token": self.token,
            "capabilities": CAPABILITIES,
            "properties": self.transport.gateway_properties().await,
            // "unknown" lets Discord apply the user's saved status.
            "presence": { "status": "unknown", "since": 0, "activities": [], "afk": false },
            "compress": self.compression == CompressionMode::Payload,
            "client_state": { "guild_versions": {} },
        });
        if let Some(threshold) = self.threshold {
            identify["large_threshold"] = json!(threshold);
        }
        self.send(op::IDENTIFY, identify).await
    }

    async fn run(
        &mut self,
        session: &mut GatewaySession,
        writer: &mut Option<writer::Writer>,
        wants: &mut Wants,
        (start, interval): (Instant, Duration),
        key: (u64, u64),
    ) -> Result<End> {
        start
            .checked_add(interval)
            .context("unusable Gateway heartbeat interval")?;
        let mut beats =
            Heartbeats::new(interval, jitter()).context("invalid heartbeat interval")?;
        let mut identify_at = None;
        let mut handshake_deadline = Instant::now() + self.timeout;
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
                    handshake_deadline = Instant::now() + self.timeout;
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
                            let resumable = payload["d"].as_bool()
                                .context("INVALID_SESSION needs a boolean").context(Malformed)?;
                            let was_resuming = session.resume_origin().is_some();
                            if was_resuming {
                                self.close(4000).await;
                                return Ok(End::InvalidSession(resumable));
                            }
                            if identify_at.is_none() {
                                let wait = self.supervisor.invalid_session_delay(session, resumable, jitter());
                                identify_at = Some(Instant::now() + wait);
                            }
                        }
                        Some(op::DISPATCH) if identify_at.is_some() => {
                            return Err(anyhow::anyhow!("dispatch before re-identification").context(Malformed));
                        }
                        Some(op::DISPATCH) => {
                            let end = {
                                let wanted = wants.online.borrow();
                                if *wanted == (true, key.1) { self.dispatch(&payload, session, writer)? } else { Some(End::Stopped) }
                            };
                            if let Some(end) = end {
                                self.live.disconnected();
                                self.inbox.disconnected();
                                let code = if matches!(end, End::Stopped | End::Halt(_)) { 1000 } else { 4000 };
                                self.close(code).await;
                                return Ok(end);
                            }
                            // Allow a long replay while contiguous dispatches keep arriving.
                            handshake_deadline = Instant::now() + self.timeout;
                        }
                        Some(code) => tracing::debug!(target: "discord_mcp::gateway", opcode = code, "unhandled Gateway opcode"),
                        None => return Err(anyhow::anyhow!("Gateway packet needs a numeric opcode").context(Malformed)),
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
            let account = data["user"]["id"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|id| *id != 0)
                .context("READY needs an account ID")?;
            if writer.as_ref().is_some_and(|w| w.account() != account) {
                return Ok(Some(End::Halt(
                    "credential changed accounts during the Gateway session".to_owned(),
                )));
            }
            if session.replayed_ready(data, seq) {
                return Ok(None);
            }
            if writer.is_none() {
                *writer = match writer::Writer::claim(account, &self.token) {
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
                if let Some(lease) = writer
                    && let Err(error) = lease.refresh(refreshed)
                {
                    return Ok(Some(End::Halt(format!(
                        "could not persist the refreshed credential generation: {error:#}"
                    ))));
                }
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
                lease.credential_generation(),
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
            Some(Sequence::Fenced) => Ok(Some(End::Halt(
                "Gateway writer lost its account lease".to_owned(),
            ))),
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
        tokio::time::timeout(
            self.timeout,
            self.ws.send(Message::text(payload.to_string())),
        )
        .await
        .context("Gateway send timed out")??;
        Ok(())
    }

    /// The next payload, or `None` while a compressed one is still arriving.
    async fn read(&mut self) -> Result<Option<Value>> {
        match self.ws.recv().await {
            Some(Ok(Message::Binary(bytes))) => self
                .inflater
                .decode(&bytes, self.compression)
                .context(Malformed),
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

/// Uniform in [0, 1).
fn jitter() -> f64 {
    f64::from(OsRng.next_u32()) / (f64::from(u32::MAX) + 1.0)
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::gateway_protocol::SessionCheckpoint;

    #[test]
    fn threshold_uses_the_protocol_range() {
        assert_eq!(large_threshold(None).unwrap(), None);
        assert_eq!(large_threshold(Some("25")).unwrap(), Some(25));
        assert_eq!(large_threshold(Some("250")).unwrap(), Some(250));
        assert!(large_threshold(Some("251")).is_err());
    }

    #[derive(Default)]
    struct FixtureSocket {
        events: VecDeque<Value>,
        sent: Vec<Value>,
        closes: Vec<u16>,
    }

    impl GatewaySocket for FixtureSocket {
        fn send(&mut self, message: Message) -> impl Future<Output = Result<()>> {
            let result = match message {
                Message::Text(text) => serde_json::from_str(text.as_str())
                    .map(|value| self.sent.push(value))
                    .map_err(Into::into),
                Message::Close(Some(close)) => {
                    self.closes.push(close.code.into());
                    Ok(())
                }
                _ => Ok(()),
            };
            std::future::ready(result)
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
            compression: CompressionMode::Stream,
            inflater: Inflater::new(),
            transport: &transport,
            credentials: &credentials,
            live: &live,
            inbox: &inbox,
            token: "fixture".to_owned(),
            generation: 0,
            timeout: Duration::from_secs(20),
            threshold: None,
            sent: VecDeque::new(),
            supervisor: &mut GatewaySupervisor::default(),
        };
        let mut session = GatewaySession::default();
        let dir = std::env::temp_dir().join(format!("discord-mcp-socket-{}", std::process::id()));
        let mut writer = Some(writer::Writer::claim_in(&dir, 123_421, "fixture").unwrap());
        connection.ws.events.extend([
            json!({"op":0,"t":"READY","s":9,"d":{"user":{"id":"123421"},"session_id":"s","resume_gateway_url":"wss://gateway.discord.gg"}}),
            json!({"op":7,"d":null}),
        ]);
        let interval = Duration::from_secs(30);
        // A handshake that took longer than the first jittered interval must
        // send its overdue heartbeat before processing the queued dispatches.
        let hello_at = Instant::now() - interval;
        assert_eq!(
            connection
                .run(
                    &mut session,
                    &mut writer,
                    &mut wants,
                    (hello_at, interval),
                    (0, 0)
                )
                .await
                .unwrap(),
            End::ReconnectNow
        );
        assert_eq!(connection.ws.sent.first(), Some(&json!({"op":1,"d":null})));
        assert_eq!(connection.ws.closes, [4000]);
        live.disconnected();
        let path = dir.join("fixture-checkpoint.json");
        serde_json::to_writer(
            std::fs::File::create(&path).unwrap(),
            session.checkpoint().unwrap(),
        )
        .unwrap();
        drop(session);
        drop(writer.take());
        connection.ws = FixtureSocket::default();
        let saved: SessionCheckpoint =
            serde_json::from_reader(std::fs::File::open(path).unwrap()).unwrap();
        writer = Some(writer::Writer::claim_in(&dir, 123_421, "fixture").unwrap());
        let mut session = GatewaySession::restore(
            saved,
            123_421,
            writer.as_ref().unwrap().credential_generation(),
            writer.as_ref().unwrap().generation(),
        )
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
                (Instant::now(), Duration::from_millis(10)),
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
                .run(
                    &mut session,
                    &mut writer,
                    &mut wants,
                    (Instant::now(), interval),
                    (0, 0)
                )
                .await
                .unwrap(),
            End::InvalidSession(true)
        );
        assert_eq!(session.sequence(), Some(10));
        connection.ws.events.push_back(json!({"op":9,"d":false}));
        assert_eq!(
            connection
                .run(
                    &mut session,
                    &mut writer,
                    &mut wants,
                    (Instant::now(), interval),
                    (0, 0)
                )
                .await
                .unwrap(),
            End::InvalidSession(false)
        );
        let mut host = GatewaySupervisor::default();
        host.disconnected(
            &mut session,
            End::InvalidSession(false),
            Duration::ZERO,
            0.5,
        );
        assert!(session.resume_payload("fixture").is_none());
        drop(writer);
        std::fs::remove_dir_all(dir).unwrap();
        drop(online);
    }
}
