use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

/// A reaction event, applied to a stored message body's `reactions`.
#[derive(Clone, Debug, PartialEq)]
pub enum Reaction {
    Add { emoji: Value, me: bool, burst: bool },
    Remove { emoji: Value, me: bool, burst: bool },
    RemoveEmoji { emoji: Value },
    RemoveAll,
}

impl Reaction {
    fn from_event(event: &str, data: &Value, my_id: &str) -> Option<Self> {
        let emoji = data["emoji"].clone(); // M252-M265: reaction ops update cached counts only.
        let me = data["user_id"].as_str() == Some(my_id);
        let burst = data["burst"] == true;
        Some(match event {
            "MESSAGE_REACTION_ADD" => Self::Add { emoji, me, burst },
            "MESSAGE_REACTION_REMOVE" => Self::Remove { emoji, me, burst },
            "MESSAGE_REACTION_REMOVE_EMOJI" => Self::RemoveEmoji { emoji },
            "MESSAGE_REACTION_REMOVE_ALL" => Self::RemoveAll,
            _ => return None,
        })
    }

    /// Updates `body["reactions"]` the way Discord's own client does.
    pub fn apply_to(&self, body: &mut Value) {
        let same = |a: &Value, b: &Value| match (a["id"].as_str(), b["id"].as_str()) {
            (Some(a), Some(b)) => a == b,
            (None, None) => a["name"] == b["name"],
            _ => false,
        };
        let Some(object) = body.as_object_mut() else {
            return;
        };
        let reactions = object
            .entry("reactions")
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(list) = reactions.as_array_mut() else {
            return;
        };
        match self {
            Self::RemoveAll => list.clear(),
            Self::RemoveEmoji { emoji } => list.retain(|r| !same(&r["emoji"], emoji)),
            Self::Add { emoji, me, burst } | Self::Remove { emoji, me, burst } => {
                let add = matches!(self, Self::Add { .. });
                let at = list.iter().position(|r| same(&r["emoji"], emoji));
                let index = match (at, add) {
                    (Some(i), _) => i,
                    (None, true) => {
                        list.push(serde_json::json!({"emoji": emoji, "count": 0,
                            "count_details": {"normal": 0, "burst": 0}, "me": false, "me_burst": false}));
                        list.len() - 1
                    }
                    (None, false) => return,
                };
                let entry = &mut list[index];
                let step = |v: &Value| {
                    let n = v.as_u64().unwrap_or(0);
                    if add { n + 1 } else { n.saturating_sub(1) }
                };
                entry["count"] = step(&entry["count"]).into();
                let kind = if *burst { "burst" } else { "normal" };
                entry["count_details"][kind] = step(&entry["count_details"][kind]).into();
                if *me {
                    entry[if *burst { "me_burst" } else { "me" }] = add.into();
                }
                if entry["count"] == 0 {
                    list.remove(index);
                }
            }
        }
    }
}

impl State {
    pub(super) fn on_reaction(&self, event: &str, data: &Value) -> Vec<Op> {
        Reaction::from_event(event, data, &self.my_id)
            .map(|change| Op::Reaction {
                channel_id: data["channel_id"].snowflake(),
                message_id: data["message_id"].snowflake(),
                change,
            })
            .into_iter()
            .collect()
    }
}
