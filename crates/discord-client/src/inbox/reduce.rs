//! The account state a gateway session keeps current, and the store
//! operations each dispatch implies. Requirement IDs: docs/target/requirements/04-unread-state.md. Pure and Wasm-safe: the native live
//! tools read [`State`] directly, and the inbox store applies the [`Op`]s
//! [`State::apply`] returns. Time is passed in as a snowflake so that
//! nothing here reads a clock.
//! <https://docs.discord.food/topics/read-state>

use std::collections::{HashMap, HashSet};

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use super::perms::{self, Overwrite};
use crate::{json::ValueExt, model::channel_kind, snowflake};

/// Relationship type of a blocked user.
const BLOCKED: u64 = 2; // N40, N102: relationship type 2.
/// Message type of a user leaving a group DM.
const RECIPIENT_REMOVE: u64 = 2; // M78, N42: RECIPIENT_REMOVE message type.
const CATEGORY: u64 = 4; // N89: channel type 4.

/// A change the inbox store applies, in dispatch order, inside one
/// transaction per dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// READY started a new session for this account. Access evidence from
    /// earlier sessions no longer counts until a scope is restated.
    Baseline {
        account_id: String,
    },
    Scope(ScopeRecord),
    /// The channel was deleted or its guild left.
    ScopeGone {
        channel_id: u64,
    },
    /// The guild is unavailable: its scopes' access is unknown.
    ScopeUncertain {
        guild_id: u64,
    },
    ReadState {
        channel_id: u64,
        last_acked_id: u64,
        mention_count: Option<u64>,
    },
    /// A newer message exists, without its content (large guilds).
    Activity {
        channel_id: u64,
        message_id: u64,
    },
    Message {
        channel_id: u64,
        message_id: u64,
        body: Value,
        mentions_me: bool,
        /// The nonce of a message the account itself sent.
        own_nonce: Option<String>,
    },
    /// The fields present in an update; absent ones are unchanged.
    MessagePatch {
        channel_id: u64,
        message_id: u64,
        fields: Value,
    },
    MessageDelete {
        channel_id: u64,
        message_ids: Vec<u64>,
    },
    /// A reaction changed on a message; applied only to a cached message.
    Reaction {
        channel_id: u64,
        message_id: u64,
        change: Reaction,
    },
}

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

/// A channel, thread or DM and what the account may do there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeRecord {
    pub channel_id: u64, // N1-N20: read-state fields.
    pub guild_id: Option<u64>,
    pub guild_name: Option<String>,
    pub parent_id: Option<u64>,
    pub kind: &'static str,
    pub name: String,
    pub last_message_id: u64,
    /// `None` when the session lacks the data to decide. Unknown access
    /// fails closed without claiming the scope is gone.
    pub access: Option<Grants>,
    pub muted: bool,
}

/// What the account may do in a scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    pub view: bool, // N80-N97: access grants.
    pub history: bool,
    pub send: bool,
}

impl Grants {
    const ALL: Self = Self {
        view: true,
        history: true,
        send: true,
    };
}

#[derive(Default)]
pub struct State {
    my_id: String, // N1-N122: in-memory read state, mutes, mention counts and visibility.
    guild_names: HashMap<String, String>,
    guilds: HashMap<String, GuildAccess>,
    channels: HashMap<String, ChannelInfo>,
    read_states: HashMap<String, ReadState>,
    /// Notification settings by guild ID; `""` holds the DM settings.
    settings: HashMap<String, Settings>,
    /// The user's own roles by guild ID.
    my_roles: HashMap<String, HashSet<String>>,
    blocked: HashSet<String>,
    users: HashMap<String, KnownUser>,
    /// Role ID -> name, across all guilds (snowflakes are globally unique).
    role_names: HashMap<String, String>,
}

/// What a guild's permissions depend on besides channel overwrites.
#[derive(Default)]
struct GuildAccess {
    owner_id: String, // N80-N97
    /// Role ID -> permission bits; the guild ID is @everyone.
    roles: HashMap<String, u64>,
}

struct ChannelInfo {
    /// `#name` for guild channels, `@user` for DMs.
    name: String, // N88-N90
    guild_id: Option<String>,
    /// Category of a channel, or channel of a thread.
    parent_id: Option<String>,
    last_message_id: u64,
    kind: u64,
    overwrites: Vec<Overwrite>,
}

#[derive(Default)]
struct Settings {
    muted: Option<Mute>, // N56-N78
    muted_channels: HashMap<String, Mute>,
    suppress_everyone: bool,
    suppress_roles: bool,
}

