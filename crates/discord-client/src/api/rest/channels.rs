use super::Rest;
use super::{Query, ReadObject, bounded, decode, objects, validate_id};
use anyhow::{Result, ensure};

use crate::{
    Discord,
    json::ValueExt,
    model::{self, Channel, Dm, Message},
};
use serde::Deserialize;
use serde_json::Value;

pub struct MessageRequest {
    pub channel_id: String,
    pub message_preview: ReadObject<Message>,
}

#[derive(Deserialize)]
struct WireMessageRequest {
    channel_id: String,
    message_preview: Value,
}

impl Discord {
    /// See [`model::sidebar_order`].
    pub async fn channels(&self, guild_id: &str, query: Option<&str>) -> Result<Vec<Channel>> {
        validate_id(guild_id)?;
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
        Ok(channel["guild_id"].opt_string())
    }
}

impl Rest<'_> {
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
        ensure!(!channel_ids.is_empty(), "provide at least one channel ID");
        bounded("channel_ids", channel_ids.len(), 25)?;
        let query = Query::new().set_each("channel_ids", channel_ids);
        let wire: Vec<WireMessageRequest> = decode(
            self.get("/users/@me/message-requests/supplemental-data", &query)
                .await?,
        )?;
        Ok(wire
            .into_iter()
            .map(|item| MessageRequest {
                channel_id: item.channel_id,
                message_preview: ReadObject::new(item.message_preview),
            })
            .collect())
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
