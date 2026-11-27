//! Login flows: the terminal one (`discord-mcp login`) and the in-MCP one,
//! which serves the QR code on a loopback page so the MCP client can send the
//! user there via URL elicitation. The token never passes through the page or
//! the MCP client; it is decrypted here and goes straight to the keyring.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use qrcode::{QrCode, render::svg, render::unicode};
use rsa::rand_core::{OsRng, RngCore};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::watch,
    time::Instant,
};

mod password;
mod remote_auth;

use crate::{
    credentials::{self, Credentials},
    transport::Transport,
};

/// Validates the token, persists it, and makes it live. Returns the username.
pub(crate) async fn with_token(
    transport: &Transport,
    credentials: &Credentials,
    token: &str,
) -> Result<String> {
    let generation = credentials.begin_login()?;
    let token = credentials::clean(token)?;
    finish(transport, credentials, generation, token).await
}

async fn finish(
    transport: &Transport,
    credentials: &Credentials,
    generation: u64,
    token: String,
) -> Result<String> {
    let username = transport
        .validate_token(&token)
        .await
        .context("could not verify the new token")?;
    credentials.save_login(generation, token)?;
    Ok(username)
}

pub(crate) async fn terminal(transport: &Transport, credentials: &Credentials) -> Result<String> {
    let generation = credentials.begin_login()?;
    let token = remote_auth::login(transport, |step| match step {
        remote_auth::Step::Code(link, deadline) => {
            let qr = QrCode::new(&link).expect("short URL fits in a QR code");
            let img = qr
                .render::<unicode::Dense1x2>()
                .dark_color(unicode::Dense1x2::Light)
                .light_color(unicode::Dense1x2::Dark)
                .build();
            eprintln!(
                "{img}\nScan with the Discord mobile app (Settings -> Scan QR Code).\n{}",
                expiry_text(Some(deadline))
            );
        }
        remote_auth::Step::Scanned(name, deadline) => {
            eprintln!(
                "Scanned by {name}. Confirm on your phone. {}",
                expiry_text(Some(deadline))
            );
        }
    })
    .await?;
    finish(transport, credentials, generation, token).await
}

#[derive(Clone, Debug)]
pub enum LoginStatus {
    Starting,
    Code(String),
    Scanned(String),
    Done(String),
    Failed(String),
}

impl LoginStatus {
    pub const fn is_final(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Failed(_))
    }
}

pub struct LoginSession {
    url: String,
    status: watch::Receiver<(LoginStatus, Option<Instant>)>,
}

impl LoginSession {
    pub(crate) async fn start(
        transport: Arc<Transport>,
        credentials: Arc<Credentials>,
    ) -> Result<Self> {
        let generation = credentials.begin_login()?;
        let port = match std::env::var("DISCORD_MCP_LOGIN_PORT") {
            Ok(port) => port
                .parse::<u16>()
                .context("DISCORD_MCP_LOGIN_PORT must be a TCP port number")?,
            Err(std::env::VarError::NotPresent) => 0,
            Err(e) => return Err(e).context("invalid DISCORD_MCP_LOGIN_PORT"),
        };
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let path = format!("/login/{:016x}{:016x}", OsRng.next_u64(), OsRng.next_u64());
        let url = format!("http://{}{path}", listener.local_addr()?);
        let (tx, rx) = watch::channel((LoginStatus::Starting, None));

        tokio::spawn(async move {
            let result = remote_auth::login(&transport, |step| {
                tx.send_replace(match step {
                    remote_auth::Step::Code(link, deadline) => {
                        (LoginStatus::Code(link), Some(deadline))
                    }
                    remote_auth::Step::Scanned(name, deadline) => {
                        (LoginStatus::Scanned(name), Some(deadline))
                    }
                });
            })
            .await;
            let status = match result {
                Ok(token) => match finish(&transport, &credentials, generation, token).await {
                    Ok(name) => LoginStatus::Done(name),
                    Err(e) => LoginStatus::Failed(format!("{e:#}")),
                },
                Err(e) => LoginStatus::Failed(format!("{e:#}")),
            };
            tx.send_replace((status, None));
        });
        tokio::spawn(serve_page(listener, path, rx.clone()));
        Ok(Self { url, status: rx })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn status(&self) -> LoginStatus {
        self.status.borrow().0.clone()
    }

    /// Waits until the login succeeds or fails, or `timeout` passes.
    pub async fn wait(&self, timeout: Duration) -> LoginStatus {
        let mut rx = self.status.clone();
        let _ = tokio::time::timeout(timeout, rx.wait_for(|(s, _)| s.is_final())).await;
        self.status()
    }
}

/// Serves the status page until the session ends, plus a minute so the
/// browser can show the outcome.
async fn serve_page(
    listener: TcpListener,
    path: String,
    status: watch::Receiver<(LoginStatus, Option<Instant>)>,
) {
    let mut done = status.clone();
    let shutdown = async {
        let _ = done.wait_for(|(s, _)| s.is_final()).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
    };
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            () = &mut shutdown => return,
            conn = listener.accept() => {
                let Ok((mut sock, _)) = conn else { continue };
                let path = path.clone();
                let status = status.clone();
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(5), async {
                        let mut header = [0; 4096];
                        let mut len = 0;
                        while len < header.len() {
                            let n = sock.read(&mut header[len..]).await?;
                            if n == 0 { return Ok::<(), std::io::Error>(()); }
                            len += n;
                            if header[..len].windows(4).any(|s| s == b"\r\n\r\n") { break; }
                        }
                        let line = std::str::from_utf8(&header[..len]).ok().and_then(|request| request.lines().next());
                        let (code, body) = if line.is_some_and(|line| login_request(line, &path)) {
                            let (state, deadline) = &*status.borrow();
                            ("200 OK", page(state, *deadline))
                        } else {
                            ("404 Not Found", "Not found".to_owned())
                        };
                        let resp = format!(
                            "HTTP/1.1 {code}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        sock.write_all(resp.as_bytes()).await
                    }).await;
                });
            }
        }
    }
}

