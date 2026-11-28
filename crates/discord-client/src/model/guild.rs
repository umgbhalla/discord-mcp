use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::json::ValueExt;

#[derive(Serialize, JsonSchema)]
pub struct Guild {
    pub id: String, // T25: guild output keeps id, name and owner only.
    pub name: String,
    /// Omitted when false, so optional in the advertised schema (`default`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner: bool,
}

impl From<&Value> for Guild {
    fn from(v: &Value) -> Self {
        Self {
            id: v["id"].string(), // T25
            name: v["name"].string(),
            owner: v["owner"] == true,
        }
    }
}
