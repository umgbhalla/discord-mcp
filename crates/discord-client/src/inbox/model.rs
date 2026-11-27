//! The inbox read contract shared by the native and remote MCP surfaces:
//! queries, pages, freshness, provenance and coverage. All Discord IDs are
//! decimal strings; compare them numerically.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::model::Message;

pub const DEFAULT_PAGE: usize = 25;
pub const MAX_PAGE: usize = 100;
/// Most hits one Discord guild search call returns.
pub const SEARCH_PAGE: usize = 25;
/// Discord rejects search offsets above this.
pub const MAX_SEARCH_OFFSET: usize = 9975;

/// Clamps a requested page size to the contract's bounds.
pub fn page_size(requested: Option<usize>) -> usize {
    requested.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE)
}

// ---- queries ----

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreviewLength {
    #[default]
    Short,
    Full,
}

/// Select the rows to page while retaining the same channel access and mute rules.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InboxView {
    /// Active DMs, unread channels, and individual mentions.
    #[default]
    Activity,
    /// One row per channel or DM with confirmed unread activity.
    UnreadChannels,
    /// One row per eligible channel or DM, including empty and fully read scopes.
    AllChannels,
    /// Only individual unread mention rows.
    Mentions,
    /// Bookmarks observed in this account session.
    SavedMessages,
}

impl InboxView {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::UnreadChannels => "unread_channels",
            Self::AllChannels => "all_channels",
            Self::Mentions => "mentions",
            Self::SavedMessages => "saved_messages",
        }
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent opt-in filters on the inbox wire contract"
)]
pub struct InboxQuery {
    #[serde(default)]
    pub view: InboxView,
    /// Include muted servers and channels (muted ones with mentions are always shown).
    #[serde(default)]
    pub include_muted: bool,
    /// Also page account and guild feature badges alongside channel rows.
    #[serde(default)]
    pub include_feature_states: bool,
    /// Include notification center items observed in this Gateway session.
    #[serde(default)]
    pub include_notifications: bool,
    /// Include message requests and spam requests as explicitly classified rows.
    #[serde(default)]
    pub include_requests: bool,
    /// Return the full preview text instead of limiting it to 120 characters.
    #[serde(default)]
    pub preview_length: PreviewLength,
    /// Items per page, 1-100, default 25.
    pub limit: Option<usize>,
    /// `next_cursor` of the previous page. The other fields must match the first request.
    pub cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct HistoryQuery {
    /// Channel, thread, or DM ID.
    pub channel_id: String,
    /// Messages per page, 1-100, default 25.
    pub limit: Option<usize>,
    /// `next_cursor` of the previous page, to load older messages.
    pub cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SearchQuery {
    /// Search a whole server. Give this or `channel_id`.
    pub guild_id: Option<String>,
    /// Search one channel, thread or DM.
    pub channel_id: Option<String>,
    /// Text to search for.
    pub content: Option<String>,
    /// Only messages by this user ID.
    pub author_id: Option<String>,
    /// Only messages mentioning this user ID.
    pub mentions: Option<String>,
    /// Only messages that have one of: link, embed, file, image, video, sound, sticker.
    pub has: Option<String>,
    /// Only messages before this date (YYYY-MM-DD or RFC 3339, UTC) or message ID.
    pub before: Option<String>,
    /// Only messages after this date (YYYY-MM-DD or RFC 3339, UTC) or message ID.
    pub after: Option<String>,
    /// `next_cursor` of the previous page. The other fields must match the first request.
    pub cursor: Option<String>,
}

impl SearchQuery {
    /// Identifies the query a cursor or coverage claim belongs to: the
    /// resolved scope and filters, without the cursor.
    pub fn fingerprint(&self, guild: Option<u64>, channel: Option<u64>) -> String {
        let normalized = json!({
            "guild": guild.map(|g| g.to_string()),
            "channel": channel.map(|c| c.to_string()),
            "content": self.content.as_deref().map(str::trim),
            "author_id": self.author_id,
            "mentions": self.mentions,
            "has": self.has,
            "before": self.before,
            "after": self.after,
        });
        let digest = format!("{:x}", Sha256::digest(normalized.to_string().as_bytes()));
        digest[..32].to_owned()
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ReplyRequest {
    /// Channel, thread, or DM ID of the message to reply to.
    pub channel_id: String,
    /// The message this reply answers. Required.
    pub reply_to_message_id: String,
    /// Reply text, Discord markdown, 1-2000 characters.
    pub content: String,
    /// Caller-chosen key, 1-64 characters. Repeating it returns the recorded outcome instead of sending again.
    pub request_id: String,
}

// ---- pages ----

/// How far the response can be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    /// Authorized and caught up with a healthy live session.
    Current,
    /// Starting or repairing; rows may still arrive.
    Syncing,
    /// Disconnected or unverifiable: protected cached fields are withheld.
    Stale,
    /// Known loss of access, or no such scope.
    Inaccessible,
}

/// Where rows came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Cache,
    DiscordHistory,
    DiscordSearch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoverageState {
    Complete,
    Partial,
    Unknown,
}

/// Message IDs in (`after`, `through`]. `after` "0" means from the start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IdRange {
    pub after: String,
    pub through: String,
}

/// Discord's current availability report. Names and icons come only from
/// the unavailable-guild event, never from cached protected scopes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnavailableGuild {
    pub guild_id: String,
    pub geo_restricted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// Coverage of the gateway read-state baseline used by an unread listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct UnreadCoverage {
    pub read_states_complete: bool,
    pub unavailable_guild_ids: Vec<String>,
    /// Active, readable channels for which Discord supplied no message marker.
    pub missing_read_marker_channel_ids: Vec<String>,
}

/// What part of a scope the result is known to cover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Coverage {
    /// `inbox`, `channel:<id>` or `guild:<id>`.
    pub scope: String,
    /// The normalized query a search covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    pub state: CoverageState,
    /// Observed contiguous history.
    pub ranges: Vec<IdRange>,
    /// Known holes up to the latest message.
    pub gaps: Vec<IdRange>,
    /// Discord's outstanding account action, when supplied on the first inbox page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_action: Option<String>,
    /// Current guild outages reported on the first page of an inbox snapshot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable_guilds: Vec<UnavailableGuild>,
}

