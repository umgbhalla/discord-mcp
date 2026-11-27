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
            "MESSAGE_CREATE" => {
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
            "READY"
            | "READY_SUPPLEMENTAL"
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
        if full {
            if let Value::Object(fields) = serde_json::to_value(self)? {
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
        }
        Ok((full || !entries.is_empty()).then_some(Op::Recovery { full, entries }))
    }

    pub(crate) fn restore(entries: Vec<crate::inbox::sql::Row>) -> Result<Self> {
        let mut root = serde_json::to_value(Self::default())?;
        for row in entries {
            let field = row[0]
                .text()
                .ok_or_else(|| anyhow::anyhow!("missing reducer field"))?;
            let id = row[1]
                .text()
                .ok_or_else(|| anyhow::anyhow!("missing reducer key"))?;
            let value = serde_json::from_str(row[2].text().unwrap_or(""))?;
            if let Some(map) = root[field].as_object_mut() {
                map.insert(id.to_owned(), value);
            } else {
                root[field] = value;
            }
        }
        Ok(serde_json::from_value(root)?)
    }
}
