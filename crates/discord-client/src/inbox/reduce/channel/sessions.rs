//! Public stage and embedded activity state for a verified channel. Participant
//! session IDs and connection credentials are not part of the inbox projection.
use super::super::{Op, State};
use serde_json::{Value, json};
use std::collections::BTreeSet;

impl State {
    pub(in crate::inbox::reduce) fn stage_changed(
        &mut self,
        event: &str,
        data: &Value,
        now: u64,
    ) -> Vec<Op> {
        let Some(channel) = self.set_stage_instance(event, data) else {
            return Vec::new();
        };
        self.scope(&channel, now)
            .map(Op::Scope)
            .into_iter()
            .collect()
    }

    fn set_stage_instance(&mut self, event: &str, data: &Value) -> Option<String> {
        let id = data["id"].as_str()?;
        let channel = data["channel_id"].as_str()?;
        let c = self
            .channels
            .get_mut(channel)
            .filter(|c| c.kind == 13 && c.guild_id.as_deref() == data["guild_id"].as_str())?;
        if event == "STAGE_INSTANCE_DELETE" {
            if c.metadata["stage_instance"]["id"].as_str() != Some(id) {
                return None;
            }
            c.metadata.as_object_mut()?.remove("stage_instance");
        } else {
            let stage = &mut c.metadata["stage_instance"];
            if stage["id"].as_str() != Some(id) {
                *stage = json!({"id":id});
            }
            for field in [
                "topic",
                "privacy_level",
                "discoverable_disabled",
                "guild_scheduled_event_id",
            ] {
                if let Some(value) = data.get(field) {
                    stage[field] = value.clone();
                }
            }
        }
        Some(channel.to_owned())
    }

    pub(in crate::inbox::reduce) fn activity_changed(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let Some(channel) = self.set_activity_instance(data) else {
            return Vec::new();
        };
        self.scope(&channel, now)
            .map(Op::Scope)
            .into_iter()
            .collect()
    }

    fn set_activity_instance(&mut self, data: &Value) -> Option<String> {
        let id = data["instance_id"].as_str()?;
        let location = &data["location"];
        let channel = location["channel_id"].as_str()?;
        let c = self
            .channels
            .get_mut(channel)
            .filter(|c| c.guild_id.as_deref() == location["guild_id"].as_str())?;
        let mut activity = json!({"instance_id":id,"application_id":data["application_id"],"launch_id":data["launch_id"]});
        if let Some(users) = data["participants"].as_array() {
            activity["participant_ids"] = json!(
                users
                    .iter()
                    .filter_map(|u| u["user_id"].as_str())
                    .collect::<BTreeSet<_>>()
            );
        }
        c.metadata["activity_instances"][id] = activity;
        Some(channel.to_owned())
    }

    pub(in crate::inbox::reduce) fn guild_sessions(&mut self, guild: &Value) -> BTreeSet<String> {
        let mut changed = BTreeSet::new();
        let Some(id) = guild["id"].as_str() else {
            return changed;
        };
        if let Some(stages) = guild["stage_instances"].as_array() {
            for (channel, c) in &mut self.channels {
                if c.guild_id.as_deref() == Some(id)
                    && c.kind == 13
                    && c.metadata
                        .as_object_mut()
                        .and_then(|v| v.remove("stage_instance"))
                        .is_some()
                {
                    changed.insert(channel.clone());
                }
            }
            for stage in stages.iter().filter(|s| s["guild_id"].as_str() == Some(id)) {
                changed.extend(self.set_stage_instance("STAGE_INSTANCE_CREATE", stage));
            }
        }
        if let Some(instances) = guild["activity_instances"].as_array() {
            for (channel, c) in &mut self.channels {
                if c.guild_id.as_deref() == Some(id)
                    && c.metadata
                        .as_object_mut()
                        .and_then(|v| v.remove("activity_instances"))
                        .is_some()
                {
                    changed.insert(channel.clone());
                }
            }
            for activity in instances
                .iter()
                .filter(|s| s["location"]["guild_id"].as_str() == Some(id))
            {
                changed.extend(self.set_activity_instance(activity));
            }
        }
        changed
    }

    pub(in crate::inbox::reduce) fn discard_unverified_sessions(&mut self, ops: &[Op]) {
        for op in ops {
            if let Op::Scope(s) = op
                && !s.access.is_some_and(|a| a.view && a.history)
                && let Some(c) = self.channels.get_mut(&s.channel_id.to_string())
                && let Some(metadata) = c.metadata.as_object_mut()
            {
                metadata.remove("stage_instance");
                metadata.remove("activity_instances");
            }
        }
    }
}
