use super::{ChannelInfo, State};
use crate::{json::ValueExt, snowflake};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Settings {
    muted: Option<Mute>, // N56-N78
    muted_channels: HashMap<String, Mute>,
    pub(super) suppress_everyone: bool,
    pub(super) suppress_roles: bool,
}

/// A mute, ending at the instant of this snowflake or never.
#[derive(Clone, Copy)]
struct Mute(Option<u64>); // N71-N78: mute state.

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
        let end = settings["mute_config"]["end_time"]
            .as_str()
            .and_then(|end| snowflake::parse(end).ok()?.parse().ok());
        (settings["muted"] == true).then_some(Self(end))
    }

    fn active(self, now: u64) -> bool {
        self.0.is_none_or(|end| end > now)
    }
}

impl State {
    /// Whether the channel is muted, directly, through its category (or a
    /// thread's channel and that one's category), or through its guild.
    pub(super) fn is_muted(&self, id: &str, channel: &ChannelInfo, now: u64) -> bool {
        let Some(settings) = self // N56-N78: notification settings and mute precedence.
            .settings
            .get(channel.guild_id.as_deref().unwrap_or_default())
        else {
            return false;
        };
        if settings.muted.is_some_and(|m| m.active(now)) {
            return true;
        }
        let mut next = Some(id);
        while let Some(id) = next {
            if settings
                .muted_channels
                .get(id)
                .is_some_and(|m| m.active(now))
            {
                return true;
            }
            next = self.channels.get(id).and_then(|c| c.parent_id.as_deref());
        }
        false
    }
}
