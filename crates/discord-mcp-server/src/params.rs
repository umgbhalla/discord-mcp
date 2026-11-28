//! Tool inputs and the object wrappers around list outputs (structured tool
//! output must be a JSON object). Doc comments become the schema
//! descriptions the model reads.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use discord_client::search_bound;

use discord_client::{self as discord, FoundUser, Unread};

#[derive(Deserialize, JsonSchema)]
pub struct ChannelsParams {
    /// Server (guild) ID from `discord_list_guilds`.
    pub guild_id: String,
    /// Only channels whose name contains this (case-insensitive), with their category.
    pub query: Option<String>,
    /// Exact channel ID.
    pub channel_id: Option<String>,
    /// Channel kind, such as text, voice, forum, or category.
    pub kind: Option<String>,
    /// Exact Discord channel type.
    #[serde(rename = "type")]
    pub channel_type: Option<u64>,
    /// Channel order, default sidebar.
    pub order: Option<ChannelOrder>,
}

impl ChannelsParams {
    pub fn listing(&self, channels: Vec<Value>) -> Channels {
        let display = discord::sidebar_order(&channels, self.query.as_deref());
        let mut by_id: HashMap<_, _> = channels
            .into_iter()
            .filter_map(|raw| Some((raw["id"].as_str()?.to_owned(), raw)))
            .collect();
        let mut channels: Vec<_> = display
            .into_iter()
            .filter_map(|channel| by_id.remove(&channel.id).map(ChannelDetails::from))
            .collect();
        channels.retain(|row| {
            self.channel_id
                .as_ref()
                .is_none_or(|id| same_id(id, &row.channel.id))
                && self
                    .kind
                    .as_ref()
                    .is_none_or(|kind| kind == row.channel.kind)
                && self.channel_type.is_none_or(|kind| row.raw["type"] == kind)
        });
        match self.order {
            None | Some(ChannelOrder::Sidebar) => {}
            Some(ChannelOrder::Position) => channels.sort_by_key(|row| {
                (
                    row.raw["position"].as_i64(),
                    row.channel.id.parse::<u64>().ok(),
                )
            }),
            Some(ChannelOrder::Name) => channels.sort_by_cached_key(|row| {
                (
                    row.channel.name.to_lowercase(),
                    row.channel.id.parse::<u64>().ok(),
                )
            }),
        }
        Channels { channels }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChannelOrder {
    Sidebar,
    Position,
    Name,
}

#[derive(Deserialize, JsonSchema)]
pub struct DmsParams {
    /// Max conversations to return, most recently active first. Default 50.
    pub limit: Option<usize>,
}

impl DmsParams {
    pub fn listing(&self, mut channels: Vec<Value>) -> Dms {
        channels.sort_by_cached_key(|raw| {
            Reverse(
                raw["last_message_id"]
                    .as_str()
                    .and_then(|id| id.parse::<u64>().ok()),
            )
        });
        Dms {
            dms: channels
                .into_iter()
                .take(self.limit.unwrap_or(50))
                .map(|raw| DmDetails {
                    channel: discord::Dm::from(&raw),
                    recipient_details: raw["recipients"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(discord::User::from)
                        .collect(),
                    raw,
                })
                .collect(),
        }
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct ReadParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    /// 1-100, default 50.
    pub limit: Option<u64>,
    /// Only messages before this message ID (page backwards).
    pub before: Option<String>,
    /// Only messages after this message ID.
    pub after: Option<String>,
    /// Messages around this message ID (for context of a search hit).
    pub around: Option<String>,
    /// Results in ascending (default) or descending chronological order.
    pub order: Option<SortOrder>,
}

impl ReadParams {
    pub fn query(&self) -> QueryPairs {
        query_pairs([
            ("limit", json!(self.limit.unwrap_or(50).clamp(1, 100))),
            ("before", json!(self.before)),
            ("after", json!(self.after)),
            ("around", json!(self.around)),
        ])
    }

    pub fn newest_first(&self) -> bool {
        matches!(self.order, Some(SortOrder::Desc))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum StringFilter {
    One(String),
    Many(Vec<String>),
}

impl StringFilter {
    fn values(&self) -> &[String] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
        }
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Asc,
    Desc,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSort {
    Timestamp,
    Relevance,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchTerm {
    /// Text in this tokenized term, up to 1024 characters.
    pub text: String,
    /// Maximum words to skip between tokens (0–100, default 2).
    pub slop: Option<u8>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchParams {
    /// Search a whole server. Give this or `channel_id`.
    pub guild_id: Option<String>,
    /// Search one channel, thread or DM.
    pub channel_id: Option<String>,
    /// Additional channels when `guild_id` is supplied. Up to 500 channel IDs in total.
    pub channel_ids: Option<Vec<String>>,
    /// Text to search for, up to 1024 characters.
    pub content: Option<String>,
    /// Alternate tokenized terms. Up to 100 terms.
    pub contents: Option<Vec<SearchTerm>>,
    /// Maximum words to skip between matching tokens (0–100, default 2).
    pub slop: Option<u8>,
    /// User IDs of the authors. One ID or up to 100 IDs.
    pub author_id: Option<StringFilter>,
    /// Discord author types: user, bot, webhook. Prefix with - to exclude.
    pub author_type: Option<Vec<String>>,
    /// Filter by link, embed, file, image, video, sound, sticker, poll or snapshot. Prefix with - to exclude.
    pub has: Option<StringFilter>,
    /// Mentioned users. One ID or up to 100 IDs, with "me" for the authenticated user.
    pub mentions: Option<StringFilter>,
    pub mention_everyone: Option<bool>,
    pub mentions_role_id: Option<Vec<String>>,
    pub replied_to_user_id: Option<Vec<String>>,
    pub replied_to_message_id: Option<Vec<String>>,
    pub embed_type: Option<Vec<String>>,
    pub embed_provider: Option<Vec<String>>,
    pub link_hostname: Option<Vec<String>>,
    pub attachment_filename: Option<Vec<String>>,
    pub attachment_extension: Option<Vec<String>>,
    /// Command ID, supplied together with `command_name`.
    pub command_id: Option<String>,
    /// Command name, supplied together with `command_id`.
    pub command_name: Option<String>,
    /// Only messages before this date (YYYY-MM-DD or RFC 3339) or message ID.
    pub before: Option<String>,
    /// Only messages after this date (YYYY-MM-DD or RFC 3339) or message ID.
    pub after: Option<String>,
    /// Only pinned (true) or unpinned (false) messages.
    pub pinned: Option<bool>,
    /// Maximum hits per page, 1–25, default 25.
    pub limit: Option<u64>,
    /// Zero-based result offset, up to 9975.
    pub offset: Option<u32>,
    pub sort_by: Option<SearchSort>,
    pub sort_order: Option<SortOrder>,
    /// Include eligible NSFW channels (default false).
    pub include_nsfw: Option<bool>,
}

type QueryPairs = Vec<(&'static str, String)>;

impl SearchParams {
    /// Prepare query pairs before resolving a channel's guild or the current user ID.
    /// The caller must replace a mention of "me" and add the single channel filter for a guild.
    ///
    /// # Errors
    /// Returns an error if a filter is invalid or exceeds its limit.
    pub fn query(&self) -> Result<QueryPairs, String> {
        let channels = self.channel_ids.as_deref().unwrap_or_default();
        if (self.guild_id.is_none() && self.channel_id.is_none())
            || (self.guild_id.is_none() && !channels.is_empty())
        {
            return Err(
                "Search needs guild_id or channel_id. channel_ids requires guild_id".into(),
            );
        }
        let author = self
            .author_id
            .as_ref()
            .map_or(&[][..], StringFilter::values);
        let mentions = self.mentions.as_ref().map_or(&[][..], StringFilter::values);
        let has = self.has.as_ref().map_or(&[][..], StringFilter::values);
        for (name, values, limit) in [
            (
                "channel_id",
                channels,
                500 - usize::from(self.channel_id.is_some()),
            ),
            ("author_id", author, 100),
            ("mentions", mentions, 100),
            (
                "mentions_role_id",
                self.mentions_role_id.as_deref().unwrap_or_default(),
                100,
            ),
            (
                "replied_to_user_id",
                self.replied_to_user_id.as_deref().unwrap_or_default(),
                100,
            ),
            (
                "replied_to_message_id",
                self.replied_to_message_id.as_deref().unwrap_or_default(),
                100,
            ),
        ] {
            check_max(name, values.len(), limit)?;
            for value in values {
                if name != "mentions" || value != "me" {
                    discord_id(value, name)?;
                }
            }
        }
        check_text(self.content.as_deref(), "content", 1024)?;
        check_text(self.command_name.as_deref(), "command_name", 32)?;
        if self.command_name.is_some() != self.command_id.is_some() {
            return Err("Supply command_id and command_name together".into());
        }
        if let Some(id) = self.command_id.as_deref() {
            discord_id(id, "command_id")?;
        }
        let contents = self.contents.as_deref().unwrap_or_default();
        check_max("contents", contents.len(), 100)?;
        let mut terms = Vec::with_capacity(contents.len());
        for term in contents {
            let slop = term.slop.unwrap_or(2);
            check_max("contents slop", usize::from(slop), 100)?;
            check_text(Some(&term.text), "contents text", 1024)?;
            terms.push(format!("{slop}|{}", term.text));
        }
        check_max("slop", usize::from(self.slop.unwrap_or(0)), 100)?;
        for (name, values, max) in [
            (
                "embed_provider",
                self.embed_provider.as_deref().unwrap_or_default(),
                256,
            ),
            (
                "link_hostname",
                self.link_hostname.as_deref().unwrap_or_default(),
                256,
            ),
            (
                "attachment_filename",
                self.attachment_filename.as_deref().unwrap_or_default(),
                1024,
            ),
            (
                "attachment_extension",
                self.attachment_extension.as_deref().unwrap_or_default(),
                256,
            ),
        ] {
            check_max(name, values.len(), 100)?;
            for value in values {
                check_text(Some(value), name, max)?;
            }
        }
        let before = self.before.as_deref().map(search_bound).transpose()?;
        let after = self.after.as_deref().map(search_bound).transpose()?;
        let mut pairs = query_pairs([
            ("limit", json!(self.limit.map(|n| n.clamp(1, 25)))),
            ("offset", json!(self.offset.unwrap_or_default().min(9975))),
            ("max_id", json!(before)),
            ("min_id", json!(after)),
            (
                "sort_by",
                json!(self.sort_by.as_ref().unwrap_or(&SearchSort::Timestamp)),
            ),
            (
                "sort_order",
                json!(self.sort_order.as_ref().unwrap_or(&SortOrder::Desc)),
            ),
            ("content", json!(self.content)),
            ("slop", json!(self.slop)),
            ("mention_everyone", json!(self.mention_everyone)),
            ("pinned", json!(self.pinned)),
            ("include_nsfw", json!(self.include_nsfw)),
            ("command_id", json!(self.command_id)),
            ("command_name", json!(self.command_name)),
        ]);
        for (key, values) in [
            ("channel_id", channels),
            ("author_id", author),
            ("mentions", mentions),
            ("has", has),
            ("contents", &terms),
            (
                "author_type",
                self.author_type.as_deref().unwrap_or_default(),
            ),
            (
                "mentions_role_id",
                self.mentions_role_id.as_deref().unwrap_or_default(),
            ),
            (
                "replied_to_user_id",
                self.replied_to_user_id.as_deref().unwrap_or_default(),
            ),
            (
                "replied_to_message_id",
                self.replied_to_message_id.as_deref().unwrap_or_default(),
            ),
            ("embed_type", self.embed_type.as_deref().unwrap_or_default()),
            (
                "embed_provider",
                self.embed_provider.as_deref().unwrap_or_default(),
            ),
            (
                "link_hostname",
                self.link_hostname.as_deref().unwrap_or_default(),
            ),
            (
                "attachment_filename",
                self.attachment_filename.as_deref().unwrap_or_default(),
            ),
            (
                "attachment_extension",
                self.attachment_extension.as_deref().unwrap_or_default(),
            ),
        ] {
            pairs.extend(values.iter().map(|value| (key, value.clone())));
        }
        Ok(pairs)
    }
}

fn query_pairs(values: impl IntoIterator<Item = (&'static str, Value)>) -> QueryPairs {
    values
        .into_iter()
        .filter_map(|(key, value)| match value {
            Value::Null => None,
            Value::String(text) => Some((key, text)),
            _ => Some((key, value.to_string())),
        })
        .collect()
}

fn check_text(text: Option<&str>, field: &str, max: usize) -> Result<(), String> {
    if text.is_some_and(|value| value.chars().count() > max) {
        return Err(format!("{field} must contain at most {max} characters"));
    }
    Ok(())
}

fn check_max(field: &str, value: usize, max: usize) -> Result<(), String> {
    if value > max {
        return Err(format!("{field} exceeds its maximum of {max}"));
    }
    Ok(())
}

#[derive(Deserialize, JsonSchema)]
pub struct SendParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    /// Message text, Discord markdown, max 2000 characters. May be empty when sending files.
    pub content: String,
    /// Message ID to reply to.
    pub reply_to: Option<String>,
    /// Local file paths to attach (max 10).
    pub files: Option<Vec<String>>,
}

#[derive(Deserialize, JsonSchema)]
pub struct EditParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    pub message_id: String,
    /// New message text, max 2000 characters.
    pub content: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct MessageParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    pub message_id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReactParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    pub message_id: String,
    /// Unicode emoji, or custom emoji as name:id.
    pub emoji: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct DmParams {
    /// The other user's ID.
    pub user_id: String,
}

#[derive(Serialize, JsonSchema)]
pub struct DmChannel {
    /// Discord's private channel object for the existing DM with that user.
    pub channel: Value,
}

#[derive(Deserialize, JsonSchema)]
pub struct BansParams {
    /// Server (guild) ID. Needs ban permission.
    pub guild_id: String,
    /// Bans before this user ID.
    pub before: Option<String>,
    /// Bans after this user ID.
    pub after: Option<String>,
    /// Bans per page (1–1000, default 100).
    pub limit: Option<u16>,
}

#[derive(Serialize, JsonSchema)]
pub struct Bans {
    /// Discord's ban objects: the user and the reason.
    pub bans: Vec<Value>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AuditLogParams {
    /// Server (guild) ID. Needs audit log permission.
    pub guild_id: String,
    /// Entries before this entry ID.
    pub before: Option<String>,
    /// Entries after this entry ID.
    pub after: Option<String>,
    /// Entries per page (1–100, default 50).
    pub limit: Option<u8>,
    /// Only actions by this user.
    pub user_id: Option<String>,
    /// Only actions on this target.
    pub target_id: Option<String>,
    /// Only this audit log action type.
    pub action_type: Option<u16>,
}

#[derive(Serialize, JsonSchema)]
pub struct AuditLog {
    /// Discord's audit log: entries, users, webhooks, threads, integrations.
    pub audit_log: Value,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReactionUsersParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    pub message_id: String,
    /// Unicode emoji, or a custom emoji as `name:id` or `<:name:id>`.
    pub emoji: String,
    /// true: only super reactions; false: only normal ones. Default normal.
    pub burst: Option<bool>,
    /// Start after this user ID.
    pub after: Option<String>,
    /// Users per page (1–100, default 25).
    pub limit: Option<u8>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PollVotersParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    /// The poll's message ID.
    pub message_id: String,
    pub answer_id: u64,
    /// Start after this user ID.
    pub after: Option<String>,
    /// Users per page (1–100, default 25).
    pub limit: Option<u8>,
}

#[derive(Serialize, JsonSchema)]
pub struct UserList {
    pub users: Vec<discord::User>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RolesParams {
    /// Server (guild) ID.
    pub guild_id: String,
    /// Also return how many members hold each role. Default false.
    pub with_member_counts: Option<bool>,
}

#[derive(Serialize, JsonSchema)]
pub struct Roles {
    /// Discord's role objects: name, color, position, permissions, flags.
    pub roles: Vec<Value>,
    /// Members per role ID, when requested.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub member_counts: std::collections::BTreeMap<String, u64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MemberParams {
    /// Server (guild) ID.
    pub guild_id: String,
    /// The member's user ID. Omit for the account's own membership.
    pub user_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct Member {
    /// Discord's guild member object: nick, roles, join date, avatar, flags.
    pub member: Value,
}

#[derive(Deserialize, JsonSchema)]
pub struct GuildParams {
    /// Server (guild) ID.
    pub guild_id: String,
    /// Include approximate member and presence counts. Default false.
    pub with_counts: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ChannelParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct PinsParams {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    /// Previous page's `next_cursor` (a pin timestamp).
    pub before: Option<String>,
    /// Pins per page (1–50, default 50).
    pub limit: Option<u64>,
}

impl PinsParams {
    pub fn limit(&self) -> u8 {
        u8::try_from(self.limit.unwrap_or(50).clamp(1, 50)).unwrap_or(50)
    }

    pub fn query(&self) -> QueryPairs {
        query_pairs([
            ("limit", json!(self.limit())),
            ("before", json!(self.before)),
        ])
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct MentionsParams {
    /// Only mentions in this server.
    pub guild_id: Option<String>,
    /// Page back: only mentions before this message ID.
    pub before: Option<String>,
    /// 1-100, default 25.
    pub limit: Option<u64>,
    /// Include role mentions (default true).
    pub roles: Option<bool>,
    /// Include @everyone mentions (default true).
    pub everyone: Option<bool>,
}

impl MentionsParams {
    pub fn query(&self) -> QueryPairs {
        query_pairs([
            ("limit", json!(self.limit.unwrap_or(25).clamp(1, 100))),
            ("roles", json!(self.roles.unwrap_or(true))),
            ("everyone", json!(self.everyone.unwrap_or(true))),
            ("guild_id", json!(self.guild_id)),
            ("before", json!(self.before)),
        ])
    }
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadSort {
    LastMessageTime,
    ArchiveTime,
    Relevance,
    CreationTime,
}

#[derive(Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TagSetting {
    MatchSome,
    MatchAll,
}

#[derive(Deserialize, JsonSchema)]
pub struct ThreadsParams {
    /// Forum or text channel ID.
    pub channel_id: String,
    /// Only threads whose title matches this.
    pub query: Option<String>,
    /// true: only archived, false: only active. Default both.
    pub archived: Option<bool>,
    /// Zero-based result offset, up to 9975.
    pub offset: Option<u32>,
    /// Number of results, 1–25, default 25.
    pub limit: Option<u64>,
    pub sort_by: Option<ThreadSort>,
    pub sort_order: Option<SortOrder>,
    /// Forum tag IDs, up to 20.
    pub tag: Option<Vec<String>>,
    pub tag_setting: Option<TagSetting>,
    pub slop: Option<u8>,
    /// When sorting by `creation_time`, page before this thread ID.
    pub max_id: Option<String>,
    /// When sorting by `creation_time`, page after this thread ID.
    pub min_id: Option<String>,
}

impl ThreadsParams {
    /// # Errors
    /// Returns an error for invalid bounds, tags or search text.
    pub fn query(&self) -> Result<QueryPairs, String> {
        let tags = self.tag.as_deref().unwrap_or_default();
        check_max("tag", tags.len(), 20)?;
        check_max("slop", usize::from(self.slop.unwrap_or(0)), 100)?;
        check_text(self.query.as_deref(), "query", 100)?;
        for tag in tags {
            discord_id(tag, "tag")?;
        }
        for (id, name) in [
            (self.max_id.as_deref(), "max_id"),
            (self.min_id.as_deref(), "min_id"),
        ] {
            if let Some(value) = id {
                discord_id(value, name)?;
            }
        }
        let seek = self.max_id.is_some() || self.min_id.is_some();
        if seek
            && (self.offset.is_some()
                || self
                    .sort_by
                    .as_ref()
                    .is_some_and(|sort| !matches!(sort, ThreadSort::CreationTime)))
        {
            return Err(
                "max_id and min_id require creation_time order and cannot be combined with offset"
                    .into(),
            );
        }
        let sort_by = self
            .sort_by
            .as_ref()
            .or(seek.then_some(&ThreadSort::CreationTime));
        let mut pairs = query_pairs([
            ("limit", json!(self.limit.unwrap_or(25).clamp(1, 25))),
            ("offset", json!(self.offset.map(|n| n.min(9975)))),
            ("sort_by", json!(sort_by)),
            ("sort_order", json!(self.sort_order)),
            ("name", json!(self.query)),
            ("archived", json!(self.archived)),
            ("tag_setting", json!(self.tag_setting)),
            ("slop", json!(self.slop)),
            ("max_id", json!(self.max_id)),
            ("min_id", json!(self.min_id)),
        ]);
        pairs.extend(tags.iter().map(|value| ("tag", value.clone())));
        Ok(pairs)
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct UnreadParams {
    /// Include muted servers and channels (default false; muted ones with mentions are always shown).
    include_muted: Option<bool>,
    /// Max channels, 0–1000, default 30.
    limit: Option<usize>,
    /// Include only conversations with an unread mention.
    mentions_only: Option<bool>,
    /// Include only DMs and group DMs.
    dms_only: Option<bool>,
}

impl UnreadParams {
    pub fn include_muted(&self) -> bool {
        self.include_muted.unwrap_or_default()
    }

    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(30).min(1000)
    }

    pub fn keeps(&self, guild: Option<&str>, mentions: impl Into<Option<u64>>) -> bool {
        (!self.dms_only.unwrap_or_default() || guild.is_none())
            && (!self.mentions_only.unwrap_or_default()
                || mentions.into().is_some_and(|count| count > 0))
    }

    pub fn priority(mentions: Option<u64>) -> Reverse<u64> {
        Reverse(mentions.unwrap_or_default())
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindUserParams {
    /// Username, display name or nickname to match.
    pub query: String,
    /// Also search this server's members (needed for people you share no DM with).
    pub guild_id: Option<String>,
    /// Limit returned matches, default 25. Defaults to `member_limit` for a guild-only lookup.
    pub limit: Option<u64>,
    /// Native stdio only. Search just this guild's members and request up to this many matches (1–100).
    pub member_limit: Option<u8>,
}

impl FindUserParams {
    /// Whether the lookup asks for a guild member search (Gateway only).
    pub fn searches_members(&self) -> bool {
        self.guild_id.is_some()
    }

    pub fn results(&self, users: Vec<FoundUser>) -> Users {
        let query = self.query.to_lowercase();
        let mut ranked: Vec<_> = users
            .into_iter()
            .filter_map(|user| {
                let id = user.id.parse::<u64>().ok().filter(|id| *id != 0)?;
                let score = [
                    Some(user.username.as_str()),
                    user.display_name.as_deref(),
                    user.nick.as_deref(),
                ]
                .into_iter()
                .flatten()
                .filter_map(|name| {
                    let name = name.to_lowercase();
                    if name == query {
                        Some(0_u8)
                    } else if name.starts_with(&query) {
                        Some(1)
                    } else if name.contains(&query) {
                        Some(2)
                    } else {
                        None
                    }
                })
                .min()?;
                Some((score, id, user))
            })
            .collect();
        ranked.sort_by_key(|(score, id, _)| (*score, *id));
        let mut seen = HashSet::new();
        let limit = self
            .limit
            .unwrap_or_else(|| self.member_limit.map_or(25, u64::from));
        let users = ranked
            .into_iter()
            .filter_map(|(_, id, user)| seen.insert(id).then_some(user))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .collect();
        Users { users }
    }
}

/// Projects a user and any supplied guild nickname into the find-user result.
pub fn found_user(user: &Value, nick: Option<&str>) -> Option<FoundUser> {
    Some(FoundUser {
        id: user["id"].as_str()?.to_owned(),
        username: user["username"].as_str()?.to_owned(),
        display_name: user["global_name"].as_str().map(str::to_owned),
        nick: nick.map(str::to_owned),
    })
}

#[derive(Serialize, JsonSchema)]
pub struct Guilds {
    pub guilds: Vec<GuildDetails>,
}

#[derive(Serialize, JsonSchema)]
pub struct GuildDetails {
    #[serde(flatten)]
    guild: discord::Guild,
    /// Discord's user guild object, including icon, features, permission bits and requested counts.
    raw: Value,
}

impl From<Value> for GuildDetails {
    fn from(raw: Value) -> Self {
        Self {
            guild: discord::Guild::from(&raw),
            raw,
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct Channels {
    pub channels: Vec<ChannelDetails>,
}

#[derive(Serialize, JsonSchema)]
pub struct ChannelDetails {
    #[serde(flatten)]
    channel: discord::Channel,
    /// Discord's channel object, including account-specific and unknown fields.
    raw: Value,
}

impl From<Value> for ChannelDetails {
    fn from(raw: Value) -> Self {
        let mut channel = discord::Channel::from(&raw);
        channel.topic = raw["topic"]
            .as_str()
            .filter(|topic| !topic.is_empty())
            .map(str::to_owned);
        Self { channel, raw }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct Dms {
    pub dms: Vec<DmDetails>,
}

#[derive(Serialize, JsonSchema)]
pub struct DmDetails {
    #[serde(flatten)]
    channel: discord::Dm,
    /// Recipient IDs, usernames and display names when Discord supplies them.
    recipient_details: Box<[discord::User]>,
    /// Discord's private channel object: group owner and icon, message
    /// request and spam markers, and unknown additions.
    raw: Value,
}

#[derive(Serialize, JsonSchema)]
pub struct Messages {
    pub messages: Vec<discord::Message>,
}

#[derive(Serialize, JsonSchema)]
pub struct PinPage {
    pub messages: Vec<discord::Message>,
    /// Pin timestamps keyed by message ID when supplied by Discord. Omitted
    /// when empty, so it is optional in the advertised schema (`default`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pinned_at: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
}

impl PinPage {
    /// # Errors
    /// Returns an error if a pin item is invalid or Discord omits or repeats the cursor.
    pub fn from_items(
        pins: Vec<(Value, String)>,
        has_more: bool,
        before: Option<&str>,
    ) -> Result<Self, String> {
        let next_cursor = if has_more {
            let (_, next) = pins.last().ok_or("Discord omitted the next pins cursor")?;
            if Some(next.as_str()) == before {
                return Err("Discord repeated a pins cursor".into());
            }
            Some(next.clone())
        } else {
            None
        };
        let mut pinned_at = std::collections::BTreeMap::new();
        let messages = pins
            .into_iter()
            .map(|(raw, timestamp)| {
                let pin = json!({"message":raw,"pinned_at":timestamp});
                let message =
                    discord::Message::from_pin(&pin).ok_or("Discord omitted a pinned message")?;
                pinned_at.insert(message.id.clone(), timestamp);
                Ok(message)
            })
            .collect::<Result<Vec<_>, &str>>()?;
        Ok(Self {
            messages,
            pinned_at,
            next_cursor,
            has_more: Some(has_more),
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct SearchPage {
    pub messages: Vec<discord::Message>,
    pub total_results: u64,
    /// Surrounding messages keyed by their search hit's message ID. Omitted
    /// when empty, so it is optional in the advertised schema (`default`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub context: std::collections::BTreeMap<String, Vec<discord::Message>>,
    /// Threads the hits belong to, as Discord returns them with the page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<discord::Channel>,
    /// Channels Discord returns with the page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<discord::Channel>,
    /// Thread members for those threads, as Discord returns them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<serde_json::Value>,
    /// Discord is still indexing older history, so results may be incomplete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing_deep_historical_index: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_indexed: Option<u64>,
}

#[derive(Serialize, JsonSchema)]
pub struct Threads {
    pub threads: Vec<ThreadDetails>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_results: Option<u64>,
    /// The account's membership in the listed threads, as Discord returns it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Value>,
}

#[derive(Serialize, JsonSchema)]
pub struct ThreadDetails {
    #[serde(flatten)]
    pub thread: discord::Thread,
    /// Discord's thread object: owner, counts, slowmode, flags, full
    /// `thread_metadata`, `applied_tags` and unknown additions.
    pub raw: Value,
}

#[derive(Serialize, JsonSchema)]
pub struct UnreadChannels {
    /// Channels and DMs with unread messages, ones with mentions first.
    pub unread: Vec<Unread>,
}

#[derive(Serialize, JsonSchema)]
pub struct Users {
    pub users: Vec<FoundUser>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GuildPage {
    /// Start after this guild ID. Omit for the first page.
    pub after: Option<String>,
    /// End before this guild ID.
    pub before: Option<String>,
    /// Maximum guilds to return (1–200, default 200).
    pub limit: Option<u64>,
    /// Request approximate member and presence counts. Default false.
    pub with_counts: Option<bool>,
}

impl GuildPage {
    pub fn limit(&self) -> u8 {
        u8::try_from(self.limit.unwrap_or(200).clamp(1, 200)).unwrap_or(200)
    }

    pub fn query(&self) -> QueryPairs {
        query_pairs([
            ("limit", json!(self.limit())),
            ("before", json!(self.before)),
            ("after", json!(self.after)),
            ("with_counts", json!(self.with_counts)),
        ])
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct GetMessage {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    /// Exact message ID.
    pub message_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoArguments {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoginParams {
    /// Start QR sign-in even when a stored credential is present, without first checking it on Discord.
    #[serde(default)]
    #[cfg_attr(
        not(feature = "native"),
        expect(
            dead_code,
            reason = "native login argument used to generate the shared schema"
        )
    )]
    pub relogin: bool,
}

impl GetMessage {
    pub fn matches(&self, channel_id: &str, message_id: &str) -> bool {
        same_id(&self.channel_id, channel_id) && same_id(&self.message_id, message_id)
    }
}

fn same_id(a: &str, b: &str) -> bool {
    a.trim_start_matches('0') == b.trim_start_matches('0')
}
/// Parses a nonzero Discord snowflake in its decimal wire format.
///
/// # Errors
/// Returns a field-specific error for an invalid ID.
pub fn discord_id(value: &str, field: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|&id| id != 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| format!("{field} must be a Discord ID"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode<T: serde::de::DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn catalog_retains_full_channel_metadata_and_filters_by_type_and_id() {
        let topic = "界".repeat(180);
        let channel = json!({
            "id": "1", "type": 15, "name": "forum", "topic": topic, "position": 3,
            "permission_overwrites": [{"id": "3", "type": 0, "allow": "0", "deny": "4"}],
            "nsfw": true, "rate_limit_per_user": 5, "available_tags": [{"id":"8","name":"tag"}]
        });
        let default: ChannelsParams = decode(json!({"guild_id":"3"}));
        let page = serde_json::to_value(default.listing(vec![channel.clone()])).unwrap();
        assert_eq!(page["channels"][0]["topic"], topic);
        assert_eq!(page["channels"][0]["raw"], channel);
        let filter: ChannelsParams = decode(json!({"guild_id":"3","type":15, "channel_id":"1"}));
        let other = json!({"id":"2","type":0,"name":"general"});
        let rows = serde_json::to_value(filter.listing(vec![channel, other])).unwrap();
        assert_eq!(rows["channels"].as_array().unwrap().len(), 1);
        assert_eq!(rows["channels"][0]["id"], "1");
    }

    #[test]
    fn catalog_preserves_upstream_guilds_and_dm_recipient_identity() {
        let raw = json!({
            "id":"10", "name":"Example", "icon":"hash", "features":["NEWS"], "permissions":"4",
            "approximate_member_count":60, "approximate_presence_count":12
        });
        let guild = serde_json::to_value(GuildDetails::from(raw.clone())).unwrap();
        assert_eq!(guild["id"], "10");
        assert_eq!(guild["raw"], raw);
        let args: GuildPage = decode(json!({"before":"50","limit":2,"with_counts":true}));
        assert_eq!(
            args.query(),
            [
                ("limit", "2".into()),
                ("before", "50".into()),
                ("with_counts", "true".into())
            ],
        );
        let args: DmsParams = decode(json!({"limit":1}));
        let dms = args.listing(vec![
            json!({"id":"20","type":1,"last_message_id":"99"}),
            json!({"id":"21","type":3,"last_message_id":"100",
                   "recipients":[{"id":"11","username":"friend","global_name":"Friend"}]}),
        ]);
        let page = serde_json::to_value(dms).unwrap();
        assert_eq!(page["dms"].as_array().unwrap().len(), 1);
        assert_eq!(page["dms"][0]["recipients"], json!(["friend"]));
        assert_eq!(page["dms"][0]["recipient_details"][0]["id"], "11");
        assert_eq!(
            page["dms"][0]["recipient_details"][0]["display_name"],
            "Friend"
        );
    }

    #[test]
    fn history_read_accepts_sample_page_sizes_and_newest_first() {
        for limit in [12, 30, 300] {
            let args: ReadParams = decode(json!({
                "channel_id":"42", "around":"43", "limit":limit, "order":"desc"
            }));
            assert_eq!(args.query()[0], ("limit", limit.min(100).to_string()));
            assert!(args.newest_first());
        }
    }

    #[test]
    fn pin_page_preserves_times_and_checks_progress() {
        let first = "2026-01-01T10:00:00Z";
        let last = "2026-01-01T09:00:00Z";
        let pins = || {
            [("8", first), ("7", last)]
                .into_iter()
                .map(|(id, time)| (json!({"channel_id":"42","id":id}), time.to_owned()))
                .collect()
        };
        let page = PinPage::from_items(pins(), true, None).unwrap();
        assert_eq!(page.next_cursor.as_deref(), Some(last));
        assert_eq!(page.pinned_at["8"], first);
        assert_eq!(
            serde_json::to_value(&page.messages[1]).unwrap()["pinned_at"],
            last
        );
        assert!(PinPage::from_items(pins(), true, Some(last)).is_err());
        assert!(PinPage::from_items(Vec::new(), true, None).is_err());
        assert!(
            PinPage::from_items(pins(), false, Some(first))
                .unwrap()
                .next_cursor
                .is_none()
        );
    }

    #[test]
    fn search_defaults_repeated_filters_and_limits_match_the_wire() {
        let default: SearchParams = decode(json!({"guild_id":"42","content":"needle"}));
        let pairs = default.query().unwrap();
        assert_eq!(
            pairs,
            [
                ("offset", "0".into()),
                ("sort_by", "timestamp".into()),
                ("sort_order", "desc".into()),
                ("content", "needle".into())
            ]
        );
        let args: SearchParams = decode(json!({
            "guild_id":"42", "channel_id":"41", "channel_ids":["44","45"],
            "author_id":["51","52"], "mentions":["53","54"], "has":["poll","snapshot"],
            "limit":4, "offset":10000, "sort_by":"relevance", "sort_order":"asc",
            "include_nsfw":false
        }));
        let pairs = args.query().unwrap();
        let values = |key| {
            pairs
                .iter()
                .filter(move |(name, _)| *name == key)
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(values("limit"), ["4"]);
        assert_eq!(values("offset"), ["9975"]);
        assert_eq!(values("sort_by"), ["relevance"]);
        assert_eq!(values("sort_order"), ["asc"]);
        assert_eq!(values("include_nsfw"), ["false"]);
        assert_eq!(values("has"), ["poll", "snapshot"]);
        assert_eq!(values("author_id"), ["51", "52"]);
        assert_eq!(values("mentions"), ["53", "54"]);
        assert_eq!(values("channel_id"), ["44", "45"]);
        let oversized: SearchParams = decode(json!({"guild_id":"42", "content":"x".repeat(1025)}));
        assert!(oversized.query().is_err());
    }

    #[test]
    fn thread_filters_support_snowflake_paging_and_mentions_can_exclude_broadcasts() {
        let threads: ThreadsParams = decode(json!({
            "channel_id":"42","min_id":"45","tag":["46","47"],"tag_setting":"match_all","sort_order":"asc"
        }));
        let query = threads.query().unwrap();
        for pair in [
            ("sort_by", "creation_time"),
            ("sort_order", "asc"),
            ("min_id", "45"),
            ("tag_setting", "match_all"),
            ("tag", "46"),
            ("tag", "47"),
        ] {
            assert!(query.contains(&(pair.0, pair.1.into())));
        }
        let invalid: ThreadsParams = decode(json!({"channel_id":"42","max_id":"45","offset":1}));
        assert!(invalid.query().is_err());
        let mentions: MentionsParams = decode(json!({"roles":false,"everyone":false}));
        assert!(mentions.query().contains(&("roles", "false".into())));
        assert!(mentions.query().contains(&("everyone", "false".into())));
    }

    #[test]
    fn user_results_rank_matches_stably_and_honor_larger_limits() {
        let mut users = vec![
            found_user(&json!({"id":"5","username":"The Alpha"}), None).unwrap(),
            found_user(&json!({"id":"6","username":"alias"}), Some("ALPHA")).unwrap(),
            found_user(&json!({"id":"4","username":"Alpha"}), None).unwrap(),
            found_user(&json!({"id":"4","username":"Alpha"}), None).unwrap(),
        ];
        users.extend((10..50).rev().map(|id| FoundUser {
            id: id.to_string(),
            username: format!("alpha-{id}"),
            display_name: None,
            nick: None,
        }));
        let params: FindUserParams = decode(json!({"query":"aLpHa","limit":32}));
        let ids: Vec<_> = params
            .results(users)
            .users
            .into_iter()
            .map(|user| user.id)
            .collect();
        assert_eq!(ids.len(), 32);
        assert_eq!(&ids[..4], &["4", "6", "10", "11"]);
    }

    #[test]
    fn unread_filters_dm_mentions_and_applies_shared_limits() {
        let params: UnreadParams =
            decode(json!({"mentions_only":true,"dms_only":true,"limit":4000}));
        assert!(params.keeps(None, Some(1)));
        assert!(!params.keeps(None, None));
        assert!(!params.keeps(Some("5"), Some(5)));
        assert_eq!(params.limit(), 1000);
        assert!(UnreadParams::priority(Some(1)) < UnreadParams::priority(None));
        assert!(serde_json::from_value::<UnreadParams>(json!({"limit":"1"})).is_err());
    }
}
