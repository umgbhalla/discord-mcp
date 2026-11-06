//! Discord REST client for a user account. Every request looks like the web
//! app's (see [`crate::browser`]); responses become [`model`] types.

mod model;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::sync::{OnceCell, watch};
use wreq::{
    Method, StatusCode,
    header::{HeaderMap, HeaderValue},
};

pub use self::model::{Channel, Dm, Guild, Message, SearchResult, Thread, User};
use crate::{
    browser::{self, Identity},
    json::ValueExt,
    live::Live,
    snowflake, token,
};

const API: &str = "https://discord.com/api/v9";
const APP_REFERER: &str = "https://discord.com/channels/@me";
const LOGIN_REFERER: &str = "https://discord.com/login";
/// Longest rate-limit wait worth sitting through inside a tool call.
const MAX_RETRY_WAIT_SECS: f64 = 15.0;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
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

/// Query string parameters; `None` values are left out.
#[derive(Default)]
pub struct Query(Vec<(&'static str, String)>);

impl Query {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "lets callers pass literals and owned strings alike"
    )]
    pub fn set(mut self, key: &'static str, value: impl ToString) -> Self {
        self.0.push((key, value.to_string()));
        self
    }

    #[must_use]
    pub fn set_opt(self, key: &'static str, value: Option<impl ToString>) -> Self {
        match value {
            Some(value) => self.set(key, value),
            None => self,
        }
    }
}

pub struct Discord {
    http: wreq::Client,
    token: watch::Sender<Option<String>>,
    /// Whether the gateway should be connected: set by any API call,
    /// cleared by `discord_disconnect`.
    online: watch::Sender<bool>,
    identity: OnceCell<Identity>,
    pub live: Live,
}

impl Discord {
    pub fn new(token: Option<String>) -> Result<Self> {
        Ok(Self {
            http: browser::client()?,
            token: watch::Sender::new(token),
            online: watch::Sender::new(false),
            identity: OnceCell::new(),
            live: Live::new(),
        })
    }

    // ---- session state ----

    pub fn set_token(&self, token: Option<String>) {
        self.token.send_replace(token);
    }

    pub fn has_token(&self) -> bool {
        self.token.borrow().is_some()
    }

    pub fn subscribe_token(&self) -> watch::Receiver<Option<String>> {
        self.token.subscribe()
    }

    /// Drops a token Discord rejected, unless it was already replaced, so the
    /// next tool call asks the user to log in again.
    pub fn forget_token(&self, rejected: &str) {
        let forgot = self.token.send_if_modified(|current| {
            let is_rejected = current.as_deref() == Some(rejected);
            if is_rejected {
                *current = None;
            }
            is_rejected
        });
        // A DISCORD_TOKEN override says nothing about the stored login.
        if forgot
            && std::env::var_os(token::ENV_VAR).is_none()
            && let Err(e) = token::delete()
        {
            tracing::warn!("{e:#}");
        }
    }

    pub fn set_online(&self, online: bool) {
        self.online
            .send_if_modified(|current| std::mem::replace(current, online) != online);
    }

    pub fn subscribe_online(&self) -> watch::Receiver<bool> {
        self.online.subscribe()
    }

    // ---- transport ----

    /// The first request loads discord.com/login like a browser tab would, to
    /// learn the current client build number and pick up cookies.
    async fn identity(&self) -> &Identity {
        self.identity
            .get_or_init(|| async { Identity::new(browser::fetch_build_number(&self.http).await) })
            .await
    }

    pub async fn gateway_properties(&self) -> &Value {
        self.identity().await.gateway_properties()
    }

    /// Opens a websocket the way Chrome does from the web app.
    pub async fn websocket(&self, url: &str) -> Result<wreq::ws::WebSocket> {
        self.identity().await;
        let (headers, order) = browser::websocket_headers();
        let response = self
            .http
            .websocket(url)
            .default_headers(false)
            .headers(headers)
            .orig_headers(order)
            .send()
            .await?;
        // We offer permessage-deflate like Chrome does, but can't decode it.
        if response.headers().contains_key("sec-websocket-extensions") {
            bail!("{url} accepted permessage-deflate, which this client can't decode");
        }
        Ok(response.into_websocket().await?)
    }

    /// An authenticated API call. Marks the session as in use, which keeps
    /// the gateway connected.
    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Value> {
        let token = self.token.borrow().clone().ok_or(AuthError::NotLoggedIn)?;
        self.set_online(true);
        let headers = self.identity().await.api_headers(Some(&token), APP_REFERER);
        let result = self.send(method, path, query, body, headers).await;
        if matches!(
            result.as_ref().map_err(|e| e.downcast_ref()),
            Err(Some(AuthError::Rejected))
        ) {
            self.forget_token(&token);
        }
        result
    }

