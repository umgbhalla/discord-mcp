//! A short-lived gateway session supplies the read states that REST does not expose.
use discord_client::{
    gateway_driver::{Action, Driver, Identity},
    gateway_protocol::{GatewaySession, GatewaySupervisor},
};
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
    let now = || Date::now().as_millis() as i64;
    let mut session = GatewaySession::default();
    let mut supervisor = GatewaySupervisor::default();
    let identity = Identity {
        token: token.to_owned(),
        properties: hosted_properties(),
        client_state: json!({"guild_versions": {}}),
        compress: false,
        large_threshold: None,
    };
    let mut driver = Driver::new(identity, Duration::from_secs(20), false, now());
    let mut last_seq: Option<u64> = None;
    loop {
        let received_actions = match driver.next_deadline() {
            Some(at) => {
                let wait = u64::try_from(at - now()).unwrap_or(0);
                let timer = Delay::from(Duration::from_millis(wait));
                let packet = events.next();
                futures::pin_mut!(timer, packet);
                match select(packet, timer).await {
                    Either::Left((event, _)) => {
                        received(event, &mut driver, &mut session, &mut supervisor, now())?
                    }
                    Either::Right(_) => Some(driver.on_timer(now(), &mut session)),
                }
            }
            None => received(
                events.next().await,
                &mut driver,
                &mut session,
                &mut supervisor,
                now(),
            )?,
        };
        let Some(actions) = received_actions else {
            // A clean end after READY still yields usable read states.
            return if reducer.my_id().is_empty() {
                Err("Discord gateway closed before READY".into())
            } else {
                Ok(())
            };
        };
        for action in actions {
            match action {
                Action::Send(packet) => ws.send(&packet).map_err(|e| e.to_string())?,
                Action::Close(code) => {
                    let _ = ws.close(Some(code), Some("snapshot ended"));
                }
                Action::End(end) => {
                    return Err(format!("Discord gateway ended the snapshot ({end:?})"));
                }
                Action::Disconnected | Action::InvalidateCheckpoint => {}
                Action::Dispatch { event, seq, data } => {
                    driver.dispatched(now());
                    if last_seq.is_some_and(|last| seq <= last) {
                        continue;
                    }
                    if last_seq.is_some_and(|last| last.checked_add(1) != Some(seq)) {
                        return Err("Discord gateway snapshot has a sequence gap".into());
                    }
                    last_seq = Some(seq);
                    reducer.apply(&event, &data, discord_client::snowflake_at(now()));
                    if event == "READY_SUPPLEMENTAL" {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Feeds one socket event to the driver. A clean close or end of stream
/// finishes the snapshot if READY was seen.
/// `None` means the stream ended cleanly (end of events or close 1000).
fn received(
    event: Option<worker::Result<WebsocketEvent>>,
    driver: &mut Driver,
    session: &mut GatewaySession,
    supervisor: &mut GatewaySupervisor,
    now: i64,
) -> Result<Option<Vec<Action>>, String> {
    let Some(event) = event else {
        return Ok(None);
    };
    match event.map_err(|e| e.to_string())? {
        WebsocketEvent::Message(message) => {
            let Some(text) = message.text() else {
                return Err("Discord gateway returned an unexpected binary message".into());
            };
            Ok(Some(driver.on_text(
                &text,
                now,
                session,
                supervisor,
                js_sys::Math::random(),
            )))
        }
        WebsocketEvent::Close(close) if close.code() == 1000 => Ok(None),
        WebsocketEvent::Close(close) => {
            Err(format!("Discord closed the gateway ({})", close.code()))
        }
    }
}

/// Client properties the Worker identifies with: honestly as this client, not a browser.
pub(crate) fn hosted_properties() -> serde_json::Value {
    json!({"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"})
}
