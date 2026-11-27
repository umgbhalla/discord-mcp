//! Keeps a gateway session open, as the web app does while it's open: zlib
//! transport compression, the web app's capabilities, heartbeats, resume
//! after drops, and a fresh identify when Discord ends the session. It
//! connects on the first tool call and stays until `discord_disconnect`, a
//! token change, or exit. Events feed [`live::Live`].
//! <https://docs.discord.food/gateway/using-gateway>

mod live;

use std::{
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
use crate::{credentials::Credentials, inbox::Inbox, transport::Transport};

const GATEWAY: &str = "wss://gateway.discord.gg";
const QUERY: &str = "/?encoding=json&v=9&compress=zlib-stream";
/// Capability flags the web client identifies with (as yapfast and
/// mautrix-discord use them).
const CAPABILITIES: u64 = 1_734_653;
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// The web client's quality-of-service heartbeat version.
const QOS_VERSION: u64 = 31;
const TIME_SPENT_INTERVAL: Duration = Duration::from_mins(30);
const READY_TIMEOUT: Duration = Duration::from_secs(20);

mod op {
    pub const DISPATCH: u64 = 0;
    pub const HEARTBEAT: u64 = 1;
    pub const IDENTIFY: u64 = 2;
    pub const RESUME: u64 = 6;
    pub const RECONNECT: u64 = 7;
    pub const INVALID_SESSION: u64 = 9;
    pub const HELLO: u64 = 10;
    pub const HEARTBEAT_ACK: u64 = 11;
    pub const QOS_HEARTBEAT: u64 = 40;
    pub const UPDATE_TIME_SPENT_SESSION_ID: u64 = 41;
}

mod close {
    pub const NOT_AUTHENTICATED: u16 = 4003;
    pub const AUTHENTICATION_FAILED: u16 = 4004;
    pub const INVALID_SEQ: u16 = 4007;
    pub const SESSION_TIMED_OUT: u16 = 4009;
    pub const TOO_MANY_SESSIONS: u16 = 4015;
}

/// What lets a closed connection be resumed.
#[derive(Default)]
struct Session {
    id: Option<String>,
    resume_url: Option<String>,
    seq: Option<u64>,
}

/// Inputs watched by the connection task.
struct Wants {
    token: watch::Receiver<Option<String>>,
    online: watch::Receiver<bool>,
    commands: mpsc::UnboundedReceiver<Value>,
}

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
    AuthFailed,
}

#[derive(Debug, thiserror::Error)]
#[error("gateway closed with code {0}")]
struct Closed(u16);

pub(crate) struct Gateway {
    live: Live,
    inbox: Arc<Inbox>,
    online: watch::Sender<bool>,
    commands: Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
}