impl Coverage {
    pub fn unknown(scope: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            query: None,
            state: CoverageState::Unknown,
            ranges: Vec::new(),
            gaps: Vec::new(),
            required_action: None,
            unavailable_guilds: Vec::new(),
        }
    }
}

/// What happened upstream, when the result depended on Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Upstream {
    Ok,
    /// Discord is still indexing; retry after `retry_after_ms`.
    Indexing,
    /// Rate limited; retry after `retry_after_ms`.
    Throttled,
    Denied,
    Unavailable,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The cursor expired or belongs to another query; start again without it.
    CursorExpired,
    /// The scope does not exist or is not accessible to this account.
    Inaccessible,
    InvalidRequest,
    /// Access could not be verified right now; try again shortly.
    AccessUnverified,
    /// The request ID was used before with different input.
    RequestConflict,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DomainError {
    pub code: ErrorCode,
    pub message: String,
}

impl DomainError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureReadState {
    pub resource_id: String,
    pub read_state_type: u8,
    pub last_acked_id: Option<String>,
    pub latest_id: Option<String>,
    pub badge_count: Option<u64>,
    pub unread: Option<bool>,
}

/// An observed notification center item. Its acknowledgement is independent
/// of the account's notification center badge and channel read markers.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct NotificationItem {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub item_enum: Option<u64>,
    pub acked: Option<bool>,
    pub completed: Option<bool>,
    pub guild_id: Option<String>,
    pub channel_id: Option<String>,
    pub message_id: Option<String>,
    pub other_user_id: Option<String>,
    /// Text of account-level notices; message content is read through history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// One page of a guarded read.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feature_read_states: Vec<FeatureReadState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notification_items: Vec<NotificationItem>,
    /// Pass back as `cursor` for the next page; absent at the end.
    pub next_cursor: Option<String>,
    /// Local store revision the page was read at.
    pub snapshot_id: String,
    /// When the page was assembled (UTC).
    pub as_of: String,
    pub freshness: Freshness,
    /// Source of the page; rows also carry their own `origin`.
    pub source: Source,
    pub coverage: Coverage,
    pub retry_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<Upstream>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<DomainError>,
}

