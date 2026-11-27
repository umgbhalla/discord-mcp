//! QR login through Discord's Remote Auth Gateway, the same flow the desktop
//! and web login pages use: we hand Discord an RSA public key, prove we hold the
//! private half, get a fingerprint to show as `https://discord.com/ra/{fp}`,
//! and once the user confirms on their phone, trade the ticket for a token
//! encrypted to our key. <https://docs.discord.food/remote-authentication/desktop>

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use rsa::{Oaep, RsaPrivateKey, pkcs8::EncodePublicKey, rand_core::OsRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use wreq::ws::{WebSocket, message::Message};

use crate::{credentials, transport::Transport};

const GATEWAY: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

#[derive(Debug, Clone)]
pub enum Step {
    /// The URL to encode as a QR code.
    Code(String, Instant),
    /// Someone scanned the code and is being asked to confirm on their phone.
    Scanned(String, Instant),
}

/// Runs one QR login session to completion and returns the token.
pub async fn login(transport: &Transport, mut on_step: impl FnMut(Step)) -> Result<String> {
    let key = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut OsRng, 2048)).await??;
    let public_key = key.to_public_key().to_public_key_der()?;

    let handshake_wait = Duration::from_secs(20);
    let mut ws = tokio::time::timeout(handshake_wait, transport.websocket(GATEWAY))
        .await
        .context("remote auth connection timed out")?
        .context("could not reach Discord's remote auth gateway")?;
    let hello = tokio::time::timeout(handshake_wait, receive(&mut ws))
        .await
        .context("remote auth HELLO timed out")??;
    let (deadline, interval) = hello_timing(&hello, Instant::now())?;
    let mut heartbeat = tokio::time::interval_at(Instant::now() + interval, interval);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let init = json!({"op": "init", "encoded_public_key": STANDARD.encode(public_key.as_bytes())});
    let mut fingerprint = String::new();
    let mut acked = true;
    let ticket = tokio::time::timeout_at(deadline, async {
        ws.send(text(&init)).await?;
        loop {
            let msg = tokio::select! {
                _ = heartbeat.tick() => {
                    if !acked {
                        bail!("remote auth heartbeat timed out; start a new login");
                    }
                    ws.send(text(&json!({"op": "heartbeat"}))).await?;
                    acked = false;
                    continue;
                }
                msg = receive(&mut ws) => msg?,
            };
            match msg["op"].as_str().unwrap_or_default() {
                "heartbeat_ack" => acked = true,
                "nonce_proof" => {
                    let nonce = decrypt(&key, &msg["encrypted_nonce"])?;
                    let proof =
                        json!({"op": "nonce_proof", "nonce": URL_SAFE_NO_PAD.encode(nonce)});
                    ws.send(text(&proof)).await?;
                }
                "pending_remote_init" => {
                    msg["fingerprint"]
                        .as_str()
                        .context("remote auth gateway sent no fingerprint")?
                        .clone_into(&mut fingerprint);
                    // The QR code must point at our key, or someone else's
                    // session would get the login.
                    if fingerprint != URL_SAFE_NO_PAD.encode(Sha256::digest(public_key.as_bytes()))
                    {
                        bail!("remote auth gateway sent a fingerprint for another key; try again");
                    }
                    on_step(Step::Code(
                        format!("https://discord.com/ra/{fingerprint}"),
                        deadline,
                    ));
                }
                "pending_ticket" => {
                    let payload = decrypt(&key, &msg["encrypted_user_payload"])?;
                    on_step(Step::Scanned(scanner_label(&payload)?, deadline));
                }
                "pending_login" => {
                    let ticket = msg["ticket"]
                        .as_str()
                        .context("remote auth gateway sent no ticket")?;
                    if fingerprint.is_empty() {
                        bail!("Discord sent a login ticket before the QR handshake completed");
                    }
                    break Ok::<_, anyhow::Error>(ticket.to_owned());
                }
                "cancel" => bail!("login was cancelled on the phone"),
                _ => {}
            }
        }
    })
    .await
    .context("the QR login expired; start a new login")??;
    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(1000u16, "")).await;
    let encrypted = tokio::time::timeout(
        handshake_wait,
        transport.exchange_remote_auth_ticket(&fingerprint, &ticket),
    )
    .await
    .context("remote auth ticket exchange timed out")??;
    let token = String::from_utf8(decrypt(&key, &Value::String(encrypted))?)?;
    credentials::clean(&token)
}

