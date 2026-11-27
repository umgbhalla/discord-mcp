//! Tool inputs and the object wrappers around list outputs (structured tool
//! output must be a JSON object). Doc comments become the schema
//! descriptions the model reads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::date::search_bound;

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
}

impl ChannelsParams {
    pub fn filter(&self, channels: &mut Vec<discord::Channel>) {
        channels.retain(|channel| {
            self.channel_id
                .as_ref()
                .is_none_or(|id| same_id(id, &channel.id))
                && self.kind.as_ref().is_none_or(|kind| kind == channel.kind)
        });
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct DmsParams {
    /// Max conversations to return, most recently active first. Default 50.
    pub limit: Option<usize>,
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
            ("offset", json!(self.offset.map(|n| n.min(9975)))),
            ("max_id", json!(before)),
            ("min_id", json!(after)),
            ("sort_by", json!(self.sort_by)),
            ("sort_order", json!(self.sort_order)),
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
        let mut pairs = query_pairs([
            ("limit", json!(self.limit.unwrap_or(25).clamp(1, 25))),
            ("offset", json!(self.offset.map(|n| n.min(9975)))),
            ("sort_by", json!(self.sort_by)),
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

    pub fn needs_filter(&self) -> bool {
        self.mentions_only.unwrap_or_default() || self.dms_only.unwrap_or_default()
    }

    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(30).min(1000)
    }

    pub fn keeps(&self, guild: Option<&str>, mentions: impl Into<Option<u64>>) -> bool {
        (!self.dms_only.unwrap_or_default() || guild.is_none())
            && (!self.mentions_only.unwrap_or_default()
                || mentions.into().is_some_and(|count| count > 0))
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct FindUserParams {
    /// Username, display name or nickname to match.
    pub query: String,
    /// Also search this server's members (needed for people you share no DM with).
    pub guild_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct Guilds {
    pub guilds: Vec<discord::Guild>,
}

#[derive(Serialize, JsonSchema)]
pub struct Channels {
    pub channels: Vec<discord::Channel>,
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
    pub dms: Vec<discord::Dm>,
}

#[derive(Serialize, JsonSchema)]
pub struct Messages {
    pub messages: Vec<discord::Message>,
}

#[derive(Serialize, JsonSchema)]
pub struct PinPage {
    pub messages: Vec<discord::Message>,
    /// Pin timestamps keyed by message ID when supplied by Discord.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pinned_at: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
}

#[derive(Serialize, JsonSchema)]
pub struct SearchPage {
    pub messages: Vec<discord::Message>,
    pub total_results: u64,
    /// Surrounding messages keyed by their search hit's message ID.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub context: std::collections::BTreeMap<String, Vec<discord::Message>>,
}

#[derive(Serialize, JsonSchema)]
pub struct Threads {
    pub threads: Vec<discord::Thread>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_results: Option<u64>,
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
}

impl GuildPage {
    pub fn limit(&self) -> u64 {
        self.limit.unwrap_or(200).clamp(1, 200)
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
