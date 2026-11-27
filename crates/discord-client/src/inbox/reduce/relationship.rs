use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

/// Relationship type of a blocked user.
pub(super) const BLOCKED: u64 = 2; // N40, N102: relationship type 2.

impl State {
    pub(super) fn on_relationship_add(&mut self, data: &Value) -> Vec<Op> {
        if data["type"] == BLOCKED {
            self.blocked.insert(data["id"].string());
        }
        Vec::new()
    }

    pub(super) fn on_relationship_remove(&mut self, data: &Value) -> Vec<Op> {
        self.blocked.remove(data["id"].as_str().unwrap_or_default());
        Vec::new()
    }
}
