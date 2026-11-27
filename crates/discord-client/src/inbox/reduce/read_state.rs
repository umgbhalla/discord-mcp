use super::{Op, Settings, State};
use crate::json::ValueExt;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize, JsonSchema)]
pub struct Unread {
    pub channel_id: String, // N121
    pub name: String,
    /// Server name; absent for DMs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    /// Unread mentions of the user.
    pub mentions: Option<u64>,
    pub muted: bool,
    pub flags: Option<u64>,
    pub last_viewed: Option<u64>,
    pub pins_unread: bool,
    /// The last message the user has seen; read after it to catch up.
    pub last_read_message_id: Option<String>,
}

impl State {
    pub(super) fn on_notifications(&mut self, data: &Value, now: u64) -> Vec<super::Op> {
        if let Some(flags) = data["flags"].as_u64() {
            self.notification_flags = flags;
            self.scopes(self.channels.keys().map(String::as_str), now)
        } else {
            Vec::new()
        }
    }

    pub(super) fn on_settings_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild_id = data["guild_id"].string();
        let settings = if let Some(old) = self.settings.get(&guild_id) {
            if let (Some(version), Some(previous)) =
                (data["version"].as_u64(), old.raw["version"].as_u64())
                && version < previous
            {
                return Vec::new();
            }
            old.patched(data)
        } else {
            Settings::default().patched(data)
        };
        self.settings.insert(guild_id.clone(), settings);
        self.guild_scopes(&guild_id, now)
    }

    pub(super) fn on_ack(&mut self, data: &Value) -> Vec<Op> {
        let channel_id = data["channel_id"].string();
        if data["ack_type"].as_u64().unwrap_or(0) != 0
            || !self.channels.contains_key(&channel_id)
            || self.channel_denied(&channel_id)
        {
            return Vec::new();
        }
        let Some(id) = data["message_id"].as_str().and_then(|s| s.parse().ok()) else {
            return Vec::new();
        };
        if !self.accept_read_version(data) {
            return Vec::new();
        }
        let read = self.read_states.entry(channel_id.clone()).or_default();
        if data["manual"] != true && read.last_acked_id.is_some_and(|last| id < last) {
            return Vec::new();
        }
        read.last_acked_id = Some(id);
        // Left out when unchanged.
        if let Some(mentions) = data["mention_count"].as_u64() {
            read.mention_count = Some(mentions);
        }
        read.flags = data["flags"].as_u64().or(read.flags);
        if let Some(viewed) = data.get("last_viewed") {
            read.last_viewed = viewed.as_u64();
        }
        vec![read.op(&channel_id)]
    }

    pub(super) fn on_pin_ack(&mut self, data: &Value) -> Vec<Op> {
        let Some(id) = data["channel_id"].as_str() else {
            return Vec::new();
        };
        let Some(pin) = data["timestamp"]
            .as_str()
            .and_then(crate::inbox::timestamp::micros)
        else {
            return Vec::new();
        };
        if !self.channels.contains_key(id)
            || self.channel_denied(id)
            || !self.accept_read_version(data)
        {
            return Vec::new();
        }
        let read = self.read_states.entry(id.to_owned()).or_default();
        read.pin = Some(pin);
        vec![read.op(id)]
    }

    pub(super) fn channel_denied(&self, id: &str) -> bool {
        self.channels
            .get(id)
            .is_some_and(|c| self.access(c).is_some_and(|g| !g.view || !g.history))
    }

    pub(super) fn accept_read_version(&mut self, data: &Value) -> bool {
        if let Some(v) = data["version"].as_u64() {
            if self.read_version.is_some_and(|last| v < last) {
                return false;
            }
            self.read_version = Some(v);
        }
        true
    }

    /// Account-level gaps alongside the readable channels. An absent or
    /// partial READY marker baseline cannot establish a clear inbox.
    pub fn unread_coverage(
        &self,
        include_muted: bool,
        now: u64,
    ) -> crate::inbox::model::UnreadCoverage {
        let mut unavailable_guild_ids: Vec<_> = self.unavailable.iter().cloned().collect();
        unavailable_guild_ids.sort_unstable();
        let mut missing_read_marker_channel_ids: Vec<_> = self
            .channels
            .iter()
            .filter_map(|(id, channel)| {
                if channel.last_message_id == 0
                    || self
                        .read_states
                        .get(id)
                        .and_then(|r| r.last_acked_id)
                        .is_some()
                {
                    return None;
                }
                let scope = self.scope(id, now)?;
                let mentions = self.read_states.get(id).and_then(|r| r.mention_count);
                (scope.inbox_visible
                    && scope.access.is_some_and(|g| g.view && g.history)
                    && (include_muted || !scope.muted || mentions.is_some_and(|n| n > 0))
                    && (!scope.mentions_only || mentions != Some(0)))
                .then(|| id.clone())
            })
            .collect();
        missing_read_marker_channel_ids.sort_unstable();
        crate::inbox::model::UnreadCoverage {
            missing_read_marker_channel_ids,
            read_states_complete: self.read_markers_complete,
            unavailable_guild_ids,
        }
    }

    /// Channels with messages after the last acknowledged one, those with
    /// newest activity first. Include muted channels on request or for a mention.
    pub fn unread(&self, include_muted: bool, now: u64) -> Vec<Unread> {
        let mut unread: Vec<_> = self // N110-N121: unread projection.
            .channels
            .iter()
            .filter_map(|(id, channel)| {
                let scope = self.scope(id, now)?;
                if !scope.inbox_visible || !scope.access.is_some_and(|g| g.view && g.history) {
                    return None;
                }
                let read = self.read_states.get(id)?;
                if scope.mentions_only && read.mention_count.unwrap_or_default() == 0 {
                    return None;
                }
                let pins_unread = channel.pin.is_some() && channel.pin > read.pin;
                let visible = include_muted
                    || read.mention_count.is_some_and(|n| n > 0)
                    || !self.is_muted(id, channel, now);
                ((read
                    .last_acked_id
                    .is_some_and(|last| channel.last_message_id > last)
                    || pins_unread)
                    && visible)
                    .then(|| {
                        let unread = Unread {
                            channel_id: id.clone(),
                            name: channel.name.clone(),
                            guild: channel
                                .guild_id
                                .as_ref()
                                .and_then(|g| self.guild_names.get(g).cloned()),
                            guild_id: channel.guild_id.clone(),
                            mentions: read.mention_count,
                            last_read_message_id: read.last_acked_id.map(|id| id.to_string()),
                            flags: read.flags,
                            last_viewed: read.last_viewed,
                            pins_unread,
                            muted: scope.muted,
                        };
                        let rank = match scope.kind {
                            "dm" => 1,
                            "group_dm" => 2,
                            _ => 3,
                        };
                        (
                            (
                                std::cmp::Reverse(channel.last_message_id),
                                rank,
                                scope.channel_id,
                            ),
                            unread,
                        )
                    })
            })
            .collect();
        unread.sort_by_key(|(key, _)| *key);
        unread.into_iter().map(|(_, u)| u).collect()
    }
}
