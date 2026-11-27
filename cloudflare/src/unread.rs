//! A short-lived gateway session supplies the read states that REST does not expose.
use discord_client::gateway_protocol::{Heartbeats, identify_payload};
use futures::{
    FutureExt, StreamExt,
    future::{Either, select},
};
use serde_json::{Value, json};
use std::time::Duration;
use worker::{Date, Delay, WebSocket, WebsocketEvent};

pub async fn unread(token: &str, args: &Value) -> Result<Value, String> {
    let mut reducer = discord_client::inbox::State::default();
    {
        let work = snapshot(token, &mut reducer).fuse();
        let timeout = Delay::from(Duration::from_secs(20)).fuse();
        futures::pin_mut!(work, timeout);
        if let Either::Left((result, _)) = select(work, timeout).await {
            result?;
        }
    }
    if reducer.my_id().is_empty() {
        return Err("Discord gateway did not become ready in time".into());
    }
    let now = discord_client::snowflake_at(Date::now().as_millis() as i64);
    let include_muted = args["include_muted"].as_bool().unwrap_or(false);
    Ok(render(
        reducer.unread(include_muted, now),
        reducer.unread_coverage(include_muted, now),
        args,
    ))
}

pub(super) fn render(
    mut result: Vec<discord_client::inbox::Unread>,
    coverage: discord_client::inbox::model::UnreadCoverage,
    args: &Value,
) -> Value {
    let limit = usize::try_from(args["limit"].as_u64().unwrap_or(30)).unwrap_or(usize::MAX);
    result.truncate(limit);
    json!({"unread": result, "coverage": coverage})
}

async fn snapshot(token: &str, reducer: &mut discord_client::inbox::State) -> Result<(), String> {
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
    let mut last_seq: Option<u64> = None;
    let mut started = Date::now().as_millis();
    let elapsed = |start: u64| Duration::from_millis(Date::now().as_millis().saturating_sub(start));
    let mut heartbeats: Option<Heartbeats> = None;
    loop {
        let next = if let Some(beats) = &mut heartbeats {
            let timer = Delay::from(beats.deadline().saturating_sub(elapsed(started)));
            let packet = events.next();
            futures::pin_mut!(timer, packet);
            match select(packet, timer).await {
                Either::Left((event, _)) => event,
                Either::Right(_) => {
                    let now = elapsed(started);
                    if beats.expired(now) {
                        return Err("snapshot heartbeat not acknowledged".into());
                    }
                    ws.send(&json!({"op":1,"d":last_seq}))
                        .map_err(|e| e.to_string())?;
                    beats.sent(now, true);
                    continue;
                }
            }
        } else {
            events.next().await
        };
        let Some(event) = next else {
            break;
        };
        let message = match event.map_err(|e| e.to_string())? {
            WebsocketEvent::Message(message) => message,
            WebsocketEvent::Close(close) if close.code() == 1000 => break,
            WebsocketEvent::Close(close) => {
                return Err(format!("Discord closed the gateway ({})", close.code()));
            }
        };
        let Some(text) = message.text() else {
            return Err("Discord gateway returned an unexpected binary message".into());
        };
        let packet: Value =
            serde_json::from_str(&text).map_err(|_| "Discord gateway returned invalid JSON")?;
        match packet["op"].as_u64() {
            Some(10) => {
                let interval = packet["d"]["heartbeat_interval"]
                    .as_u64()
                    .filter(|v| *v > 0)
                    .ok_or("invalid heartbeat interval")?;
                started = Date::now().as_millis();
                heartbeats =
                    Heartbeats::new(Duration::from_millis(interval), js_sys::Math::random());
                let identify = identify_payload(
                    token,
                    &hosted_properties(),
                    &json!({"guild_versions": {}}),
                    false,
                    None,
                );
                ws.send(&json!({"op": 2, "d": identify}))
                    .map_err(|e| e.to_string())?;
            }
            Some(1) => {
                ws.send(&json!({"op": 1, "d": last_seq}))
                    .map_err(|e| e.to_string())?;
                if let Some(beats) = &mut heartbeats {
                    beats.sent(elapsed(started), false);
                }
            }
            Some(11) => {
                if let Some(beats) = &mut heartbeats {
                    beats.acknowledge(elapsed(started));
                }
            }
            Some(0) => {
                let seq = packet["s"].as_u64().ok_or("missing dispatch sequence")?;
                if last_seq.is_some_and(|last| seq <= last) {
                    continue;
                }
                if last_seq.is_some_and(|last| last.checked_add(1) != Some(seq)) {
                    return Err("Discord gateway snapshot has a sequence gap".into());
                }
                last_seq = Some(seq);
                let event = packet["t"].as_str().unwrap_or_default();
                reducer.apply(
                    event,
                    &packet["d"],
                    discord_client::snowflake_at(Date::now().as_millis() as i64),
                );
                if event == "READY_SUPPLEMENTAL" {
                    return Ok(());
                }
            }
            Some(7 | 9) => return Err("Discord gateway rejected or interrupted the session".into()),
            _ => {}
        }
    }
    if reducer.my_id().is_empty() {
        Err("Discord gateway closed before READY".into())
    } else {
        Ok(())
    }
}

/// Client properties the Worker identifies with: honestly as this client, not a browser.
pub(crate) fn hosted_properties() -> serde_json::Value {
    json!({"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"})
}
