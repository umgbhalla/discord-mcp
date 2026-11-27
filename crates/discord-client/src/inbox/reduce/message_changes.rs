//! A bounded record of the inputs to the unread counter. No content or
//! recipient lists are retained. Outside the observed window an edit or a
//! deletion can invalidate the count until Discord supplies it again.
use super::{Op, State};
use crate::json::ValueExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
enum Importance {
    #[default]
    None,
    Low,
    Mention,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent Discord mention indicators and a deletion marker"
)]
pub(super) struct Observation {
    author: String,
    message_type: u64,
    direct: bool,
    role: bool,
    everyone: bool,
    importance: Importance,
    previous: Option<u64>,
    edited: Option<i64>,
    deleted: bool,
}

impl Observation {
    pub(super) fn ping(&self) -> bool {
        self.importance == Importance::Mention
    }

    pub(super) fn counted(&self) -> bool {
        self.importance != Importance::None
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Observations(BTreeMap<u64, Observation>);

impl Observations {
    pub(super) fn insert(&mut self, id: u64, observed: Observation) {
        self.0.insert(id, observed);
        // Older messages still have their ordinary durable cache and tombstones.
        if self.0.len() > 64 {
            self.0.pop_first();
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

impl State {
    pub(super) fn observe(&self, channel: &str, data: &Value, head: u64, now: u64) -> Observation {
        let mut seen = Observation {
            author: data["author"]["id"].string(),
            message_type: data["type"].as_u64().unwrap_or(0),
            previous: (data["id"].snowflake() > head).then_some(head),
            ..Observation::default()
        };
        self.update_observation(channel, data, &mut seen, now);
        seen
    }

    fn update_observation(&self, id: &str, data: &Value, seen: &mut Observation, now: u64) {
        let c = &self.channels[id];
        let guild = c.guild_id.as_deref();
        if let Some(mentions) = data.get("mentions") {
            seen.direct = mentions
                .items()
                .any(|u| u["id"].as_str() == Some(&self.my_id));
        }
        if let Some(roles) = data.get("mention_roles") {
            seen.role = guild
                .and_then(|g| self.my_roles.get(g))
                .is_some_and(|mine| {
                    roles
                        .items()
                        .filter_map(Value::as_str)
                        .any(|role| mine.contains(role))
                });
        }
        if let Some(all) = data["mention_everyone"].as_bool() {
            seen.everyone = all;
        }
        if let Some(edit) = edit_time(data) {
            seen.edited = Some(edit);
        }
        let muted = self.is_muted(id, c, now);
        let ping = if let Some(guild) = guild {
            let (everyone, roles) = self.suppression(id, guild);
            seen.direct || (seen.role && !roles) || (seen.everyone && !everyone)
        } else {
            seen.message_type != 2 && (seen.direct || !muted)
        };
        seen.importance = if seen.author == self.my_id
            || self.blocked.contains(&seen.author)
            || self.ignored.contains(&seen.author)
            || c.spam
            || c.message_request
        {
            Importance::None
        } else if ping {
            Importance::Mention
        } else if self.notification_flags & (1 << 5) != 0
            && !matches!(c.kind, 2 | 13)
            && !muted
            && self.notification_level(id, c) == Some(0)
        {
            Importance::Low
        } else {
            Importance::None
        };
    }

    pub(super) fn on_message_update(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let channel = data["channel_id"].string();
        let id = data["id"].snowflake();
        let channel_id = data["channel_id"].snowflake();
        let mut ops = vec![Op::MessagePatch {
            channel_id,
            message_id: id,
            fields: data.clone(),
        }];
        if !["mentions", "mention_roles", "mention_everyone"]
            .iter()
            .any(|k| data.get(*k).is_some())
        {
            // An edit that changes only content still fences older mention edits.
            if let Some(seen) = self
                .channels
                .get_mut(&channel)
                .and_then(|c| c.observations.0.get_mut(&id))
            {
                seen.edited = seen.edited.max(edit_time(data));
            }
            return ops;
        }
        let Some(mut seen) = self
            .channels
            .get(&channel)
            .and_then(|c| c.observations.0.get(&id))
            .cloned()
        else {
            if let Some(read) = self.read_states.get_mut(&channel)
                && read.last_acked_id.is_none_or(|ack| id > ack)
                && read.mention_count.take().is_some()
            {
                ops.push(read.op(&channel));
            }
            return ops;
        };
        if seen.deleted || edit_time(data).is_some_and(|time| Some(time) < seen.edited) {
            return ops;
        }
        let old = seen.importance;
        self.update_observation(&channel, data, &mut seen, now);
        if old != seen.importance {
            ops.push(Op::MentionChanged {
                channel_id,
                message_id: id,
                present: seen.ping(),
            });
            if let Some(read) = self.read_states.get_mut(&channel)
                && read.last_acked_id.is_none_or(|ack| id > ack)
            {
                read.mention_count = read.mention_count.map(|n| match (old, seen.counted()) {
                    (Importance::None, true) => n.saturating_add(1),
                    (_, false) => n.saturating_sub(1),
                    _ => n,
                });
                if seen.ping() {
                    read.flags = read.flags.map(|flags| flags & !4);
                }
                ops.push(read.op(&channel));
            }
        }
        if let Some(c) = self.channels.get_mut(&channel) {
            c.observations.insert(id, seen);
        }
        ops
    }

    pub(super) fn on_message_delete(&mut self, data: &Value) -> Vec<Op> {
        let key = data["channel_id"].string();
        let channel_id = data["channel_id"].snowflake();
        let ids: Vec<_> = data["ids"].as_array().map_or_else(
            || vec![data["id"].snowflake()],
            |ids| ids.iter().map(ValueExt::snowflake).collect(),
        );
        let mut ops = vec![Op::MessageDelete {
            channel_id,
            message_ids: ids.clone(),
        }];
        let Some(c) = self.channels.get_mut(&key) else {
            return ops;
        };
        if data["guild_id"]
            .as_str()
            .is_some_and(|guild| Some(guild) != c.guild_id.as_deref())
        {
            return Vec::new();
        }
        let head = c.last_message_id;
        let read = self.read_states.get_mut(&key);
        let mut counter = read.as_ref().and_then(|r| r.mention_count);
        let ack = read.as_ref().and_then(|r| r.last_acked_id);
        // Process newest first so a bulk removal can walk a known predecessor chain.
        let mut sorted = ids;
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        sorted.dedup();
        for id in sorted {
            let old = c.observations.0.get(&id);
            if old.is_some_and(|s| s.deleted) {
                continue;
            }
            let predecessor = old.and_then(|s| s.previous);
            if ack.is_none_or(|ack| id > ack) {
                counter = match (old, counter) {
                    (Some(seen), Some(count)) => {
                        Some(count.saturating_sub(u64::from(seen.counted())))
                    }
                    (None, Some(0)) => Some(0),
                    _ => None,
                };
            }
            if c.last_message_id == id {
                c.last_message_id = predecessor.unwrap_or(0);
            }
            for seen in c.observations.0.values_mut() {
                if seen.previous == Some(id) {
                    seen.previous = predecessor;
                }
            }
            c.observations.insert(
                id,
                Observation {
                    previous: predecessor,
                    deleted: true,
                    ..Observation::default()
                },
            );
        }
        if head != c.last_message_id {
            ops.push(Op::DeletedHead {
                channel_id,
                previous: head,
                remaining: c.last_message_id,
            });
        }
        if let Some(read) = read
            && read.mention_count != counter
        {
            read.mention_count = counter;
            ops.push(read.op(&key));
        }
        ops
    }
}

fn edit_time(data: &Value) -> Option<i64> {
    data["edited_timestamp"]
        .as_str()
        .and_then(crate::inbox::timestamp::micros)
}
