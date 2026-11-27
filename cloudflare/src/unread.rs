//! A short-lived gateway session supplies the read states that REST does not expose.
use futures::{
    FutureExt, StreamExt,
    future::{Either, select},
};
use serde_json::{Value, json};
use std::time::Duration;
use worker::{Date, Delay, WebSocket, WebsocketEvent};

pub async fn unread(token: &str, args: &Value) -> Result<Value, String> {
    let work = snapshot(token).fuse();
    let timeout = Delay::from(Duration::from_secs(20)).fuse();
    futures::pin_mut!(work, timeout);
    let ready = match select(work, timeout).await {
        Either::Left((result, _)) => result?,
        Either::Right(_) => return Err("Discord gateway did not become ready in time".into()),
    };
    let now = discord_client::snowflake_at(Date::now().as_millis() as i64);
    let mut reducer = discord_client::inbox::State::default();
    reducer.apply("READY", &ready, now);
    Ok(render(&reducer, args, now))
}

pub(super) fn render(reducer: &discord_client::inbox::State, args: &Value, now: u64) -> Value {
    let mut result = reducer.unread(args["include_muted"].as_bool().unwrap_or(false), now);
    let limit = args["limit"].as_u64().unwrap_or(30).min(1000) as usize;
    result.truncate(limit);
    json!({"unread": result})
}

async fn snapshot(token: &str) -> Result<Value, String> {
    let ws = WebSocket::connect(
        "wss://gateway.discord.gg/?encoding=json&v=9"
            .parse()
            .map_err(|_| "invalid gateway URL")?,
    )
    .await
    .map_err(|e| e.to_string())?;
    struct CloseSocket<'a>(&'a WebSocket);
    impl Drop for CloseSocket<'_> {
        fn drop(&mut self) {
            let _ = self.0.close(Some(1000), Some("snapshot finished"));
        }
    }
    let _close = CloseSocket(&ws);
    let mut events = ws.events().map_err(|e| e.to_string())?;
    ws.accept().map_err(|e| e.to_string())?;
    while let Some(event) = events.next().await {
        let event = event.map_err(|e| e.to_string())?;
        let WebsocketEvent::Message(message) = event else {
            return Err("Discord gateway closed before READY".into());
        };
        let Some(text) = message.text() else {
            return Err("Discord gateway returned an unexpected binary message".into());
        };
        let packet: Value =
            serde_json::from_str(&text).map_err(|_| "Discord gateway returned invalid JSON")?;
        match packet["op"].as_u64() {
            Some(10) => {
                // Identify honestly as this client; do not impersonate a browser.
                ws.send(&json!({"op": 2, "d": {"token": token, "capabilities": 1734653,
                    "properties": {"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"},
                    "presence": {"status": "unknown", "since": 0, "activities": [], "afk": false},
                    "compress": false, "client_state": {"guild_versions": {}}}})).map_err(|e| e.to_string())?;
            }
            Some(1) => ws
                .send(&json!({"op": 1, "d": packet["s"]}))
                .map_err(|e| e.to_string())?,
            Some(0) if packet["t"] == "READY" => {
                return Ok(packet["d"].clone());
            }
            Some(7 | 9) => return Err("Discord gateway rejected or interrupted the session".into()),
            _ => {}
        }
    }
    Err("Discord gateway closed before READY".into())
}
