use super::{Op, ReadState, State};
use crate::json::ValueExt;
use serde_json::Value;

/// Message type of a user leaving a group DM.
const RECIPIENT_REMOVE: u64 = 2; // M78, N42: RECIPIENT_REMOVE message type.

impl State {
    pub(super) fn on_passive_update(&mut self, data: &Value) -> Vec<Op> {
        let mut ops = Vec::new();
        for update in data["updated_channels"].items() {
            let id = update["id"].as_str().unwrap_or_default();
            if let Some(channel) = self.channels.get_mut(id) {
                let last = update["last_message_id"].snowflake();
                channel.last_message_id = channel.last_message_id.max(last);
                ops.push(Op::Activity {
                    channel_id: id.parse().unwrap_or(0),
                    message_id: last,
                });
            }
        }
        ops
    }

    pub(super) fn on_message_update(data: &Value) -> Vec<Op> {
        vec![Op::MessagePatch {
            channel_id: data["channel_id"].snowflake(),
            message_id: data["id"].snowflake(),
            fields: data.clone(),
        }]
    }

    pub(super) fn on_message_delete(data: &Value) -> Vec<Op> {
        vec![Op::MessageDelete {
            channel_id: data["channel_id"].snowflake(),
            message_ids: vec![data["id"].snowflake()],
        }]
    }

    pub(super) fn on_message_delete_bulk(data: &Value) -> Vec<Op> {
        vec![Op::MessageDelete {
            channel_id: data["channel_id"].snowflake(),
            message_ids: data["ids"].items().map(ValueExt::snowflake).collect(),
        }]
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

    /// Whether a message from someone else counts as a mention, as the
    /// official clients count them.
    /// <https://docs.discord.food/topics/read-state#channel-read-state-automations>
    fn counts_as_mention(&self, message: &Value, channel_id: &str, now: u64) -> bool {
        if message["author"]["id"] // N40-N55: mention counting automations.
            .as_str()
            .is_some_and(|author| self.blocked.contains(author) || self.ignored.contains(author))
        {
            return false;
        }
        let mentions_me = message["mentions"]
            .items()
            .any(|u| u["id"].as_str() == Some(&self.my_id));
        let Some(channel) = self.channels.get(channel_id) else {
            return false;
        };
        if channel.spam || channel.message_request {
            return false;
        }
        let Some(guild_id) = channel.guild_id.as_deref() else {
            // Every DM message counts, unless the DM is muted.
            let muted = self
                .channels
                .get(channel_id)
                .is_some_and(|c| self.is_muted(channel_id, c, now));
            return message["type"] != RECIPIENT_REMOVE && (mentions_me || !muted);
        };
        let settings = self.settings.get(guild_id);
        let everyone =
            message["mention_everyone"] == true && !settings.is_some_and(|s| s.suppress_everyone);
        let my_roles = self.my_roles.get(guild_id);
        let role = !settings.is_some_and(|s| s.suppress_roles)
            && message["mention_roles"].items().any(|r| {
                my_roles.is_some_and(|mine| mine.contains(r.as_str().unwrap_or_default()))
            });
        mentions_me || everyone || role
    }

    pub(super) fn on_message(&mut self, message: &Value, now: u64) -> Vec<Op> {
        let channel_id = message["channel_id"].string(); // N40-N55
        let message_id = message["id"].snowflake();
        self.add_user(&message["author"]);
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            // A message does not establish channel type, membership, or access.
            return Vec::new();
        };
        let advances = message_id > channel.last_message_id;
        channel.last_message_id = channel.last_message_id.max(message_id);

        let from_me = message["author"]["id"].as_str() == Some(&self.my_id);
        let mention = advances && !from_me && self.counts_as_mention(message, &channel_id, now);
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
            };
        } else if mention {
            read.mention_count = read.mention_count.map(|count| count.saturating_add(1));
        }

        let numeric_channel = channel_id.parse().unwrap_or(0);
        let mut ops = Vec::with_capacity(3);

        ops.push(Op::Message {
            channel_id: numeric_channel,
            message_id,
            body: message.clone(),
            mentions_me: mention,
            own_nonce: message["nonce"].opt_string().filter(|_| from_me),
        });
        if own_ack || mention {
            self.read_states.insert(channel_id, read);
            ops.push(Op::ReadState {
                channel_id: numeric_channel,
                last_acked_id: read.last_acked_id,
                mention_count: read.mention_count,
            });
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
            self.channels.get(id)?.name.clone()
        };
        let tag_len = text.len() - rest.len() + id.len() + 1;
        Some((name, tag_len))
    }
}