impl Gateway {
    pub fn new(inbox: Arc<Inbox>) -> Self {
        let (live, commands) = Live::new();
        Self {
            live,
            inbox,
            online: watch::Sender::new(false),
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

    pub fn set_online(&self, online: bool) {
        self.online
            .send_if_modified(|current| std::mem::replace(current, online) != online);
    }

    pub fn guild_of(&self, channel_id: &str) -> Option<String> {
        self.live.guild_of(channel_id)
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
        if !self.live.is_ready() {
            let _ = self.live.wait_ready(Duration::from_secs(5)).await;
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
        let mut session = Session::default();
        let mut backoff = Duration::from_secs(1);
        loop {
            let token = wants.token.borrow_and_update().clone();
            let Some(token) = token.filter(|_| *wants.online.borrow_and_update()) else {
                session = Session::default();
                let changed = tokio::select! {
                    changed = wants.token.changed() => changed,
                    changed = wants.online.changed() => changed,
                };
                if changed.is_err() {
                    return;
                }
                continue;
            };

            let started = Instant::now();
            let ended = connect(
                &transport,
                &credentials,
                (&self.live, &self.inbox),
                token.clone(),
                &mut session,
                &mut wants,
            )
            .await;
            self.inbox.disconnected();
            match ended {
                Ok(End::Reconnect) => {
                    tracing::debug!(target: "discord_mcp::gateway", "gateway reconnecting");
                }
                Ok(End::ReconnectNow) => continue,
                Ok(End::Throttled) => {
                    tracing::warn!(target: "discord_mcp::gateway",
                        "too many Discord sessions open; close some clients. Retrying in a minute"
                    );
                    backoff = MAX_BACKOFF;
                }
                Ok(End::Stopped) => {
                    session = Session::default();
                    self.live.reset();
                    continue;
                }
                Ok(End::AuthFailed) => {
                    tracing::warn!(target: "discord_mcp::gateway", "gateway rejected the token; log in again");
                    session = Session::default();
                    self.live.reset();
                    credentials.reject(&token);
                    continue;
                }
                Err(e) => {
                    tracing::warn!(target: "discord_mcp::gateway", "gateway connection failed: {e:#}");
                }
            }
            if started.elapsed() > MAX_BACKOFF {
                backoff = Duration::from_secs(1);
            }
            tokio::time::sleep(backoff.mul_f64(0.5 + jitter())).await;
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }
}

async fn connect(
    transport: &Transport,
    credentials: &Credentials,
    (live, inbox): (&Live, &Inbox),
    token: String,
    session: &mut Session,
    wants: &mut Wants,
) -> Result<End> {
    let base = match (&session.id, &session.resume_url) {
        (Some(_), Some(url)) => url.as_str(),
        _ => GATEWAY,
    };
    let mut connection = Connection {
        ws: transport.websocket(&format!("{base}{QUERY}")).await?,
        inflater: Inflater::new(),
        transport,
        credentials,
        live,
        inbox,
        token,
    };
    let interval = connection.hello().await?;
    connection.identify_or_resume(session).await?;
    connection.run(session, wants, interval).await
}

struct Connection<'a> {
    ws: WebSocket,
    inflater: Inflater,
    transport: &'a Transport,
    credentials: &'a Credentials,
    live: &'a Live,
    inbox: &'a Inbox,
    token: String,
}

impl Connection<'_> {
    /// Waits for HELLO and returns the heartbeat interval.
    async fn hello(&mut self) -> Result<Duration> {
        let hello = loop {
            if let Some(payload) = self.read().await? {
                break payload;
            }
        };
        if hello["op"] != op::HELLO {
            bail!("gateway sent op {} before HELLO", hello["op"]);
        }
        let interval_ms = hello["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250);
        Ok(Duration::from_millis(interval_ms))
    }

    async fn identify_or_resume(&mut self, session: &mut Session) -> Result<()> {
        if let (Some(id), Some(seq)) = (&session.id, session.seq) {
            let resume = json!({ "token": self.token, "session_id": id, "seq": seq });
            return self.send(op::RESUME, resume).await;
        }
        *session = Session::default();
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
        session: &mut Session,
        wants: &mut Wants,
        interval: Duration,
    ) -> Result<End> {
        let mut next_heartbeat = Instant::now() + interval.mul_f64(jitter());
        let mut time_spent =
            tokio::time::interval_at(Instant::now() + TIME_SPENT_INTERVAL, TIME_SPENT_INTERVAL);
        let mut acked = true;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next_heartbeat) => {
                    if !acked {
                        return Ok(End::Reconnect); // zombie connection
                    }
                    self.heartbeat(session).await?;
                    acked = false;
                    next_heartbeat = Instant::now() + interval;
                }
                _ = time_spent.tick(), if session.id.is_some() => {
                    self.update_time_spent(session).await?;
                }
                changed = wants.token.changed() => {
                    if changed.is_err() || wants.token.borrow().as_deref() != Some(self.token.as_str()) {
                        return Ok(self.stop().await);
                    }
                }
                changed = wants.online.changed() => {
                    if changed.is_err() || !*wants.online.borrow() {
                        return Ok(self.stop().await);
                    }
                }
                Some(command) = wants.commands.recv(), if self.live.is_ready() => {
                    tracing::debug!(target: "discord_mcp::gateway", "send op {}", command["op"]);
                    self.ws.send(Message::text(command.to_string())).await?;
                }
                payload = self.read() => {
                    let payload = match payload {
                        Ok(Some(payload)) => payload,
                        Ok(None) => continue,
                        Err(e) => return closed(&e, session).ok_or(e),
                    };
                    if payload["op"] == op::HEARTBEAT_ACK {
                        acked = true;
                    } else if let Some(end) = self.on_payload(&payload, session).await? {
                        return Ok(end);
                    }
                }
            }
        }
    }

    async fn on_payload(&mut self, payload: &Value, session: &mut Session) -> Result<Option<End>> {
        if let Some(seq) = payload["s"].as_u64() {
            session.seq = Some(seq);
        }
        match payload["op"].as_u64() {
            Some(op::DISPATCH) => {
                let (event, data) = (payload["t"].as_str().unwrap_or_default(), &payload["d"]);
                if event == "READY" {
                    self.on_ready(data, session);
                    self.update_time_spent(session).await?;
                }
                let ops = self.live.handle(event, data);
                self.inbox.dispatch(payload["s"].as_u64(), &ops);
                if event == "RESUMED" {
                    self.inbox.resumed();
                }
            }
            Some(op::HEARTBEAT) => self.heartbeat(session).await?,
            Some(op::RECONNECT) => return Ok(Some(End::ReconnectNow)),
            Some(op::INVALID_SESSION) => {
                if payload["d"] != true {
                    *session = Session::default();
                }
                tokio::time::sleep(Duration::from_secs_f64(1.0 + 4.0 * jitter())).await;
                return Ok(Some(End::ReconnectNow));
            }
            _ => {}
        }
        Ok(None)
    }

