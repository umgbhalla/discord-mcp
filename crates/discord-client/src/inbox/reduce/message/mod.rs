mod changes;

use super::{Op, ReadState, State};
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn on_saved_message(data: &Value) -> Vec<Op> {
        let save = &data["save_data"];
        let channel_id = save["channel_id"].snowflake();
        let message_id = save["message_id"].snowflake();
        let message = data["message"].as_object().map(|_| &data["message"]);
        if channel_id == 0
            || message_id == 0
            || message.is_some_and(|m| {
                m["id"].snowflake() != message_id || m["channel_id"].snowflake() != channel_id
            })
        {
            return Vec::new();
        }
        vec![Op::SavedMessage {
            channel_id,
            message_id,
            save_data: save.clone(),
            message: message.cloned(),
        }]
    }

    pub(super) fn on_vote(&self, event: &str, data: &Value) -> Vec<Op> {
        let Some(answer) = data["answer_id"].as_u64() else {
            return Vec::new();
        };
        vec![Op::PollVote {
            channel_id: data["channel_id"].snowflake(),
            message_id: data["message_id"].snowflake(),
            answer,
            add: event == "MESSAGE_POLL_VOTE_ADD",
            mine: data["user_id"].as_str() == Some(&self.my_id),
        }]
    }

    pub(super) fn on_head(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let Some(id) = data["channel_id"].as_str().or_else(|| data["id"].as_str()) else {
            return Vec::new();
        };
        let Some(channel) = self.channels.get_mut(id) else {
            return Vec::new();
        };
        let reported = data["last_message_id"].snowflake();
        let unseen = reported > channel.last_message_id;
        channel.last_message_id = channel.last_message_id.max(reported);
        if let Some(value) = data.get("last_pin_timestamp") {
            channel.pin = value.as_str().and_then(crate::inbox::timestamp::micros);
        }
        let mut ops: Vec<_> = self.scope(id, now).map(Op::Scope).into_iter().collect();
        if unseen
            && let Some(read) = self.read_states.get_mut(id)
            && read.last_acked_id.is_none_or(|ack| reported > ack)
            && read.mention_count.take().is_some()
        {
            // The head alone does not tell whether any new message pinged us.
            ops.push(read.op(id));
        }
        ops
    }

    /// Replaces `<@&role>` and `<#channel>` mentions with names it knows.
    pub fn resolve_mentions(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len()); // M279-M308: user, role and channel tokens resolved from gateway state.
        let mut rest = text;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            rest = &rest[start..];
            if let Some((name, tag_len)) = self.mention_name(rest) {
                out.push_str(&name);
                rest = &rest[tag_len..];
            } else {
                out.push('<');
                rest = &rest[1..];
            }
        }
        out.push_str(rest);
        out
    }

    pub(super) fn on_message(&mut self, message: &Value, now: u64) -> Vec<Op> {
        let channel_id = message["channel_id"].string(); // N40-N55
        let message_id = message["id"].snowflake();
        self.add_user(&message["author"]);
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            // A message does not establish channel type, membership, or access.
            return Vec::new();
        };
        let previous = channel.last_message_id;
        let advances = message_id > channel.last_create;
        channel.last_create = channel.last_create.max(message_id);
        channel.last_message_id = channel.last_message_id.max(message_id);

        if self.channel_denied(&channel_id) {
            return Vec::new();
        }
        let from_me = message["author"]["id"].as_str() == Some(&self.my_id);
        let observation = self.observe(&channel_id, message, previous, now);
        let ping = advances && observation.ping();
        let mention = advances && observation.counted();
        let low = mention && !ping;
        let unknown =
            advances && observation.importance == super::channel::observations::Importance::Unknown;
        if advances && let Some(channel) = self.channels.get_mut(&channel_id) {
            channel.observations.insert(message_id, observation);
        }
        let own_ack = from_me && message["type"] != 46 && advances;
        let mut read = self
            .read_states
            .get(&channel_id)
            .copied()
            .unwrap_or_default();
        if own_ack {
            // Sending a message acknowledges the channel.
            read = ReadState {
                last_acked_id: Some(message_id),
                mention_count: Some(0),
                ..read
            };
        } else if unknown && read.last_acked_id.is_none_or(|ack| message_id > ack) {
            read.mention_count = None;
        } else if mention && read.last_acked_id.is_none_or(|ack| message_id > ack) {
            if low && read.mention_count == Some(0) {
                read.flags = Some(read.flags.unwrap_or(0) | 4);
            }
            if ping {
                read.flags = read.flags.map(|f| f & !4);
            }
            read.mention_count = read.mention_count.map(|count| count.saturating_add(1));
        }

        let numeric_channel = channel_id.parse().unwrap_or(0);
        let mut ops = Vec::with_capacity(3);

        ops.push(Op::Message {
            channel_id: numeric_channel,
            message_id,
            body: message.clone(),
            mentions_me: ping,
            own_nonce: message["nonce"].opt_string().filter(|_| from_me),
        });
        if own_ack || mention || unknown {
            self.read_states.insert(channel_id.clone(), read);
            ops.push(read.op(&channel_id));
        }
        ops
    }

    /// If `text` starts with a `<@&role>` or `<#channel>` tag naming
    /// something known, its readable name and the tag's length.
    fn mention_name(&self, text: &str) -> Option<(String, usize)> {
        let (rest, is_role) = text
            .strip_prefix("<@&")
            .map(|rest| (rest, true))
            .or_else(|| text.strip_prefix("<#").map(|rest| (rest, false)))?;
        let (id, _) = rest.split_once('>')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let name = if is_role {
            format!("@{}", self.role_names.get(id)?)
        } else {
            let channel = self.channels.get(id)?;
            self.access(channel).filter(|grants| grants.view)?;
            channel.name.clone()
        };
        let tag_len = text.len() - rest.len() + id.len() + 1;
        Some((name, tag_len))
    }
}
