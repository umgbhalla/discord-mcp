//! Read-only projections of guild and account feature read states.
use super::{Op, State};
use crate::inbox::model::FeatureReadState;
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn load_feature(&mut self, entry: &Value, kind: u8) {
        let Some(resource) = entry["id"].as_str() else {
            return;
        };
        let feature = self.feature(resource, kind);
        entry["last_acked_id"]
            .as_str()
            .map(str::to_owned)
            .clone_into(&mut feature.last_acked_id);
        feature.badge_count = entry["badge_count"].as_u64();
    }

    fn feature(&mut self, resource: &str, kind: u8) -> &mut FeatureReadState {
        self.features
            .entry(resource.to_owned())
            .or_default()
            .entry(kind)
            .or_insert_with(|| FeatureReadState {
                resource_id: resource.into(),
                read_state_type: kind,
                last_acked_id: None,
                badge_count: None,
                latest_id: None,
                unread: None,
            })
    }

    pub(super) fn feature_ops(&self, resource: &str) -> Vec<Op> {
        let allowed = resource == self.my_id
            || (self.guilds.contains_key(resource)
                && !self.unavailable.contains(resource)
                && !self.missing_deletes.contains(resource));
        if !allowed {
            return Vec::new();
        }
        self.features
            .get(resource)
            .into_iter()
            .flat_map(|map| map.values())
            .cloned()
            .map(Op::Feature)
            .collect()
    }

    pub(super) fn on_feature_ack(&mut self, data: &Value) -> Vec<Op> {
        let Some(kind) = data["ack_type"]
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|k| (1..=5).contains(k))
        else {
            return Vec::new();
        };
        let Some(resource) = data["resource_id"]
            .as_str()
            .or_else(|| data["channel_id"].as_str())
        else {
            return Vec::new();
        };
        let Some(entity) = data["entity_id"]
            .as_str()
            .or_else(|| data["message_id"].as_str())
        else {
            return Vec::new();
        };
        if !self.accept_read_version(data) {
            return Vec::new();
        }
        let feature = self.feature(resource, kind);
        feature.last_acked_id = Some(entity.to_owned());
        feature.badge_count = data["badge_count"].as_u64().or_else(|| {
            let head = feature.latest_id.as_deref()?.parse::<u64>().ok()?;
            (head <= entity.parse::<u64>().ok()?).then_some(0)
        });
        self.feature_ops(resource)
    }

    pub(super) fn feature_heads(&mut self, guild: &Value) {
        let id = guild["id"].string();
        if let Some(events) = guild["guild_scheduled_events"].as_array() {
            let ids = events
                .iter()
                .filter_map(|e| e["id"].as_str()?.parse::<u64>().ok())
                .collect::<std::collections::BTreeSet<_>>();
            let head = ids.last().copied().unwrap_or(0);
            self.event_ids.insert(id.clone(), ids);
            self.feature(&id, 1).latest_id = Some(head.to_string());
        }
        if let Some(question) = guild
            .get("latest_onboarding_question_id")
            .or_else(|| guild["properties"].get("latest_onboarding_question_id"))
        {
            self.feature(&id, 4).latest_id = Some(question.as_str().unwrap_or("0").to_owned());
        }
    }

    pub(super) fn on_scheduled_event(&mut self, event: &str, data: &Value) -> Vec<Op> {
        let guild = data["guild_id"].string();
        let id = data["id"].snowflake();
        let ids = self.event_ids.entry(guild.clone()).or_default();
        let added = if event == "GUILD_SCHEDULED_EVENT_DELETE" {
            ids.remove(&id);
            false
        } else {
            ids.insert(id)
        };
        let newest = ids.last().copied().unwrap_or(0);
        let mine = data["creator_id"].as_str() == Some(&self.my_id);
        let muted = self
            .settings
            .get(&guild)
            .is_some_and(|s| s.raw["mute_scheduled_events"] == true);
        let feature = self.feature(&guild, 1);
        feature.latest_id = Some(newest.to_string());
        if added && mine {
            feature.last_acked_id = Some(id.to_string());
            feature.badge_count = Some(0);
        } else if added && !muted {
            feature.badge_count = feature.badge_count.map(|n| n.saturating_add(1));
        }
        self.feature_ops(&guild)
    }

    pub(super) fn on_notification_item(&mut self, data: &Value) -> Vec<Op> {
        let Some(id) = data["id"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return Vec::new();
        };
        let mut ops = self.user_badge(true, Some(id));
        if let Some(kind) = data["type"].as_str() {
            let channel = data["message_channel_id"]
                .as_str()
                .or_else(|| data["message"]["channel_id"].as_str());
            let message = data["message_id"]
                .as_str()
                .or_else(|| data["message"]["id"].as_str());
            // A message without a channel cannot pass a scope check.
            if message.is_none() || channel.is_some() {
                let guild = data["guild_id"]
                    .as_str()
                    .or_else(|| data["message"]["guild_id"].as_str());
                ops.push(Op::NotificationItem(
                    crate::inbox::model::NotificationItem {
                        id: id.to_string(),
                        kind: kind.into(),
                        item_enum: data["item_enum"].as_u64(),
                        acked: data["acked"].as_bool(),
                        completed: data["completed"].as_bool(),
                        guild_id: guild.map(str::to_owned),
                        channel_id: channel.map(str::to_owned),
                        message_id: message.map(str::to_owned),
                        other_user_id: data["other_user"]["id"].opt_string(),
                        body: data["body"]
                            .opt_string()
                            .filter(|_| guild.is_none() && channel.is_none()),
                    },
                ));
            }
        }
        ops
    }

    pub(super) fn user_badge(&mut self, add: bool, id: Option<u64>) -> Vec<Op> {
        let me = self.my_id.clone();
        let feature = self.feature(&me, 2);
        if let Some(id) = id {
            if feature
                .latest_id
                .as_deref()
                .is_some_and(|s| numeric(s) >= id)
            {
                return Vec::new();
            }
            feature.latest_id = Some(id.to_string());
        }
        feature.badge_count = feature.badge_count.map(|n| {
            if add {
                n.saturating_add(1)
            } else {
                n.saturating_sub(1)
            }
        });
        self.feature_ops(&me)
    }

    pub(super) fn refresh_requests(&mut self) -> Vec<Op> {
        let latest = self
            .channels
            .iter()
            .filter(|(_, c)| c.message_request)
            .map(|(id, _)| numeric(id))
            .max()
            .unwrap_or_default();
        let me = self.my_id.clone();
        if latest == 0 && !self.features.get(&me).is_some_and(|s| s.contains_key(&5)) {
            return Vec::new();
        }
        self.feature(&me, 5).latest_id = Some(latest.to_string());
        self.feature_ops(&me)
    }
}

fn numeric(id: &str) -> u64 {
    id.parse().unwrap_or(0)
}
