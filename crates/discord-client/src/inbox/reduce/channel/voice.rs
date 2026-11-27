//! Inbound guild voice membership. A delta identifies observed members;
//! only a full guild voice-state array establishes an empty or complete roster.
use super::super::{Op, State};
use crate::json::ValueExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(in crate::inbox::reduce) struct Roster {
    complete: bool,
    user_ids: BTreeSet<String>,
}

impl State {
    pub(in crate::inbox::reduce) fn voice_members(
        &mut self,
        guild: &str,
        states: &[Value],
        removed: &Value,
        full: bool,
    ) -> Vec<String> {
        let mut destinations: HashMap<_, _> = states
            .iter()
            .filter(|s| s["guild_id"].as_str().is_none_or(|g| g == guild))
            .filter_map(|s| Some((s["user_id"].as_str()?, s.get("channel_id")?.as_str())))
            .collect();
        for user in removed.items().filter_map(Value::as_str) {
            destinations.insert(user, None);
        }
        if !full && destinations.is_empty() {
            return Vec::new();
        }
        let mut arrivals: HashMap<&str, BTreeSet<String>> = HashMap::new();
        for (&user, destination) in &destinations {
            if let Some(channel) = destination {
                arrivals.entry(channel).or_default().insert(user.to_owned());
            }
        }
        let mut changed = Vec::new();
        for (id, channel) in &mut self.channels {
            if channel.guild_id.as_deref() != Some(guild) || !matches!(channel.kind, 2 | 13) {
                continue;
            }
            let arriving = arrivals.remove(id.as_str()).unwrap_or_default();
            if full {
                channel.voice_members = Some(Roster {
                    complete: true,
                    user_ids: arriving,
                });
            } else {
                if channel.voice_members.is_none() && arriving.is_empty() {
                    continue;
                }
                let roster = channel.voice_members.get_or_insert_with(Roster::default);
                let old = roster.user_ids.len();
                roster.user_ids.retain(|user| {
                    destinations
                        .get(user.as_str())
                        .is_none_or(|dest| *dest == Some(id.as_str()))
                });
                let left = roster.user_ids.len() < old;
                let joined = !arriving.is_subset(&roster.user_ids);
                roster.user_ids.extend(arriving);
                if !left && !joined {
                    continue;
                }
            }
            changed.push(id.clone());
        }
        changed
    }

    pub(in crate::inbox::reduce) fn voice_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let Some(guild) = data["guild_id"].as_str() else {
            return Vec::new();
        };
        let ids = self.voice_members(guild, std::slice::from_ref(data), &Value::Null, false);
        self.scopes(ids.iter().map(String::as_str), now)
    }
}

impl State {
    pub(in crate::inbox::reduce) fn on_channel_info(
        &mut self,
        event: &str,
        data: &Value,
        now: u64,
    ) -> Vec<Op> {
        let Some(guild) = data["guild_id"].as_str() else {
            return Vec::new();
        };
        let fields: &[&str] = match event {
            "CHANNEL_MEMBER_COUNT_UPDATE" => &["member_count", "presence_count"],
            "VOICE_CHANNEL_START_TIME_UPDATE" => &["voice_start_time"],
            "VOICE_CHANNEL_STATUS_UPDATE" | "CHANNEL_STATUSES" => &["status"],
            _ => &["status", "voice_start_time"],
        };
        let entries = if matches!(event, "CHANNEL_STATUSES" | "CHANNEL_INFO") {
            let Some(channels) = data["channels"].as_array() else {
                return Vec::new();
            };
            channels.as_slice()
        } else {
            std::slice::from_ref(data)
        };
        let mut stated = BTreeSet::new();
        for entry in entries {
            let Some(id) = entry["channel_id"]
                .as_str()
                .or_else(|| entry["id"].as_str())
            else {
                continue;
            };
            let Some(channel) = self
                .channels
                .get_mut(id)
                .filter(|c| c.guild_id.as_deref() == Some(guild))
            else {
                continue;
            };
            for &field in fields {
                if let Some(value) = entry.get(field) {
                    channel.metadata[field] = value.clone();
                }
            }
            stated.insert(id.to_owned());
        }
        if event == "CHANNEL_STATUSES" {
            for (id, channel) in &mut self.channels {
                if channel.guild_id.as_deref() == Some(guild)
                    && matches!(channel.kind, 2 | 13)
                    && !stated.contains(id)
                    && let Some(fields) = channel.metadata.as_object_mut()
                    && fields.remove("status").is_some()
                {
                    stated.insert(id.clone());
                }
            }
        }
        self.scopes(stated.iter().map(String::as_str), now)
    }
}
