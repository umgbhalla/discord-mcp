use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn on_thread_create(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let mut ops = self.on_channel_update(data, now);
        if data["newly_created"] != true {
            return ops;
        }
        let Some(parent) = data["parent_id"].as_str() else {
            return ops;
        };
        let Some(channel) = self
            .channels
            .get_mut(parent)
            .filter(|c| matches!(c.kind, 15 | 16))
        else {
            return ops;
        };
        let thread = data["id"].snowflake();
        channel.last_message_id = channel.last_message_id.max(thread);
        ops.extend(self.scope(parent, now).map(Op::Scope));
        if data["owner_id"].as_str() == Some(&self.my_id) {
            let read = self.read_states.entry(parent.to_owned()).or_default();
            if read.last_acked_id.is_none_or(|id| thread >= id) {
                read.last_acked_id = Some(thread);
                read.mention_count = Some(0);
                ops.push(read.op(parent));
            }
        }
        ops
    }

    pub(super) fn on_thread_list_sync(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let guild = data["guild_id"].string();
        let threads: std::collections::HashSet<_> = data["threads"]
            .items()
            .filter_map(|t| t["id"].as_str())
            .collect();
        let members: std::collections::HashMap<_, _> = data["members"]
            .items()
            .filter_map(|m| Some((m["id"].as_str()?, m)))
            .collect();
        let missing: Vec<_> = self
            .channels
            .iter()
            .filter(|(id, c)| {
                c.guild_id.as_deref() == Some(&guild)
                    && super::channel::is_thread(c.kind)
                    && !threads.contains(id.as_str())
                    && (!data["channel_ids"].is_array()
                        || data["channel_ids"]
                            .items()
                            .any(|p| p.as_str() == c.parent_id.as_deref()))
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut ops = Vec::new();
        for id in missing {
            self.channels.remove(&id);
            self.read_states.remove(&id);
            ops.push(Op::ScopeGone {
                channel_id: id.parse().unwrap_or(0),
            });
        }
        for thread in data["threads"].items() {
            let id = thread["id"].string();
            self.add_channel(thread, Some(guild.clone()));
            if let Some(c) = self.channels.get_mut(&id) {
                let member = members
                    .get(id.as_str())
                    .copied()
                    .or_else(|| thread.get("member"));
                c.joined = member.is_some_and(Value::is_object);
                c.member = member.cloned().unwrap_or_default();
            }
            ops.extend(self.scope(&id, now).map(Op::Scope));
        }
        ops
    }

    pub(super) fn on_thread_members(&mut self, event: &str, data: &Value, now: u64) -> Vec<Op> {
        let id = data["id"].string();
        let Some(c) = self.channels.get_mut(&id) else {
            return Vec::new();
        };
        let member = if event == "THREAD_MEMBER_UPDATE"
            && data["user_id"].as_str().is_none_or(|u| u == self.my_id)
        {
            Some(data)
        } else {
            data["added_members"]
                .items()
                .find(|m| m["user_id"].as_str() == Some(&self.my_id))
        };
        let count = data["member_count"].as_u64();
        if let Some(count) = count {
            c.metadata["member_count"] = count.into();
        }
        if let Some(member) = member {
            c.joined = true;
            if let (Some(previous), Some(patch)) = (c.member.as_object_mut(), member.as_object()) {
                previous.extend(patch.clone());
            } else {
                c.member = member.clone();
            }
        } else if data["removed_member_ids"]
            .items()
            .any(|u| u.as_str() == Some(&self.my_id))
        {
            c.joined = false;
            c.member = Value::Null;
        } else if count.is_none() {
            return Vec::new();
        }
        self.scope(&id, now).map(Op::Scope).into_iter().collect()
    }
}
