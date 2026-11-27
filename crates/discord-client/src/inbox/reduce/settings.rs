use super::{ChannelInfo, State};
use crate::json::ValueExt;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Settings {
    pub(super) raw: Value,
    overrides: HashMap<String, Value>,
    muted: Option<Mute>, // N56-N78
    muted_channels: HashMap<String, Mute>,
    pub(super) suppress_everyone: bool,
    pub(super) suppress_roles: bool,
}

/// A mute, ending at the instant of this snowflake or never.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Mute(u64); // N71-N78: mute state.

impl Settings {
    /// Gateway snapshots carry an array. Keyed updates change only the
    /// supplied channels, and an explicit null removes that override.
    pub(super) fn patched(&self, patch: &Value) -> Self {
        let mut raw = self
            .raw
            .as_object()
            .cloned()
            .map_or_else(|| serde_json::json!({}), Value::Object);
        if let (Some(dst), Some(src)) = (raw.as_object_mut(), patch.as_object()) {
            dst.extend(src.clone());
        }
        if let Some(delta) = patch["channel_overrides"].as_object() {
            let mut overrides = self.overrides.clone();
            for (id, fields) in delta {
                if fields.is_null() {
                    overrides.remove(id);
                } else if let Some(fields) = fields.as_object() {
                    let entry = overrides
                        .entry(id.clone())
                        .or_insert_with(|| serde_json::json!({}));
                    for (name, value) in fields {
                        entry[name] = value.clone();
                    }
                    entry["channel_id"] = id.clone().into();
                }
            }
            raw["channel_overrides"] = Value::Array(overrides.into_values().collect());
        }
        Self::from_json(&raw)
    }

    /// Only include overrides for this verified channel and its parent.
    pub(super) fn annotate(&self, id: &str, parent: Option<&str>, metadata: &mut Value) {
        let mut fields = serde_json::Map::new();
        for name in [
            "notify_highlights",
            "mobile_push",
            "hide_muted_channels",
            "mute_config",
        ] {
            if let Some(value) = self.raw.get(name) {
                fields.insert(name.to_owned(), value.clone());
            }
        }
        if let Some(own) = self.overrides.get(id) {
            for name in ["collapsed", "flags", "mute_config", "message_notifications"] {
                if let Some(value) = own.get(name) {
                    fields
                        .entry("channel_override")
                        .or_insert_with(|| serde_json::json!({}))[name] = value.clone();
                }
            }
            if let Some(flags) = own["flags"].as_u64() {
                fields.insert("favorited".into(), (flags & (1 << 11) != 0).into());
            }
        }
        if let Some(collapsed) = parent
            .and_then(|p| self.overrides.get(p))
            .and_then(|p| p["collapsed"].as_bool())
        {
            fields.insert("parent_collapsed".into(), collapsed.into());
        }
        if !fields.is_empty() {
            metadata["notification_settings"] = Value::Object(fields);
        }
    }

    pub(super) fn from_json(settings: &Value) -> Self {
        Self {
            raw: settings.clone(),
            overrides: settings["channel_overrides"]
                .items()
                .map(|v| (v["channel_id"].string(), v.clone()))
                .collect(),
            muted: Mute::from_json(settings), // N56-N70: notification settings.
            muted_channels: settings["channel_overrides"]
                .items()
                .filter_map(|o| Some((o["channel_id"].string(), Mute::from_json(o)?)))
                .collect(),
            suppress_everyone: settings["suppress_everyone"] == true,
            suppress_roles: settings["suppress_roles"] == true,
        }
    }
}

impl Mute {
    fn from_json(settings: &Value) -> Option<Self> {
        let end = match settings["mute_config"]["end_time"].as_str() {
            None => u64::MAX,
            Some(text) => u64::try_from(crate::inbox::timestamp::micros(text)? / 1000)
                .ok()?
                .checked_mul(1 << 22)?,
        };
        (settings["muted"] == true).then_some(Self(end))
    }
}

