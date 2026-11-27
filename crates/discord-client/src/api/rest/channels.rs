use super::Query;
use anyhow::Result;

use crate::{
    Discord,
    json::ValueExt,
    model::{self, Channel, Dm, Thread},
};
use serde_json::Value;

impl Discord {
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
}