    fn on_ready(&mut self, ready: &Value, session: &mut Session) {
        session.id = ready["session_id"].as_str().map(str::to_owned);
        session.resume_url = ready["resume_gateway_url"].as_str().map(str::to_owned);
        tracing::info!(target: "discord_mcp::gateway", "gateway ready");
        // Discord may hand out a new token (AUTH_TOKEN_REFRESH capability).
        if let Some(refreshed) = ready["auth_token"].as_str()
            && self.credentials.refresh(&self.token, refreshed)
        {
            refreshed.clone_into(&mut self.token);
        }
    }

    /// A heartbeat as the web client sends it, with its quality-of-service report: an open,
    /// focused window.
    async fn heartbeat(&mut self, session: &Session) -> Result<()> {
        let qos = json!({ "active": true, "ver": QOS_VERSION, "reasons": ["foregrounded"] });
        self.send(op::QOS_HEARTBEAT, json!({ "seq": session.seq, "qos": qos }))
            .await
    }

    /// Reports the analytics session, on connect and every 30 minutes, each
    /// time followed by a heartbeat as the web client does.
    async fn update_time_spent(&mut self, session: &Session) -> Result<()> {
        let payload = self.transport.time_spent_session().await;
        self.send(op::UPDATE_TIME_SPENT_SESSION_ID, payload).await?;
        self.heartbeat(session).await
    }

    /// Closes with 1000, which ends the session so Discord shows the user
    /// offline right away.
    async fn stop(&mut self) -> End {
        let normal = CloseFrame {
            code: CloseCode::from(1000),
            reason: "".into(),
        };
        let _ = self.ws.send(Message::close(normal)).await;
        End::Stopped
    }

    async fn send(&mut self, op: u64, data: Value) -> Result<()> {
        tracing::debug!(target: "discord_mcp::gateway", "send op {op}");
        let payload = json!({ "op": op, "d": data });
        self.ws.send(Message::text(payload.to_string())).await?;
        Ok(())
    }

    /// The next payload, or `None` while a compressed one is still arriving.
    async fn read(&mut self) -> Result<Option<Value>> {
        match self.ws.recv().await {
            Some(Ok(Message::Binary(bytes))) => match self.inflater.push(&bytes)? {
                Some(json) => Ok(Some(serde_json::from_slice(&json)?)),
                None => Ok(None),
            },
            Some(Ok(Message::Text(text))) => Ok(Some(serde_json::from_str(text.as_str())?)),
            Some(Ok(Message::Close(frame))) => {
                Err(Closed(frame.map_or(1005, |f| f.code.into())).into())
            }
            Some(Ok(_)) => Ok(None),
            Some(Err(e)) => Err(e).context("gateway read failed"),
            None => Err(Closed(1006).into()),
        }
    }
}

/// How a close by Discord ends the connection; `None` if `error` isn't one.
fn closed(error: &anyhow::Error, session: &mut Session) -> Option<End> {
    let Closed(code) = error.downcast_ref::<Closed>()?;
    Some(match *code {
        close::AUTHENTICATION_FAILED => End::AuthFailed,
        close::NOT_AUTHENTICATED | close::INVALID_SEQ | close::SESSION_TIMED_OUT => {
            *session = Session::default();
            End::Reconnect
        }
        close::TOO_MANY_SESSIONS => End::Throttled,
        _ => End::Reconnect,
    })
}

/// zlib-stream transport compression: one zlib context for the whole
/// connection; each payload ends with a sync flush marker.
struct Inflater {
    zlib: Decompress,
    pending: Vec<u8>,
}

impl Inflater {
    const SYNC_FLUSH: [u8; 4] = [0, 0, 0xff, 0xff];

    fn new() -> Self {
        Self {
            zlib: Decompress::new(true),
            pending: Vec::new(),
        }
    }

    fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>> {
        self.pending.extend_from_slice(frame);
        if !self.pending.ends_with(&Self::SYNC_FLUSH) {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(self.pending.len() * 4);
        let mut input = self.pending.as_slice();
        loop {
            if out.capacity() - out.len() < 4096 {
                out.reserve(out.capacity().max(4096));
            }
            let before = self.zlib.total_in();
            self.zlib
                .decompress_vec(input, &mut out, FlushDecompress::Sync)?;
            let consumed = usize::try_from(self.zlib.total_in() - before)?;
            input = &input[consumed..];
            if input.is_empty() && out.len() < out.capacity() {
                break;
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

    use super::Inflater;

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
