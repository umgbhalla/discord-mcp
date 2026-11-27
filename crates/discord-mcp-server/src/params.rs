//! Tool inputs and the object wrappers around list outputs (structured tool
//! output must be a JSON object). Doc comments become the schema
//! descriptions the model reads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use discord_client::{self as discord, FoundUser, Unread};

#[derive(Deserialize, JsonSchema)]
pub struct ChannelsParams {
    /// Server (guild) ID from `discord_list_guilds`.
    pub guild_id: String,
    /// Only channels whose name contains this (case-insensitive), with their category.
    pub query: Option<String>,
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

#[derive(Deserialize, JsonSchema)]
pub struct SearchParams {
    /// Search a whole server. Give this or `channel_id`.
    pub guild_id: Option<String>,
    /// Search one channel, thread or DM.
    pub channel_id: Option<String>,
    /// Text to search for.
    pub content: Option<String>,
    /// Only messages by this user ID.
    pub author_id: Option<String>,
    /// Only messages that have one of: link, embed, file, image, video, sound, sticker, poll, snapshot.
    pub has: Option<String>,
    /// Only messages mentioning this user ID, or "me".
    pub mentions: Option<String>,
    /// Only messages before this date (YYYY-MM-DD or RFC 3339, UTC) or message ID.
    pub before: Option<String>,
    /// Only messages after this date (YYYY-MM-DD or RFC 3339, UTC) or message ID.
    pub after: Option<String>,
    /// Only pinned (true) or unpinned (false) messages.
    pub pinned: Option<bool>,
    /// Zero-based result offset, up to 9975.
    pub offset: Option<u32>,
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
pub struct MentionsParams {
    /// Only mentions in this server.
    pub guild_id: Option<String>,
    /// Page back: only mentions before this message ID.
    pub before: Option<String>,
    /// 1-100, default 25.
    pub limit: Option<u64>,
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
}

#[derive(Deserialize, JsonSchema)]
pub struct UnreadParams {
    /// Include muted servers and channels (default false; muted ones with mentions are always shown).
    pub include_muted: Option<bool>,
    /// Max channels, default 30.
    pub limit: Option<usize>,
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
pub struct Dms {
    pub dms: Vec<discord::Dm>,
}

#[derive(Serialize, JsonSchema)]
pub struct Messages {
    pub messages: Vec<discord::Message>,
}

#[derive(Serialize, JsonSchema)]
pub struct Threads {
    pub threads: Vec<discord::Thread>,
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
