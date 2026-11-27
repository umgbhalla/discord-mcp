//! Discord REST operations.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use wreq::Method;

use crate::model::{self, Channel, Dm, Guild, Message, SearchResult, Thread, User};
use crate::{
    Discord,
    inbox::read::{Raw, search_hits},
    json::ValueExt,
    snowflake,
    transport::AuthError,
};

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

impl Discord {
    /// An authenticated API call. Marks the session as in use, which keeps
    /// the gateway connected.
    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Value> {
        let token = self.credentials.current().ok_or(AuthError::NotLoggedIn)?;
        self.gateway.set_online(true);
        let result = self
            .transport
            .call(method, path, &query.0, body, &token)
            .await;
        if matches!(
            result.as_ref().map_err(|e| e.downcast_ref()),
            Err(Some(AuthError::Rejected))
        ) {
            self.credentials.reject(&token);
        }
        result
    }

    /// One unretried call. A 401 forgets the token as [`Self::call`] does.
    pub(crate) async fn call_once(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Raw> {
        let token = self.credentials.current().ok_or(AuthError::NotLoggedIn)?;
        self.gateway.set_online(true);
        let raw = self
            .transport
            .call_once(method, path, &query.0, body, &token)
            .await?;
        if raw.status == 401 {
            self.credentials.reject(&token);
            return Err(AuthError::Rejected.into());
        }
        Ok(raw)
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
        let result = self.get(&search_path(guild_id, channel_id)?, query).await?;
        let messages = search_hits(&result)
            .map(|(hit, _)| Message::from(hit))
            .collect();
        Ok(SearchResult {
            total_results: result["total_results"].as_u64().unwrap_or(0),
            messages,
        })
    }

    /// The guild of a channel, or `None` for a DM.
    pub async fn guild_of(&self, channel_id: &str) -> Result<Option<String>> {
        if let Some(guild_id) = self.gateway.guild_of(channel_id) {
            return Ok(Some(guild_id));
        }
        let channel = self
            .get(&format!("/channels/{channel_id}"), &Query::new())
            .await?;
        Ok(channel["guild_id"].opt_string())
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

    pub(crate) async fn get(&self, path: &str, query: &Query) -> Result<Value> {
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
            "content": content, "nonce": snowflake::now().to_string(), "tts": false, "flags": 0,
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
        self.transport.prepare().await;
        let mut attachments = Vec::with_capacity(files.len());
        for (i, (name, bytes)) in files.into_iter().enumerate() {
            // The web app asks for one upload URL per file.
            let request = json!({ "id": (i + 1).to_string(), "filename": name, "file_size": bytes.len(), "is_clip": false });
            let slots = self
                .call(
                    Method::POST,
                    &format!("/channels/{channel_id}/attachments"),
                    &Query::new(),
                    Some(&json!({ "files": [request] })),
                )
                .await?;
            let slot = &slots["attachments"][0];
            let url = slot["upload_url"]
                .as_str()
                .context("Discord gave no upload URL")?;
            self.transport.upload(url, bytes, &name).await?;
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

pub(crate) fn search_path(guild_id: Option<&str>, channel_id: Option<&str>) -> Result<String> {
    Ok(match (guild_id, channel_id) {
        (Some(guild), _) => format!("/guilds/{guild}/messages/search"),
        (None, Some(channel)) => format!("/channels/{channel}/messages/search"),
        (None, None) => bail!("search needs guild_id or channel_id"),
    })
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
