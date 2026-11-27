use super::{Op, State};
use crate::inbox::perms;
use crate::json::ValueExt;
use serde_json::Value;
use std::collections::HashSet;

impl State {
    pub(super) fn on_passive_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let mut ops = Vec::new();
        for update in ["updated_channels", "channel_unread_updates", "channels"]
            .iter()
            .flat_map(|key| data[*key].items())
        {
            let Some(id) = update["id"].as_str() else {
                continue;
            };
            let guild = data["guild_id"].as_str();
            if let Some(channel) = self.channels.get(id) {
                if guild.is_none() || channel.guild_id.as_deref() == guild {
                    ops.extend(self.on_head(update, now));
                }
            } else if let Some(guild) =
                guild.filter(|g| self.guilds.contains_key(*g) && !self.unavailable.contains(*g))
            {
                let entry = self
                    .pending_activity
                    .entry(id.to_owned())
                    .or_insert_with(|| super::PendingActivity {
                        guild: guild.to_owned(),
                        ..super::PendingActivity::default()
                    });
                if entry.guild == guild {
                    entry.head = entry.head.max(update["last_message_id"].snowflake());
                    if let Some(pin) = update.get("last_pin_timestamp") {
                        entry.pin = pin.as_str().and_then(crate::inbox::timestamp::micros);
                    }
                }
            }
        }
        let guild = data["guild_id"].string();
        if let Some(states) = data["voice_states"].as_array() {
            let changed = self.voice_members(&guild, states, &Value::Null, true);
            ops.extend(self.scopes(changed.iter().map(String::as_str), now));
        } else {
            let changed = self.voice_members(
                &guild,
                data["updated_voice_states"]
                    .as_array()
                    .map_or(&[], Vec::as_slice),
                &data["removed_voice_states"],
                false,
            );
            ops.extend(self.scopes(changed.iter().map(String::as_str), now));
        }
        for field in ["updated_members", "members"] {
            ops.extend(self.members_changed(&guild, &data[field], now));
        }
        ops
    }

    pub(super) fn on_member_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild = data["guild_id"].string();
        if self.observe_member(&guild, data) {
            self.guild_scopes(&guild, now)
        } else {
            Vec::new()
        }
    }

    pub(super) fn members_changed(&mut self, guild: &str, members: &Value, now: u64) -> Vec<Op> {
        let mut own = false;
        for member in members.items() {
            own |= self.observe_member(guild, member);
        }
        if own {
            self.guild_scopes(guild, now)
        } else {
            Vec::new()
        }
    }

    pub(super) fn observe_member(&mut self, guild: &str, member: &Value) -> bool {
        self.add_user(&member["user"]);
        if member["user_id"]
            .as_str()
            .or_else(|| member["user"]["id"].as_str())
            != Some(&self.my_id)
        {
            return false;
        }
        if let Some(roles) = member["roles"].as_array() {
            self.my_roles.insert(
                guild.to_owned(),
                roles.iter().map(ValueExt::string).collect(),
            );
        }
        let own = &mut self.guilds.entry(guild.to_owned()).or_default().own_member;
        for key in [
            "communication_disabled_until",
            "pending",
            "flags",
            "nick",
            "joined_at",
        ] {
            if let Some(value) = member.get(key) {
                own[key] = value.clone();
            }
        }
        true
    }

    pub(super) fn on_guild_create(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild = data["id"].string();
        let mut ops = Vec::new();
        // The old permission inputs stopped being authoritative at the outage.
        // A partial guild cannot reauthorize cached private channels.
        if self.unavailable.contains(&guild) && !unavailable(data) {
            if !data["roles"].is_array() || !data["channels"].is_array() {
                return ops;
            }
            let restored: HashSet<_> = data["channels"]
                .items()
                .chain(data["threads"].items())
                .filter_map(|c| c["id"].as_str())
                .collect();
            for id in self.channels_of(&guild) {
                self.channels.remove(&id);
                if !restored.contains(id.as_str()) {
                    self.read_states.remove(&id);
                    ops.push(Op::ScopeGone {
                        channel_id: id.parse().unwrap_or(0),
                    });
                }
            }
        }
        if !unavailable(data) {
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
        ops.push(availability(data));
        let patches = &data["partial_updates"];
        for channel in patches["channels"].items() {
            self.add_channel(channel, Some(guild.clone()));
        }
        for id in patches["deleted_channel_ids"]
            .items()
            .filter_map(Value::as_str)
        {
            if self.guild_of(id).as_deref() == Some(&guild) {
                ops.extend(self.on_channel_delete(&serde_json::json!({"id":id}), now));
            }
        }
        for role in patches["roles"].items() {
            self.set_role(&guild, role);
        }
        for id in patches["deleted_role_ids"]
            .items()
            .filter_map(Value::as_str)
        {
            self.remove_role(&guild, id);
        }
        for head in data["channel_updates"].items() {
            if head["id"]
                .as_str()
                .and_then(|id| self.guild_of(id))
                .as_deref()
                == Some(&guild)
            {
                ops.extend(self.on_head(head, now));
            }
        }
        if self.missing_deletes.contains(&guild) || self.unavailable.contains(&guild) {
            ops.push(Op::ScopeUncertain {
                guild_id: data["id"].snowflake(),
            });
        }
        ops.extend(self.guild_scopes(&guild, now));
        for id in self.channels_of(&guild) {
            ops.extend(self.read_states.get(&id).map(|r| r.op(&id)));
        }
        ops.extend(self.feature_ops(&guild));
        ops
    }

    pub(super) fn on_guild_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild_id = data["id"].string();
        if let Some(nsfw) = data["nsfw"].as_bool() {
            self.guilds.entry(guild_id.clone()).or_default().nsfw = Some(nsfw);
        }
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
        self.set_role(&guild_id, role);
        self.guild_scopes(&guild_id, now)
    }

    fn set_role(&mut self, guild: &str, role: &Value) {
        let Some(id) = role["id"].as_str() else {
            return;
        };
        if let Some(name) = role["name"].as_str() {
            self.role_names.insert(id.to_owned(), name.to_owned());
        }
        if let Some(bits) = role.get("permissions") {
            self.guilds
                .entry(guild.to_owned())
                .or_default()
                .roles
                .insert(id.to_owned(), perms::bits(bits));
        }
    }

    pub(super) fn reconcile_entities(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild = data["guild_id"].string();
        let mut ops = Vec::new();
        // Supplied lists are surviving IDs. An omitted field means its hash matched.
        if let Some(channels) = data["channels"].as_array() {
            let present: HashSet<_> = channels.iter().filter_map(Value::as_str).collect();
            let removed: Vec<_> = self
                .channels
                .iter()
                .filter(|(id, c)| {
                    c.guild_id.as_deref() == Some(&guild)
                        && !super::channel::is_thread(c.kind)
                        && !present.contains(id.as_str())
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in removed {
                ops.extend(self.on_channel_delete(&serde_json::json!({"id":id}), now));
            }
        }
        if let Some(roles) = data["roles"].as_array() {
            let present: HashSet<_> = roles.iter().filter_map(Value::as_str).collect();
            let removed: Vec<_> = self
                .guilds
                .get(&guild)
                .into_iter()
                .flat_map(|g| g.roles.keys())
                .filter(|id| !present.contains(id.as_str()))
                .cloned()
                .collect();
            for id in removed {
                self.remove_role(&guild, &id);
            }
        }
        self.missing_deletes.remove(&guild);
        ops.extend(self.guild_scopes(&guild, now));
        ops.extend(self.feature_ops(&guild));
        ops
    }

    fn remove_role(&mut self, guild_id: &str, role_id: &str) {
        self.role_names.remove(role_id);
        if let Some(guild) = self.guilds.get_mut(guild_id) {
            guild.roles.remove(role_id);
        }
        if let Some(roles) = self.my_roles.get_mut(guild_id) {
            roles.remove(role_id);
        }
    }

    pub(super) fn on_role_delete(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild_id = data["guild_id"].string();
        self.remove_role(&guild_id, &data["role_id"].string());
        self.guild_scopes(&guild_id, now)
    }

    pub(super) fn on_guild_delete(&mut self, data: &Value) -> Vec<Op> {
        let guild_id = data["id"].string();
        if unavailable(data) {
            self.suspend_guild(&guild_id);
            return vec![
                Op::ScopeUncertain {
                    guild_id: data["id"].snowflake(),
                },
                availability(data),
            ];
        }
        // Without `unavailable`, the user left or was removed.
        self.leave_guild(&guild_id)
    }

    fn suspend_guild(&mut self, guild_id: &str) {
        self.unavailable.insert(guild_id.to_owned());
        self.my_roles.remove(guild_id);
        self.pending_activity.retain(|_, p| p.guild != guild_id);
        if let Some(guild) = self.guilds.remove(guild_id) {
            for id in guild.roles.keys() {
                self.role_names.remove(id);
            }
        }
    }

    pub(super) fn leave_guild(&mut self, guild_id: &str) -> Vec<Op> {
        let gone = self.channels_of(guild_id);
        self.settings.remove(guild_id);
        self.unavailable.remove(guild_id);
        self.missing_deletes.remove(guild_id);
        self.pending_activity
            .retain(|_, entry| entry.guild != guild_id);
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
        if unavailable(guild) {
            self.suspend_guild(&guild_id);
            return;
        }
        self.unavailable.remove(&guild_id);
        if guild["unable_to_sync_deletes"] == true {
            self.missing_deletes.insert(guild_id.clone());
        } else if guild["channels"].is_array() && guild["roles"].is_array() {
            self.missing_deletes.remove(&guild_id);
        }
        self.feature_heads(guild);
        for member in guild["members"].items() {
            self.observe_member(&guild_id, member);
        }
        // READY puts guild fields under `properties`; GUILD_CREATE may not.
        let properties = if guild["properties"].is_object() {
            &guild["properties"]
        } else {
            guild
        };
        if let Some(level) = properties["default_message_notifications"].as_u64() {
            self.guilds
                .entry(guild_id.clone())
                .or_default()
                .default_notifications = Some(level);
        }
        if let Some(nsfw) = properties["nsfw"].as_bool() {
            self.guilds.entry(guild_id.clone()).or_default().nsfw = Some(nsfw);
        }
        if let Some(level) = properties["nsfw_level"].as_u64() {
            self.guilds.entry(guild_id.clone()).or_default().nsfw_level = Some(level);
        }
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
        self.guild_sessions(guild);
        if let Some(states) = guild["voice_states"].as_array() {
            self.voice_members(&guild_id, states, &Value::Null, true);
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
        if let Some(mine) = self.my_roles.get_mut(guild_id) {
            mine.retain(|id| access.roles.contains_key(id));
        }
    }
}

pub(super) fn availability(guild: &Value) -> Op {
    let restricted = guild["geo_restricted"] == true;
    let report = unavailable(guild).then(|| crate::inbox::model::UnavailableGuild {
        guild_id: guild["id"].string(),
        geo_restricted: restricted,
        name: guild["name"].opt_string().filter(|_| restricted),
        icon: guild["icon"].opt_string().filter(|_| restricted),
    });
    Op::GuildAvailability {
        guild_id: guild["id"].snowflake(),
        report,
    }
}

fn unavailable(guild: &Value) -> bool {
    guild["unavailable"] == true
        || guild["geo_restricted"] == true
        || guild["data_mode"] == "unavailable"
}
