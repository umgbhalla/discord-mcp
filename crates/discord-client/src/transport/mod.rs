//! Shared HTTP and WebSocket transport.

mod browser;

use std::{fmt::Write, time::Duration};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use wreq::{
    Method, StatusCode,
    header::{HeaderMap, HeaderValue, RETRY_AFTER, SEC_WEBSOCKET_EXTENSIONS},
};

use self::browser::Identity;
use crate::{inbox::read::Raw, json::ValueExt};

const API: &str = "https://discord.com/api/v9";
const APP_REFERER: &str = "https://discord.com/channels/@me";
const LOGIN_REFERER: &str = "https://discord.com/login";
/// Longest rate-limit wait worth sitting through inside a tool call.
const MAX_RETRY_WAIT_SECS: f64 = 15.0;
const MAX_ATTEMPTS: u32 = 4;
/// Server errors Discord says to retry with a backoff.
const RETRIED_SERVER_ERRORS: [u16; 7] = [502, 503, 504, 507, 522, 523, 524];

#[derive(Debug, thiserror::Error)]
pub(crate) enum AuthError {
    #[error("not logged in to Discord")]
    NotLoggedIn,
    /// Expired, revoked, or invalidated by a password change.
    #[error("Discord rejected the token")]
    Rejected,
}

