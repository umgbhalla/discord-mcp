use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn on_relationship_add(&mut self, data: &Value, count_badge: bool) -> Vec<Op> {
        self.add_user(&data["user"]);
        let id = data["id"].string();
        let old = self.relationships.get(&id).copied();
        if data["type"].as_u64().is_some_and(|kind| Some(kind) != old) {
            self.relationship_details.remove(&id);
            self.nicknames.remove(&id);
        }
        for field in [
            "type",
            "since",
            "nickname",
            "should_notify",
            "user_ignored",
            "stranger_request",
            "is_spam_request",
        ] {
            if let Some(value) = data.get(field) {
                self.relationship_details.entry(id.clone()).or_default()[field] = value.clone();
            }
        }
        if let Some(nick) = data.get("nickname") {
            if let Some(name) = nick.as_str() {
                self.nicknames.insert(id.clone(), name.to_owned());
            } else {
                self.nicknames.remove(&id);
            }
        }
        if let Some(kind) = data["type"].as_u64() {
            self.relationships.insert(id.clone(), kind);
            if kind == 2 {
                self.blocked.insert(id.clone());
            } else {
                self.blocked.remove(&id);
            }
        }
        if let Some(ignored) = data["user_ignored"].as_bool() {
            if ignored {
                self.ignored.insert(id.clone());
            } else {
                self.ignored.remove(&id);
            }
        }
        if count_badge && old != self.relationships.get(&id).copied() {
            if data["type"] == 3 {
                return self.user_badge(true, None);
            }
            if old == Some(3) {
                return self.user_badge(false, None);
            }
        }
        Vec::new()
    }

    pub(super) fn on_relationship_remove(&mut self, data: &Value) -> Vec<Op> {
        let id = data["id"].string();
        if let (Some(removed), Some(current)) = (data["type"].as_u64(), self.relationships.get(&id))
            && removed != *current
        {
            return Vec::new();
        }
        let old = self.relationships.remove(&id);
        self.relationship_details.remove(&id);
        self.nicknames.remove(&id);
        self.blocked.remove(&id);
        self.ignored.remove(&id);
        if old == Some(3) {
            return self.user_badge(false, None);
        }

        Vec::new()
    }
}
