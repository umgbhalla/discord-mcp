mod call;
pub(super) mod observations;
mod sessions;
pub(super) mod voice;

use super::{ChannelInfo, Grants, Op, ScopeRecord, State};
use crate::json::ValueExt;
use crate::{
    inbox::perms::{self, Overwrite},
    model::channel_kind,
};
use serde_json::Value;
use std::collections::HashSet;

const CATEGORY: u64 = 4; // N89: channel type 4.

pub(super) const fn is_thread(kind: u64) -> bool {
    matches!(kind, 10..=12) // N84-N87
}

impl State {
    pub(super) fn on_channel_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        for user in data["recipients"].items() {
            self.add_user(user);
        }
        self.add_channel(data, data["guild_id"].opt_string());
        let id = data["id"].string();
        let mut affected = vec![id.clone()];
        affected.extend(self.children_of(&id));
        let mut ops = self.scopes(affected.iter().map(String::as_str), now);
        ops.extend(self.read_states.get(&id).map(|read| read.op(&id)));
        ops
    }

    pub(super) fn on_channel_delete(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let id = data["id"].string();
        let mut gone = vec![id.clone()];
        gone.extend(
            self.children_of(&id)
                .into_iter()
                .filter(|c| self.channels.get(c).is_some_and(|c| is_thread(c.kind))),
        );
        for channel in &gone {
            self.pending_activity.remove(channel);
            self.channels.remove(channel);
            self.read_states.remove(channel);
        }
        let mut affected = Vec::new();
        for child in self.children_of(&id) {
            if let Some(c) = self.channels.get_mut(&child) {
                c.parent_id = None;
            }
            affected.extend(self.scope(&child, now).map(Op::Scope));
            affected.extend(self.scopes(self.children_of(&child).iter().map(String::as_str), now));
        }
        affected.extend(gone.iter().map(|id| Op::ScopeGone {
            channel_id: id.parse().unwrap_or(0),
        }));
        affected
    }

    /// The guild of a known server channel or thread.
    pub fn guild_of(&self, channel_id: &str) -> Option<String> {
        self.channels.get(channel_id)?.guild_id.clone() // N84-N87
    }

    /// The scope of a known channel, with current access.
    pub fn scope(&self, id: &str, now: u64) -> Option<ScopeRecord> {
        let channel = self.channels.get(id)?; // N122
        if channel.kind == CATEGORY {
            return None;
        }
        let (mentions_only, subscribed) = self.unread_policy(id, channel);
        let mut metadata = channel.metadata.clone();
        metadata["channel_type"] = channel.kind.into();
        if is_thread(channel.kind)
            && let Some(flags) = channel.metadata["flags"].as_u64()
        {
            metadata["pinned"] = (flags & (1 << 1) != 0).into();
        }
        if let Some(roster) = &channel.voice_members {
            metadata["voice_members"] = serde_json::json!(roster);
        }
        if channel.guild_id.is_none()
            && let [recipient] = channel.recipients.as_slice()
            && let Some(relationship) = self.relationship_details.get(recipient)
        {
            metadata["relationship"] = relationship.clone();
        }
        if let Some(settings) = self.settings.get(channel.guild_id.as_deref().unwrap_or("")) {
            settings.annotate(id, channel.parent_id.as_deref(), &mut metadata);
        }
        if let Some(guild) = channel.guild_id.as_ref().and_then(|id| self.guilds.get(id)) {
            if let Some(level) = guild.nsfw_level {
                metadata["guild_nsfw_level"] = level.into();
            }
            if let Some(nsfw) = guild.nsfw {
                metadata["guild_nsfw"] = nsfw.into();
            }
        }
        if let Some(guild) = channel.guild_id.as_deref() {
            let (everyone, roles) = self.suppression(id, guild);
            if everyone {
                metadata["suppress_everyone"] = true.into();
            }
            if roles {
                metadata["suppress_roles"] = true.into();
            }
        }
        let mut access = self.access(channel);
        let mut send_after_ms = None;
        if let Some(own) = channel
            .guild_id
            .as_deref()
            .and_then(|guild| self.guilds.get(guild))
            .map(|g| &g.own_member)
            && !own.is_null()
        {
            metadata["own_member"] = own.clone();
            if let Some(grants) = &mut access {
                if own["pending"] == true {
                    grants.send = false;
                }
                if let Some(end_us) = own["communication_disabled_until"]
                    .as_str()
                    .and_then(crate::inbox::timestamp::micros)
                    && grants.send
                    && end_us > i64::try_from(now >> 22).ok()? * 1000
                {
                    grants.send = false;
                    send_after_ms = Some(1_420_070_400_000 + end_us.saturating_add(999) / 1000);
                }
            }
        }
        Some(ScopeRecord {
            send_after_ms,
            metadata,
            channel_id: id.parse().ok()?,
            guild_id: channel.guild_id.as_deref().and_then(|g| g.parse().ok()),
            guild_name: channel
                .guild_id
                .as_ref()
                .and_then(|g| self.guild_names.get(g).cloned()),
            parent_id: channel.parent_id.as_deref().and_then(|p| p.parse().ok()),
            kind: if channel.guild_id.is_none() {
                if channel.is_spam() {
                    "spam_request"
                } else if channel.message_request {
                    "message_request"
                } else if channel.kind == 18 {
                    "ephemeral_dm"
                } else if channel.kind == 3 {
                    "group_dm"
                } else {
                    "dm"
                }
            } else {
                match channel.kind {
                    14 => "directory",
                    17 => "lobby",
                    18 => "ephemeral_dm",
                    kind => channel_kind(kind),
                }
            },
            name: channel.name.clone(),
            last_message_id: channel.last_message_id,
            access,
            pin: channel.pin,
            mute_until: self.mute_until(id, channel),
            muted: self.is_muted(id, channel, now),
            mentions_only,
            inbox_visible: subscribed
                && !channel.message_request
                && !channel.is_spam()
                && channel.kind != 14
                && !channel.hidden_from_list()
                && !channel
                    .parent_id
                    .as_deref()
                    .and_then(|id| self.channels.get(id))
                    .is_some_and(ChannelInfo::hidden_from_list)
                && (!is_thread(channel.kind) || (channel.joined && !channel.archived)),
        })
    }

    pub(super) fn scopes<'a>(&self, ids: impl Iterator<Item = &'a str>, now: u64) -> Vec<Op> {
        ids.filter_map(|id| self.scope(id, now)) // N80-N97
            .map(Op::Scope)
            .collect()
    }

    pub(super) fn guild_scopes(&self, guild_id: &str, now: u64) -> Vec<Op> {
        let ids = if guild_id.is_empty() {
            self.channels // N80-N97
                .iter()
                .filter(|(_, c)| c.guild_id.is_none())
                .map(|(id, _)| id.clone())
                .collect()
        } else {
            self.channels_of(guild_id)
        };
        self.scopes(ids.iter().map(String::as_str), now)
    }

    pub(super) fn channels_of(&self, guild_id: &str) -> Vec<String> {
        self.channels // N89
            .iter()
            .filter(|(_, c)| c.guild_id.as_deref() == Some(guild_id))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Threads of a channel, and channels of a category.
    fn children_of(&self, id: &str) -> Vec<String> {
        self.channels // N84-N87
            .iter()
            .filter(|(_, c)| c.parent_id.as_deref() == Some(id))
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn access(&self, channel: &ChannelInfo) -> Option<Grants> {
        let Some(guild_id) = channel.guild_id.as_deref() else {
            return matches!(channel.kind, 1 | 3 | 18).then_some(Grants::ALL); // N80-N97: VIEW_CHANNEL, history, thread membership and nsfw.
        };
        if self.unavailable.contains(guild_id) || self.missing_deletes.contains(guild_id) {
            return None;
        }
        let guild = self.guilds.get(guild_id).filter(|g| !g.roles.is_empty())?;
        let none = HashSet::new();
        let my_roles = self.my_roles.get(guild_id).unwrap_or(&none);
        let base = perms::base(
            guild_id,
            &guild.owner_id,
            &self.my_id,
            &guild.roles,
            my_roles,
        );
        let (target, thread) = if is_thread(channel.kind) {
            (
                channel
                    .parent_id
                    .as_deref()
                    .and_then(|p| self.channels.get(p))?,
                true,
            )
        } else {
            (channel, false)
        };
        if channel.obfuscated() || target.obfuscated() {
            return Some(Grants::default());
        }
        if !self.my_roles.contains_key(guild_id)
            && guild.owner_id != self.my_id
            && target
                .overwrites
                .iter()
                .any(|o| o.unknown_role_deny(guild_id))
        {
            return None;
        }
        let p = perms::in_channel(base, &target.overwrites, guild_id, &self.my_id, my_roles);
        let has = |bit| p & bit != 0;
        let age_restricted = channel.metadata["nsfw"] == true
            || target.metadata["nsfw"] == true
            || guild
                .nsfw_level
                .map_or(guild.nsfw == Some(true), |level| matches!(level, 1 | 3));
        if age_restricted && self.nsfw_allowed != Some(true) {
            return self.nsfw_allowed.map(|_| Grants::default());
        }
        let may_view = has(perms::VIEW_CHANNEL)
            && (channel.kind != 12 || channel.joined || has(perms::MANAGE_THREADS));
        let voice = matches!(target.kind, 2 | 13);
        Some(Grants {
            view: may_view && (!voice || has(perms::CONNECT)),
            history: may_view
                && has(perms::READ_MESSAGE_HISTORY)
                && (!voice || has(perms::CONNECT)),
            send: may_view
                && (!channel.locked || has(perms::MANAGE_THREADS))
                && has(if thread {
                    perms::SEND_MESSAGES_IN_THREADS
                } else {
                    perms::SEND_MESSAGES
                }),
        })
    }

    pub(super) fn add_channel(&mut self, channel: &Value, guild_id: Option<String>) {
        let Some(id) = channel["id"].opt_string() else {
            return; // N88-N90
        };
        let pending = self
            .pending_activity
            .remove(&id)
            .filter(|entry| Some(entry.guild.as_str()) == guild_id.as_deref());
        let previous = self.channels.get(&id);
        let guild_id = guild_id.or_else(|| previous.and_then(|c| c.guild_id.clone()));
        let recipients_changed =
            channel.get("recipients").is_some() || channel.get("recipient_ids").is_some();
        let name = match channel["name"].as_str().filter(|n| !n.is_empty()) {
            Some(name) if guild_id.is_some() => format!("#{name}"),
            Some(name) => name.to_owned(),
            None if channel.get("name").is_none()
                && previous.is_some_and(|c| c.explicit_name || !recipients_changed) =>
            {
                previous.map(|c| c.name.clone()).unwrap_or_default()
            }
            None if !recipients_changed && guild_id.is_none() => previous
                .map(|c| self.recipient_names(c.recipients.iter().map(String::as_str)))
                .unwrap_or_default(),
            None => self.dm_name(channel),
        };
        // Updates may leave out the last message ID.
        let last_message_id = previous
            .map_or(0, |c| c.last_message_id)
            .max(channel["last_message_id"].snowflake())
            .max(pending.as_ref().map_or(0, |p| p.head));
        if let Some(pending) = &pending
            && let Some(read) = self.read_states.get_mut(&id)
            && pending.head > 0
            && read.last_acked_id.is_none_or(|ack| pending.head > ack)
        {
            read.mention_count = None;
        }
        let overwrites = if channel["permission_overwrites"].is_array() {
            Overwrite::parse_all(channel)
        } else {
            previous.map(|c| c.overwrites.clone()).unwrap_or_default()
        };
        let mut metadata = previous.map(|c| c.metadata.clone()).unwrap_or_default();
        for field in [
            "nsfw",
            "flags",
            "is_message_request_timestamp",
            "safety_warnings",
            "origin_channel_id",
            "topic",
            "position",
            "rate_limit_per_user",
            "owner_id",
            "icon",
            "last_pin_timestamp",
            "available_tags",
            "bitrate",
            "user_limit",
            "rtc_region",
            "video_quality_mode",
            "status",
            "member_count",
            "message_count",
            "total_message_sent",
            "applied_tags",
            "is_message_request",
            "is_spam",
        ] {
            if let Some(v) = channel.get(field) {
                metadata[field] = v.clone();
            }
        }
        if let Some(fields) = channel.as_object() {
            for (key, value) in fields.iter().filter(|(key, _)| key.starts_with("default_")) {
                metadata[key] = value.clone();
            }
        }
        let info = ChannelInfo {
            voice_members: previous.and_then(|c| c.voice_members.clone()),
            observations: previous.map(|c| c.observations.clone()).unwrap_or_default(),
            metadata,
            name,
            guild_id,
            parent_id: channel.get("parent_id").map_or_else(
                || previous.and_then(|c| c.parent_id.clone()),
                ValueExt::opt_string,
            ),
            last_message_id,
            last_create: previous.map_or(last_message_id, |c| c.last_create),
            explicit_name: channel.get("name").map_or_else(
                || previous.is_some_and(|c| c.explicit_name),
                |v| v.as_str().is_some_and(|s| !s.is_empty()),
            ),
            recipients: if channel["recipients"].is_array() || channel["recipient_ids"].is_array() {
                channel["recipient_ids"]
                    .items()
                    .filter_map(Value::as_str)
                    .chain(
                        channel["recipients"]
                            .items()
                            .filter_map(|u| u["id"].as_str()),
                    )
                    .map(str::to_owned)
                    .collect()
            } else {
                previous.map(|c| c.recipients.clone()).unwrap_or_default()
            },
            kind: channel["type"]
                .as_u64()
                .unwrap_or_else(|| previous.map_or(0, |c| c.kind)),
            pin: channel.get("last_pin_timestamp").map_or_else(
                || {
                    previous
                        .and_then(|c| c.pin)
                        .or_else(|| pending.as_ref().and_then(|p| p.pin))
                },
                |v| v.as_str().and_then(crate::inbox::timestamp::micros),
            ),
            joined: channel
                .get("member")
                .map_or_else(|| previous.is_some_and(|c| c.joined), Value::is_object),
            member: channel
                .get("member")
                .cloned()
                .or_else(|| previous.map(|c| c.member.clone()))
                .unwrap_or_default(),
            archived: channel["thread_metadata"]["archived"]
                .as_bool()
                .unwrap_or_else(|| previous.is_some_and(|c| c.archived)),
            locked: channel["thread_metadata"]["locked"]
                .as_bool()
                .unwrap_or_else(|| previous.is_some_and(|c| c.locked)),
            message_request: channel["is_message_request"]
                .as_bool()
                .unwrap_or_else(|| previous.is_some_and(|c| c.message_request)),
            spam: channel["is_spam"]
                .as_bool()
                .unwrap_or_else(|| previous.is_some_and(|c| c.spam)),
            overwrites,
        };
        self.channels.insert(id, info);
    }

    pub(super) fn recipient_change(&mut self, event: &str, data: &Value, now: u64) -> Vec<Op> {
        let id = data["channel_id"].string();
        let user = &data["user"];
        let Some(recipient) = user["id"].as_str() else {
            return Vec::new();
        };
        if event == "CHANNEL_RECIPIENT_REMOVE" && recipient == self.my_id {
            return self.on_channel_delete(&serde_json::json!({"id":id}), now);
        }
        self.add_user(user);
        let Some(c) = self.channels.get_mut(&id).filter(|c| c.kind == 3) else {
            return Vec::new();
        };
        if event == "CHANNEL_RECIPIENT_ADD" {
            if !c.recipients.iter().any(|u| u == recipient) {
                c.recipients.push(recipient.to_owned());
            }
        } else {
            c.recipients.retain(|u| u != recipient);
        }
        if !c.explicit_name {
            c.name = c
                .recipients
                .iter()
                .map(|u| {
                    self.users
                        .get(u)
                        .map_or_else(|| u.clone(), |user| format!("@{}", user.username))
                })
                .collect::<Vec<_>>()
                .join(", ");
        }
        self.scope(&id, now).map(Op::Scope).into_iter().collect()
    }

    /// Names a DM after its recipients (`recipient_ids` in READY).
    fn dm_name(&self, channel: &Value) -> String {
        let ids = channel["recipient_ids"]
            .items()
            .filter_map(Value::as_str)
            .chain(
                channel["recipients"]
                    .items()
                    .filter_map(|u| u["id"].as_str()),
            );
        self.recipient_names(ids)
    }

    fn recipient_names<'a>(&self, ids: impl Iterator<Item = &'a str>) -> String {
        ids.map(|id| {
            self.users
                .get(id)
                .map_or_else(|| id.to_owned(), |user| format!("@{}", user.username))
        })
        .collect::<Vec<_>>()
        .join(", ")
    }
}
