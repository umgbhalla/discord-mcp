//! The inbox tools as every MCP surface publishes them: names, titles,
//! descriptions, read-only flags and JSON schemas. Native stdio and the
//! remote Worker render the same definitions; only native lists the reply.

use discord_client::inbox::model::{
    HistoryItem, HistoryQuery, InboxItem, InboxQuery, Page, ReplyOutcome, ReplyRequest, SearchHit,
    SearchQuery,
};
use schemars::{JsonSchema, schema_for};
use serde_json::Value;

pub const INBOX: &str = "discord_inbox";
pub const HISTORY: &str = "discord_inbox_history";
pub const SEARCH: &str = "discord_inbox_search";
pub const REPLY: &str = "discord_inbox_reply";

pub const INBOX_DESCRIPTION: &str = "Open the account inbox: unread server channels, recent DMs and group DMs, and recent mentions, newest activity first, from the local store with no Discord round trip. \
Check `freshness`: \"syncing\" means still loading (call again shortly), \"stale\" means disconnected so protected rows are withheld. \
Null unread/mention_count means unknown, not zero. Open a row with discord_inbox_history. Never marks anything as read.";

pub const HISTORY_DESCRIPTION: &str = "Messages of a channel, thread or DM, newest first. Recent pages come from the local store when it covers them; older pages are fetched on demand. \
Pass `next_cursor` back as `cursor` to load older messages; it is absent at the start of the channel. `coverage` tells which ID ranges are known. Never marks anything as read.";

pub const SEARCH_DESCRIPTION: &str = "Search an explicit server (guild_id) or channel/DM (channel_id) with Discord's search before any local history. Hits are the matching messages; `context` holds surrounding messages, not matches. \
`upstream` reports indexing or throttling with `retry_after_ms`; cached matches returned meanwhile are labeled origin \"cache\" and coverage \"partial\". Never marks anything as read.";

pub const REPLY_DESCRIPTION: &str = "Reply as the user to one specific message. Requires the parent message ID and a caller-chosen request_id: repeating the same request_id returns the recorded outcome and never sends twice. \
\"ambiguous\" means delivery is unknown; it is not re-sent automatically. Only send what the user explicitly asked for.";

/// A tool as published on a surface.
pub struct ToolContract {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    /// Excluded from remote discovery and rejected by remote dispatch.
    pub native_only: bool,
    pub input_schema: fn() -> Value,
    pub output_schema: fn() -> Value,
}

fn schema<T: JsonSchema>() -> Value {
    serde_json::to_value(schema_for!(T)).unwrap_or_default()
}

pub const TOOLS: &[ToolContract] = &[
    ToolContract {
        name: INBOX,
        title: "Discord inbox",
        description: INBOX_DESCRIPTION,
        read_only: true,
        native_only: false,
        input_schema: schema::<InboxQuery>,
        output_schema: schema::<Page<InboxItem>>,
    },
    ToolContract {
        name: HISTORY,
        title: "Discord conversation history",
        description: HISTORY_DESCRIPTION,
        read_only: true,
        native_only: false,
        input_schema: schema::<HistoryQuery>,
        output_schema: schema::<Page<HistoryItem>>,
    },
    ToolContract {
        name: SEARCH,
        title: "Search Discord conversations",
        description: SEARCH_DESCRIPTION,
        read_only: true,
        native_only: false,
        input_schema: schema::<SearchQuery>,
        output_schema: schema::<Page<SearchHit>>,
    },
    ToolContract {
        name: REPLY,
        title: "Reply to a Discord message",
        description: REPLY_DESCRIPTION,
        read_only: false,
        native_only: true,
        input_schema: schema::<ReplyRequest>,
        output_schema: schema::<ReplyOutcome>,
    },
];

/// The tools a read-only remote surface may list and dispatch.
pub fn remote_tools() -> impl Iterator<Item = &'static ToolContract> {
    TOOLS.iter().filter(|t| !t.native_only)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_surface_is_read_only_and_schemas_are_objects() {
        let remote: Vec<_> = remote_tools().map(|t| t.name).collect();
        assert_eq!(remote, [INBOX, HISTORY, SEARCH]);
        assert!(remote_tools().all(|t| t.read_only));
        for tool in TOOLS {
            assert_eq!((tool.input_schema)()["type"], "object", "{}", tool.name);
            assert_eq!((tool.output_schema)()["type"], "object", "{}", tool.name);
        }
        let reply = (REPLY_TOOL.input_schema)();
        let required = reply["required"].as_array().unwrap();
        assert!(required.iter().any(|r| r == "reply_to_message_id"));
        assert!(required.iter().any(|r| r == "request_id"));
    }

    const REPLY_TOOL: &ToolContract = &TOOLS[3];
}
