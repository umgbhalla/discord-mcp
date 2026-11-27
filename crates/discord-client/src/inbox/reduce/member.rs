use super::KnownUser;
use super::{Op, State};
use crate::json::ValueExt;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize, JsonSchema)]
pub struct FoundUser {
    pub id: String,
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Server nickname, for members found in a server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
}

impl State {
    pub(super) fn on_member_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        if data["user"]["id"].as_str() != Some(&self.my_id) {
            return Vec::new();
        }
        let guild_id = data["guild_id"].string();
        let roles = data["roles"].items().map(ValueExt::string).collect();
        self.my_roles.insert(guild_id.clone(), roles);
        self.guild_scopes(&guild_id, now)
    }

    /// Users whose username or display name contains `query`: friends, DM
    /// partners and authors seen since connecting.
    pub fn find_known_users(&self, query: &str) -> Vec<FoundUser> {
        let query = query.to_lowercase(); // T72-T78
        let contains = |name: &str| name.to_lowercase().contains(&query);
        self.users
            .iter()
            .filter(|(id, u)| {
                contains(&u.username)
                    || u.display_name.as_deref().is_some_and(contains)
                    || self.nicknames.get(*id).is_some_and(|name| contains(name))
            })
            .map(|(id, u)| FoundUser {
                id: id.clone(),
                username: u.username.clone(),
                display_name: u.display_name.clone(),
                nick: self.nicknames.get(id).cloned(),
            })
            .collect()
    }

    pub(super) fn add_user(&mut self, user: &Value) {
        if let Some(id) = user["id"].as_str() {
            let known = KnownUser {
                username: user["username"].string(), // N97
                display_name: user["global_name"].opt_string(),
            };
            self.users.insert(id.to_owned(), known);
        }
    }
}
