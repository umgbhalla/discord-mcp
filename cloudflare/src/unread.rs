//! A short-lived gateway session supplies the read states that REST does not expose.
use discord_client::{
    gateway_driver::{Action, Driver, Identity},
    gateway_protocol::{GatewaySession, GatewaySupervisor},
};
use futures::{
    FutureExt,
    future::{Either, select},
};
use serde_json::{Value, json};
use std::time::Duration;
use worker::{Date, Delay};

use crate::discord::DiscordNetwork;

pub async fn unread(network: &DiscordNetwork, token: &str, args: &Value) -> Result<Value, String> {
    let mut reducer = discord_client::inbox::State::default();
    {
        let work = snapshot(network, token, &mut reducer).fuse();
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

/// One short Gateway session through the account's network route (the same
/// connector the inbox uses), read until READY_SUPPLEMENTAL, then closed.
async fn snapshot(
    network: &DiscordNetwork,
    token: &str,
    reducer: &mut discord_client::inbox::State,
) -> Result<(), String> {
    use discord_client::{
        gateway_protocol::{CloseAction, close_action},
        platform::{Frame, GatewayConnector, GatewaySocket},
    };
    let mut socket = network.connect("").await.map_err(|e| format!("{e:#}"))?;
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
    let mut zlib = discord_client::gateway_zlib::ZlibStream::default();
    let result = loop {
        let wait = driver
            .next_deadline()
            .map_or(20_000, |at| at.saturating_sub(now()).max(0));
        let frame = {
            let next = socket.recv();
            let timer = Delay::from(Duration::from_millis(u64::try_from(wait).unwrap_or(0)));
            futures::pin_mut!(next, timer);
            match select(next, timer).await {
                Either::Left((frame, _)) => Some(frame),
                Either::Right(_) => None,
            }
        };
        let actions = match frame {
            None => driver.on_timer(now(), &mut session),
            // A clean end after READY still yields usable read states.
            Some(None) => break ready_or("Discord closed the gateway before READY", reducer),
            Some(Some(Err(e))) => break Err(format!("{e:#}")),
            Some(Some(Ok(Frame::Close(close)))) => {
                let code = close.map_or(1005, |(code, _)| code);
                if code == 1000 {
                    break ready_or("Discord closed the gateway before READY", reducer);
                }
                // Read the close code (register G18): a rejected credential
                // or rate limit is reported as such, not as a generic failure.
                break Err(match close_action(code) {
                    CloseAction::RejectCredential => {
                        format!("credential_rejected: Discord closed the gateway ({code})")
                    }
                    CloseAction::Throttle => {
                        format!("gateway_cooldown: Discord closed the gateway ({code})")
                    }
                    _ => format!("Discord closed the gateway ({code})"),
                });
            }
            // zlib-stream: inflate through the connection's one context.
            Some(Some(Ok(Frame::Binary(bytes)))) => match zlib.push(&bytes) {
                Err(e) => break Err(format!("{e:#}")),
                Ok(None) => continue,
                Ok(Some(payload)) => match String::from_utf8(payload) {
                    Ok(text) => driver.on_text(
                        &text,
                        now(),
                        &mut session,
                        &mut supervisor,
                        js_sys::Math::random(),
                    ),
                    Err(_) => break Err("Discord sent a Gateway payload that is not UTF-8".into()),
                },
            },
            Some(Some(Ok(Frame::Text(text)))) => driver.on_text(
                &text,
                now(),
                &mut session,
                &mut supervisor,
                js_sys::Math::random(),
            ),
        };
        let mut finished = None;
        for action in actions {
            match action {
                Action::Send(packet) => {
                    if let Err(e) = socket.send(Frame::Text(packet.to_string())).await {
                        finished = Some(Err(format!("{e:#}")));
                        break;
                    }
                }
                Action::Close(_) | Action::Disconnected | Action::InvalidateCheckpoint => {}
                Action::End(end) => {
                    finished = Some(Err(format!("Discord gateway ended the snapshot ({end:?})")));
                    break;
                }
                Action::Dispatch { event, seq, data } => {
                    driver.dispatched(now());
                    if last_seq.is_some_and(|last| seq <= last) {
                        continue;
                    }
                    if last_seq.is_some_and(|last| last.checked_add(1) != Some(seq)) {
                        finished = Some(Err("Discord gateway snapshot has a sequence gap".into()));
                        break;
                    }
                    last_seq = Some(seq);
                    reducer.apply(&event, &data, discord_client::snowflake_at(now()));
                    if event == "READY_SUPPLEMENTAL" {
                        finished = Some(Ok(()));
                        break;
                    }
                }
            }
        }
        if let Some(result) = finished {
            break result;
        }
    };
    // A one-shot snapshot ends its session (register G50 records this cost).
    let _ = socket
        .send(Frame::Close(Some((1000, "snapshot finished".into()))))
        .await;
    result
}

fn ready_or(message: &str, reducer: &discord_client::inbox::State) -> Result<(), String> {
    if reducer.my_id().is_empty() {
        Err(message.into())
    } else {
        Ok(())
    }
}

/// Client properties the Worker identifies with: honestly as this client, not a browser.
pub(crate) fn hosted_properties() -> serde_json::Value {
    json!({"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"})
}