/// Whether `error` means the user has to log in (again).
pub fn is_auth_error(error: &anyhow::Error) -> bool {
    error.is::<AuthError>()
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct GatewayRateLimit(String);

pub(crate) struct Transport {
    http: wreq::Client,
    identity: OnceCell<Identity>,
    gateway_origin: OnceCell<String>,
}

impl Transport {
    pub fn new() -> Result<Self> {
        Ok(Self {
            http: browser::client()?,
            identity: OnceCell::new(),
            gateway_origin: OnceCell::new(),
        })
    }

    pub async fn prepare(&self) {
        self.identity().await;
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&'static str, String)],
        body: Option<&Value>,
        token: &str,
    ) -> Result<Value> {
        let headers = self.identity().await.api_headers(Some(token), APP_REFERER);
        self.send(method, path, query, body, headers).await
    }

    /// One request with no retries, for calls whose outcome the caller has
    /// to classify itself: a search that may still be indexing, or a send
    /// that must never be repeated. Fails only when no response arrived.
    pub async fn call_once(
        &self,
        method: Method,
        path: &str,
        query: &[(&'static str, String)],
        body: Option<&Value>,
        token: &str,
    ) -> Result<Raw> {
        let headers = self.identity().await.api_headers(Some(token), APP_REFERER);
        let mut request = self
            .http
            .request(method.clone(), format!("{API}{path}"))
            .default_headers(false)
            .headers(headers)
            .query(query);
        if let Some(body) = body {
            request = request.json(body);
        }
        tracing::debug!(target: "discord_mcp::http", "{method} {path}");
        raw_response(request.send().await?, path).await
    }

    pub async fn upload(&self, url: &str, bytes: Vec<u8>, name: &str) -> Result<()> {
        let headers = self.identity().await.upload_headers();
        self.http
            .put(url)
            .default_headers(false)
            .headers(headers)
            .body(bytes)
            .send()
            .await?
            .error_for_status()
            .with_context(|| format!("uploading {name} failed"))?;
        Ok(())
    }

    /// The first request loads discord.com/login like a browser tab would, to
    /// learn the current client build number and pick up cookies.
    async fn identity(&self) -> &Identity {
        self.identity
            .get_or_init(|| async { Identity::new(browser::fetch_build_number(&self.http).await) })
            .await
    }

    pub async fn gateway_properties(&self) -> Value {
        self.identity().await.gateway_properties()
    }

    #[allow(
        dead_code,
        reason = "legacy identity fields are owned by the browser transport"
    )]
    pub async fn time_spent_session(&self) -> Value {
        self.identity().await.time_spent_session()
    }

    pub async fn gateway_origin(&self) -> Result<&str> {
        let origin = self
            .gateway_origin
            .get_or_try_init(|| async {
                let response = self.http.get(format!("{API}/gateway")).send().await?;
                let status = response.status();
                let retry = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|h| h.to_str().ok()?.parse().ok());
                if status == StatusCode::TOO_MANY_REQUESTS {
                    let body = response.json::<Value>().await.unwrap_or(Value::Null);
                    return Err(GatewayRateLimit(rate_limit_error(
                        "/gateway",
                        body["retry_after"].as_f64().or(retry),
                    ))
                    .into());
                }
                let body = response.error_for_status()?.json::<Value>().await?;
                body["url"]
                    .as_str()
                    .and_then(crate::gateway_protocol::gateway_origin)
                    .map(str::to_owned)
                    .context("Discord returned an invalid Gateway origin")
            })
            .await?;
        Ok(origin)
    }

    /// Opens a socket using the frame codecs supported by the reader.
    pub async fn websocket(&self, url: &str) -> Result<wreq::ws::WebSocket> {
        self.identity().await;
        let (mut headers, order) = browser::websocket_headers();
        // Gateway compression is negotiated in the URL or IDENTIFY payload.
        headers.remove(SEC_WEBSOCKET_EXTENSIONS);
        let response = self
            .http
            .websocket(url)
            .default_headers(false)
            .headers(headers)
            .orig_headers(order)
            .send()
            .await?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            let retry = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|h| h.to_str().ok()?.parse().ok());
            return Err(GatewayRateLimit(rate_limit_error("WebSocket upgrade", retry)).into());
        }
        if response.headers().contains_key(SEC_WEBSOCKET_EXTENSIONS) {
            bail!("Discord selected an unsolicited WebSocket extension");
        }
        Ok(response.into_websocket().await?)
    }

    /// Sends a request, retrying reads for resources still being
    /// prepared such as a search index (202), and transient server errors.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&'static str, String)],
        body: Option<&Value>,
        headers: HeaderMap,
    ) -> Result<Value> {
        let mut not_ready = 0;
        let mut server_errors = 0;
        for _ in 0..MAX_ATTEMPTS {
            let mut params = query.to_vec();
            if not_ready > 0 {
                params.push(("attempts", not_ready.to_string()));
            }
            let mut request = self
                .http
                .request(method.clone(), format!("{API}{path}"))
                .default_headers(false)
                .headers(headers.clone())
                .query(&params);
            if let Some(body) = body {
                request = request.json(body);
            }
            tracing::debug!(target: "discord_mcp::http", "{method} {path}");
            let response = request.send().await?;
            let status = response.status();
            let retry_after_header = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.parse::<f64>().ok());
            let bytes = response.bytes().await?;
            let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

            let wait = match status {
                StatusCode::UNAUTHORIZED if rejected_credential(status.as_u16(), &value) => {
                    return Err(AuthError::Rejected.into());
                }
                // Error codes 11xxxx: not available yet, retry_after 0 or
                // missing means about 5s.
                StatusCode::ACCEPTED
                    if method == Method::GET
                        && value["code"]
                            .as_u64()
                            .is_some_and(|c| (110_000..120_000).contains(&c)) =>
                {
                    not_ready += 1;
                    value["retry_after"]
                        .as_f64()
                        .filter(|&s| s > 0.0)
                        .unwrap_or(5.0)
                }
                status if status.is_success() => return Ok(value),
                StatusCode::TOO_MANY_REQUESTS => {
                    bail!(rate_limit_error(
                        path,
                        value["retry_after"].as_f64().or(retry_after_header)
                    ));
                }
                status
                    if method == Method::GET
                        && RETRIED_SERVER_ERRORS.contains(&status.as_u16()) =>
                {
                    server_errors += 1;
                    f64::from(1 + 2 * server_errors)
                }
                status => bail!(api_error(status, path, &value, &bytes)),
            };
            if wait > MAX_RETRY_WAIT_SECS {
                bail!("Discord asks to wait {wait:.0}s before retrying {path}");
            }
            tokio::time::sleep(Duration::from_secs_f64(wait.max(0.5))).await;
        }
        bail!("Discord didn't complete {path} after {MAX_ATTEMPTS} tries; try again later")
    }

    pub async fn exchange_remote_auth_ticket(
        &self,
        fingerprint: &str,
        ticket: &str,
    ) -> Result<String> {
        let mut headers = self.identity().await.api_headers(None, LOGIN_REFERER);
        headers.insert("x-fingerprint", HeaderValue::from_str(fingerprint)?);
        let body = json!({ "ticket": ticket });
        let response = self
            .send(
                Method::POST,
                "/users/@me/remote-auth/login",
                &[],
                Some(&body),
                headers,
            )
            .await?;
        response["encrypted_token"]
            .opt_string()
            .context("Discord returned no token for the login ticket")
    }

    /// Checks a token without storing it.
    pub async fn validate_token(&self, token: &str) -> Result<String> {
        let user = self
            .call(Method::GET, "/users/@me", &[], None, token)
            .await?;
        if user["bot"].as_bool() == Some(true) {
            bail!("this login needs a Discord user account");
        }
        user["username"]
            .opt_string()
            .filter(|s| !s.is_empty())
            .context("Discord returned no username for the credential")
    }
}

