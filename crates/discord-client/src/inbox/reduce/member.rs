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

    pub(super) fn on_user_update(&mut self, user: &Value, now: u64) -> Vec<Op> {
        if user["id"].as_str() != Some(&self.my_id) {
            return Vec::new();
        }
        self.add_user(user);
        if user.get("nsfw_allowed").is_some() && self.nsfw_allowed != user["nsfw_allowed"].as_bool()
        {
            self.nsfw_allowed = user["nsfw_allowed"].as_bool();
            return self.scopes(self.channels.keys().map(String::as_str), now);
        }
        Vec::new()
    }

    pub(super) fn add_user(&mut self, user: &Value) {
        if let Some(id) = user["id"].as_str() {
            let known = self
                .users
                .entry(id.to_owned())
                .or_insert_with(|| KnownUser {
                    username: String::new(),
                    display_name: None,
                });
            if let Some(name) = user["username"].as_str() {
                name.clone_into(&mut known.username);
            }
            if let Some(name) = user.get("global_name") {
                known.display_name = name.opt_string();
            }
        }
    }
}
