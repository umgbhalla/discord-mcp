use super::Rest;
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Query, decode};

#[derive(Debug, Clone, Copy)]
pub enum CommandIndexScope {
    Application(u64),
    Channel(u64),
    Guild(u64),
    CurrentUser,
}

impl CommandIndexScope {
    fn path(self) -> String {
        let root = match self {
            Self::Application(id) => format!("/applications/{id}"),
            Self::Channel(id) => format!("/channels/{id}"),
            Self::Guild(id) => format!("/guilds/{id}"),
            Self::CurrentUser => "/users/@me".to_owned(),
        };
        format!("{root}/application-command-index")
    }
}

#[derive(Deserialize)]
pub struct CommandIndex {
    pub applications: Vec<Value>,
    pub application_commands: Vec<Value>,
    pub version: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl<H: crate::platform::Http> Rest<'_, H> {
    pub async fn application_command_index(
        &self,
        scope: CommandIndexScope,
    ) -> Result<CommandIndex> {
        decode(self.get(&scope.path(), &Query::new()).await?)
    }

    pub async fn public_applications(&self, application_ids: &[u64]) -> Result<Vec<Value>> {
        ensure!(
            !application_ids.is_empty() && !application_ids.contains(&0),
            "provide at least one application ID"
        );
        let query = Query::new().set_each("application_ids", application_ids);
        decode(self.get("/applications/public", &query).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn command_index_routes_keep_localized_commands_and_version() {
        for (scope, path) in [
            (
                CommandIndexScope::Application(1),
                "/applications/1/application-command-index",
            ),
            (
                CommandIndexScope::Channel(2),
                "/channels/2/application-command-index",
            ),
            (
                CommandIndexScope::Guild(3),
                "/guilds/3/application-command-index",
            ),
            (
                CommandIndexScope::CurrentUser,
                "/users/@me/application-command-index",
            ),
        ] {
            assert_eq!(scope.path(), path);
        }
        let index: CommandIndex = decode(json!({
            "applications": [{"id": "1", "name": "Example"}],
            "application_commands": [{
                "id": "10", "application_id": "1", "name": "inspecter", "name_default": "inspect",
                "options": []
            }],
            "version": "1985523115622400042"
        }))
        .unwrap();
        assert_eq!(index.application_commands[0]["name_default"], "inspect");
        assert_eq!(index.version, "1985523115622400042");
    }
}
