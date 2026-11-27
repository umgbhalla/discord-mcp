//! Save the reducer's account state without retaining gateway packets, tokens,
//! message bodies or presence payloads. Frequent messages replace only the
//! affected channel, read marker and author. Structural events reset the base.
use super::{Op, State};
use anyhow::Result;
use serde_json::Value;

impl State {
    pub fn recovery_op(&self, event: &str, data: &Value, ops: &[Op]) -> Result<Option<Op>> {
        let mut entries = Vec::new();
        let full = match event {
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" | "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK" => {
                if let Some(id) = data["channel_id"].as_str() {
                    if let Some(channel) = self.channels.get(id) {
                        entries.push((
                            "channels".into(),
                            id.into(),
                            serde_json::to_string(channel)?,
                        ));
                    }
                    if let Some(read) = self.read_states.get(id) {
                        entries.push((
                            "read_states".into(),
                            id.into(),
                            serde_json::to_string(read)?,
                        ));
                    }
                }
                if let Some(id) = data["author"]["id"].as_str()
                    && let Some(user) = self.users.get(id)
                {
                    entries.push(("users".into(), id.into(), serde_json::to_string(user)?));
                }
                false
            }
            "CHANNEL_INFO"
            | "CHANNEL_STATUSES"
            | "CHANNEL_MEMBER_COUNT_UPDATE"
            | "VOICE_CHANNEL_STATUS_UPDATE"
            | "VOICE_CHANNEL_START_TIME_UPDATE"
            | "STAGE_INSTANCE_CREATE"
            | "STAGE_INSTANCE_UPDATE"
            | "STAGE_INSTANCE_DELETE"
            | "EMBEDDED_ACTIVITY_UPDATE_V2"
            | "VOICE_STATE_UPDATE"
            | "CALL_CREATE"
            | "CALL_UPDATE"
            | "CALL_DELETE" => {
                for op in ops {
                    if let Op::Scope(scope) = op {
                        let id = scope.channel_id.to_string();
                        if let Some(channel) = self.channels.get(&id) {
                            entries.push(("channels".into(), id, serde_json::to_string(channel)?));
                        }
                    }
                }
                false
            }
            "READY"
            | "READY_SUPPLEMENTAL"
            | "GUILD_MEMBERS_CHUNK"
            | "NOTIFICATION_SETTINGS_UPDATE"
            | "GUILD_FEATURE_ACK"
            | "USER_NON_CHANNEL_ACK"
            | "USER_UPDATE"
            | "DELETED_ENTITY_IDS"
            | "CHANNEL_UNREAD_UPDATE"
            | "PASSIVE_UPDATE_V1"
            | "PASSIVE_UPDATE_V2"
            | "RELATIONSHIP_ADD"
            | "RELATIONSHIP_REMOVE"
            | "RELATIONSHIP_UPDATE" => true,
            _ => {
                ops.iter().any(|op| {
                    matches!(
                        op,
                        Op::Feature(_)
                            | Op::Scope(_)
                            | Op::ScopeGone { .. }
                            | Op::ScopeUncertain { .. }
                            | Op::GuildGone { .. }
                            | Op::ReadState { .. }
                            | Op::Activity { .. }
                    )
                }) || matches!(
                    event,
                    "GUILD_CREATE"
                        | "GUILD_UPDATE"
                        | "GUILD_ROLE_CREATE"
                        | "GUILD_ROLE_UPDATE"
                        | "GUILD_ROLE_DELETE"
                        | "GUILD_MEMBER_UPDATE"
                        | "USER_GUILD_SETTINGS_UPDATE"
                        | "GUILD_MEMBER_REMOVE"
                        | "MESSAGE_ACK"
                )
            }
        };
        if full && let Value::Object(fields) = serde_json::to_value(self)? {
            for (field, value) in fields {
                if let Value::Object(map) = value {
                    entries.extend(
                        map.into_iter()
                            .map(|(id, value)| (field.clone(), id, value.to_string())),
                    );
                } else {
                    entries.push((field, String::new(), value.to_string()));
                }
            }
        }
        Ok((full || !entries.is_empty()).then_some(Op::Recovery { full, entries }))
    }

    pub(crate) fn restore(entries: Vec<(String, String, String)>) -> Result<Self> {
        let mut root = serde_json::to_value(Self::default())?;
        for (field, id, body) in entries {
            let value = serde_json::from_str(&body)?;
            if let Some(map) = root[&field].as_object_mut() {
                map.insert(id, value);
            } else {
                root[field] = value;
            }
        }
        Ok(serde_json::from_value(root)?)
    }
}
