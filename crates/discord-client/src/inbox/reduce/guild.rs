use super::{Op, State};
use crate::inbox::perms;
use crate::json::ValueExt;
use serde_json::Value;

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

    pub(super) fn on_guild_create(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild = data["id"].string();
        let mut ops = Vec::new();
        if data["unavailable"] != true {
            for field in ["channels", "threads"] {
                let Some(present) = data[field].as_array() else {
                    continue;
                };
                let present: std::collections::HashSet<_> =
                    present.iter().filter_map(|c| c["id"].as_str()).collect();
                let gone: Vec<_> = self
                    .channels
                    .iter()
                    .filter(|(id, c)| {
                        c.guild_id.as_deref() == Some(&guild)
                            && super::channel::is_thread(c.kind) == (field == "threads")
                            && !present.contains(id.as_str())
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in gone {
                    ops.extend(self.on_channel_delete(&serde_json::json!({"id":id}), now));
                }
            }
        }
        self.add_guild(data);
        ops.extend(self.guild_scopes(&guild, now));
        ops.extend(self.feature_ops(&guild));
        ops
    }

    pub(super) fn on_guild_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild_id = data["id"].string();
        if let Some(level) = data["nsfw_level"].as_u64() {
            self.guilds.entry(guild_id.clone()).or_default().nsfw_level = Some(level);
        }
        if let Some(level) = data["default_message_notifications"].as_u64() {
            self.guilds
                .entry(guild_id.clone())
                .or_default()
                .default_notifications = Some(level);
        }
        if let Some(name) = data["name"].as_str() {
            self.guild_names.insert(guild_id.clone(), name.to_owned());
        }
        if let Some(owner) = data["owner_id"].as_str() {
            owner.clone_into(&mut self.guilds.entry(guild_id.clone()).or_default().owner_id);
        }
        if data["roles"].is_array() {
            self.set_roles(&guild_id, &data["roles"]);
        }
        self.feature_heads(data);
        let mut ops = self.guild_scopes(&guild_id, now);
        ops.extend(self.feature_ops(&guild_id));
        ops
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
        self.role_names.remove(&role_id);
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
            self.unavailable.insert(guild_id.clone());
            return vec![Op::ScopeUncertain {
                guild_id: guild_id.parse().unwrap_or(0),
            }];
        }
        // Without `unavailable`, the user left or was removed.
        self.leave_guild(&guild_id)
    }

    pub(super) fn leave_guild(&mut self, guild_id: &str) -> Vec<Op> {
        let gone = self.channels_of(guild_id);
        self.settings.remove(guild_id);
        self.unavailable.remove(guild_id);
        for channel in gone {
            self.read_states.remove(&channel);
        }
        self.channels
            .retain(|_, channel| channel.guild_id.as_deref() != Some(guild_id));
        self.features.remove(guild_id);
        self.event_ids.remove(guild_id);
        self.guild_names.remove(guild_id);
        if let Some(guild) = self.guilds.remove(guild_id) {
            for id in guild.roles.keys() {
                self.role_names.remove(id);
            }
        }
        self.my_roles.remove(guild_id);
        vec![Op::GuildGone {
            guild_id: guild_id.parse().unwrap_or(0),
        }]
    }

    pub(super) fn add_guild(&mut self, guild: &Value) {
        let Some(guild_id) = guild["id"].opt_string() else {
            return; // N94-N96
        };
        if guild["unavailable"] == true {
            self.unavailable.insert(guild_id);
            return;
        }
        self.unavailable.remove(&guild_id);
        self.feature_heads(guild);
        if let Some(me) = guild["members"]
            .items()
            .find(|m| m["user"]["id"].as_str() == Some(&self.my_id))
        {
            self.my_roles.insert(
                guild_id.clone(),
                me["roles"].items().map(ValueExt::string).collect(),
            );
        }
        // READY puts guild fields under `properties`; GUILD_CREATE may not.
        let properties = if guild["properties"].is_object() {
            &guild["properties"]
        } else {
            guild
        };
        self.guilds
            .entry(guild_id.clone())
            .or_default()
            .default_notifications = properties["default_message_notifications"].as_u64();
        self.guilds.entry(guild_id.clone()).or_default().nsfw_level =
            properties["nsfw_level"].as_u64();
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
        if !roles.is_array() {
            return;
        }
        for id in access.roles.keys() {
            self.role_names.remove(id);
        }
        access.roles.clear();
        for role in roles.items() {
            self.role_names
                .insert(role["id"].string(), role["name"].string());
            access
                .roles
                .insert(role["id"].string(), perms::bits(&role["permissions"]));
        }
    }
}