/// Authentication secrets travel only to the fixed API origin. This client
/// has no ambient credentials, cookie jar, redirect following or retry loop.
pub(crate) struct LoginHttp {
    http: wreq::Client,
    api: String,
}

impl LoginHttp {
    pub fn new() -> Result<Self> {
        Ok(Self {
            api: API.to_owned(),
            http: wreq::Client::builder()
                .redirect(wreq::redirect::Policy::none())
                .retry(wreq::retry::Policy::never())
                .timeout(Duration::from_secs(30))
                .build()?,
        })
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let raw = self.post_once(path, body, None, None).await?;
        if !(200..300).contains(&raw.status) {
            bail!(
                "{}",
                raw.message
                    .unwrap_or_else(|| format!("Discord login failed (HTTP {})", raw.status))
            );
        }
        Ok(raw.body)
    }

    pub async fn post_once(
        &self,
        path: &str,
        body: &Value,
        credential: Option<&str>,
        mfa: Option<&str>,
    ) -> Result<Raw> {
        let mut request = self.http.post(format!("{}{path}", self.api)).json(body);
        if let Some(token) = credential {
            request = request.header(wreq::header::AUTHORIZATION, token);
        }
        if let Some(token) = mfa {
            request = request.header("X-Discord-MFA-Authorization", token);
        }
        raw_response(request.send().await?, path).await
    }
}

async fn raw_response(response: wreq::Response, path: &str) -> Result<Raw> {
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok()?.parse::<f64>().ok());
    let bytes = response.bytes().await?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let retry_after = body["retry_after"].as_f64().or(retry_after);
    let message = (status >= 400).then(|| {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
        if status == StatusCode::TOO_MANY_REQUESTS {
            rate_limit_error(path, retry_after)
        } else {
            api_error(status, path, &body, &bytes)
        }
    });
    Ok(Raw {
        status,
        body,
        retry_after,
        message,
    })
}

fn rate_limit_error(path: &str, retry_after: Option<f64>) -> String {
    retry_after.map_or_else(
        || format!("Discord rate limited {path} (HTTP 429, retry_after unknown)"),
        |seconds| format!("Discord rate limited {path} (HTTP 429, retry_after {seconds}s)"),
    )
}

pub(crate) fn rejected_credential(status: u16, body: &Value) -> bool {
    status == 401 && account_action(body).is_none()
}

fn account_action(value: &Value) -> Option<&'static str> {
    if value.get("suspended_user_token").is_some() {
        Some("Account suspended. Review account standing in Discord.")
    } else {
        match value["code"].as_u64() {
            Some(70007) => Some("Verify the account phone number in Discord."),
            Some(60003) => Some("This action needs multi-factor authentication in Discord."),
            Some(20013) => Some("This Discord account is disabled."),
            Some(20011) => Some("This Discord account is marked for deletion."),
            _ => None,
        }
    }
}

