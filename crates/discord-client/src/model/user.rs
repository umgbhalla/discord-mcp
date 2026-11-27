use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::json::ValueExt;

#[derive(Debug, Serialize, JsonSchema)]
pub struct User {
    pub id: String, // M165-M173: id, username and global_name only.
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl From<&Value> for User {
    fn from(v: &Value) -> Self {
        Self {
            id: v["id"].string(), // M166-M173: bot, system, discriminator, avatar, banner, flags, clan and decorations are dropped.
            username: v["username"].string(),
            display_name: v["global_name"].opt_string(),
        }
    }
}