fn login_request(line: &str, path: &str) -> bool {
    let mut words = line.split_ascii_whitespace();
    words.next() == Some("GET")
        && words.next() == Some(path)
        && matches!(words.next(), Some("HTTP/1.0" | "HTTP/1.1"))
        && words.next().is_none()
}

fn expiry_text(deadline: Option<Instant>) -> String {
    deadline.map_or_else(String::new, |at| {
        let remaining = at.saturating_duration_since(Instant::now());
        let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
        format!("Code expires in {seconds} seconds.")
    })
}

fn page(status: &LoginStatus, deadline: Option<Instant>) -> String {
    let (body, refresh) = match status {
        LoginStatus::Starting => ("<p>Connecting to Discord...</p>".to_owned(), true),
        LoginStatus::Code(link) => {
            let svg = QrCode::new(link)
                .expect("short URL fits in a QR code")
                .render::<svg::Color>()
                .min_dimensions(280, 280)
                .build();
            (
                format!(
                    "{svg}<p>Open the Discord mobile app -> Settings -> <b>Scan QR Code</b>.</p><p class=dim>{}</p>",
                    expiry_text(deadline)
                ),
                true,
            )
        }
        LoginStatus::Scanned(name) => (
            format!(
                "<p>Scanned by <b>{}</b>. Confirm the login on your phone.</p><p class=dim>{}</p>",
                html_escape(name),
                expiry_text(deadline)
            ),
            true,
        ),
        LoginStatus::Done(name) => (
            format!(
                "<p>Logged in as <b>{}</b>. You can close this tab.</p>",
                html_escape(name)
            ),
            false,
        ),
        LoginStatus::Failed(err) => (
            format!(
                "<p>Login failed: {}</p><p class=dim>Run discord_login again for a new code.</p>",
                html_escape(err)
            ),
            false,
        ),
    };
    let refresh = if refresh {
        r#"<meta http-equiv="refresh" content="2">"#
    } else {
        ""
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>Discord MCP login</title>
<style>body{{font:16px system-ui,sans-serif;display:flex;flex-direction:column;align-items:center;justify-content:center;min-height:90vh;margin:0 16px;background:#fff;color:#111;text-align:center}}svg{{padding:8px;background:#fff}}.dim{{color:#666}}</style>
</head><body><h2>Sign in to Discord MCP</h2>{body}</body></html>"#
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

impl crate::Discord {
    /// Revokes the active session. An environment override never changes the keyring.
    pub async fn revoke_login(&self) -> Result<()> {
        self.logout_sessions(None, |_, _| bail!("complete MFA in Discord"))
            .await
    }

    pub async fn auth_sessions(&self) -> Result<String> {
        let result = self.get("/auth/sessions", &crate::Query::new()).await?;
        let sessions = result["user_sessions"]
            .as_array()
            .context("Discord returned no session list")?;
        Ok(serde_json::to_string_pretty(sessions)?)
    }

    pub async fn revoke_sessions(&self, hashes: &[&str]) -> Result<()> {
        self.revoke_sessions_with_mfa(hashes, |_, _| {
            bail!("session logout needs MFA; use discord-mcp sessions logout")
        })
        .await
    }

    /// Re-submit only a session logout explicitly rejected with an MFA challenge.
    pub async fn revoke_sessions_with_mfa(
        &self,
        hashes: &[&str],
        ask: impl FnMut(&str, bool) -> Result<String>,
    ) -> Result<()> {
        if !(1..=64).contains(&hashes.len()) || hashes.iter().any(|s| s.trim().is_empty()) {
            bail!("supply between 1 and 64 non-empty session hashes from discord-mcp sessions");
        }
        self.logout_sessions(Some(hashes), ask).await
    }

    async fn logout_sessions(
        &self,
        hashes: Option<&[&str]>,
        ask: impl FnMut(&str, bool) -> Result<String>,
    ) -> Result<()> {
        use crate::transport::LoginHttp;
        let (generation, token) = self.credentials.snapshot();
        let token = token.ok_or(crate::AuthError::NotLoggedIn)?;
        let (path, body) = match hashes {
            Some(ids) => (
                "/auth/sessions/logout",
                serde_json::json!({"session_id_hashes":ids}),
            ),
            None => ("/auth/logout", serde_json::json!({})),
        };
        let http = LoginHttp::new()?;
        let mut response = http.post_once(path, &body, Some(&token), None).await?;
        if hashes.is_some() && response.status == 401 && response.body["code"] == 60003 {
            let challenge = &response.body["mfa"];
            let ticket = challenge["ticket"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing account verification ticket")?;
            let methods: Vec<_> = challenge["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["type"].as_str())
                .filter(|m| matches!(*m, "totp" | "sms" | "backup" | "password"))
                .collect();
            let (method, code) = password::mfa_input(&http, &methods, ticket, ask).await?;
            let verify_current = || {
                if self.credentials.with_generation(generation, || {
                    self.credentials.current().as_deref() == Some(&token)
                }) != Some(true)
                {
                    bail!("login changed during account verification");
                }
                Ok(())
            };
            verify_current()?;
            let verification = http
                .post_once(
                    "/mfa/finish",
                    &serde_json::json!({"ticket":ticket, "mfa_type":method, "data":code}),
                    Some(&token),
                    None,
                )
                .await?;
            if !(200..300).contains(&verification.status) {
                bail!(
                    "{}",
                    verification.message.unwrap_or_else(|| format!(
                        "account verification failed (HTTP {})",
                        verification.status
                    ))
                );
            }
            let proof = verification.body["token"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Discord did not confirm account verification")?;
            verify_current()?;
            response = http
                .post_once(path, &body, Some(&token), Some(proof))
                .await?;
        }
        let rejected = crate::transport::rejected_credential(response.status, &response.body);
        if rejected && hashes.is_some() {
            self.credentials.reject(&token);
            return Err(crate::AuthError::Rejected.into());
        }
        if !rejected && !(200..300).contains(&response.status) {
            bail!(
                "{}",
                response
                    .message
                    .unwrap_or_else(|| format!("session logout failed (HTTP {})", response.status))
            );
        }
        if hashes.is_none() {
            self.credentials
                .revoke(&token)
                .context("Discord session revoked, but the stored token could not be removed")?;
        }
        Ok(())
    }
}

/// `DISCORD_MCP_DATA_DIR`, or the platform's per-user data directory.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("DISCORD_MCP_DATA_DIR").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".local/share")))
    };
    match base {
        Some(base) => Ok(base.join("discord-mcp")),
        None => bail!("no data directory; set DISCORD_MCP_DATA_DIR"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_issued_loopback_url_displays_the_login() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (_status, rx) = watch::channel((
            LoginStatus::Scanned("fixture".into()),
            Some(Instant::now() + Duration::from_secs(30)),
        ));
        let task = tokio::spawn(serve_page(listener, "/login/example".into(), rx));
        for (path, code) in [("/", "404"), ("/login/example", "200")] {
            let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
            socket
                .write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut text = String::new();
            socket.read_to_string(&mut text).await.unwrap();
            assert!(text.starts_with(&format!("HTTP/1.1 {code}")));
            assert_eq!(text.contains("fixture"), code == "200");
            assert_eq!(text.contains("Code expires"), code == "200");
        }
        task.abort();
    }
}
