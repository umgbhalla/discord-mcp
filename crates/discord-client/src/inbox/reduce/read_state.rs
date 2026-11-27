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
    /// The last message the user has seen; read after it to catch up.
    pub last_read_message_id: String,
}

impl State {
    pub(super) fn on_settings_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild_id = data["guild_id"].string();
        self.settings
            .insert(guild_id.clone(), Settings::from_json(data));
        self.guild_scopes(&guild_id, now)
    }

    pub(super) fn on_ack(&mut self, data: &Value) -> Vec<Op> {
        let channel_id = data["channel_id"].string();
        if data["ack_type"].as_u64().unwrap_or(0) != 0 || self.channel_denied(&channel_id) {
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
        vec![Op::ReadState {
            channel_id: channel_id.parse().unwrap_or(0),
            last_acked_id: read.last_acked_id,
            mention_count: read.mention_count,
        }]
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

    /// Channels with messages after the last acknowledged one, those with
    /// mentions first, then most recent. Muted ones only if `include_muted`
    /// or they mention the user.
    pub fn unread(&self, include_muted: bool, now: u64) -> Vec<Unread> {
        let mut unread: Vec<(u64, Unread)> = self // N110-N121: unread projection.
            .channels
            .iter()
            .filter_map(|(id, channel)| {
                let scope = self.scope(id, now)?;
                if !scope.inbox_visible || !scope.access.is_some_and(|g| g.view && g.history) {
                    return None;
                }
                let read = self.read_states.get(id)?;
                let last = read.last_acked_id?;
                let visible = include_muted
                    || read.mention_count.is_some_and(|n| n > 0)
                    || !self.is_muted(id, channel, now);
                (channel.last_message_id > last && visible).then(|| {
                    let unread = Unread {
                        channel_id: id.clone(),
                        name: channel.name.clone(),
                        guild: channel
                            .guild_id
                            .as_ref()
                            .and_then(|g| self.guild_names.get(g).cloned()),
                        guild_id: channel.guild_id.clone(),
                        mentions: read.mention_count,
                        last_read_message_id: last.to_string(),
                        muted: scope.muted,
                    };
                    (channel.last_message_id, unread)
                })
            })
            .collect();
        unread.sort_by(|(a_last, a), (b_last, b)| {
            b_last.cmp(a_last).then(a.channel_id.cmp(&b.channel_id))
        });
        unread.into_iter().map(|(_, u)| u).collect()
    }
}
