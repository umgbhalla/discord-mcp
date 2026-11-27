use super::{Op, ReadState, Settings, State};
use crate::json::ValueExt;
use serde_json::Value;

/// Entries of a READY "versioned array" (`{entries, partial, version}`),
/// which older payloads send as a plain array.
fn versioned(value: &Value) -> std::slice::Iter<'_, Value> {
    value.get("entries").unwrap_or(value).items() // N16: READY versioned arrays.
}

impl State {
    pub(super) fn on_ready(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let mut next = Self::from_ready(data);
        if self.my_id == next.my_id {
            if data["read_state"]["partial"] == true {
                for (resource, states) in std::mem::take(&mut self.features) {
                    let entries = next.features.entry(resource).or_default();
                    for (kind, state) in states {
                        entries.entry(kind).or_insert(state);
                    }
                }
                for (id, read) in std::mem::take(&mut self.read_states) {
                    next.read_states.entry(id).or_insert(read);
                }
            }
            if data["user_guild_settings"]["partial"] == true {
                for (id, settings) in std::mem::take(&mut self.settings) {
                    next.settings.entry(id).or_insert(settings);
                }
            }
        }
        *self = next; // N21-N55, N110-N122: event reducer.
        let mut ops = vec![Op::Baseline {
            account_id: self.my_id.clone(),
        }];
        for guild in data["guilds"]
            .items()
            .filter(|g| self.unavailable.contains(&g["id"].string()))
        {
            ops.push(Op::ScopeUncertain {
                guild_id: guild["id"].snowflake(),
            });
            ops.push(super::guild::availability(guild));
        }
        let ids: Vec<String> = self.channels.keys().cloned().collect();
        ops.extend(self.scopes(ids.iter().map(String::as_str), now));
        self.refresh_requests();
        for id in self.features.keys() {
            ops.extend(self.feature_ops(id));
        }
        ops.extend(self.read_states.iter().map(|(id, read)| read.op(id)));
        ops
    }

    pub(super) fn on_supplemental(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let mut ops = Vec::new();
        for channel in data["lazy_private_channels"].items() {
            for user in channel["recipients"].items() {
                self.add_user(user);
            }
            self.add_channel(channel, None);
            let id = channel["id"].string();
            ops.extend(self.scope(&id, now).map(Op::Scope));
            ops.extend(self.read_states.get(&id).map(|r| r.op(&id)));
        }
        for (guild, members) in data["guilds"].items().zip(data["merged_members"].items()) {
            if let Some(me) = members.items().find(|m| {
                m["user_id"].as_str().or_else(|| m["user"]["id"].as_str()) == Some(&self.my_id)
            }) && me["roles"].is_array()
            {
                let id = guild["id"].string();
                self.my_roles.insert(
                    id.clone(),
                    me["roles"].items().map(ValueExt::string).collect(),
                );
                ops.extend(self.guild_scopes(&id, now));
            }
        }
        ops
    }

    fn from_ready(ready: &Value) -> Self {
        let mut state = Self {
            my_id: ready["user"]["id"].string(), // N1-N20, N94-N97: READY read states and guild availability.
            nsfw_allowed: ready["user"]["nsfw_allowed"].as_bool(),
            notification_flags: ready["notification_settings"]["flags"]
                .as_u64()
                .unwrap_or(0),
            read_version: ready["read_state"]["version"].as_u64(),
            ..Self::default()
        };
        state.add_user(&ready["user"]);
        for user in ready["users"].items() {
            state.add_user(user);
        }
        for relationship in ready["relationships"].items() {
            state.on_relationship_add(relationship, false);
        }
        // merged_members has the user's own member object for each guild,
        // in the order of `guilds`.
        let members = ready["merged_members"]
            .items()
            .map(Some)
            .chain(std::iter::repeat(None));
        for (guild, members) in ready["guilds"].items().zip(members) {
            state.add_guild(guild);
            let me = members.into_iter().flat_map(ValueExt::items).find(|m| {
                m["user_id"].as_str().or_else(|| m["user"]["id"].as_str()) == Some(&state.my_id)
            });
            if let Some(me) = me {
                let roles = me["roles"].items().map(ValueExt::string).collect();
                state.my_roles.insert(guild["id"].string(), roles);
            }
        }
        for channel in ready["private_channels"].items() {
            for user in channel["recipients"].items() {
                state.add_user(user);
            }
            state.add_channel(channel, None);
        }
        for read in versioned(&ready["read_state"]) {
            // Type 0 is channel messages; others track events, badges, etc.
            if read["read_state_type"].as_u64().unwrap_or(0) == 0 {
                let read_state = ReadState {
                    last_acked_id: read["last_message_id"]
                        .as_str()
                        .and_then(|s| s.parse().ok()),
                    mention_count: read["mention_count"].as_u64(),
                    flags: read["flags"].as_u64(),
                    last_viewed: read["last_viewed"].as_u64(),
                    pin: read["last_pin_timestamp"]
                        .as_str()
                        .and_then(crate::inbox::timestamp::micros),
                };
                state.read_states.insert(read["id"].string(), read_state);
            } else if let Some(kind) = read["read_state_type"]
                .as_u64()
                .and_then(|k| u8::try_from(k).ok())
                .filter(|k| (1..=5).contains(k))
            {
                state.load_feature(read, kind);
            }
        }
        for settings in versioned(&ready["user_guild_settings"]) {
            state
                .settings
                .insert(settings["guild_id"].string(), Settings::from_json(settings));
        }
        state
    }
}
