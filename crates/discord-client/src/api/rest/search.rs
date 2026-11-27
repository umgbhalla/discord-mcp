use super::Query;
use anyhow::Result;

use crate::{
    Discord,
    inbox::read::search_hits,
    model::{Message, SearchResult},
};
use anyhow::bail;

impl Discord {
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
}

fn search_path(guild_id: Option<&str>, channel_id: Option<&str>) -> Result<String> {
    Ok(match (guild_id, channel_id) {
        (Some(guild), _) => format!("/guilds/{guild}/messages/search"),
        (None, Some(channel)) => format!("/channels/{channel}/messages/search"),
        (None, None) => bail!("search needs guild_id or channel_id"),
    })
}
