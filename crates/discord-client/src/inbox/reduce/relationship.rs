use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn on_relationship_add(&mut self, data: &Value) -> Vec<Op> {
        self.add_user(&data["user"]);
        let id = data["id"].string();
        if let Some(kind) = data["type"].as_u64() {
            if kind == 2 {
                self.blocked.insert(id.clone());
            } else {
                self.blocked.remove(&id);
            }
        }
        if let Some(ignored) = data["user_ignored"].as_bool() {
            if ignored {
                self.ignored.insert(id);
            } else {
                self.ignored.remove(&id);
            }
        }
        Vec::new()
    }

    pub(super) fn on_relationship_remove(&mut self, data: &Value) -> Vec<Op> {
        let id = data["id"].string();
        self.blocked.remove(&id);
        self.ignored.remove(&id);
        Vec::new()
    }
}