impl Settings {
    fn from_json(settings: &Value) -> Self {
        Self {
            muted: Mute::from_json(settings), // N56-N70: notification settings.
            muted_channels: settings["channel_overrides"]
                .items()
                .filter_map(|o| Some((o["channel_id"].string(), Mute::from_json(o)?)))
                .collect(),
            suppress_everyone: settings["suppress_everyone"] == true,
            suppress_roles: settings["suppress_roles"] == true,
        }
    }
}

/// A mute, ending at the instant of this snowflake or never.
#[derive(Clone, Copy)]
struct Mute(Option<u64>); // N71-N78: mute state.

impl Mute {
    fn from_json(settings: &Value) -> Option<Self> {
        let end = settings["mute_config"]["end_time"]
            .as_str()
            .and_then(|end| snowflake::parse(end).ok()?.parse().ok());
        (settings["muted"] == true).then_some(Self(end))
    }

    fn active(self, now: u64) -> bool {
        self.0.is_none_or(|end| end > now)
    }
}

#[derive(Clone, Copy, Default)]
struct ReadState {
    last_acked_id: u64, // N1-N20
    mention_count: u64,
}

struct KnownUser {
    username: String,
    display_name: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct Unread {
    pub channel_id: String, // N121
    pub name: String,
    /// Server name; absent for DMs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    /// Unread mentions of the user.
    pub mentions: u64,
    /// The last message the user has seen; read after it to catch up.
    pub last_read_message_id: String,
}

#[derive(Serialize, JsonSchema)]
pub struct FoundUser {
    pub id: String,
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Server nickname, for members found in a server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
}

impl State {
    /// Applies a gateway dispatch at instant `now` and returns what the
    /// inbox store has to change.
    pub fn apply(&mut self, event: &str, data: &Value, now: u64) -> Vec<Op> {
        match event {
            "READY" => {
                *self = Self::from_ready(data); // N21-N55, N110-N122: event reducer.
                let mut ops = vec![Op::Baseline {
                    account_id: self.my_id.clone(),
                }];
                let ids: Vec<String> = self.channels.keys().cloned().collect();
                ops.extend(self.scopes(ids.iter().map(String::as_str), now));
                ops.extend(self.read_states.iter().map(|(id, read)| Op::ReadState {
                    channel_id: id.parse().unwrap_or(0),
                    last_acked_id: read.last_acked_id,
                    mention_count: Some(read.mention_count),
                }));
                ops
            }
            "GUILD_CREATE" => {
                self.add_guild(data);
                self.guild_scopes(&data["id"].string(), now)
            }
            "GUILD_UPDATE" => {
                let guild_id = data["id"].string();
                if let Some(name) = data["name"].as_str() {
                    self.guild_names.insert(guild_id.clone(), name.to_owned());
                }
                if let Some(owner) = data["owner_id"].as_str() {
                    owner
                        .clone_into(&mut self.guilds.entry(guild_id.clone()).or_default().owner_id);
                }
                if data["roles"].is_array() {
                    self.set_roles(&guild_id, &data["roles"]);
                }
                self.guild_scopes(&guild_id, now)
            }
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => {
                let (guild_id, role) = (data["guild_id"].string(), &data["role"]);
                self.role_names
                    .insert(role["id"].string(), role["name"].string());
                self.guilds
                    .entry(guild_id.clone())
                    .or_default()
                    .roles
                    .insert(role["id"].string(), perms::bits(&role["permissions"]));
                self.guild_scopes(&guild_id, now)
            }
            "GUILD_ROLE_DELETE" => {
                let (guild_id, role_id) = (data["guild_id"].string(), data["role_id"].string());
                if let Some(guild) = self.guilds.get_mut(&guild_id) {
                    guild.roles.remove(&role_id);
                }
                if let Some(roles) = self.my_roles.get_mut(&guild_id) {
                    roles.remove(&role_id);
                }
                self.guild_scopes(&guild_id, now)
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
                self.add_channel(data, data["guild_id"].opt_string());
                let id = data["id"].string();
                let mut affected = vec![id.clone()];
                affected.extend(self.children_of(&id));
                self.scopes(affected.iter().map(String::as_str), now)
            }
            "THREAD_LIST_SYNC" => {
                let ids: Vec<String> = data["threads"].items().map(|t| t["id"].string()).collect();
                for thread in data["threads"].items() {
                    self.add_channel(thread, data["guild_id"].opt_string());
                }
                self.scopes(ids.iter().map(String::as_str), now)
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                let id = data["id"].string();
                let mut gone = vec![id.clone()];
                gone.extend(
                    self.children_of(&id)
                        .into_iter()
                        .filter(|c| self.channels.get(c).is_some_and(|c| is_thread(c.kind))),
                );
                for channel in &gone {
                    self.channels.remove(channel);
                    self.read_states.remove(channel);
                }
                gone.iter()
                    .map(|id| Op::ScopeGone {
                        channel_id: id.parse().unwrap_or(0),
                    })
                    .collect()
            }
            "GUILD_DELETE" => {
                let guild_id = data["id"].string();
                if data["unavailable"] == true {
                    return vec![Op::ScopeUncertain {
                        guild_id: guild_id.parse().unwrap_or(0),
                    }];
                }
                // Without `unavailable`, the user left or was removed.
                let gone: Vec<String> = self.channels_of(&guild_id);
                self.channels
                    .retain(|_, channel| channel.guild_id.as_deref() != Some(&guild_id));
                self.guilds.remove(&guild_id);
                self.my_roles.remove(&guild_id);
                gone.iter()
                    .map(|id| Op::ScopeGone {
                        channel_id: id.parse().unwrap_or(0),
                    })
                    .collect()
            }
            // In large guilds Discord sends new message IDs this way instead
            // of MESSAGE_CREATE.
            "PASSIVE_UPDATE_V2" => {
                let mut ops = Vec::new();
                for update in data["updated_channels"].items() {
                    let id = update["id"].as_str().unwrap_or_default();
                    if let Some(channel) = self.channels.get_mut(id) {
                        let last = update["last_message_id"].snowflake();
                        channel.last_message_id = channel.last_message_id.max(last);
                        ops.push(Op::Activity {
                            channel_id: id.parse().unwrap_or(0),
                            message_id: last,
                        });
                    }
                }
                ops
            }
            "USER_GUILD_SETTINGS_UPDATE" => {
                let guild_id = data["guild_id"].string();
                self.settings
                    .insert(guild_id.clone(), Settings::from_json(data));
                self.guild_scopes(&guild_id, now)
            }
            "GUILD_MEMBER_UPDATE" => {
                if data["user"]["id"].as_str() != Some(&self.my_id) {
                    return Vec::new();
                }
                let guild_id = data["guild_id"].string();
                let roles = data["roles"].items().map(ValueExt::string).collect();
                self.my_roles.insert(guild_id.clone(), roles);
                self.guild_scopes(&guild_id, now)
            }
            "RELATIONSHIP_ADD" => {
                if data["type"] == BLOCKED {
                    self.blocked.insert(data["id"].string());
                }
                Vec::new()
            }
            "RELATIONSHIP_REMOVE" => {
                self.blocked.remove(data["id"].as_str().unwrap_or_default());
                Vec::new()
            }
            "MESSAGE_CREATE" => self.on_message(data, now),
            "MESSAGE_UPDATE" => vec![Op::MessagePatch {
                channel_id: data["channel_id"].snowflake(),
                message_id: data["id"].snowflake(),
                fields: data.clone(),
            }],
            "MESSAGE_DELETE" => vec![Op::MessageDelete {
                channel_id: data["channel_id"].snowflake(),
                message_ids: vec![data["id"].snowflake()],
            }],
            "MESSAGE_DELETE_BULK" => vec![Op::MessageDelete {
                channel_id: data["channel_id"].snowflake(),
                message_ids: data["ids"].items().map(ValueExt::snowflake).collect(),
            }],
            "MESSAGE_REACTION_ADD"
            | "MESSAGE_REACTION_REMOVE"
            | "MESSAGE_REACTION_REMOVE_EMOJI"
            | "MESSAGE_REACTION_REMOVE_ALL" => Reaction::from_event(event, data, &self.my_id)
                .map(|change| Op::Reaction {
                    channel_id: data["channel_id"].snowflake(),
                    message_id: data["message_id"].snowflake(),
                    change,
                })
                .into_iter()
                .collect(),
            "MESSAGE_ACK" => {
                let channel_id = data["channel_id"].string();
                let read = self.read_states.entry(channel_id.clone()).or_default();
                read.last_acked_id = data["message_id"].snowflake();
                // Left out when unchanged.
                if let Some(mentions) = data["mention_count"].as_u64() {
                    read.mention_count = mentions;
                }
                vec![Op::ReadState {
                    channel_id: channel_id.parse().unwrap_or(0),
                    last_acked_id: read.last_acked_id,
                    mention_count: Some(read.mention_count),
                }]
            }
            _ => Vec::new(),
        }
    }

