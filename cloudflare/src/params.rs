//! MCP tool input and output contracts mirrored from discord-mcp-server.
//!
//! The `*Params` structs exist to generate each tool's JSON Schema; the Worker
//! decodes call arguments elsewhere, so their fields are never read in Rust.
#![expect(
    dead_code,
    reason = "schema-only input mirrors; fields are read by MCP clients through the generated JSON Schema"
)]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
    pub limit: Option<u8>,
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
    /// Only messages that have one of: link, embed, file, image, video, sound, sticker.
    pub has: Option<String>,
    /// Only messages mentioning this user ID, or "me".
    pub mentions: Option<String>,
    /// Only messages before this date (YYYY-MM-DD or RFC 3339, UTC) or message ID.
    pub before: Option<String>,
    /// Only messages after this date (YYYY-MM-DD or RFC 3339, UTC) or message ID.
    pub after: Option<String>,
    /// Only pinned (true) or unpinned (false) messages.
    pub pinned: Option<bool>,
    /// Pagination offset, step 25.
    pub offset: Option<u32>,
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
    pub limit: Option<u8>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ThreadsParams {
    /// Forum or text channel ID.
    pub channel_id: String,
    /// Only threads whose title matches this.
    pub query: Option<String>,
    /// true: only archived, false: only active. Default both.
    pub archived: Option<bool>,
    /// Pagination offset, step 25.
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
    /// Start of a username, display name or nickname.
    pub query: String,
    /// Also search this server's members (needed for people you share no DM with).
    pub guild_id: Option<String>,
}

// Result models mirror discord-client's public API models. Keeping these local
// lets the Worker publish the same JSON schema without depending on that crate.
pub use crate::discord::model::SearchResult;
use crate::discord::model::{Channel, Dm, Guild, Message, Thread};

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

#[derive(Serialize, JsonSchema)]
pub struct Unread {
    pub channel_id: String,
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
pub struct Guilds {
    pub guilds: Vec<Guild>,
}
#[derive(Serialize, JsonSchema)]
pub struct Channels {
    pub channels: Vec<Channel>,
}
#[derive(Serialize, JsonSchema)]
pub struct Dms {
    pub dms: Vec<Dm>,
}
#[derive(Serialize, JsonSchema)]
pub struct Messages {
    pub messages: Vec<Message>,
}
#[derive(Serialize, JsonSchema)]
pub struct Threads {
    pub threads: Vec<Thread>,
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
    pub channel_id: String,
    pub message_id: String,
}
