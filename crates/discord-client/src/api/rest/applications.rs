use anyhow::Result;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Query, decode};
use crate::Discord;

#[derive(Debug, Clone, Copy)]
pub enum CommandIndexScope {
    Application(u64),
    Channel(u64),
    Guild(u64),
    CurrentUser,
}

#[derive(Deserialize)]
pub struct CommandIndex {
    pub applications: Vec<Value>,
    pub application_commands: Vec<Value>,
    pub version: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Discord {
    pub async fn application_command_index(
        &self,
        scope: CommandIndexScope,
    ) -> Result<CommandIndex> {
        let root = match scope {
            CommandIndexScope::Application(id) => format!("/applications/{id}"),
            CommandIndexScope::Channel(id) => format!("/channels/{id}"),
            CommandIndexScope::Guild(id) => format!("/guilds/{id}"),
            CommandIndexScope::CurrentUser => "/users/@me".to_owned(),
        };
        decode(
            self.get(&format!("{root}/application-command-index"), &Query::new())
                .await?,
        )
    }

    pub async fn public_applications(&self, application_ids: &[u64]) -> Result<Vec<Value>> {
        let query = Query::new().set_each("application_ids", application_ids);
        decode(self.get("/applications/public", &query).await?)
    }
}
