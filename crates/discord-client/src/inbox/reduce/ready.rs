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
        // A stale delta cannot introduce a marker, even for a resource
        // with no previous entry. Guild feature heads still come from READY.
        let stale_reads = data["user"]["id"].as_str() == Some(&self.my_id)
            && data["read_state"]["partial"] == true
            && data["read_state"]["version"]
                .as_u64()
                .zip(self.read_version)
                .is_some_and(|(new, old)| new < old);
        let mut next = Self::from_ready(data, stale_reads);
        if self.my_id == next.my_id {
            if data["read_state"]["partial"] == true {
                next.read_version = next.read_version.max(self.read_version);
                next.read_markers_complete = self.read_markers_complete;
                for (id, read) in std::mem::take(&mut self.read_states) {
                    next.read_states.entry(id).or_insert(read);
                }
                let updated: std::collections::HashSet<_> = versioned(&data["read_state"])
                    .filter_map(|r| {
                        Some((
                            r["id"].as_str()?,
                            u8::try_from(r["read_state_type"].as_u64()?).ok()?,
                        ))
                    })
                    .collect();
                for (id, states) in std::mem::take(&mut self.features) {
                    for (kind, mut saved) in states {
                        let entry = next.features.entry(id.clone()).or_default().entry(kind);
                        if let std::collections::btree_map::Entry::Occupied(mut current) = entry {
                            if stale_reads || !updated.contains(&(id.as_str(), kind)) {
                                saved.latest_id =
                                    current.get().latest_id.clone().or(saved.latest_id);
                                current.insert(saved);
                            }
                        } else {
                            entry.or_insert(saved);
                        }
                    }
                }
            }
            if data["user_guild_settings"]["partial"] == true {
                if next
                    .settings_version
                    .zip(self.settings_version)
                    .is_some_and(|(new, old)| new < old)
                {
                    next.settings.clear();
                }
                next.settings_version = next.settings_version.max(self.settings_version);
                next.complete_settings = self.complete_settings;
                for (id, settings) in std::mem::take(&mut self.settings) {
                    next.settings.entry(id).or_insert(settings);
                }
            }
        }
        *self = next; // N21-N55, N110-N122: event reducer.
        let mut ops = vec![Op::Baseline {
            account_id: self.my_id.clone(),
        }];
        if let Some(action) = data["required_action"].as_str() {
            ops.push(Op::RequiredAction(Some(action.to_owned())));
        }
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
        if data["lazy_private_channels"].is_array() {
            self.private_channels_complete = true;
        }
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
        for guild in data["guilds"].items() {
            let changed = self.guild_sessions(guild);
            ops.extend(self.scopes(changed.iter().map(String::as_str), now));
            if let (Some(id), Some(states)) =
                (guild["id"].as_str(), guild["voice_states"].as_array())
            {
                let changed = self.voice_members(id, states, &Value::Null, true);
                ops.extend(self.scopes(changed.iter().map(String::as_str), now));
            }
        }
        for (guild, members) in data["guilds"].items().zip(data["merged_members"].items()) {
            ops.extend(self.members_changed(&guild["id"].string(), members, now));
        }
        ops
    }

    /// Only advertise versions backed by an account snapshot. A partial
    /// READY without its base cannot satisfy a subsequent delta.
    pub fn client_state(&self) -> Value {
        let mut state = serde_json::json!({"guild_versions":{}});
        if let Some(version) = self.read_version.filter(|_| self.read_markers_complete) {
            state["read_state_version"] = version.into();
        }
        if let Some(version) = self.settings_version.filter(|_| self.complete_settings) {
            state["user_guild_settings_version"] = version.into();
        }
        if self.private_channels_complete
            && let Some(head) = self
                .channels
                .values()
                .filter(|c| c.guild_id.is_none() && matches!(c.kind, 1 | 3 | 18))
                .map(|c| c.last_message_id)
                .max()
                .filter(|id| *id > 0)
        {
            state["private_channels_version"] = head.to_string().into();
        }
        state
    }

    fn from_ready(ready: &Value, stale_reads: bool) -> Self {
        let mut state = Self {
            my_id: ready["user"]["id"].string(), // N1-N20, N94-N97: READY read states and guild availability.
            nsfw_allowed: ready["user"]["nsfw_allowed"].as_bool(),
            notification_flags: ready["notification_settings"]["flags"]
                .as_u64()
                .unwrap_or(0),
            read_version: ready["read_state"]["version"].as_u64(),
            read_markers_complete: ready["read_state"].is_array()
                || (ready["read_state"]["entries"].is_array()
                    && ready["read_state"]["partial"] != true),
            settings_version: ready["user_guild_settings"]["version"].as_u64(),
            complete_settings: ready["user_guild_settings"]["entries"].is_array()
                && ready["user_guild_settings"]["partial"] != true,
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
            for member in members.into_iter().flat_map(ValueExt::items) {
                state.observe_member(&guild["id"].string(), member);
            }
        }
        for channel in ready["private_channels"].items() {
            for user in channel["recipients"].items() {
                state.add_user(user);
            }
            state.add_channel(channel, None);
        }
        for read in versioned(&ready["read_state"]).filter(|_| !stale_reads) {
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
