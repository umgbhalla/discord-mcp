use crate::json::ValueExt;
use serde_json::Value;

pub(super) fn summaries(reactions: &Value) -> Vec<String> {
    reactions
        .items()
        .map(|r| {
            let count = r["count"].as_u64().unwrap_or(0);
            format!("{} {count}", r["emoji"]["name"].string())
        })
        .collect()
}