impl<T> Page<T> {
    /// A page with no rows.
    pub fn empty(freshness: Freshness, coverage: Coverage, as_of: String) -> Self {
        Self {
            items: Vec::new(),
            feature_read_states: Vec::new(),
            notification_items: Vec::new(),
            next_cursor: None,
            snapshot_id: "none".into(),
            as_of,
            freshness,
            source: Source::Cache,
            coverage,
            retry_after_ms: None,
            upstream: None,
            error: None,
        }
    }

    pub fn failed(error: DomainError, scope: impl Into<String>, as_of: String) -> Self {
        let freshness = if error.code == ErrorCode::Inaccessible {
            Freshness::Inaccessible
        } else {
            Freshness::Stale
        };
        Self {
            error: Some(error),
            ..Self::empty(freshness, Coverage::unknown(scope), as_of)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InboxKind {
    /// A server channel or thread with unread messages.
    Channel,
    Dm,
    GroupDm,
    MessageRequest,
    SpamRequest,
    /// A message that mentioned the account.
    Mention,
    SavedMessage,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct InboxItem {
    pub kind: InboxKind,
    /// The bookmark and reminder fields supplied with a saved message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_data: Option<Value>,
    /// Optional Discord channel attributes known for this scope.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub channel_metadata: Value,
    pub channel_id: String,
    /// The mentioning message, for mention rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_name: Option<String>,
    pub name: String,
    /// The ID the row is ordered by (newest first).
    pub activity_id: String,
    pub latest_message_id: Option<String>,
    /// The last message the account has read; null when unknown.
    pub last_read_message_id: Option<String>,
    /// Null when the read state is unknown.
    pub unread: Option<bool>,
    /// Null when unknown.
    pub mention_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_state_flags: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_viewed: Option<u64>,
    #[serde(default)]
    pub pins_unread: bool,
    pub muted: bool,
    /// "author: text" of the latest known message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub origin: Source,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct HistoryItem {
    #[serde(flatten)]
    pub message: Message,
    pub origin: Source,
}

impl HistoryItem {
    pub fn from_bodies(bodies: &[Value], origin: Source) -> Vec<Self> {
        bodies
            .iter()
            .map(|body| Self {
                message: Message::from(body),
                origin,
            })
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SearchHit {
    /// The matching message.
    pub message: Message,
    pub origin: Source,
    /// Surrounding messages Discord returned, when any. Not matches.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub context: Vec<Message>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplyState {
    /// Discord created the message.
    Confirmed,
    /// Discord definitely refused it.
    Rejected,
    /// Delivery is unknown. It is never re-sent automatically; repeat the
    /// request ID later to see whether it was reconciled.
    Ambiguous,
}

impl ReplyState {
    /// The state a reply journal records; anything unresolved is ambiguous.
    pub fn from_journal(state: &str) -> Self {
        match state {
            "confirmed" => Self::Confirmed,
            "rejected" => Self::Rejected,
            _ => Self::Ambiguous,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ReplyOutcome {
    pub request_id: String,
    pub state: Option<ReplyState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<DomainError>,
}

/// An unretried Discord response.
pub struct Raw {
    pub status: u16, // N110-N122
    /// The JSON body; `Null` when it wasn't JSON.
    pub body: Value,
    /// Seconds, from the body or the `Retry-After` header.
    pub retry_after: Option<f64>,
    /// Discord's description of a failure (status 400 and up).
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The cold-start shape the SDK design promises consumers.
    #[test]
    fn cold_page_serializes_as_documented() {
        let page: Page<InboxItem> = Page::empty(
            Freshness::Syncing,
            Coverage::unknown("inbox"),
            "2026-11-26T09:00:00Z".into(),
        );
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            json!({
                "items": [], "next_cursor": null, "snapshot_id": "none",
                "as_of": "2026-11-26T09:00:00Z", "freshness": "syncing", "source": "cache",
                "coverage": {"scope": "inbox", "state": "unknown", "ranges": [], "gaps": []},
                "retry_after_ms": null,
            })
        );
        assert_eq!(page_size(Some(0)), 1);
        assert_eq!(page_size(Some(500)), MAX_PAGE);
        assert_eq!(page_size(None), DEFAULT_PAGE);
    }
}
