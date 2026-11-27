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
use wreq::ws::message::Message;

use crate::{credentials, transport::Transport};

const GATEWAY: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

#[derive(Debug, Clone)]
pub enum Step {
    /// The URL to encode as a QR code.
    Code(String, Option<Instant>),
    /// Someone scanned the code and is being asked to confirm on their phone.
    Scanned(String),
}

/// Runs one QR login session to completion and returns the token.
pub async fn login(transport: &Transport, mut on_step: impl FnMut(Step)) -> Result<String> {
    let key = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut OsRng, 2048)).await??;
    let public_key = key.to_public_key().to_public_key_der()?;

    let mut ws = transport
        .websocket(GATEWAY)
        .await
        .context("could not reach Discord's remote auth gateway")?;

    let mut heartbeat = tokio::time::interval(Duration::from_secs(40));
    heartbeat.tick().await;
    let mut fingerprint = String::new();
    let mut expires_at = None;

    loop {
        let expiry = async {
            match expires_at {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        let msg = tokio::select! {
            () = expiry => bail!("the QR login expired; start a new login"),
            _ = heartbeat.tick() => {
                ws.send(text(&json!({"op": "heartbeat"}))).await?;
                continue;
            }
            msg = ws.recv() => msg,
        };
        let msg = match msg {
            Some(Ok(Message::Text(t))) => t.as_str().to_owned(),
            Some(Ok(Message::Close(frame))) => match frame.map(|f| u16::from(f.code)) {
                Some(4003) => bail!("the QR login expired; start a new login"),
                None => bail!("remote auth gateway closed the connection"),
                Some(code) => bail!("remote auth gateway closed the session (code {code})"),
            },
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e).context("remote auth gateway connection failed"),
            None => bail!("remote auth gateway closed the connection"),
        };
        let msg: Value = serde_json::from_str(&msg)?;
        match msg["op"].as_str().unwrap_or_default() {
            "hello" => {
                expires_at = msg["timeout_ms"]
                    .as_u64()
                    .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
                if let Some(ms) = msg["heartbeat_interval"].as_u64() {
                    let every = Duration::from_millis(ms.max(1000));
                    heartbeat =
                        tokio::time::interval_at(tokio::time::Instant::now() + every, every);
                }
                let init = json!({"op": "init", "encoded_public_key": STANDARD.encode(public_key.as_bytes())});
                ws.send(text(&init)).await?;
            }
            "nonce_proof" => {
                let nonce = decrypt(&key, &msg["encrypted_nonce"])?;
                let proof = json!({"op": "nonce_proof", "nonce": URL_SAFE_NO_PAD.encode(nonce)});
                ws.send(text(&proof)).await?;
            }
            "pending_remote_init" => {
                fingerprint = msg["fingerprint"]
                    .as_str()
                    .context("remote auth gateway sent no fingerprint")?
                    .to_owned();
                // The QR code must point at our key, or someone else's
                // session would get the login.
                if fingerprint != URL_SAFE_NO_PAD.encode(Sha256::digest(public_key.as_bytes())) {
                    bail!("remote auth gateway sent a fingerprint for another key; try again");
                }
                on_step(Step::Code(
                    format!("https://discord.com/ra/{fingerprint}"),
                    expires_at,
                ));
            }
            "pending_ticket" => {
                // id:discriminator:avatar:username
                let payload = decrypt(&key, &msg["encrypted_user_payload"])?;
                let payload = String::from_utf8_lossy(&payload);
                let mut fields = payload.splitn(4, ':');
                let account = fields
                    .next()
                    .and_then(|id| id.parse::<u64>().ok())
                    .context("remote auth returned no scanner account ID")?;
                let discriminator = fields.next().unwrap_or_default();
                let _avatar = fields.next();
                let username = fields
                    .next()
                    .context("remote auth returned no scanner username")?;
                let tag = match discriminator {
                    "" | "0" => username.to_owned(),
                    value => format!("{username}#{value}"),
                };
                on_step(Step::Scanned(format!("{tag} (ID {account})")));
            }
            "pending_login" => {
                let ticket = msg["ticket"]
                    .as_str()
                    .context("remote auth gateway sent no ticket")?;
                let _ = ws.close(1000u16, "").await;
                let encrypted = transport
                    .exchange_remote_auth_ticket(&fingerprint, ticket)
                    .await?;
                let token = String::from_utf8(decrypt(&key, &Value::String(encrypted))?)?;
                return credentials::clean(&token);
            }
            "cancel" => bail!("login was cancelled on the phone"),
            _ => {}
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
