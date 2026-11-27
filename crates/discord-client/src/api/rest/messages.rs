use super::Rest;
use super::{Query, ReadObject, bounded, decode, ids, limit, objects, validate_id};
#[cfg(feature = "native")]
use crate::Discord;
#[cfg(feature = "native")]
use crate::snowflake;
use crate::{
    json::ValueExt,
    model::{Message, User},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(feature = "native")]
use std::collections::HashSet;
#[cfg(feature = "native")]
use wreq::Method;

#[derive(Debug, Clone, Copy)]
pub enum MessageCursor {
    Before(u64),
    After(u64),
    Around(u64),
}

#[derive(Debug, Default)]
pub struct MessagePage {
    /// Defaults to 50 on Discord.
    pub limit: Option<u8>,
    pub cursor: Option<MessageCursor>,
}

impl MessagePage {
    pub fn query(&self) -> Result<Query> {
        let query = Query::new().set_opt("limit", limit(self.limit, 1, 100)?);
        let query = match self.cursor {
            Some(MessageCursor::Before(id)) => query.set("before", id),
            Some(MessageCursor::After(id)) => query.set("after", id),
            Some(MessageCursor::Around(id)) => query.set("around", id),
            None => query,
        };
        validate_message_cursor(&query)?;
        Ok(query)
    }
}

#[derive(Debug, Default)]
pub struct PinQuery {
    pub limit: Option<u8>,
    /// Timestamp as returned by a previous page's `next_before`.
    pub before: Option<String>,
}

impl PinQuery {
    pub fn query(&self) -> Result<Query> {
        Ok(Query::new()
            .set_opt("limit", limit(self.limit, 1, 50)?)
            .set_opt("before", self.before.as_deref()))
    }
}

pub struct Pin {
    pub pinned_at: String,
    pub message: ReadObject<Message>,
}

pub struct PinPage {
    pub items: Vec<Pin>,
    pub has_more: bool,
    pub next_before: Option<String>,
    pub raw: Value,
}

