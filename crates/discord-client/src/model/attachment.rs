use crate::json::ValueExt;
use serde_json::Value;

pub(super) fn urls(attachments: &Value) -> Vec<String> {
    attachments.items().map(|a| a["url"].string()).collect()
}