/// Describes a failed request: Discord's message and error code, plus the
/// per-field reasons of a form error.
fn api_error(status: StatusCode, path: &str, value: &Value, body: &[u8]) -> String {
    if let Some(action) = account_action(value) {
        return format!("Discord API {} on {path}: {action}", status.as_u16());
    }
    if let Some(reason) = value["captcha_key"].get(0).and_then(Value::as_str) {
        return format!(
            "Discord wants a captcha for {path} ({reason}), which this server can't solve; do it in the official client"
        );
    }
    let mut text = format!("Discord API {} on {path}: ", status.as_u16());
    match value["message"].as_str() {
        Some(message) => text.push_str(message),
        None if path.starts_with("/auth/") || path.starts_with("/mfa/") => {
            text.push_str("authentication request failed");
        }
        None => text.extend(String::from_utf8_lossy(body).chars().take(300)),
    }
    if let Some(code) = value["code"].as_u64() {
        let _ = write!(text, " (code {code})");
    }
    let mut fields = Vec::new();
    field_errors(&value["errors"], "", &mut fields);
    if !fields.is_empty() {
        text.push_str(": ");
        text.push_str(&fields.join("; "));
    }
    text
}

/// Flattens `{"content": {"_errors": [{"message": ...}]}}` into
/// `content: ...`.
fn field_errors(errors: &Value, path: &str, out: &mut Vec<String>) {
    let Some(map) = errors.as_object() else {
        return;
    };
    for (key, value) in map {
        if key == "_errors" {
            for error in value.items() {
                out.push(format!("{path}: {}", error["message"].string()));
            }
        } else if path.is_empty() {
            field_errors(value, key, out);
        } else {
            field_errors(value, &format!("{path}.{key}"), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn login_posts_one_request_and_reports_the_rate_limit() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = LoginHttp {
            api: format!("http://{}", listener.local_addr().unwrap()),
            ..LoginHttp::new().unwrap()
        };
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut size = None;
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("POST /auth/login HTTP/1.1"));
            loop {
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                let header = line.to_ascii_lowercase();
                assert!(!header.starts_with("authorization:"));
                if let Some(value) = header.strip_prefix("content-length:") {
                    size = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut body = vec![0; size.unwrap()];
            reader.read_exact(&mut body).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"login":"fixture","password":"fixture-password"})
            );
            reader.get_mut().write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1.25\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await.unwrap();
        };
        let body = json!({"login":"fixture","password":"fixture-password"});
        let ((), result) = tokio::join!(server, http.post("/auth/login", &body));
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("retry_after 1.25s")
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(25), listener.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn preserves_credentials_on_mfa_and_redacts_suspension_details() {
        let challenge = json!({"code":60003, "mfa":{"ticket":"fixture-ticket"}});
        assert!(!rejected_credential(401, &challenge));
        assert!(rejected_credential(401, &json!({"message":"Unauthorized"})));
        let text = api_error(
            StatusCode::FORBIDDEN,
            "/users/@me",
            &json!({"suspended_user_token":"fixture-secret"}),
            b"",
        );
        assert!(text.contains("suspended"));
        assert!(!text.contains("fixture-secret"));
        assert!(rate_limit_error("/gateway", Some(1.25)).contains("retry_after 1.25s"));
    }

    #[test]
    fn describes_form_errors() {
        let body = json!({
            "code": 50035,
            "message": "Invalid Form Body",
            "errors": {
                "content": {"_errors": [{"code": "BASE_TYPE_MAX_LENGTH", "message": "Too long."}]},
                "message_reference": {"message_id": {"_errors": [{"message": "Unknown message"}]}},
            },
        });
        assert_eq!(
            api_error(StatusCode::BAD_REQUEST, "/x", &body, b""),
            "Discord API 400 on /x: Invalid Form Body (code 50035): content: Too long.; message_reference.message_id: Unknown message"
        );
        assert!(
            api_error(
                StatusCode::BAD_REQUEST,
                "/x",
                &json!({"captcha_key": ["captcha-required"]}),
                b""
            )
            .contains("captcha-required")
        );
    }
}