    /// Sends a request, retrying rate limits (429) and search-index warmups
    /// (202) a few times.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
        headers: HeaderMap,
    ) -> Result<Value> {
        for _ in 0..3 {
            let mut request = self
                .http
                .request(method.clone(), format!("{API}{path}"))
                .default_headers(false)
                .headers(headers.clone())
                .query(&query.0);
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await?;
            let status = response.status();
            let bytes = response.bytes().await?;
            let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

            match status {
                StatusCode::TOO_MANY_REQUESTS | StatusCode::ACCEPTED
                    if value.get("retry_after").is_some() =>
                {
                    let wait = value["retry_after"].as_f64().unwrap_or(1.0);
                    if wait > MAX_RETRY_WAIT_SECS {
                        bail!("Discord rate limit: retry after {wait:.0}s");
                    }
                    tokio::time::sleep(Duration::from_secs_f64(wait.max(0.5))).await;
                }
                StatusCode::UNAUTHORIZED => return Err(AuthError::Rejected.into()),
                status if status.is_success() => return Ok(value),
                status => {
                    if value.get("captcha_key").is_some() {
                        bail!(
                            "Discord requires a captcha for this action; do it once in the official client and retry"
                        );
                    }
                    let message = value["message"].as_str().map_or_else(
                        || String::from_utf8_lossy(&bytes).chars().take(300).collect(),
                        str::to_owned,
                    );
                    bail!("Discord API {} on {path}: {message}", status.as_u16());
                }
            }
        }
        bail!("Discord kept rate limiting {path}; try again later")
    }

    // ---- login ----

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
                &Query::new(),
                Some(&body),
                headers,
            )
            .await?;
        response["encrypted_token"]
            .opt_string()
            .context("Discord returned no token for the login ticket")
    }

    /// Checks a token without storing it.
    pub async fn whoami_with(&self, token: &str) -> Result<User> {
        let headers = self.identity().await.api_headers(Some(token), APP_REFERER);
        let user = self
            .send(Method::GET, "/users/@me", &Query::new(), None, headers)
            .await?;
        Ok(User::from(&user))
    }

    // ---- reading ----

    pub async fn whoami(&self) -> Result<User> {
        let user = self.get("/users/@me", &Query::new()).await?;
        Ok(User::from(&user))
    }

    pub async fn guilds(&self) -> Result<Vec<Guild>> {
        let guilds = self.get("/users/@me/guilds", &Query::new()).await?;
        Ok(guilds.items().map(Guild::from).collect())
    }

    /// See [`model::sidebar_order`].
    pub async fn channels(&self, guild_id: &str, query: Option<&str>) -> Result<Vec<Channel>> {
        let channels = self
            .get(&format!("/guilds/{guild_id}/channels"), &Query::new())
            .await?;
        Ok(model::sidebar_order(
            channels.as_array().map(Vec::as_slice).unwrap_or_default(),
            query,
        ))
    }

    /// DMs and group DMs, most recently active first.
    pub async fn dms(&self, limit: usize) -> Result<Vec<Dm>> {
        let channels = self.get("/users/@me/channels", &Query::new()).await?;
        let mut channels: Vec<&Value> = channels.items().collect();
        channels.sort_by_key(|c| std::cmp::Reverse(c["last_message_id"].snowflake()));
        Ok(channels.into_iter().take(limit).map(Dm::from).collect())
    }

    /// Messages oldest first (Discord returns newest first).
    pub async fn messages(&self, channel_id: &str, query: &Query) -> Result<Vec<Message>> {
        let messages = self
            .get(&format!("/channels/{channel_id}/messages"), query)
            .await?;
        Ok(messages.items().rev().map(Message::from).collect())
    }

    /// Searches a guild, or a single DM/channel when `guild_id` is `None`.
    pub async fn search(
        &self,
        guild_id: Option<&str>,
        channel_id: Option<&str>,
        query: &Query,
    ) -> Result<SearchResult> {
        let path = match (guild_id, channel_id) {
            (Some(guild), _) => format!("/guilds/{guild}/messages/search"),
            (None, Some(channel)) => format!("/channels/{channel}/messages/search"),
            (None, None) => bail!("search needs guild_id or channel_id"),
        };
        let result = self.get(&path, query).await?;
        // Each hit is an array whose first element is the matching message.
        let messages = result["messages"]
            .items()
            .map(|hit| hit.get(0).unwrap_or(hit))
            .map(Message::from)
            .collect();
        Ok(SearchResult {
            total_results: result["total_results"].as_u64().unwrap_or(0),
            messages,
        })
    }

    pub async fn pins(&self, channel_id: &str) -> Result<Vec<Message>> {
        let pins = self
            .get(
                &format!("/channels/{channel_id}/messages/pins"),
                &Query::new().set("limit", 50),
            )
            .await?;
        Ok(pins["items"]
            .items()
            .map(|pin| Message::from(&pin["message"]))
            .collect())
    }

    /// Messages that mentioned the user in the last 7 days, newest first.
    pub async fn recent_mentions(&self, query: &Query) -> Result<Vec<Message>> {
        let messages = self.get("/users/@me/mentions", query).await?;
        Ok(messages.items().map(Message::from).collect())
    }

    /// Threads or forum posts of a channel.
    pub async fn threads(&self, channel_id: &str, query: &Query) -> Result<Vec<Thread>> {
        let result = self
            .get(&format!("/channels/{channel_id}/threads/search"), query)
            .await?;
        Ok(result["threads"]
            .items()
            .map(|thread| Thread::new(thread, &result["first_messages"]))
            .collect())
    }

    async fn get(&self, path: &str, query: &Query) -> Result<Value> {
        self.call(Method::GET, path, query, None).await
    }

    // ---- writing ----

    pub async fn send_message(
        &self,
        channel_id: &str,
        content: &str,
        reply_to: Option<&str>,
        files: &[String],
    ) -> Result<Message> {
        let mut body = json!({
            "content": content, "nonce": snowflake::now(), "tts": false, "flags": 0,
        });
        if let Some(message_id) = reply_to {
            body["message_reference"] =
                json!({ "message_id": message_id, "channel_id": channel_id });
        }
        if !files.is_empty() {
            body["attachments"] = Value::Array(self.upload(channel_id, files).await?);
        }
        let message = self
            .call(
                Method::POST,
                &format!("/channels/{channel_id}/messages"),
                &Query::new(),
                Some(&body),
            )
            .await?;
        Ok(Message::from(&message))
    }

    /// Uploads files like the web app: get upload URLs from Discord, PUT each
    /// file to cloud storage, and return the references a message sends.
    async fn upload(&self, channel_id: &str, paths: &[String]) -> Result<Vec<Value>> {
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let bytes = tokio::fs::read(path)
                .await
                .with_context(|| format!("could not read {path}"))?;
            let name = std::path::Path::new(path)
                .file_name()
                .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
            files.push((name, bytes));
        }
        let requests: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(i, (name, bytes))| {
                json!({ "id": i.to_string(), "filename": name, "file_size": bytes.len(), "is_clip": false })
            })
            .collect();
        let slots = self
            .call(
                Method::POST,
                &format!("/channels/{channel_id}/attachments"),
                &Query::new(),
                Some(&json!({ "files": requests })),
            )
            .await?;

        let headers = self.identity().await.upload_headers();
        let mut attachments = Vec::with_capacity(files.len());
        for (i, ((name, bytes), slot)) in files
            .into_iter()
            .zip(slots["attachments"].items())
            .enumerate()
        {
            let url = slot["upload_url"]
                .as_str()
                .context("Discord gave no upload URL")?;
            self.http
                .put(url)
                .default_headers(false)
                .headers(headers.clone())
                .body(bytes)
                .send()
                .await?
                .error_for_status()
                .with_context(|| format!("uploading {name} failed"))?;
            attachments.push(json!({
                "id": i.to_string(), "filename": name, "uploaded_filename": slot["upload_filename"],
            }));
        }
        Ok(attachments)
    }

    pub async fn edit_message(
        &self,
        channel_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<Message> {
        let message = self
            .call(
                Method::PATCH,
                &format!("/channels/{channel_id}/messages/{message_id}"),
                &Query::new(),
                Some(&json!({ "content": content })),
            )
            .await?;
        Ok(Message::from(&message))
    }

    pub async fn delete_message(&self, channel_id: &str, message_id: &str) -> Result<()> {
        self.call(
            Method::DELETE,
            &format!("/channels/{channel_id}/messages/{message_id}"),
            &Query::new(),
            None,
        )
        .await?;
        Ok(())
    }

    /// `emoji` is a Unicode emoji or a custom one as `name:id` (`<:name:id>`
    /// is accepted too).
    pub async fn add_reaction(
        &self,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<()> {
        let emoji = emoji.trim_start_matches(['<', ':']).trim_end_matches('>');
        let path = format!(
            "/channels/{channel_id}/messages/{message_id}/reactions/{}/@me",
            percent_encode(emoji)
        );
        let query = Query::new().set("location", "Message").set("type", 0);
        self.call(Method::PUT, &path, &query, None).await?;
        Ok(())
    }
}

/// Percent-encodes a path segment, keeping `:` for `name:id` emoji.
fn percent_encode(segment: &str) -> String {
    segment
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}