/// Display the account the phone selected, including a disambiguating ID.
fn scanner_label(payload: &[u8]) -> Result<String> {
    let mut fields = std::str::from_utf8(payload)?.splitn(4, ':');
    let account = fields
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|id| *id != 0)
        .context("remote auth returned no scanner account ID")?;
    let discriminator = fields.next().unwrap_or_default();
    let _avatar = fields.next();
    let username = fields
        .next()
        .filter(|s| !s.is_empty())
        .context("remote auth returned no scanner username")?;
    if username.chars().any(char::is_control) || !discriminator.bytes().all(|b| b.is_ascii_digit())
    {
        bail!("remote auth returned an invalid scanner name");
    }
    match discriminator {
        "" | "0" => Ok(format!("{username} (ID {account})")),
        value => Ok(format!("{username}#{value} (ID {account})")),
    }
}

fn hello_timing(hello: &Value, now: Instant) -> Result<(Instant, Duration)> {
    if hello["op"] != "hello" {
        bail!("expected a remote auth HELLO");
    }
    let duration = |field: &str| {
        hello[field]
            .as_u64()
            .filter(|n| *n > 0)
            .map(Duration::from_millis)
            .with_context(|| format!("remote auth HELLO needs a positive {field}"))
    };
    let expiry = now
        .checked_add(duration("timeout_ms")?)
        .context("invalid QR expiry")?;
    let interval = duration("heartbeat_interval")?;
    now.checked_add(interval)
        .context("invalid QR heartbeat interval")?;
    Ok((expiry, interval))
}

async fn receive(ws: &mut WebSocket) -> Result<Value> {
    loop {
        match ws.recv().await {
            Some(Ok(Message::Text(text))) => return Ok(serde_json::from_str(text.as_str())?),
            Some(Ok(Message::Close(frame))) => match frame.map(|f| u16::from(f.code)) {
                Some(4003) => bail!("the QR login expired; start a new login"),
                None => bail!("remote auth gateway closed the connection"),
                Some(code) => bail!("remote auth gateway closed the session (code {code})"),
            },
            Some(Ok(_)) => (),
            Some(Err(e)) => return Err(e).context("remote auth gateway connection failed"),
            None => bail!("remote auth gateway closed the connection"),
        }
    }
}

fn text(payload: &Value) -> Message {
    Message::text(payload.to_string())
}

fn decrypt(key: &RsaPrivateKey, b64: &Value) -> Result<Vec<u8>> {
    let data = STANDARD.decode(b64.as_str().context("missing encrypted field")?)?;
    key.decrypt(Oaep::new::<Sha256>(), &data)
        .map_err(|_| anyhow!("could not decrypt remote auth payload"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_confirmation_includes_the_account_id() {
        assert_eq!(scanner_label(b"42:0::sample").unwrap(), "sample (ID 42)");
        assert_eq!(
            scanner_label(b"42:0012:avatar:old:name").unwrap(),
            "old:name#0012 (ID 42)"
        );
        assert!(scanner_label(b"0:0::sample").is_err());
        assert!(scanner_label(b"42:0::sample\rhidden").is_err());
    }

    #[test]
    fn qr_timing_comes_from_hello() {
        let now = Instant::now();
        let hello = json!({"op":"hello","timeout_ms":142_637,"heartbeat_interval":41_250});
        assert_eq!(
            hello_timing(&hello, now).unwrap(),
            (
                now + Duration::from_millis(142_637),
                Duration::from_millis(41_250)
            )
        );
        assert!(hello_timing(&json!({"op":"heartbeat_ack"}), now).is_err());
        assert!(
            hello_timing(
                &json!({"op":"hello","timeout_ms":0,"heartbeat_interval":1}),
                now
            )
            .is_err()
        );
    }
}
