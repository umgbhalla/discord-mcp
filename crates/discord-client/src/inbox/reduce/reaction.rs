use super::{Op, State};
use crate::json::ValueExt;
use serde_json::Value;

/// A reaction event, applied to a stored message body's `reactions`.
#[derive(Clone, Debug, PartialEq)]
pub enum Reaction {
    Add {
        emoji: Value,
        me: bool,
        burst: bool,
    },
    Remove {
        emoji: Value,
        me: bool,
        burst: bool,
    },
    RemoveEmoji {
        emoji: Value,
    },
    RemoveAll,
    AddMany(Vec<(Value, u64, bool)>),
    AddBurst {
        emoji: Value,
        me: bool,
        colors: Value,
    },
}

impl Reaction {
    fn from_event(event: &str, data: &Value, my_id: &str) -> Option<Self> {
        let emoji = data["emoji"].clone(); // M252-M265: reaction ops update cached counts only.
        let me = data["user_id"].as_str() == Some(my_id);
        let burst = data["type"]
            .as_u64()
            .map_or(data["burst"] == true, |kind| kind == 1);
        Some(match event {
            "MESSAGE_REACTION_ADD_MANY" => Self::AddMany(
                data["reactions"]
                    .items()
                    .filter_map(|r| {
                        let users: std::collections::HashSet<_> =
                            r["users"].items().filter_map(Value::as_str).collect();
                        (!users.is_empty()).then(|| {
                            (
                                r["emoji"].clone(),
                                users.len() as u64,
                                users.contains(my_id),
                            )
                        })
                    })
                    .collect(),
            ),
            "MESSAGE_REACTION_ADD" if burst && data["burst_colors"].is_array() => Self::AddBurst {
                emoji,
                me,
                colors: data["burst_colors"].clone(),
            },
            "MESSAGE_REACTION_ADD" => Self::Add { emoji, me, burst },
            "MESSAGE_REACTION_REMOVE" => Self::Remove { emoji, me, burst },
            "MESSAGE_REACTION_REMOVE_EMOJI" => Self::RemoveEmoji { emoji },
            "MESSAGE_REACTION_REMOVE_ALL" => Self::RemoveAll,
            _ => return None,
        })
    }

    /// Updates `body["reactions"]` the way Discord's own client does.
    pub fn apply_to(&self, body: &mut Value) {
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
            Self::RemoveEmoji { emoji } => list.retain(|r| !same_emoji(&r["emoji"], emoji)),
            Self::AddBurst { emoji, me, colors } => {
                change_count(list, emoji, true, 1, *me, true, Some(colors));
            }
            Self::AddMany(groups) => {
                for (emoji, count, me) in groups {
                    change_count(list, emoji, true, *count, *me, false, None);
                }
            }
            Self::Add { emoji, me, burst } | Self::Remove { emoji, me, burst } => {
                change_count(
                    list,
                    emoji,
                    matches!(self, Self::Add { .. }),
                    1,
                    *me,
                    *burst,
                    None,
                );
            }
        }
    }
}

fn same_emoji(a: &Value, b: &Value) -> bool {
    match (a["id"].as_str(), b["id"].as_str()) {
        (Some(a), Some(b)) => a == b,
        (None, None) => a["name"] == b["name"],
        _ => false,
    }
}

fn change_count(
    list: &mut Vec<Value>,
    emoji: &Value,
    add: bool,
    amount: u64,
    me: bool,
    burst: bool,
    colors: Option<&Value>,
) {
    let at = list.iter().position(|r| same_emoji(&r["emoji"], emoji));
    let index = match (at, add) {
        (Some(i), _) => i,
        (None, true) => {
            list.push(serde_json::json!({"emoji":emoji,"count":0,"count_details":{"normal":0,"burst":0},"me":false,"me_burst":false}));
            list.len() - 1
        }
        (None, false) => return,
    };
    let entry = &mut list[index];
    let kind = if burst { "burst" } else { "normal" };
    let change = |n: u64| {
        if add {
            n.saturating_add(amount)
        } else {
            n.saturating_sub(amount)
        }
    };
    if let Some(n) = entry["count"].as_u64() {
        entry["count"] = change(n).into();
    }
    if let Some(n) = entry["count_details"][kind].as_u64() {
        entry["count_details"][kind] = change(n).into();
    }
    if me {
        entry[if burst { "me_burst" } else { "me" }] = add.into();
    }
    if let Some(colors) = colors {
        entry["burst_colors"] = colors.clone();
    }
    if entry["count"] == 0 {
        list.remove(index);
    }
}

impl State {
    pub(super) fn on_reaction(&self, event: &str, data: &Value) -> Vec<Op> {
        if let Some(guild) = data["guild_id"].as_str()
            && self.guild_of(&data["channel_id"].string()).as_deref() != Some(guild)
        {
            return Vec::new();
        }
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

impl State {
    pub(super) fn reaction_notice(&self, data: &Value) -> Vec<Op> {
        let message = &data["message"];
        let (Some(id), Some(actor), Some(message_id)) = (
            message["channel_id"].as_str(),
            data["reactor_user_id"].as_str(),
            message["id"].as_str().and_then(|s| s.parse::<u64>().ok()),
        ) else {
            return Vec::new();
        };
        if message["author"]["id"].as_str() != Some(&self.my_id)
            || self.blocked.contains(actor)
            || self.ignored.contains(actor)
            || !self.channels.get(id).is_some_and(|c| {
                message["guild_id"]
                    .as_str()
                    .is_none_or(|g| Some(g) == c.guild_id.as_deref())
                    && self.access(c).is_some_and(|a| a.view && a.history)
            })
        {
            return Vec::new();
        }
        vec![Op::ReactionNotice {
            channel_id: message["channel_id"].snowflake(),
            message_id,
            notice: serde_json::json!({"message_id":message["id"],"reactor_user_id":actor,"emoji":data["emoji"]}),
        }]
    }
}
