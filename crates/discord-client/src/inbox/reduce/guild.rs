use super::{Op, State};
use crate::inbox::perms;
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn on_guild_create(&mut self, data: &Value, now: u64) -> Vec<Op> {
        self.add_guild(data);
        self.guild_scopes(&data["id"].string(), now)
    }

    pub(super) fn on_guild_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild_id = data["id"].string();
        if let Some(name) = data["name"].as_str() {
            self.guild_names.insert(guild_id.clone(), name.to_owned());
        }
        if let Some(owner) = data["owner_id"].as_str() {
            owner.clone_into(&mut self.guilds.entry(guild_id.clone()).or_default().owner_id);
        }
        if data["roles"].is_array() {
            self.set_roles(&guild_id, &data["roles"]);
        }
        self.guild_scopes(&guild_id, now)
    }

    pub(super) fn on_role_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let (guild_id, role) = (data["guild_id"].string(), &data["role"]);
        self.role_names
            .insert(role["id"].string(), role["name"].string());
        self.guilds
            .entry(guild_id.clone())
            .or_default()
            .roles
            .insert(role["id"].string(), perms::bits(&role["permissions"]));
        self.guild_scopes(&guild_id, now)
    }

    pub(super) fn on_role_delete(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let (guild_id, role_id) = (data["guild_id"].string(), data["role_id"].string());
        if let Some(guild) = self.guilds.get_mut(&guild_id) {
            guild.roles.remove(&role_id);
        }
        if let Some(roles) = self.my_roles.get_mut(&guild_id) {
            roles.remove(&role_id);
        }
        self.guild_scopes(&guild_id, now)
    }

    pub(super) fn on_guild_delete(&mut self, data: &Value) -> Vec<Op> {
        let guild_id = data["id"].string();
        if data["unavailable"] == true {
            return vec![Op::ScopeUncertain {
                guild_id: guild_id.parse().unwrap_or(0),
            }];
        }
        // Without `unavailable`, the user left or was removed.
        let gone: Vec<String> = self.channels_of(&guild_id);
        self.channels
            .retain(|_, channel| channel.guild_id.as_deref() != Some(&guild_id));
        self.guilds.remove(&guild_id);
        self.my_roles.remove(&guild_id);
        gone.iter()
            .map(|id| Op::ScopeGone {
                channel_id: id.parse().unwrap_or(0),
            })
            .collect()
    }

    pub(super) fn add_guild(&mut self, guild: &Value) {
        let Some(guild_id) = guild["id"].opt_string() else {
            return; // N94-N96
        };
        // READY puts guild fields under `properties`; GUILD_CREATE may not.
        let properties = if guild["properties"].is_object() {
            &guild["properties"]
        } else {
            guild
        };
        if let Some(name) = properties["name"].as_str() {
            self.guild_names.insert(guild_id.clone(), name.to_owned());
        }
        if let Some(owner) = properties["owner_id"].as_str() {
            owner.clone_into(&mut self.guilds.entry(guild_id.clone()).or_default().owner_id);
        }
        self.set_roles(&guild_id, &guild["roles"]);
        for channel in guild["channels"].items().chain(guild["threads"].items()) {
            self.add_channel(channel, Some(guild_id.clone()));
        }
    }

    fn set_roles(&mut self, guild_id: &str, roles: &Value) {
        let access = self.guilds.entry(guild_id.to_owned()).or_default(); // N82
        for role in roles.items() {
            self.role_names
                .insert(role["id"].string(), role["name"].string());
            access
                .roles
                .insert(role["id"].string(), perms::bits(&role["permissions"]));
        }
    }
}
