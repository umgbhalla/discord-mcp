//! Keeps a gateway session open, as the web app does while it's open: zlib
//! transport compression, the web app's capabilities, heartbeats, resume
//! after drops, and a fresh identify when Discord ends the session. It
//! connects on the first tool call and stays until `discord_disconnect`, a
//! token change, or exit. Events feed [`crate::live::Live`].
//! <https://docs.discord.food/gateway/using-gateway>

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use flate2::{Decompress, FlushDecompress};
use rsa::rand_core::{OsRng, RngCore};
use serde_json::{Value, json};
use tokio::{sync::watch, time::Instant};
use wreq::ws::{
    WebSocket,
    message::{CloseCode, CloseFrame, Message},
};

use crate::{discord::Discord, token};

const GATEWAY: &str = "wss://gateway.discord.gg";
const QUERY: &str = "/?encoding=json&v=9&compress=zlib-stream";
/// Capability flags the web client identifies with (as yapfast and
/// mautrix-discord use them).
const CAPABILITIES: u64 = 1_734_653;
const MAX_BACKOFF: Duration = Duration::from_secs(60);

mod op {
    pub const DISPATCH: u64 = 0;
    pub const HEARTBEAT: u64 = 1;
    pub const IDENTIFY: u64 = 2;
    pub const RESUME: u64 = 6;
    pub const RECONNECT: u64 = 7;
    pub const INVALID_SESSION: u64 = 9;
    pub const HELLO: u64 = 10;
    pub const HEARTBEAT_ACK: u64 = 11;
}

mod close {
    pub const AUTHENTICATION_FAILED: u16 = 4004;
    pub const INVALID_SEQ: u16 = 4007;
    pub const SESSION_TIMED_OUT: u16 = 4009;
}

/// What lets a closed connection be resumed.
#[derive(Default)]
struct Session {
    id: Option<String>,
    resume_url: Option<String>,
    seq: Option<u64>,
}

/// What the user wants: a token, and whether to be connected.
struct Wants {
    token: watch::Receiver<Option<String>>,
    online: watch::Receiver<bool>,
}

enum End {
    /// Connect again, resuming if the session allows.
    Reconnect,
    /// The token changed or the user went offline: close without backoff.
    Stopped,
    /// Discord rejected the token.
    AuthFailed,
}

#[derive(Debug, thiserror::Error)]
#[error("gateway closed with code {0}")]
struct Closed(u16);

pub fn spawn(discord: Arc<Discord>) {
    tokio::spawn(run(discord));
}

async fn run(discord: Arc<Discord>) {
    let mut wants = Wants {
        token: discord.subscribe_token(),
        online: discord.subscribe_online(),
    };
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
        match connect(&discord, token.clone(), &mut session, &mut wants).await {
            Ok(End::Reconnect) => tracing::debug!("gateway reconnecting"),
            Ok(End::Stopped) => {
                session = Session::default();
                discord.live.reset();
                continue;
            }
            Ok(End::AuthFailed) => {
                tracing::warn!("gateway rejected the token; log in again");
                session = Session::default();
                discord.live.reset();
                discord.forget_token(&token);
                continue;
            }
            Err(e) => tracing::warn!("gateway connection failed: {e:#}"),
        }
        if started.elapsed() > MAX_BACKOFF {
            backoff = Duration::from_secs(1);
        }
        tokio::time::sleep(backoff.mul_f64(0.5 + jitter())).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn connect(
    discord: &Discord,
    token: String,
    session: &mut Session,
    wants: &mut Wants,
) -> Result<End> {
    let base = match (&session.id, &session.resume_url) {
        (Some(_), Some(url)) => url.as_str(),
        _ => GATEWAY,
    };
    let mut connection = Connection {
        ws: discord.websocket(&format!("{base}{QUERY}")).await?,
        inflater: Inflater::new(),
        discord,
        token,
    };
    let interval = connection.hello().await?;
    connection.identify_or_resume(session).await?;
    connection.run(session, wants, interval).await
}

struct Connection<'a> {
    ws: WebSocket,
    inflater: Inflater,
    discord: &'a Discord,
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
            "properties": self.discord.gateway_properties().await,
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
        let mut commands = self.discord.live.command_rx.lock().await;
        let mut next_heartbeat = Instant::now() + interval.mul_f64(jitter());
        let mut acked = true;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next_heartbeat) => {
                    if !acked {
                        return Ok(End::Reconnect); // zombie connection
                    }
                    self.send(op::HEARTBEAT, json!(session.seq)).await?;
                    acked = false;
                    next_heartbeat = Instant::now() + interval;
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
                Some(command) = commands.recv() => {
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
                }
                self.discord.live.handle(event, data);
            }
            Some(op::HEARTBEAT) => self.send(op::HEARTBEAT, json!(session.seq)).await?,
            Some(op::RECONNECT) => return Ok(Some(End::Reconnect)),
            Some(op::INVALID_SESSION) => {
                if payload["d"] != true {
                    *session = Session::default();
                }
                tokio::time::sleep(Duration::from_secs_f64(1.0 + 4.0 * jitter())).await;
                return Ok(Some(End::Reconnect));
            }
            _ => {}
        }
        Ok(None)
    }

    fn on_ready(&mut self, ready: &Value, session: &mut Session) {
        session.id = ready["session_id"].as_str().map(str::to_owned);
        session.resume_url = ready["resume_gateway_url"].as_str().map(str::to_owned);
        tracing::info!("gateway ready");
        // Discord may hand out a new token (AUTH_TOKEN_REFRESH capability).
        if let Some(refreshed) = ready["auth_token"].as_str() {
            refreshed.clone_into(&mut self.token);
            if let Err(e) = token::store(&self.token) {
                tracing::warn!("{e:#}");
            }
            self.discord.set_token(Some(self.token.clone()));
        }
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
        close::INVALID_SEQ | close::SESSION_TIMED_OUT => {
            *session = Session::default();
            End::Reconnect
        }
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
