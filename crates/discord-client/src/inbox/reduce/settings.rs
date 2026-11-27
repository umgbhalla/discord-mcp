use super::{ChannelInfo, State};
use crate::json::ValueExt;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Settings {
    muted: Option<Mute>, // N56-N78
    muted_channels: HashMap<String, Mute>,
    pub(super) suppress_everyone: bool,
    pub(super) suppress_roles: bool,
}

/// A mute, ending at the instant of this snowflake or never.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Mute(u64); // N71-N78: mute state.

impl Settings {
    pub(super) fn from_json(settings: &Value) -> Self {
        Self {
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