    pub fn my_id(&self) -> &str {
        &self.my_id
    }

    /// Channels with messages after the last acknowledged one, those with
    /// mentions first, then most recent. Muted ones only if `include_muted`
    /// or they mention the user.
    pub fn unread(&self, include_muted: bool, now: u64) -> Vec<Unread> {
        let mut unread: Vec<(u64, Unread)> = self // N110-N121: unread projection.
            .channels
            .iter()
            .filter_map(|(id, channel)| {
                let read = self.read_states.get(id)?;
                let visible =
                    include_muted || read.mention_count > 0 || !self.is_muted(id, channel, now);
                (channel.last_message_id > read.last_acked_id && visible).then(|| {
                    let unread = Unread {
                        channel_id: id.clone(),
                        name: channel.name.clone(),
                        guild: channel
                            .guild_id
                            .as_ref()
                            .and_then(|g| self.guild_names.get(g).cloned()),
                        guild_id: channel.guild_id.clone(),
                        mentions: read.mention_count,
                        last_read_message_id: read.last_acked_id.to_string(),
                    };
                    (channel.last_message_id, unread)
                })
            })
            .collect();
        unread.sort_by(|(a_last, a), (b_last, b)| {
            b.mentions.cmp(&a.mentions).then(b_last.cmp(a_last))
        });
        unread.into_iter().map(|(_, u)| u).collect()
    }