impl State {
    /// Whether the channel is muted, directly, through its category (or a
    /// thread's channel and that one's category), or through its guild.
    pub(super) fn is_muted(&self, id: &str, channel: &ChannelInfo, now: u64) -> bool {
        self.mute_until(id, channel).is_some_and(|end| end > now)
    }

    pub(super) fn mute_until(&self, id: &str, channel: &ChannelInfo) -> Option<u64> {
        let settings = self
            .settings
            .get(channel.guild_id.as_deref().unwrap_or_default());
        let mut end = Mute::from_json(&channel.member).map(|m| m.0);
        if let Some(settings) = settings {
            end = end.max(settings.muted.map(|m| m.0));
            let mut next = Some(id);
            // The deepest valid chain is thread, channel, category.
            for _ in 0..3 {
                let Some(id) = next else {
                    break;
                };
                end = end.max(settings.muted_channels.get(id).map(|m| m.0));
                next = self.channels.get(id).and_then(|c| c.parent_id.as_deref());
            }
        }
        end
    }
}

impl State {
    pub(super) fn notification_level(&self, id: &str, c: &ChannelInfo) -> Option<u64> {
        let member = c.member["flags"].as_u64().unwrap_or(0);
        if member & 8 != 0 {
            return Some(2);
        }
        if member & 4 != 0 {
            return Some(1);
        }
        if member & 2 != 0 {
            return Some(0);
        }
        let guild = c.guild_id.as_deref().unwrap_or("");
        let settings = self.settings.get(guild);
        if let Some(settings) = settings {
            for key in [Some(id), c.parent_id.as_deref()].into_iter().flatten() {
                if let Some(level) = settings
                    .overrides
                    .get(key)
                    .and_then(|o| o["message_notifications"].as_u64())
                    .filter(|n| *n < 3)
                {
                    return Some(level);
                }
            }
            if let Some(level) = settings.raw["message_notifications"]
                .as_u64()
                .filter(|n| *n < 3)
            {
                return Some(level);
            }
        }
        self.guilds.get(guild).and_then(|g| g.default_notifications)
    }

    pub(super) fn suppression(&self, id: &str, guild: &str) -> (bool, bool) {
        let Some(s) = self.settings.get(guild) else {
            return (false, false);
        };
        let channel = s.overrides.get(id);
        let flag =
            |key: &str, default: bool| channel.and_then(|v| v[key].as_bool()).unwrap_or(default);
        (
            flag("suppress_everyone", s.suppress_everyone),
            flag("suppress_roles", s.suppress_roles),
        )
    }

    pub(super) fn unread_policy(&self, id: &str, c: &ChannelInfo) -> (bool, bool) {
        let setting = self.settings.get(c.guild_id.as_deref().unwrap_or(""));
        let flags = setting.and_then(|s| s.raw["flags"].as_u64()).unwrap_or(0);
        let override_flags = |id: &str| {
            setting
                .and_then(|s| s.overrides.get(id))
                .and_then(|o| o["flags"].as_u64())
                .unwrap_or(0)
        };
        let channel = override_flags(id);
        let parent = c.parent_id.as_deref().map_or(0, override_flags);
        let visible = flags & (1 << 14) == 0 || (channel | parent) & (1 << 12) != 0;
        let only = if matches!(c.kind, 15 | 16) && channel & ((1 << 13) | (1 << 14)) != 0 {
            channel & (1 << 13) != 0
        } else if self.notification_flags & (1 << 4) != 0 && channel & ((1 << 9) | (1 << 10)) != 0 {
            channel & (1 << 9) != 0
        } else if self.notification_flags & (1 << 4) != 0 && flags & ((1 << 11) | (1 << 12)) != 0 {
            flags & (1 << 12) != 0
        } else {
            self.notification_level(id, c)
                .is_some_and(|n| n == 1 || n == 2)
        };
        (only, visible)
    }
}
