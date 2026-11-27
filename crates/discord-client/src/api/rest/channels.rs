use super::Rest;
use super::{Query, ReadObject, bounded, decode, objects};
use anyhow::{Result, ensure};
#[cfg(feature = "native")]
use {super::validate_id, anyhow::bail};

#[cfg(feature = "native")]
use crate::Discord;
use crate::model::{Channel, Dm, Message};
#[cfg(feature = "native")]
use crate::{json::ValueExt, model};
use serde::Deserialize;
use serde_json::{Map, Value};

pub struct MessageRequest {
    pub channel_id: String,
    pub message_preview: ReadObject<Message>,
    pub extra: Map<String, Value>,
}

#[derive(Deserialize)]
struct WireMessageRequest {
    channel_id: String,
    message_preview: Value,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[cfg(feature = "native")]
impl Discord {
    /// See [`model::sidebar_order`].
    pub async fn channels(&self, guild_id: &str, query: Option<&str>) -> Result<Vec<Channel>> {
        validate_id(guild_id)?;
        let body = self
            .get(&format!("/guilds/{guild_id}/channels"), &Query::new())
            .await?;
        let channels: Vec<Value> = decode(body)?;
        Ok(model::sidebar_order(&channels, query))
    }

    /// DMs and group DMs, most recently active first.
    pub async fn dms(&self, limit: usize) -> Result<Vec<Dm>> {
        let mut channels = self.rest().private_channels().await?;
        channels.sort_by_key(|c| std::cmp::Reverse(c.raw["last_message_id"].snowflake()));
        Ok(channels.into_iter().take(limit).map(|c| c.model).collect())
    }

    /// The guild of a channel, or `None` for a DM.
    pub async fn guild_of(&self, channel_id: &str) -> Result<Option<String>> {
        validate_id(channel_id)?;
        if let Some(guild_id) = self.gateway.guild_of(channel_id) {
            return Ok(Some(guild_id));
        }
        let channel = self
            .get(&format!("/channels/{channel_id}"), &Query::new())
            .await?;
        channel_guild(&channel)
    }
}

impl<H: crate::platform::Http> Rest<'_, H> {
    pub async fn private_channels(&self) -> Result<Vec<ReadObject<Dm>>> {
        objects(self.get("/users/@me/channels", &Query::new()).await?)
    }

    pub async fn dm_channel(&self, user_id: u64) -> Result<ReadObject<Dm>> {
        Ok(ReadObject::new(
            self.get(&format!("/users/@me/dms/{user_id}"), &Query::new())
                .await?,
        ))
    }

    pub async fn message_requests(&self, channel_ids: &[u64]) -> Result<Vec<MessageRequest>> {
        let query = message_requests_query(channel_ids)?;
        let body = self
            .get("/users/@me/message-requests/supplemental-data", &query)
            .await?;
        decode_message_requests(body)
    }

    pub async fn channel(&self, channel_id: u64) -> Result<ReadObject<Channel>> {
        Ok(ReadObject::new(
            self.get(&format!("/channels/{channel_id}"), &Query::new())
                .await?,
        ))
    }

    pub async fn guild_channels(
        &self,
        guild_id: u64,
        permissions: Option<bool>,
    ) -> Result<Vec<ReadObject<Channel>>> {
        let query = Query::new().set_opt("permissions", permissions);
        objects(
            self.get(&format!("/guilds/{guild_id}/channels"), &query)
                .await?,
        )
    }

    pub async fn top_read_channels(&self, guild_id: u64) -> Result<Vec<String>> {
        decode(
            self.get(
                &format!("/guilds/{guild_id}/top-read-channels"),
                &Query::new(),
            )
            .await?,
        )
    }

    pub async fn call_eligibility(&self, channel_id: u64) -> Result<bool> {
        #[derive(Deserialize)]
        struct Eligibility {
            ringable: bool,
        }
        let eligibility: Eligibility = decode(
            self.get(&format!("/channels/{channel_id}/call"), &Query::new())
                .await?,
        )?;
        Ok(eligibility.ringable)
    }
}

#[cfg(feature = "native")]
fn channel_guild(channel: &Value) -> Result<Option<String>> {
    match channel.get("guild_id") {
        Some(Value::String(id)) => {
            validate_id(id)?;
            Ok(Some(id.clone()))
        }
        None | Some(Value::Null) if matches!(channel["type"].as_u64(), Some(1 | 3)) => Ok(None),
        _ => bail!("Discord did not identify a guild or DM for this channel"),
    }
}

fn message_requests_query(channel_ids: &[u64]) -> Result<Query> {
    ensure!(!channel_ids.is_empty(), "provide at least one channel ID");
    bounded("channel_ids", channel_ids.len(), 25)?;
    ensure!(!channel_ids.contains(&0), "expected a Discord ID");
    Ok(Query::new().set_each("channel_ids", channel_ids))
}

fn decode_message_requests(body: Value) -> Result<Vec<MessageRequest>> {
    Ok(decode::<Vec<WireMessageRequest>>(body)?
        .into_iter()
        .map(|item| MessageRequest {
            channel_id: item.channel_id,
            message_preview: ReadObject::new(item.message_preview),
            extra: item.extra,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_scope_requires_a_guild_id_or_an_explicit_dm_kind() {
        assert_eq!(
            channel_guild(&json!({"type": 11, "guild_id": "12"}))
                .unwrap()
                .as_deref(),
            Some("12")
        );
        assert!(channel_guild(&json!({"type": 1})).unwrap().is_none());
        assert!(channel_guild(&json!({"type": 0})).is_err());
    }

    #[test]
    fn message_requests_preserve_the_trigger_message_and_enforce_the_batch_size() {
        assert!(message_requests_query(&[]).is_err());
        assert_eq!(
            message_requests_query(&[42; 25])
                .unwrap()
                .values("channel_ids")
                .count(),
            25
        );
        assert!(message_requests_query(&[42; 26]).is_err());
        let body = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/d3b-message-requests.json"
        ))
        .unwrap();
        let requests = decode_message_requests(body).unwrap();
        let request = &requests[0];
        assert_eq!(request.channel_id, request.message_preview.model.channel_id);
        assert_eq!(request.message_preview.model.content, "A message request");
        assert_eq!(request.extra.get("future_field"), Some(&Value::Null));
    }
}
