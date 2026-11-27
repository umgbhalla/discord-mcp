use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::json::ValueExt;

use super::Message;

#[derive(Serialize, JsonSchema)]
pub struct Channel {
    pub id: String, // T28-T29: id, name, kind, parent_id and a 150-char topic.
    pub name: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
}

impl From<&Value> for Channel {
    fn from(v: &Value) -> Self {
        Self {
            id: v["id"].string(), // T28-T29
            name: v["name"].string(),
            kind: channel_kind(v["type"].as_u64().unwrap_or(0)), // T29: channel type mapping.
            parent_id: v["parent_id"].opt_string(),
            topic: v["topic"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(channel_topic_preview),
        }
    }
}

fn channel_topic_preview(topic: &str) -> String {
    match topic.char_indices().nth(150) {
        Some((cut, _)) => format!("{}...", &topic[..cut]),
        None => topic.to_owned(),
    }
}

const CATEGORY: u64 = 4;

/// Guild channels in the client's sidebar order: uncategorized channels, then
/// each category followed by its channels, text before voice. With `query`,
/// keeps channels whose name contains it and the categories around them.
pub fn sidebar_order(channels: &[Value], query: Option<&str>) -> Vec<Channel> {
    let is_category = |c: &Value| c["type"] == CATEGORY; // T27: uncategorized, then each category and its children, text before voice.
    let sort_key = |c: &&Value| {
        let voice = matches!(c["type"].as_u64(), Some(2 | 13));
        (
            voice,
            c["position"].as_i64().unwrap_or(0),
            c["id"].snowflake(),
        )
    };

    let mut ordered: Vec<&Value> = channels
        .iter()
        .filter(|c| c["parent_id"].is_null() && !is_category(c))
        .collect();
    ordered.sort_by_key(sort_key);
    let mut categories: Vec<&Value> = channels.iter().filter(|c| is_category(c)).collect();
    categories.sort_by_key(|c| (c["position"].as_i64().unwrap_or(0), c["id"].snowflake()));
    for category in categories {
        ordered.push(category);
        let mut children: Vec<&Value> = channels
            .iter()
            .filter(|c| c["parent_id"] == category["id"])
            .collect();
        children.sort_by_key(sort_key);
        ordered.extend(children);
    }

    let query = query.map(str::to_lowercase);
    let matches = |c: &Value| {
        query
            .as_ref()
            .is_none_or(|q| c["name"].string().to_lowercase().contains(q))
    };
    let parent_matches = |c: &Value| {
        channels
            .iter()
            .any(|p| is_category(p) && p["id"] == c["parent_id"] && matches(p))
    };
    let has_matching_child = |c: &Value| {
        is_category(c)
            && channels
                .iter()
                .any(|child| child["parent_id"] == c["id"] && matches(child))
    };
    ordered
        .into_iter()
        .filter(|c| matches(c) || parent_matches(c) || has_matching_child(c))
        .map(Channel::from)
        .collect()
}

pub(crate) const fn channel_kind(channel_type: u64) -> &'static str {
    match channel_type {
        0 => "text",
        2 => "voice",
        4 => "category",
        5 => "announcement",
        10..=12 => "thread",
        13 => "stage",
        15 => "forum",
        16 => "media",
        _ => "other",
    }
}

#[derive(Serialize, JsonSchema)]
pub struct Dm {
    pub id: String, // T31: id, kind, name, recipients and last_message_id.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub recipients: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<String>,
}

impl From<&Value> for Dm {
    fn from(v: &Value) -> Self {
        Self {
            id: v["id"].string(), // T31; N98-N100: message-request, spam and safety fields are not read.
            kind: if v["type"] == 3 { "group_dm" } else { "dm" },
            name: v["name"].opt_string().filter(|n| !n.is_empty()),
            recipients: v["recipients"]
                .items()
                .map(|u| u["username"].string())
                .collect(),
            last_message_id: v["last_message_id"].opt_string(),
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct Thread {
    pub id: String, // T64; M278, M312: thread output and first_message cut.
    pub name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    pub message_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<String>,
    /// Start of the first message (forum posts).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_message: Option<String>,
    /// The complete first message returned by forum searches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_message_full: Option<Message>,
}

impl Thread {
    /// `first_messages` comes with forum searches; a post's first message
    /// lives in the thread's own channel.
    pub fn new(thread: &Value, first_messages: &Value) -> Self {
        let id = thread["id"].string(); // M278, M312
        let first_message_full = first_messages
            .items()
            .find(|m| m["channel_id"].as_str() == Some(&id))
            .map(Message::from);
        let first_message = first_message_full
            .as_ref()
            .map(|message| message.excerpt(300));
        Self {
            name: thread["name"].string(),
            archived: thread["thread_metadata"]["archived"] == true, // N86: archived only; locked and the rest of thread metadata are not read.
            message_count: thread["message_count"].as_u64().unwrap_or(0),
            last_message_id: thread["last_message_id"].opt_string(),
            first_message,
            first_message_full,
            id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sidebar_order;
    use serde_json::json;
    #[test]
    fn channels_follow_sidebar_order_and_filter() {
        let raw = json!([
            {"id": "5", "name": "voice-chat", "type": 2, "position": 0, "parent_id": "1"},
            {"id": "1", "name": "Projects", "type": 4, "position": 1},
            {"id": "3", "name": "alpha", "type": 0, "position": 1, "parent_id": "1"},
            {"id": "2", "name": "Welcome", "type": 4, "position": 0},
            {"id": "4", "name": "rules", "type": 0, "position": 0, "parent_id": "2"},
            {"id": "6", "name": "lobby", "type": 0, "position": 9},
        ]);
        let channels = raw.as_array().unwrap();
        let names = |q| -> Vec<String> {
            sidebar_order(channels, q)
                .into_iter()
                .map(|c| c.name)
                .collect()
        };
        assert_eq!(
            names(None),
            [
                "lobby",
                "Welcome",
                "rules",
                "Projects",
                "alpha",
                "voice-chat"
            ]
        );
        assert_eq!(names(Some("ALPHA")), ["Projects", "alpha"]);
        assert_eq!(names(Some("welcome")), ["Welcome", "rules"]);
    }
}
