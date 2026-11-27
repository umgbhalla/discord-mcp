use crate::inbox::model::{
    Coverage, CoverageState, DomainError, ErrorCode, Freshness, InboxItem, InboxKind, InboxQuery,
    Page, Source, page_size,
};
use crate::inbox::sql::Backend;
use crate::inbox::store::{ReadRow, ScopeRow, Store};
use crate::inbox::tracker::View;
use crate::model::Message;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Host, as_of, expired, save_cursor};

/// Rows an inbox manifest freezes.
const MANIFEST_ROWS: usize = 500; // N130
const MENTION_ROWS: usize = 50; // N131

/// An inbox row's identity in a manifest.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct RowKey {
    kind: InboxKind,
    channel: u64,
    message: Option<u64>,
    activity: u64,
}

impl RowKey {
    fn rank(&self) -> u8 {
        match self.kind {
            InboxKind::Mention => 0,
            InboxKind::Dm => 1,
            InboxKind::GroupDm => 2,
            InboxKind::Channel => 3,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    keys: Vec<RowKey>, // N97
    offset: usize,
    revision: i64,
}

/// Unread channels, DMs and mentions, newest activity first, from the
/// store alone: no request reaches Discord.
pub fn inbox<H: Host>(host: &H, query: &InboxQuery) -> Result<Page<InboxItem>> {
    let view = host.view(); // N110-N122, T94-T114: inbox pages from the local store.
    let as_of = as_of(host);
    let Some(store) = view.live_store() else {
        let mut page = Page::empty(Freshness::Syncing, Coverage::unknown("inbox"), as_of);
        if let Some(reason) = &view.unavailable {
            page.error = Some(DomainError::new(
                ErrorCode::AccessUnverified,
                reason.clone(),
            ));
        }
        return Ok(page);
    };
    if !view.healthy {
        return Ok(Page::empty(
            Freshness::Stale,
            Coverage::unknown("inbox"),
            as_of,
        ));
    }
    let limit = page_size(query.limit);
    let binding = format!("inbox|{}", query.include_muted);
    let manifest = match &query.cursor {
        Some(cursor) => match store.cursor(cursor, &binding, host.now_ms())? {
            Some(state) => serde_json::from_value::<Manifest>(state)?,
            None => return Ok(expired("inbox", as_of)),
        },
        None => Manifest {
            keys: inbox_keys(store, view.session, query.include_muted)?,
            offset: 0,
            revision: store.revision()?,
        },
    };
    let end = (manifest.offset + limit).min(manifest.keys.len());
    let mut items = Vec::with_capacity(end - manifest.offset);
    for key in &manifest.keys[manifest.offset..end] {
        items.extend(hydrate(store, &view, key)?);
    }
    let next_cursor = if end < manifest.keys.len() {
        let next = Manifest {
            offset: end,
            keys: manifest.keys.clone(),
            revision: manifest.revision,
        };
        Some(save_cursor(
            host,
            store,
            &binding,
            None,
            &serde_json::to_value(next)?,
        )?)
    } else {
        None
    };
    let mut coverage = Coverage::unknown("inbox");
    coverage.state = if view.preloaded {
        CoverageState::Complete
    } else {
        CoverageState::Partial
    };
    Ok(Page {
        items,
        next_cursor,
        snapshot_id: format!("rev-{}", manifest.revision),
        as_of,
        freshness: Freshness::Current,
        source: Source::Cache,
        coverage,
        retry_after_ms: None,
        upstream: None,
        error: None,
    })
}

/// The ordered rows of a new inbox manifest.
fn inbox_keys<B: Backend>(
    store: &Store<B>, // N107
    session: i64,
    include_muted: bool,
) -> Result<Vec<RowKey>> {
    let mut keys = Vec::new();
    for (scope, read) in store.inbox_scopes(session, MANIFEST_ROWS)? {
        let mentioned = read.and_then(|r| r.mention_count).unwrap_or(0) > 0;
        if scope.muted && !include_muted && !mentioned {
            continue;
        }
        keys.push(RowKey {
            kind: kind_of(&scope),
            channel: scope.channel_id,
            message: None,
            activity: scope.last_message_id,
        });
    }
    for (channel, message) in store.mentions(session, MENTION_ROWS)? {
        keys.push(RowKey {
            kind: InboxKind::Mention,
            channel,
            message: Some(message),
            activity: message,
        });
    }
    keys.sort_by(|a, b| {
        b.activity
            .cmp(&a.activity)
            .then(a.rank().cmp(&b.rank()))
            .then(a.channel.cmp(&b.channel))
            .then(a.message.cmp(&b.message))
    });
    keys.truncate(MANIFEST_ROWS);
    Ok(keys)
}

/// The current, authorized contents of a manifest row; `None` if withdrawn.
fn hydrate<B: Backend>(
    store: &Store<B>, // T113, N100
    view: &View<B>,
    key: &RowKey,
) -> Result<Option<InboxItem>> {
    let Some(scope) = store
        .scope(key.channel)?
        .filter(|s| view.verified(s) && s.grants.view)
    else {
        return Ok(None);
    };
    let read: Option<ReadRow> = store.read_state(key.channel)?;
    let preview_body = match key.message {
        Some(message) => match store.message(key.channel, message)? {
            Some(body) if scope.grants.history => Some(body),
            _ => return Ok(None),
        },
        None => store.latest(key.channel)?,
    };
    Ok(Some(InboxItem {
        kind: key.kind,
        channel_id: key.channel.to_string(),
        message_id: key.message.map(|m| m.to_string()),
        guild_id: scope.guild_id.map(|g| g.to_string()),
        guild_name: scope.guild_name.clone(),
        name: scope.name.clone(),
        activity_id: key.activity.to_string(),
        latest_message_id: (scope.last_message_id > 0).then(|| scope.last_message_id.to_string()),
        last_read_message_id: read.map(|r| r.last_acked_id.to_string()),
        unread: read.map(|r| scope.last_message_id > r.last_acked_id),
        mention_count: read.and_then(|r| r.mention_count),
        muted: scope.muted,
        preview: preview_body.as_ref().map(preview),
        origin: Source::Cache,
    }))
}

fn kind_of(scope: &ScopeRow) -> InboxKind {
    match scope.kind.as_str() {
        "dm" => InboxKind::Dm, // N99
        "group_dm" => InboxKind::GroupDm,
        _ => InboxKind::Channel,
    }
}

fn preview(body: &Value) -> String {
    let message = Message::from(body); // N120, M313-M314
    let text: String = message.content.chars().take(120).collect();
    let ellipsis = if message.content.chars().count() > 120 {
        "..."
    } else {
        ""
    };
    format!("{}: {text}{ellipsis}", message.author)
}
