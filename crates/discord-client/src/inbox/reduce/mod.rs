//! The account state a gateway session keeps current, and the store
//! operations each dispatch implies. Requirement IDs: docs/target/requirements/04-unread-state.md. Pure and Wasm-safe: the native live
//! tools read [`State`] directly, and the inbox store applies the [`Op`]s
//! [`State::apply`] returns. Time is passed in as a snowflake so that
//! nothing here reads a clock.
//! <https://docs.discord.food/topics/read-state>

mod channel;
mod features;
mod guild;
mod member;
mod message;
mod reaction;
mod read_state;
mod ready;
mod recovery;
mod relationship;
mod settings;
mod thread;

use crate::inbox::perms::Overwrite;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

use crate::json::ValueExt;
use settings::Settings;

pub use member::FoundUser;
pub use reaction::Reaction;
pub use read_state::Unread;

/// A change the inbox store applies, in dispatch order, inside one
/// transaction per dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Observed activity for this dispatch and the configured delivery
    /// destinations, recorded in the dispatch's own transaction (C3). Events
    /// for a channel without live history access are dropped.
    Observed {
        events: Vec<crate::inbox::activity::Event>,
        destinations: Vec<String>,
    },
    /// READY started a new session for this account. Access evidence from
    /// earlier sessions no longer counts until a scope is restated.
    Recovery {
        full: bool,
        entries: Vec<(String, String, String)>,
    },
    Baseline {
        account_id: String,
    },
    RequiredAction(Option<String>),
    NotificationItem(crate::inbox::model::NotificationItem),
    SavedMessage {
        channel_id: u64,
        message_id: u64,
        save_data: Value,
        message: Option<Value>,
    },
    BookmarkRemoved {
        channel_id: u64,
        message_id: u64,
    },
    NotificationDeleted(u64),
    NotificationAcknowledged(u64),
    NotificationCompleted(u64),
    Scope(ScopeRecord),
    /// The channel was deleted or its guild left.
    ScopeGone {
        channel_id: u64,
    },
    /// The guild is unavailable: its scopes' access is unknown.
    ScopeUncertain {
        guild_id: u64,
    },
    GuildAvailability {
        guild_id: u64,
        report: Option<crate::inbox::model::UnavailableGuild>,
    },
    Feature(crate::inbox::model::FeatureReadState),
    MentionRoles {
        guild_id: u64,
        roles: Vec<String>,
    },
    FilterAuthor {
        user_id: u64,
        excluded: bool,
    },
    ReactionNotice {
        channel_id: u64,
        message_id: u64,
        notice: Value,
    },
    MentionGone {
        message_id: u64,
    },
    GuildGone {
        guild_id: u64,
    },
    ReadState {
        channel_id: u64,
        last_acked_id: Option<u64>,
        mention_count: Option<u64>,
        flags: Option<u64>,
        last_viewed: Option<u64>,
        pin: Option<i64>,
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
    ReindexMention {
        channel_id: u64,
        message_id: u64,
        now: u64,
    },
    DeletedHead {
        channel_id: u64,
        previous: u64,
        remaining: u64,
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
    PollVote {
        channel_id: u64,
        message_id: u64,
        answer: u64,
        add: bool,
        mine: bool,
    },
    /// A reaction changed on a message; applied only to a cached message.
    Reaction {
        channel_id: u64,
        message_id: u64,
        change: Reaction,
    },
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
    /// A temporary timeout is the only reason send permission is false until this Unix time.
    pub send_after_ms: Option<i64>,
    pub muted: bool,
    pub inbox_visible: bool,
    pub metadata: Value,
    pub mentions_only: bool,
    pub mute_until: Option<u64>,
    pub pin: Option<i64>,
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

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct State {
    my_id: String, // N1-N122: in-memory read state, mutes, mention counts and visibility.
    guild_names: HashMap<String, String>,
    guilds: HashMap<String, GuildAccess>,
    channels: HashMap<String, ChannelInfo>,
    #[serde(default)]
    pending_activity: HashMap<String, PendingActivity>,
    read_states: HashMap<String, ReadState>,
    read_version: Option<u64>,
    #[serde(default)]
    read_markers_complete: bool,
    #[serde(default)]
    settings_version: Option<u64>,
    #[serde(default)]
    complete_settings: bool,
    #[serde(default)]
    private_channels_complete: bool,
    notification_flags: u64,
    nsfw_allowed: Option<bool>,
    features:
        HashMap<String, std::collections::BTreeMap<u8, crate::inbox::model::FeatureReadState>>,
    event_ids: HashMap<String, std::collections::BTreeSet<u64>>,
    /// Notification settings by guild ID; `""` holds the DM settings.
    settings: HashMap<String, Settings>,
    /// The user's own roles by guild ID.
    my_roles: HashMap<String, HashSet<String>>,
    relationships: HashMap<String, u64>,
    #[serde(default)]
    relationship_details: HashMap<String, Value>,
    nicknames: HashMap<String, String>,
    blocked: HashSet<String>,
    ignored: HashSet<String>,
    unavailable: HashSet<String>,
    #[serde(default)]
    missing_deletes: HashSet<String>,
    users: HashMap<String, KnownUser>,
    /// Role ID -> name, across all guilds (snowflakes are globally unique).
    role_names: HashMap<String, String>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct PendingActivity {
    guild: String,
    head: u64,
    pin: Option<i64>,
}

/// What a guild's permissions depend on besides channel overwrites.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct GuildAccess {
    #[serde(default)]
    own_member: Value,
    default_notifications: Option<u64>,
    nsfw_level: Option<u64>,
    #[serde(default)]
    nsfw: Option<bool>,
    owner_id: String, // N80-N97
    /// Role ID -> permission bits; the guild ID is @everyone.
    roles: HashMap<String, u64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Discord supplies independent channel, thread and message request flags"
)]
struct ChannelInfo {
    /// `#name` for guild channels, `@user` for DMs.
    name: String, // N88-N90
    guild_id: Option<String>,
    /// Category of a channel, or channel of a thread.
    parent_id: Option<String>,
    last_message_id: u64,
    kind: u64,
    overwrites: Vec<Overwrite>,
    pin: Option<i64>,
    #[serde(default)]
    voice_members: Option<channel::voice::Roster>,
    joined: bool,
    archived: bool,
    locked: bool,
    message_request: bool,
    recipients: Vec<String>,
    explicit_name: bool,
    last_create: u64,
    #[serde(default)]
    observations: channel::observations::Observations,
    #[serde(default)]
    metadata: Value,
    spam: bool,
    member: Value,
}

impl ChannelInfo {
    fn hidden_from_list(&self) -> bool {
        self.metadata["flags"]
            .as_u64()
            .is_some_and(|flags| flags & ((1 << 7) | (1 << 9)) != 0)
    }

    fn obfuscated(&self) -> bool {
        self.metadata["flags"]
            .as_u64()
            .is_some_and(|flags| flags & (1 << 17) != 0)
    }

    fn is_spam(&self) -> bool {
        self.spam
            || self.metadata["flags"]
                .as_u64()
                .is_some_and(|flags| flags & (1 << 5) != 0)
    }
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct ReadState {
    last_acked_id: Option<u64>, // N1-N20
    mention_count: Option<u64>,
    flags: Option<u64>,
    last_viewed: Option<u64>,
    pin: Option<i64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct KnownUser {
    username: String,
    display_name: Option<String>,
}

impl State {
    /// Applies a gateway dispatch at instant `now` and returns what the
    /// inbox store has to change.
    pub fn apply(&mut self, event: &str, data: &Value, now: u64) -> Vec<Op> {
        let mut ops = match event {
            "READY_SUPPLEMENTAL" => self.on_supplemental(data, now),
            "READY" => self.on_ready(data, now),
            "GUILD_CREATE" => self.on_guild_create(data, now),
            "DELETED_ENTITY_IDS" => self.reconcile_entities(data, now),
            "USER_REQUIRED_ACTION_UPDATE" => data
                .get("required_action")
                .into_iter()
                .filter(|v| v.is_null() || v.is_string())
                .map(|v| Op::RequiredAction(v.opt_string()))
                .collect(),
            "USER_UPDATE" => self.on_user_update(data, now),
            "GUILD_UPDATE" => self.on_guild_update(data, now),
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => self.on_role_update(data, now),
            "GUILD_ROLE_DELETE" => self.on_role_delete(data, now),
            "CHANNEL_INFO"
            | "CHANNEL_STATUSES"
            | "CHANNEL_MEMBER_COUNT_UPDATE"
            | "VOICE_CHANNEL_STATUS_UPDATE"
            | "VOICE_CHANNEL_START_TIME_UPDATE" => self.on_channel_info(event, data, now),
            "STAGE_INSTANCE_CREATE" | "STAGE_INSTANCE_UPDATE" | "STAGE_INSTANCE_DELETE" => {
                self.stage_changed(event, data, now)
            }
            "EMBEDDED_ACTIVITY_UPDATE_V2" => self.activity_changed(data, now),
            "VOICE_STATE_UPDATE" => self.voice_update(data, now),
            "CALL_CREATE" | "CALL_UPDATE" | "CALL_DELETE" => self.on_call(event, data, now),
            "CHANNEL_RECIPIENT_ADD" | "CHANNEL_RECIPIENT_REMOVE" => {
                self.recipient_change(event, data, now)
            }
            "THREAD_CREATE" => self.on_thread_create(data, now),
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_UPDATE" => {
                self.on_channel_update(data, now)
            }
            "THREAD_MEMBER_UPDATE" | "THREAD_MEMBERS_UPDATE" => {
                self.on_thread_members(event, data, now)
            }
            "GUILD_MEMBER_REMOVE" if data["user"]["id"].as_str() == Some(&self.my_id) => {
                self.leave_guild(&data["guild_id"].string())
            }
            "THREAD_LIST_SYNC" => self.on_thread_list_sync(data, now),
            "CHANNEL_DELETE" | "THREAD_DELETE" => self.on_channel_delete(data, now),
            "GUILD_DELETE" => self.on_guild_delete(data),
            // In large guilds Discord sends new message IDs this way instead
            // of MESSAGE_CREATE.
            "CHANNEL_PINS_ACK" => self.on_pin_ack(data),
            "CHANNEL_PINS_UPDATE" | "CHANNEL_UPDATE_PARTIAL" => self.on_head(data, now),
            "PASSIVE_UPDATE_V1" | "PASSIVE_UPDATE_V2" | "CHANNEL_UNREAD_UPDATE" => {
                self.on_passive_update(data, now)
            }
            "NOTIFICATION_SETTINGS_UPDATE" => self.on_notifications(data, now),
            "USER_GUILD_SETTINGS_UPDATE" => self.on_settings_update(data, now),
            "GUILD_MEMBER_ADD" | "GUILD_MEMBER_UPDATE" => self.on_member_update(data, now),
            "GUILD_MEMBERS_CHUNK" => {
                self.members_changed(&data["guild_id"].string(), &data["members"], now)
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
                self.on_relationship_add(data, event == "RELATIONSHIP_ADD")
            }
            "RELATIONSHIP_REMOVE" => self.on_relationship_remove(data),
            "MESSAGE_CREATE" => self.on_message(data, now),
            "MESSAGE_UPDATE" => self.on_message_update(data, now),
            "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK" => self.on_message_delete(data),
            "MESSAGE_POLL_VOTE_ADD" | "MESSAGE_POLL_VOTE_REMOVE" => self.on_vote(event, data),
            "MESSAGE_REACTION_ADD_MANY"
            | "MESSAGE_REACTION_ADD"
            | "MESSAGE_REACTION_REMOVE"
            | "MESSAGE_REACTION_REMOVE_EMOJI"
            | "MESSAGE_REACTION_REMOVE_ALL" => self.on_reaction(event, data),
            "SAVED_MESSAGE_CREATE" => Self::on_saved_message(data),
            "SAVED_MESSAGE_DELETE" => vec![Op::BookmarkRemoved {
                channel_id: data["channel_id"].snowflake(),
                message_id: data["message_id"].snowflake(),
            }],
            "REACTION_NOTIFICATION_SENT" => self.reaction_notice(data),
            "RECENT_MENTION_DELETE" => vec![Op::MentionGone {
                message_id: data["message_id"].snowflake(),
            }],
            "GUILD_FEATURE_ACK" | "USER_NON_CHANNEL_ACK" => self.on_feature_ack(data),
            "MESSAGE_ACK" if data["ack_type"].as_u64().unwrap_or(0) != 0 => {
                self.on_feature_ack(data)
            }
            "GUILD_SCHEDULED_EVENT_CREATE" | "GUILD_SCHEDULED_EVENT_DELETE" => {
                self.on_scheduled_event(event, data)
            }
            "NOTIFICATION_CENTER_ITEM_CREATE" => self.on_notification_item(data),
            "NOTIFICATION_CENTER_ITEM_DELETE" if data["user_id"].as_str() == Some(&self.my_id) => {
                data["id"]
                    .as_str()
                    .and_then(|v| v.parse().ok())
                    .map(Op::NotificationDeleted)
                    .into_iter()
                    .collect()
            }
            "NOTIFICATION_CENTER_ITEMS_ACK" => data["id"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .map(Op::NotificationAcknowledged)
                .into_iter()
                .collect(),
            "NOTIFICATION_CENTER_ITEM_COMPLETED" => data["item_enum"]
                .as_u64()
                .map(Op::NotificationCompleted)
                .into_iter()
                .collect(),
            "MESSAGE_ACK" => self.on_ack(data),
            _ => Vec::new(),
        };
        if matches!(
            event,
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "CHANNEL_DELETE" | "READY_SUPPLEMENTAL"
        ) {
            ops.extend(self.refresh_requests());
        }
        if event == "READY" || event == "READY_SUPPLEMENTAL" {
            for (id, roles) in &self.my_roles {
                if let Ok(guild_id) = id.parse() {
                    ops.push(Op::MentionRoles {
                        guild_id,
                        roles: roles.iter().cloned().collect(),
                    });
                }
            }
        } else if matches!(
            event,
            "GUILD_MEMBER_ADD"
                | "GUILD_MEMBER_UPDATE"
                | "GUILD_UPDATE"
                | "GUILD_MEMBERS_CHUNK"
                | "GUILD_CREATE"
                | "DELETED_ENTITY_IDS"
                | "GUILD_ROLE_DELETE"
                | "PASSIVE_UPDATE_V1"
                | "PASSIVE_UPDATE_V2"
        ) {
            let guild = if matches!(event, "GUILD_CREATE" | "GUILD_UPDATE") {
                &data["id"]
            } else {
                &data["guild_id"]
            };
            if let Some(id) = guild.as_str()
                && let Some(roles) = self.my_roles.get(id)
            {
                ops.push(Op::MentionRoles {
                    guild_id: guild.snowflake(),
                    roles: roles.iter().cloned().collect(),
                });
            }
        }
        if event == "READY" {
            for id in self.blocked.union(&self.ignored) {
                if let Ok(user_id) = id.parse() {
                    ops.push(Op::FilterAuthor {
                        user_id,
                        excluded: true,
                    });
                }
            }
        } else if matches!(
            event,
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" | "RELATIONSHIP_REMOVE"
        ) && let Some(id) = data["id"].as_str()
        {
            ops.extend(
                self.scopes(
                    self.channels
                        .iter()
                        .filter(|(_, c)| {
                            c.guild_id.is_none()
                                && c.recipients.iter().any(|recipient| recipient == id)
                        })
                        .map(|(key, _)| key.as_str()),
                    now,
                ),
            );
            ops.push(Op::FilterAuthor {
                user_id: data["id"].snowflake(),
                excluded: self.blocked.contains(id) || self.ignored.contains(id),
            });
        }
        for op in &ops {
            if let Op::Scope(scope) = op
                && scope.access.is_some_and(|g| !g.view || !g.history)
            {
                let id = scope.channel_id.to_string();
                self.read_states.remove(&id);
                if let Some(c) = self.channels.get_mut(&id) {
                    c.observations.clear();
                    c.voice_members = None;
                }
            }
        }
        self.discard_unverified_sessions(&ops);
        ops
    }

    fn on_user_update(&mut self, user: &Value, now: u64) -> Vec<Op> {
        if user["id"].as_str() != Some(&self.my_id) {
            return Vec::new();
        }
        self.add_user(user);
        if user.get("nsfw_allowed").is_some() && self.nsfw_allowed != user["nsfw_allowed"].as_bool()
        {
            self.nsfw_allowed = user["nsfw_allowed"].as_bool();
            return self.scopes(self.channels.keys().map(String::as_str), now);
        }
        Vec::new()
    }

    pub fn my_id(&self) -> &str {
        &self.my_id
    }
}

impl ReadState {
    fn op(self, id: &str) -> Op {
        Op::ReadState {
            channel_id: id.parse().unwrap_or(0),
            last_acked_id: self.last_acked_id,
            mention_count: self.mention_count,
            flags: self.flags,
            last_viewed: self.last_viewed,
            pin: self.pin,
        }
    }
}

#[cfg(test)]
mod tests;
