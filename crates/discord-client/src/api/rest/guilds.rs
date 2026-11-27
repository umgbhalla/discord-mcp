use super::Query;
use anyhow::Result;

use crate::{Discord, json::ValueExt, model::Guild};

impl Discord {
    pub async fn guilds(&self) -> Result<Vec<Guild>> {
        let guilds = self.get("/users/@me/guilds", &Query::new()).await?;
        Ok(guilds.items().map(Guild::from).collect())
    }
}
