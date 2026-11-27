//! Private call announcements are inbound channel state. Only the call
//! identifiers and ringing users belong in the inbox, never a voice session token.
use super::super::{Op, State};
use crate::json::ValueExt;
use serde_json::{Value, json};

impl State {
    pub(in crate::inbox::reduce) fn on_call(
        &mut self,
        event: &str,
        data: &Value,
        now: u64,
    ) -> Vec<Op> {
        let Some(id) = data["channel_id"].as_str() else {
            return Vec::new();
        };
        let Some(channel) = self
            .channels
            .get_mut(id)
            .filter(|c| c.guild_id.is_none() && matches!(c.kind, 1 | 3))
        else {
            return Vec::new();
        };
        if event == "CALL_DELETE" {
            if data["unavailable"] == true {
                channel.metadata["call"] = json!({"unavailable":true});
            } else if let Some(metadata) = channel.metadata.as_object_mut() {
                metadata.remove("call");
            }
        } else {
            let Some(message_id) = data["message_id"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
            else {
                return Vec::new();
            };
            channel.last_message_id = channel.last_message_id.max(message_id);
            let mut call = if event == "CALL_UPDATE"
                && channel.metadata["call"]["message_id"] == data["message_id"]
            {
                channel.metadata["call"].clone()
            } else {
                json!({"message_id":data["message_id"]})
            };
            for key in ["region", "ringing"] {
                if let Some(value) = data.get(key) {
                    call[key] = value.clone();
                }
            }
            if data["voice_states"].is_array() {
                call["participant_ids"] = data["voice_states"]
                    .items()
                    .filter_map(|state| state["user_id"].as_str())
                    .collect::<Vec<_>>()
                    .into();
            }
            channel.metadata["call"] = call;
        }
        self.scope(id, now).map(Op::Scope).into_iter().collect()
    }
}