    /// Replaces `<@&role>` and `<#channel>` mentions with names it knows.
    pub fn resolve_mentions(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len()); // M279-M308: user, role and channel tokens resolved from gateway state.
        let mut rest = text;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            rest = &rest[start..];
            if let Some((name, tag_len)) = self.mention_name(rest) {
                out.push_str(&name);
                rest = &rest[tag_len..];
            } else {
                out.push('<');
                rest = &rest[1..];
            }
        }
        out.push_str(rest);
        out
    }

    /// The guild of a known server channel or thread.
    pub fn guild_of(&self, channel_id: &str) -> Option<String> {
        self.channels.get(channel_id)?.guild_id.clone() // N84-N87
    }

    /// Users whose username or display name contains `query`: friends, DM
    /// partners and authors seen since connecting.
    pub fn find_known_users(&self, query: &str) -> Vec<FoundUser> {
        let query = query.to_lowercase(); // T72-T78
        let contains = |name: &str| name.to_lowercase().contains(&query);
        self.users
            .iter()
            .filter(|(_, u)| {
                contains(&u.username) || u.display_name.as_deref().is_some_and(contains)
            })
            .map(|(id, u)| FoundUser {
                id: id.clone(),
                username: u.username.clone(),
                display_name: u.display_name.clone(),
                nick: None,
            })
            .collect()
    }

    /// The scope of a known channel, with current access.
    pub fn scope(&self, id: &str, now: u64) -> Option<ScopeRecord> {
        let channel = self.channels.get(id)?; // N122
        if channel.kind == CATEGORY {
            return None;
        }
        Some(ScopeRecord {
            channel_id: id.parse().ok()?,
            guild_id: channel.guild_id.as_deref().and_then(|g| g.parse().ok()),
            guild_name: channel
                .guild_id
                .as_ref()
                .and_then(|g| self.guild_names.get(g).cloned()),
            parent_id: channel.parent_id.as_deref().and_then(|p| p.parse().ok()),
            kind: if channel.guild_id.is_none() {
                if channel.kind == 3 { "group_dm" } else { "dm" }
            } else {
                channel_kind(channel.kind)
            },
            name: channel.name.clone(),
            last_message_id: channel.last_message_id,
            access: self.access(channel),
            muted: self.is_muted(id, channel, now),
        })
    }

    fn scopes<'a>(&self, ids: impl Iterator<Item = &'a str>, now: u64) -> Vec<Op> {
        ids.filter_map(|id| self.scope(id, now)) // N80-N97
            .map(Op::Scope)
            .collect()
    }

    fn guild_scopes(&self, guild_id: &str, now: u64) -> Vec<Op> {
        let ids = if guild_id.is_empty() {
            self.channels // N80-N97
                .iter()
                .filter(|(_, c)| c.guild_id.is_none())
                .map(|(id, _)| id.clone())
                .collect()
        } else {
            self.channels_of(guild_id)
        };
        self.scopes(ids.iter().map(String::as_str), now)
    }

    fn channels_of(&self, guild_id: &str) -> Vec<String> {
        self.channels // N89
            .iter()
            .filter(|(_, c)| c.guild_id.as_deref() == Some(guild_id))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Threads of a channel, and channels of a category.
    fn children_of(&self, id: &str) -> Vec<String> {
        self.channels // N84-N87
            .iter()
            .filter(|(_, c)| c.parent_id.as_deref() == Some(id))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn access(&self, channel: &ChannelInfo) -> Option<Grants> {
        let Some(guild_id) = channel.guild_id.as_deref() else {
            return Some(Grants::ALL); // N80-N97: VIEW_CHANNEL, history, thread membership and nsfw.
        };
        let guild = self.guilds.get(guild_id).filter(|g| !g.roles.is_empty())?;
        let none = HashSet::new();
        let my_roles = self.my_roles.get(guild_id).unwrap_or(&none);
        let base = perms::base(
            guild_id,
            &guild.owner_id,
            &self.my_id,
            &guild.roles,
            my_roles,
        );
        let (target, thread) = if is_thread(channel.kind) {
            (
                channel
                    .parent_id
                    .as_deref()
                    .and_then(|p| self.channels.get(p))?,
                true,
            )
        } else {
            (channel, false)
        };
        let p = perms::in_channel(base, &target.overwrites, guild_id, &self.my_id, my_roles);
        let has = |bit| p & bit != 0;
        let voice = matches!(target.kind, 2 | 13);
        Some(Grants {
            view: has(perms::VIEW_CHANNEL) && (!voice || has(perms::CONNECT)),
            history: has(perms::VIEW_CHANNEL)
                && has(perms::READ_MESSAGE_HISTORY)
                && (!voice || has(perms::CONNECT)),
            send: has(if thread {
                perms::SEND_MESSAGES_IN_THREADS
            } else {
                perms::SEND_MESSAGES
            }),
        })
    }

    fn from_ready(ready: &Value) -> Self {
        let mut state = Self {
            my_id: ready["user"]["id"].string(), // N1-N20, N94-N97: READY read states and guild availability.
            ..Self::default()
        };
        for user in ready["users"].items() {
            state.add_user(user);
        }
        for relationship in ready["relationships"].items() {
            state.add_user(&relationship["user"]);
            if relationship["type"] == BLOCKED {
                state.blocked.insert(relationship["id"].string());
            }
        }
        // merged_members has the user's own member object for each guild,
        // in the order of `guilds`.
        let members = ready["merged_members"]
            .items()
            .map(Some)
            .chain(std::iter::repeat(None));
        for (guild, members) in ready["guilds"].items().zip(members) {
            state.add_guild(guild);
            let me = members.into_iter().flat_map(ValueExt::items).find(|m| {
                m["user_id"].as_str().or_else(|| m["user"]["id"].as_str()) == Some(&state.my_id)
            });
            if let Some(me) = me {
                let roles = me["roles"].items().map(ValueExt::string).collect();
                state.my_roles.insert(guild["id"].string(), roles);
            }
        }
        for channel in ready["private_channels"].items() {
            for user in channel["recipients"].items() {
                state.add_user(user);
            }
            state.add_channel(channel, None);
        }
        for read in versioned(&ready["read_state"]) {
            // Type 0 is channel messages; others track events, badges, etc.
            if read["read_state_type"].as_u64().unwrap_or(0) == 0 {
                let read_state = ReadState {
                    last_acked_id: read["last_message_id"].snowflake(),
                    mention_count: read["mention_count"].as_u64().unwrap_or(0),
                };
                state.read_states.insert(read["id"].string(), read_state);
            }
        }
        for settings in versioned(&ready["user_guild_settings"]) {
            state
                .settings
                .insert(settings["guild_id"].string(), Settings::from_json(settings));
        }
        state
    }

    /// Whether the channel is muted, directly, through its category (or a
    /// thread's channel and that one's category), or through its guild.
    fn is_muted(&self, id: &str, channel: &ChannelInfo, now: u64) -> bool {
        let Some(settings) = self // N56-N78: notification settings and mute precedence.
            .settings
            .get(channel.guild_id.as_deref().unwrap_or_default())
        else {
            return false;
        };
        if settings.muted.is_some_and(|m| m.active(now)) {
            return true;
        }
        let mut next = Some(id);
        while let Some(id) = next {
            if settings
                .muted_channels
                .get(id)
                .is_some_and(|m| m.active(now))
            {
                return true;
            }
            next = self.channels.get(id).and_then(|c| c.parent_id.as_deref());
        }
        false
    }

    /// Whether a message from someone else counts as a mention, as the
    /// official clients count them.
    /// <https://docs.discord.food/topics/read-state#channel-read-state-automations>
    fn counts_as_mention(&self, message: &Value, channel_id: &str, now: u64) -> bool {
        if message["author"]["id"] // N40-N55: mention counting automations.
            .as_str()
            .is_some_and(|author| self.blocked.contains(author))
        {
            return false;
        }
        let mentions_me = message["mentions"]
            .items()
            .any(|u| u["id"].as_str() == Some(&self.my_id));
        let Some(guild_id) = message["guild_id"].as_str() else {
            // Every DM message counts, unless the DM is muted.
            let muted = self
                .channels
                .get(channel_id)
                .is_some_and(|c| self.is_muted(channel_id, c, now));
            return message["type"] != RECIPIENT_REMOVE && (mentions_me || !muted);
        };
        let settings = self.settings.get(guild_id);
        let everyone =
            message["mention_everyone"] == true && !settings.is_some_and(|s| s.suppress_everyone);
        let my_roles = self.my_roles.get(guild_id);
        let role = !settings.is_some_and(|s| s.suppress_roles)
            && message["mention_roles"].items().any(|r| {
                my_roles.is_some_and(|mine| mine.contains(r.as_str().unwrap_or_default()))
            });
        mentions_me || everyone || role
    }

    fn add_user(&mut self, user: &Value) {
        if let Some(id) = user["id"].as_str() {
            let known = KnownUser {
                username: user["username"].string(), // N97
                display_name: user["global_name"].opt_string(),
            };
            self.users.insert(id.to_owned(), known);
        }
    }

    fn add_guild(&mut self, guild: &Value) {
        let Some(guild_id) = guild["id"].opt_string() else {
            return; // N94-N96
        };
        // READY puts guild fields under `properties`; GUILD_CREATE may not.
        let properties = if guild["properties"].is_object() {
            &guild["properties"]
        } else {
            guild
        };
        if let Some(name) = properties["name"].as_str() {
            self.guild_names.insert(guild_id.clone(), name.to_owned());
        }
        if let Some(owner) = properties["owner_id"].as_str() {
            owner.clone_into(&mut self.guilds.entry(guild_id.clone()).or_default().owner_id);
        }
        self.set_roles(&guild_id, &guild["roles"]);
        for channel in guild["channels"].items().chain(guild["threads"].items()) {
            self.add_channel(channel, Some(guild_id.clone()));
        }
    }

    fn set_roles(&mut self, guild_id: &str, roles: &Value) {
        let access = self.guilds.entry(guild_id.to_owned()).or_default(); // N82
        for role in roles.items() {
            self.role_names
                .insert(role["id"].string(), role["name"].string());
            access
                .roles
                .insert(role["id"].string(), perms::bits(&role["permissions"]));
        }
    }

    fn add_channel(&mut self, channel: &Value, guild_id: Option<String>) {
        let Some(id) = channel["id"].opt_string() else {
            return; // N88-N90
        };
        let name = match channel["name"].as_str().filter(|n| !n.is_empty()) {
            Some(name) if guild_id.is_some() => format!("#{name}"),
            Some(name) => name.to_owned(),
            None => self.dm_name(channel),
        };
        let previous = self.channels.get(&id);
        // Updates may leave out the last message ID.
        let last_message_id = previous
            .map_or(0, |c| c.last_message_id)
            .max(channel["last_message_id"].snowflake());
        let overwrites = if channel["permission_overwrites"].is_array() {
            Overwrite::parse_all(channel)
        } else {
            previous.map(|c| c.overwrites.clone()).unwrap_or_default()
        };
        let info = ChannelInfo {
            name,
            guild_id,
            parent_id: channel["parent_id"].opt_string(),
            last_message_id,
            kind: channel["type"].as_u64().unwrap_or(0),
            overwrites,
        };
        self.channels.insert(id, info);
    }

    /// Names a DM after its recipients (`recipient_ids` in READY).
    fn dm_name(&self, channel: &Value) -> String {
        let ids = channel["recipient_ids"] // N98-N108
            .items()
            .map(ValueExt::string)
            .chain(channel["recipients"].items().map(|u| u["id"].string()));
        ids.map(|id| match self.users.get(&id) {
            Some(user) => format!("@{}", user.username),
            None => id,
        })
        .collect::<Vec<_>>()
        .join(", ")
    }

    fn on_message(&mut self, message: &Value, now: u64) -> Vec<Op> {
        let channel_id = message["channel_id"].string(); // N40-N55
        let message_id = message["id"].snowflake();
        self.add_user(&message["author"]);
        let known = self.channels.contains_key(&channel_id);
        let channel = self.channels.entry(channel_id.clone()).or_insert_with(|| {
            let guild_id = message["guild_id"].opt_string();
            let name = if guild_id.is_some() {
                channel_id.clone()
            } else {
                format!("@{}", message["author"]["username"].string())
            };
            ChannelInfo {
                name,
                guild_id,
                parent_id: None,
                last_message_id: 0,
                kind: u64::from(message["guild_id"].is_null()),
                overwrites: Vec::new(),
            }
        });
        channel.last_message_id = channel.last_message_id.max(message_id);

        let from_me = message["author"]["id"].as_str() == Some(&self.my_id);
        let mention = !from_me && self.counts_as_mention(message, &channel_id, now);
        let read = self.read_states.entry(channel_id.clone()).or_default();
        if from_me {
            // Sending a message acknowledges the channel.
            *read = ReadState {
                last_acked_id: message_id,
                mention_count: 0,
            };
        } else if mention {
            read.mention_count += 1;
        }
        let read = *read;

        let numeric_channel = channel_id.parse().unwrap_or(0);
        let mut ops = Vec::with_capacity(3);
        if !known {
            ops.extend(self.scope(&channel_id, now).map(Op::Scope));
        }
        ops.push(Op::Message {
            channel_id: numeric_channel,
            message_id,
            body: message.clone(),
            mentions_me: mention,
            own_nonce: message["nonce"].opt_string().filter(|_| from_me),
        });
        if from_me || mention {
            ops.push(Op::ReadState {
                channel_id: numeric_channel,
                last_acked_id: read.last_acked_id,
                mention_count: Some(read.mention_count),
            });
        }
        ops
    }

    /// If `text` starts with a `<@&role>` or `<#channel>` tag naming
    /// something known, its readable name and the tag's length.
    fn mention_name(&self, text: &str) -> Option<(String, usize)> {
        let (rest, is_role) = text
            .strip_prefix("<@&")
            .map(|rest| (rest, true))
            .or_else(|| text.strip_prefix("<#").map(|rest| (rest, false)))?;
        let (id, _) = rest.split_once('>')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let name = if is_role {
            format!("@{}", self.role_names.get(id)?)
        } else {
            self.channels.get(id)?.name.clone()
        };
        let tag_len = text.len() - rest.len() + id.len() + 1;
        Some((name, tag_len))
    }
}

const fn is_thread(kind: u64) -> bool {
    matches!(kind, 10..=12) // N84-N87
}

/// Entries of a READY "versioned array" (`{entries, partial, version}`),
/// which older payloads send as a plain array.
fn versioned(value: &Value) -> std::slice::Iter<'_, Value> {
    value.get("entries").unwrap_or(value).items() // N16: READY versioned arrays.
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: u64 = 1 << 60;

    fn ready_with_roles() -> Value {
        json!({
            "user": {"id": "1"},
            "guilds": [{"id": "10", "properties": {"name": "G", "owner_id": "9"},
                "roles": [
                    {"id": "10", "name": "@everyone", "permissions": (perms::VIEW_CHANNEL | perms::READ_MESSAGE_HISTORY | perms::SEND_MESSAGES).to_string()},
                    {"id": "77", "name": "Mods", "permissions": "0"},
                ],
                "channels": [
                    {"id": "100", "name": "general", "type": 0, "last_message_id": "500"},
                    {"id": "101", "name": "secret", "type": 0, "permission_overwrites": [
                        {"id": "10", "type": 0, "allow": "0", "deny": (perms::VIEW_CHANNEL).to_string()},
                        {"id": "77", "type": 0, "allow": (perms::VIEW_CHANNEL).to_string(), "deny": "0"},
                    ]},
                ]}],
            "merged_members": [[{"user_id": "1", "roles": ["77"]}]],
            "private_channels": [{"id": "200", "type": 1, "recipients": [{"id": "2", "username": "bob"}]}],
            "read_state": {"entries": [{"id": "100", "last_message_id": "400", "mention_count": 2}]},
        })
    }

    fn scope_of(ops: &[Op], id: u64) -> Option<&ScopeRecord> {
        ops.iter().find_map(|op| match op {
            Op::Scope(s) if s.channel_id == id => Some(s),
            _ => None,
        })
    }

    #[test]
    fn ready_states_every_scope_with_access() {
        let mut state = State::default();
        let ops = state.apply("READY", &ready_with_roles(), NOW);
        assert_eq!(
            ops[0],
            Op::Baseline {
                account_id: "1".into()
            }
        );
        assert!(scope_of(&ops, 100).unwrap().access.unwrap().history);
        // The role overwrite opens the channel @everyone can't see.
        assert!(scope_of(&ops, 101).unwrap().access.unwrap().view);
        assert_eq!(scope_of(&ops, 200).unwrap().kind, "dm");
        assert!(ops.contains(&Op::ReadState {
            channel_id: 100,
            last_acked_id: 400,
            mention_count: Some(2)
        }));

        // Losing the role revokes the private channel only.
        let ops = state.apply(
            "GUILD_MEMBER_UPDATE",
            &json!({"guild_id": "10", "user": {"id": "1"}, "roles": []}),
            NOW,
        );
        assert!(!scope_of(&ops, 101).unwrap().access.unwrap().view);
        assert!(scope_of(&ops, 100).unwrap().access.unwrap().view);
    }

    #[test]
    fn guild_without_roles_is_unknown_not_denied() {
        let mut state = State::default();
        let ops = state.apply(
            "READY",
            &json!({"user": {"id": "1"}, "guilds": [{"id": "10", "channels": [{"id": "100", "name": "x"}]}]}),
            NOW,
        );
        assert_eq!(scope_of(&ops, 100).unwrap().access, None);
    }

    #[test]
    fn reactions_update_cached_counts() {
        let mut state = State::default();
        state.my_id = "1".into();
        let thumbs = json!({"id": null, "name": "👍"});
        let custom = json!({"id": "9", "name": "blob"});
        let mut body = json!({"id": "5", "reactions": [
            {"emoji": thumbs, "count": 1, "count_details": {"normal": 1, "burst": 0}, "me": false, "me_burst": false}
        ]});
        let event = |state: &mut State, t: &str, d: Value| match state.apply(t, &d, 0).as_slice() {
            [
                Op::Reaction {
                    channel_id: 2,
                    message_id: 5,
                    change,
                },
            ] => change.clone(),
            other => panic!("{other:?}"),
        };
        event(
            &mut state,
            "MESSAGE_REACTION_ADD",
            json!({"channel_id": "2", "message_id": "5", "user_id": "1", "emoji": thumbs}),
        )
        .apply_to(&mut body);
        assert_eq!(body["reactions"][0]["count"], 2);
        assert_eq!(body["reactions"][0]["me"], true);
        event(&mut state, "MESSAGE_REACTION_ADD", json!({"channel_id": "2", "message_id": "5", "user_id": "3", "emoji": custom, "burst": true}))
            .apply_to(&mut body);
        assert_eq!(body["reactions"][1]["count_details"]["burst"], 1);
        assert_eq!(body["reactions"][1]["me_burst"], false);
        event(&mut state, "MESSAGE_REACTION_REMOVE", json!({"channel_id": "2", "message_id": "5", "user_id": "3", "emoji": custom, "burst": true}))
            .apply_to(&mut body);
        assert_eq!(
            body["reactions"].as_array().unwrap().len(),
            1,
            "a reaction at zero disappears"
        );
        event(
            &mut state,
            "MESSAGE_REACTION_REMOVE_EMOJI",
            json!({"channel_id": "2", "message_id": "5", "emoji": thumbs}),
        )
        .apply_to(&mut body);
        assert_eq!(body["reactions"], json!([]));
        event(
            &mut state,
            "MESSAGE_REACTION_REMOVE",
            json!({"channel_id": "2", "message_id": "5", "user_id": "1", "emoji": thumbs}),
        )
        .apply_to(&mut body);
        assert_eq!(
            body["reactions"],
            json!([]),
            "removing an absent reaction is a no-op"
        );
    }

    #[test]
    fn messages_edits_and_deletes_become_ops() {
        let mut state = State::default();
        state.apply("READY", &ready_with_roles(), NOW);
        let ops = state.apply(
            "MESSAGE_CREATE",
            &json!({"id": "600", "channel_id": "100", "guild_id": "10", "author": {"id": "2"}, "mentions": [{"id": "1"}]}),
            NOW,
        );
        assert!(matches!(
            ops[0],
            Op::Message {
                message_id: 600,
                mentions_me: true,
                ..
            }
        ));
        assert!(ops.contains(&Op::ReadState {
            channel_id: 100,
            last_acked_id: 400,
            mention_count: Some(3)
        }));
        let own = state.apply(
            "MESSAGE_CREATE",
            &json!({"id": "601", "channel_id": "100", "guild_id": "10", "author": {"id": "1"}, "nonce": "n1"}),
            NOW,
        );
        assert!(matches!(&own[0], Op::Message { own_nonce: Some(n), .. } if n == "n1"));
        let ops = state.apply(
            "MESSAGE_DELETE_BULK",
            &json!({"channel_id": "100", "ids": ["600", "601"]}),
            NOW,
        );
        assert_eq!(
            ops,
            [Op::MessageDelete {
                channel_id: 100,
                message_ids: vec![600, 601]
            }]
        );
        let gone = state.apply("GUILD_DELETE", &json!({"id": "10"}), NOW);
        assert!(gone.contains(&Op::ScopeGone { channel_id: 101 }));
        assert_eq!(
            state.apply(
                "GUILD_DELETE",
                &json!({"id": "11", "unavailable": true}),
                NOW
            ),
            [Op::ScopeUncertain { guild_id: 11 }]
        );
    }
}
