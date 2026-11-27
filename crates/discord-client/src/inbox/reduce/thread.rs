use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

impl State {
    pub(super) fn on_thread_list_sync(&mut self, data: &Value, now: u64) -> Vec<Op> {
        let ids: Vec<String> = data["threads"].items().map(|t| t["id"].string()).collect();
        for thread in data["threads"].items() {
            self.add_channel(thread, data["guild_id"].opt_string());
        }
        self.scopes(ids.iter().map(String::as_str), now)
    }
}