impl PinPage {
    fn decode(raw: Value, before: Option<&str>) -> Result<Self> {
        let has_more = raw["has_more"]
            .as_bool()
            .context("Discord omitted pin pagination")?;
        let items = raw["items"]
            .as_array()
            .context("Discord omitted pin items")?
            .iter()
            .map(|item| {
                let pinned_at = item["pinned_at"]
                    .as_str()
                    .context("Discord omitted the pin timestamp")?
                    .to_owned();
                let model =
                    Message::from_pin(item).context("Discord omitted the pinned message")?;
                Ok(Pin {
                    pinned_at,
                    message: ReadObject {
                        model,
                        raw: item["message"].clone(),
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next_before = if has_more {
            let last = items
                .last()
                .context("Discord returned an empty pin page with has_more")?;
            ensure!(
                Some(last.pinned_at.as_str()) != before,
                "Discord repeated the pin cursor"
            );
            Some(last.pinned_at.clone())
        } else {
            None
        };
        Ok(Self {
            items,
            has_more,
            next_before,
            raw,
        })
    }
}

#[derive(Debug, Default)]
pub struct MentionQuery {
    pub limit: Option<u8>,
    pub before: Option<u64>,
    pub guild_id: Option<u64>,
    pub roles: Option<bool>,
    pub everyone: Option<bool>,
}

impl MentionQuery {
    pub fn query(&self) -> Result<Query> {
        Ok(Query::new()
            .set_opt("limit", limit(self.limit, 1, 100)?)
            .set_opt("before", self.before)
            .set_opt("guild_id", self.guild_id)
            .set_opt("roles", self.roles)
            .set_opt("everyone", self.everyone))
    }
}

#[derive(Debug, Default)]
pub struct UserPage {
    pub after: Option<u64>,
    pub limit: Option<u8>,
}

impl UserPage {
    pub(super) fn query(&self) -> Result<Query> {
        Ok(Query::new()
            .set_opt("after", self.after)
            .set_opt("limit", limit(self.limit, 1, 100)?))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ReactionType {
    Regular = 0,
    Burst = 1,
}

#[cfg(feature = "native")]
impl Discord {
    /// Messages oldest first (Discord returns newest first).
    pub async fn messages(&self, channel_id: &str, query: &Query) -> Result<Vec<Message>> {
        let body = self.rest().list_messages(channel_id, query).await?;
        Ok(objects::<Message>(body)?
            .into_iter()
            .rev()
            .map(|message| message.model)
            .collect())
    }

    pub async fn pins(&self, channel_id: &str) -> Result<Vec<Message>> {
        let mut before = None;
        let mut seen = HashSet::new();
        let mut messages = Vec::new();
        loop {
            let page = self.pins_page(channel_id, None, before.as_deref()).await?;
            messages.extend(page.items.into_iter().map(|pin| pin.message.model));
            let Some(next) = page.next_before else {
                return Ok(messages);
            };
            ensure!(seen.insert(next.clone()), "Discord repeated a pin cursor");
            before = Some(next);
        }
    }

    /// A single page of pins. Pass its `next_before` for the next page.
    pub async fn pins_page(
        &self,
        channel_id: &str,
        page_size: Option<u8>,
        before: Option<&str>,
    ) -> Result<PinPage> {
        let query = PinQuery {
            limit: page_size,
            before: before.map(str::to_owned),
        };
        self.rest().fetch_pin_page(channel_id, &query).await
    }

    /// Messages that mentioned the user in the last 7 days, newest first.
    pub async fn recent_mentions(&self, query: &Query) -> Result<Vec<Message>> {
        let messages = self.rest().fetch_mentions(query).await?;
        Ok(messages.into_iter().map(|message| message.model).collect())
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

impl<H: crate::platform::Http> Rest<'_, H> {
    /// A history page in Discord's wire order.
    pub async fn message_page(
        &self,
        channel_id: u64,
        page: &MessagePage,
    ) -> Result<Vec<ReadObject<Message>>> {
        objects(
            self.list_messages(&channel_id.to_string(), &page.query()?)
                .await?,
        )
    }

    /// One page of channel messages, newest first, as Discord returns them.
    pub async fn list_messages(&self, channel_id: &str, query: &Query) -> Result<Value> {
        validate_id(channel_id)?;
        validate_message_cursor(query)?;
        if let Some(value) = query.value("limit") {
            limit(Some(value.parse::<u8>().context("invalid limit")?), 1, 100)?;
        }
        self.get(&format!("/channels/{channel_id}/messages"), query)
            .await
    }

    /// Fetches one message with the application-only Get Message endpoint.
    pub async fn message(&self, channel_id: u64, message_id: u64) -> Result<ReadObject<Message>> {
        Ok(ReadObject::new(
            self.get(
                &format!("/channels/{channel_id}/messages/{message_id}"),
                &Query::new(),
            )
            .await?,
        ))
    }

    /// Looks up one message with List Messages, which accepts user accounts.
    /// An empty page or a neighboring message yields `None`.
    pub async fn lookup_message(
        &self,
        channel_id: u64,
        message_id: u64,
    ) -> Result<Option<ReadObject<Message>>> {
        let query = MessagePage {
            limit: Some(1),
            cursor: Some(MessageCursor::Around(message_id)),
        }
        .query()?;
        let body = self.list_messages(&channel_id.to_string(), &query).await?;
        exact_message(body, channel_id, message_id)
    }

    pub async fn pin_page(&self, channel_id: u64, page: &PinQuery) -> Result<PinPage> {
        self.fetch_pin_page(&channel_id.to_string(), page).await
    }

    async fn fetch_pin_page(&self, channel_id: &str, page: &PinQuery) -> Result<PinPage> {
        validate_id(channel_id)?;
        let body = self
            .get(
                &format!("/channels/{channel_id}/messages/pins"),
                &page.query()?,
            )
            .await?;
        PinPage::decode(body, page.before.as_deref())
    }

    /// The first 50 pins through Discord's deprecated pins route.
    pub async fn legacy_pins(&self, channel_id: u64) -> Result<Vec<ReadObject<Message>>> {
        objects(
            self.get(&format!("/channels/{channel_id}/pins"), &Query::new())
                .await?,
        )
    }

    pub async fn mention_page(&self, params: &MentionQuery) -> Result<Vec<ReadObject<Message>>> {
        self.fetch_mentions(&params.query()?).await
    }

    /// Messages that mentioned the user recently, newest first.
    pub async fn fetch_mentions(&self, query: &Query) -> Result<Vec<ReadObject<Message>>> {
        objects(self.get("/users/@me/mentions", query).await?)
    }

    /// The newest message of each requested private channel, when available.
    pub async fn preload_private_messages(
        &self,
        channel_ids: &[u64],
    ) -> Result<Vec<ReadObject<Message>>> {
        bounded("channel_ids", channel_ids.len(), 100)?;
        objects(
            self.post_read(
                "/channels/preload-messages",
                json!({"channel_ids": ids(channel_ids)}),
            )
            .await?,
        )
    }

    pub async fn reaction_users(
        &self,
        channel_id: u64,
        message_id: u64,
        emoji: &str,
        reaction: Option<ReactionType>,
        page: &UserPage,
    ) -> Result<Vec<ReadObject<User>>> {
        let emoji = emoji
            .strip_prefix("<a:")
            .or_else(|| emoji.strip_prefix("<:"))
            .and_then(|value| value.strip_suffix('>'))
            .unwrap_or(emoji);
        ensure!(
            !emoji.is_empty() && emoji != "." && emoji != "..",
            "invalid emoji"
        );
        let path = format!(
            "/channels/{channel_id}/messages/{message_id}/reactions/{}",
            percent_encode(emoji)
        );
        let query = page
            .query()?
            .set_opt("type", reaction.map(|kind| kind as u8));
        objects(self.get(&path, &query).await?)
    }

    pub async fn poll_voters(
        &self,
        channel_id: u64,
        message_id: u64,
        answer_id: u64,
        page: &UserPage,
    ) -> Result<Vec<ReadObject<User>>> {
        let path = format!("/channels/{channel_id}/polls/{message_id}/answers/{answer_id}");
        decode_poll_voters(self.get(&path, &page.query()?).await?)
    }

    pub async fn message_interaction_data(
        &self,
        channel_id: u64,
        message_id: u64,
    ) -> Result<Value> {
        self.get(
            &format!("/channels/{channel_id}/messages/{message_id}/interaction-data"),
            &Query::new(),
        )
        .await
    }

    pub async fn conversation_summaries(&self, channel_id: u64) -> Result<Value> {
        self.get(&format!("/channels/{channel_id}/summaries"), &Query::new())
            .await
    }

    pub async fn unfurl(&self, url: &str) -> Result<Value> {
        self.post_read("/unfurler/unfurl", json!({"url": url}))
            .await
    }

    pub async fn embed_urls(&self, urls: &[&str]) -> Result<Value> {
        bounded("urls", urls.len(), 4)?;
        self.post_read("/unfurler/embed-urls", json!({"urls": urls}))
            .await
    }
}

fn decode_poll_voters(body: Value) -> Result<Vec<ReadObject<User>>> {
    #[derive(Deserialize)]
    struct PollVoters {
        users: Box<[Value]>,
    }
    let PollVoters { users } = decode(body)?;
    Ok(users.into_iter().map(ReadObject::new).collect())
}

fn validate_message_cursor(query: &Query) -> Result<()> {
    let mut cursors = ["before", "after", "around"]
        .into_iter()
        .flat_map(|key| query.values(key));
    if let Some(value) = cursors.next() {
        ensure!(
            cursors.next().is_none(),
            "Supply only one of before, after, or around"
        );
        validate_id(value)?;
    }
    Ok(())
}

fn exact_message(
    body: Value,
    channel_id: u64,
    message_id: u64,
) -> Result<Option<ReadObject<Message>>> {
    Ok(decode::<Vec<Value>>(body)?
        .into_iter()
        .find(|message| {
            message["id"].snowflake() == message_id
                && message["channel_id"].snowflake() == channel_id
        })
        .map(ReadObject::new))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_page_encodes_one_cursor_and_checks_boundaries() {
        for (cursor, key) in [
            (MessageCursor::Before(101), "before"),
            (MessageCursor::After(101), "after"),
            (MessageCursor::Around(101), "around"),
        ] {
            let query = MessagePage {
                limit: Some(100),
                cursor: Some(cursor),
            }
            .query()
            .unwrap();
            assert_eq!(
                query.pairs(),
                [("limit", "100".into()), (key, "101".into())]
            );
        }
        assert!(
            MessagePage {
                limit: Some(101),
                cursor: None
            }
            .query()
            .is_err()
        );
        assert!(
            validate_message_cursor(&Query::new().set("before", 101).set("after", 99)).is_err()
        );
        assert!(validate_message_cursor(&Query::new().set("before", 0)).is_err());
    }

    #[test]
    fn lookup_requires_the_exact_message_and_channel_and_keeps_reactions() {
        let channel = 1_985_523_115_622_400_006;
        let id = 1_985_523_115_622_400_405;
        let hit: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/message-lookup-hit.json"
        ))
        .unwrap();
        let message = exact_message(hit.clone(), channel, id).unwrap().unwrap();
        assert_eq!(message.model.id, id.to_string());
        assert_eq!(message.raw["reactions"][0]["count"], 2);
        assert!(exact_message(hit, channel + 1, id).unwrap().is_none());
        for body in [
            include_str!("../../../tests/fixtures/discord/rest/message-lookup-miss.json"),
            include_str!("../../../tests/fixtures/discord/rest/message-lookup-empty.json"),
        ] {
            assert!(
                exact_message(serde_json::from_str(body).unwrap(), channel, id)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn pins_use_the_last_pin_timestamp_and_stop_on_last_page() {
        let first: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/pins-page.json"
        ))
        .unwrap();
        let boundary = first["items"].as_array().unwrap().last().unwrap()["pinned_at"]
            .as_str()
            .unwrap()
            .to_owned();
        let page = PinPage::decode(first.clone(), None).unwrap();
        assert!(page.has_more);
        assert_eq!(page.next_before.as_deref(), Some(boundary.as_str()));
        assert_eq!(page.raw, first);
        assert_eq!(
            serde_json::to_value(&page.items[0].message.model).unwrap()["pinned_at"].as_str(),
            Some(page.items[0].pinned_at.as_str())
        );
        let query = PinQuery {
            limit: Some(2),
            before: page.next_before,
        }
        .query()
        .unwrap();
        assert_eq!(query.value("limit"), Some("2"));
        assert_eq!(query.value("before"), Some(boundary.as_str()));
        assert!(PinPage::decode(first, Some(&boundary)).is_err());
        let last = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/pins-last-page.json"
        ))
        .unwrap();
        assert!(
            PinPage::decode(last, Some(&boundary))
                .unwrap()
                .next_before
                .is_none()
        );
    }

    #[test]
    fn recent_mentions_preserve_explicit_exclusions_and_cursor() {
        let query = MentionQuery {
            limit: Some(100),
            before: Some(1_985_523_115_622_400_405),
            guild_id: Some(123),
            roles: Some(false),
            everyone: Some(false),
        }
        .query()
        .unwrap();
        assert_eq!(query.value("limit"), Some("100"));
        assert_eq!(query.value("before"), Some("1985523115622400405"));
        assert_eq!(query.value("guild_id"), Some("123"));
        assert_eq!(query.value("roles"), Some("false"));
        assert_eq!(query.value("everyone"), Some("false"));
        let mentions: Vec<ReadObject<Message>> = objects(
            serde_json::from_str(include_str!(
                "../../../tests/fixtures/discord/rest/recent-mentions.json"
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(mentions.len(), 2);
        assert_eq!(mentions[1].raw["mention_everyone"], true);
    }

    #[test]
    fn reaction_and_poll_reads_keep_user_data_and_share_paging() {
        let query = UserPage {
            after: Some(10),
            limit: Some(25),
        }
        .query()
        .unwrap();
        assert_eq!(query.value("after"), Some("10"));
        assert_eq!(query.value("limit"), Some("25"));
        assert_eq!(percent_encode("✨"), "%E2%9C%A8");
        assert_eq!(percent_encode("favorite:123"), "favorite:123");
        let reaction_fixture =
            include_str!("../../../tests/fixtures/discord/rest/reaction-users.json");
        let reactions = objects::<User>(serde_json::from_str(reaction_fixture).unwrap()).unwrap();
        assert!(!reactions[0].model.id.is_empty());
        let poll_fixture =
            include_str!("../../../tests/fixtures/discord/rest/poll-answer-voters.json");
        let voters = decode_poll_voters(serde_json::from_str(poll_fixture).unwrap()).unwrap();
        assert!(!voters[0].model.id.is_empty());
        assert!(decode_poll_voters(json!("invalid response")).is_err());
    }
}
