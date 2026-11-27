use super::Query;
use crate::{Discord, json::ValueExt, model::Message, snowflake};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use wreq::Method;

impl Discord {
    /// Messages oldest first (Discord returns newest first).
    pub async fn messages(&self, channel_id: &str, query: &Query) -> Result<Vec<Message>> {
        let messages = self
            .get(&format!("/channels/{channel_id}/messages"), query)
            .await?;
        Ok(messages.items().rev().map(Message::from).collect())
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
