//! The inbox read operations, shared by every host: native stdio and the
//! Worker's account object run this same code over their own store and
//! Discord transport, so equivalent observations give equivalent pages. Requirement IDs: docs/target/requirements/04-unread-state.md.
//!
//! An inbox read answers from the store alone. History and search go to
//! Discord only for what the store can't cover, with one unretried request
//! each. Nothing here acknowledges a channel.

use std::{collections::BTreeMap, future::Future};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    coverage::{self, Interval},
    model::{
        Coverage, CoverageState, DomainError, ErrorCode, Freshness, HistoryItem, HistoryQuery,
        InboxItem, InboxKind, InboxQuery, MAX_SEARCH_OFFSET, Page, SEARCH_PAGE, SearchHit,
        SearchQuery, Source, Upstream, page_size,
    },
    sql::Backend,
    store::{Fence, ReadRow, ScopeRow, SearchScope, Store},
    tracker::View,
};
use crate::{json::ValueExt, model::Message, snowflake};

/// How long a continuation stays valid.
const CURSOR_TTL_MS: i64 = 15 * 60 * 1_000; // N128
/// Rows an inbox manifest freezes.
const MANIFEST_ROWS: usize = 500; // N130
const MENTION_ROWS: usize = 50; // N131
/// Channels whose newest page is fetched ahead of a request.
const PRELOAD_CHANNELS: usize = 8; // N132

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

/// What a host supplies: its trusted view, a clock, randomness and one
/// unretried read-only Discord request. Hosts expose no way to send or
/// acknowledge anything here.
pub trait Host {
    type Backend: Backend;

    fn view(&self) -> View<Self::Backend>;
    fn now_ms(&self) -> i64;
    /// A fresh unguessable cursor handle.
    fn random_id(&self) -> String;
    fn fetch(
        &self,
        path: &str,
        query: Vec<(&'static str, String)>,
    ) -> impl Future<Output = Result<Raw>>;
    /// The guild of a channel, or `None` for a DM.
    fn guild_of(&self, channel_id: u64) -> impl Future<Output = Result<Option<u64>>>;
    /// A short pause between background requests.
    fn pause(&self) -> impl Future<Output = ()>;
    fn set_preloaded(&self, session: i64);
}

/// An inbox row's identity in a manifest.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct RowKey {
    kind: InboxKind,
    channel: u64,
    message: Option<u64>,
    activity: u64,
}

impl Raw {
    /// The retry delay in seconds, from the header or Discord's body field.
    fn retry_seconds(&self) -> Option<f64> {
        self.retry_after
            .or_else(|| self.body["retry_after"].as_f64())
            .filter(|s| *s > 0.0)
    }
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

#[derive(Serialize, Deserialize)]
struct HistoryCursor {
    high_water: u64, // T103-T107
    before: u64,
}

#[derive(Serialize, Deserialize)]
struct SearchCursor {
    offset: usize, // T103-T114
    seen: Vec<String>,
}

/// The result of one demanded history page.
enum Fetched {
    Page {
        bodies: Vec<Value>,
        exhausted: bool,
    },
    Inaccessible,
    Upstream {
        state: Upstream,
        retry_after_ms: Option<u64>,
    },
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

/// Newest-first messages of a channel. Pages the store covers come from
/// it; others are fetched from Discord one page at a time and recorded, so
/// an interrupted scroll resumes where it stopped.
pub async fn history<H: Host>(host: &H, query: &HistoryQuery) -> Result<Page<HistoryItem>> {
    let as_of = as_of(host);
    let Some(channel_id) = parse_id(&query.channel_id) else {
        return Ok(invalid("channel_id must be a channel ID", as_of));
    };
    let scope_name = format!("channel:{channel_id}");
    let limit = page_size(query.limit);
    let view = host.view();
    let store = view.store.clone();
    let scope = match &store {
        Some(store) => store.scope(channel_id)?,
        None => None,
    };
    let verified = scope.as_ref().filter(|s| view.verified(s));
    if verified.is_some_and(|s| !s.grants.view || !s.grants.history) {
        return Ok(inaccessible(scope_name, as_of));
    }

    let binding = format!("history|{channel_id}");
    let cursor = match (&query.cursor, &store) {
        (Some(cursor), Some(store)) => match store.cursor(cursor, &binding, host.now_ms())? {
            Some(state) => Some(serde_json::from_value::<HistoryCursor>(state)?),
            None => return Ok(expired(scope_name, as_of)),
        },
        (Some(_), None) => return Ok(expired(scope_name, as_of)),
        (None, _) => None,
    };
    let head = verified.map_or(0, |s| s.last_message_id);
    let high_water = cursor.as_ref().map_or(head, |c| c.high_water);
    let before = cursor.as_ref().map(|c| c.before);

    // The cache answers when a covered range below the bound holds a full
    // page or reaches the channel's start.
    if let (Some(store), Some(scope)) = (&store, verified) {
        let intervals = store.coverage(channel_id)?;
        let bound = before.unwrap_or(scope.last_message_id.saturating_add(1));
        if let Some(range) = coverage::below(&intervals, bound) {
            let bodies = store.history(channel_id, range.lo, bound, limit)?;
            if bodies.len() == limit || range.terminal {
                let next_cursor = match bodies.last() {
                    Some(oldest) if bodies.len() == limit => {
                        let state = HistoryCursor {
                            high_water,
                            before: oldest["id"].snowflake(),
                        };
                        Some(save_cursor(
                            host,
                            store,
                            &binding,
                            Some(channel_id),
                            &serde_json::to_value(state)?,
                        )?)
                    }
                    _ => None,
                };
                return Ok(Page {
                    items: HistoryItem::from_bodies(&bodies, Source::Cache),
                    next_cursor,
                    snapshot_id: format!("rev-{}", store.revision()?),
                    as_of,
                    freshness: Freshness::Current,
                    source: Source::Cache,
                    coverage: coverage::describe(scope_name, &intervals, head),
                    retry_after_ms: None,
                    upstream: None,
                    error: None,
                });
            }
        }
    }

    let fence = match (&store, verified) {
        (Some(store), Some(scope)) => Some(Fence {
            session: view.session,
            acl_generation: scope.acl_generation,
            start_revision: store.revision()?,
        }),
        _ => None,
    };
    let (bodies, exhausted) = match fetch_history(host, channel_id, before, limit).await? {
        Fetched::Page { bodies, exhausted } => (bodies, exhausted),
        Fetched::Inaccessible => return Ok(inaccessible(scope_name, as_of)),
        Fetched::Upstream {
            state,
            retry_after_ms,
        } => {
            let mut page = Page::empty(freshness_of(&view), Coverage::unknown(scope_name), as_of);
            page.upstream = Some(state);
            page.retry_after_ms = retry_after_ms;
            return Ok(page);
        }
    };
    let ids: Vec<u64> = bodies.iter().map(|b| b["id"].snowflake()).collect();
    // Only positive history access lets a short page prove the start.
    let exhausted = exhausted && verified.is_some();
    let through = before.map_or_else(
        || ids.iter().copied().max().unwrap_or(head).max(head),
        |b| b.saturating_sub(1),
    );
    let interval = Interval::from_page(&ids, through, exhausted);
    let mut items = HistoryItem::from_bodies(&bodies, Source::DiscordHistory);
    let mut snapshot_id = "none".to_owned();
    let mut coverage = Coverage::unknown(scope_name.clone());
    if let (Some(store), Some(fence)) = (&store, fence) {
        if store.merge_page(channel_id, fence, &bodies, interval, false)? {
            // Serve what was recorded: newer edits and deletions win.
            let current: Vec<Value> = ids
                .iter()
                .filter_map(|id| store.message(channel_id, *id).transpose())
                .collect::<Result<_>>()?;
            items = HistoryItem::from_bodies(&current, Source::DiscordHistory);
            snapshot_id = format!("rev-{}", store.revision()?);
            coverage =
                coverage::describe(scope_name, &store.coverage(channel_id)?, head.max(through));
        } else if !still_readable(host, channel_id)? {
            // Access changed while the page was in flight: whatever Discord
            // returned before that is not released.
            return Ok(inaccessible(scope_name, as_of));
        }
    }
    let next_cursor = match (&store, ids.iter().copied().min()) {
        (Some(store), Some(oldest)) if !exhausted && ids.len() == limit => {
            let state = HistoryCursor {
                high_water,
                before: oldest,
            };
            Some(save_cursor(
                host,
                store,
                &binding,
                Some(channel_id),
                &serde_json::to_value(state)?,
            )?)
        }
        _ => None,
    };
    Ok(Page {
        items,
        next_cursor,
        snapshot_id,
        as_of,
        freshness: freshness_of(&view),
        source: Source::DiscordHistory,
        coverage,
        retry_after_ms: None,
        upstream: Some(Upstream::Ok),
        error: None,
    })
}

/// Searches Discord within an explicit guild or channel scope. While Discord
/// indexes or throttles, readable cached matches come back labeled partial
/// with the retry delay.
pub async fn search<H: Host>(host: &H, query: &SearchQuery) -> Result<Page<SearchHit>> {
    let as_of = as_of(host);
    let guild = query.guild_id.as_deref().map(parse_id);
    let channel = query.channel_id.as_deref().map(parse_id);
    if matches!(guild, Some(None)) || matches!(channel, Some(None)) {
        return Ok(invalid("guild_id and channel_id must be IDs", as_of));
    }
    let (guild, channel) = (guild.flatten(), channel.flatten());
    let view = host.view();
    let store = view.store.clone();
    if let (Some(store), Some(channel)) = (&store, channel)
        && let Some(scope) = store.scope(channel)?
        && view.verified(&scope)
        && (!scope.grants.view || !scope.grants.history)
    {
        return Ok(inaccessible(format!("channel:{channel}"), as_of));
    }
    let guild = match (guild, channel) {
        (None, Some(channel)) => host.guild_of(channel).await?,
        (guild, _) => guild,
    };
    let (path, scope_name) = match (guild, channel) {
        (Some(guild), Some(channel)) => (
            format!("/guilds/{guild}/messages/search"),
            format!("channel:{channel}"),
        ),
        (Some(guild), None) => (
            format!("/guilds/{guild}/messages/search"),
            format!("guild:{guild}"),
        ),
        (None, Some(channel)) => (
            format!("/channels/{channel}/messages/search"),
            format!("channel:{channel}"),
        ),
        (None, None) => return Ok(invalid("search needs guild_id or channel_id", as_of)),
    };
    let fingerprint = query.fingerprint(guild, channel);
    let binding = format!("search|{fingerprint}");
    let cursor = match (&query.cursor, &store) {
        (Some(cursor), Some(store)) => match store.cursor(cursor, &binding, host.now_ms())? {
            Some(state) => serde_json::from_value::<SearchCursor>(state)?,
            None => return Ok(expired(scope_name, as_of)),
        },
        (Some(_), None) => return Ok(expired(scope_name, as_of)),
        (None, _) => SearchCursor {
            offset: 0,
            seen: Vec::new(),
        },
    };

    let mut params: Vec<(&'static str, String)> = vec![
        ("limit", SEARCH_PAGE.to_string()),
        ("include_nsfw", "true".into()),
    ];
    if let (Some(_), Some(channel)) = (guild, channel) {
        params.push(("channel_id", channel.to_string()));
    }
    let filters = [
        ("content", &query.content),
        ("author_id", &query.author_id),
        ("has", &query.has),
        ("mentions", &query.mentions),
    ];
    params.extend(
        filters
            .into_iter()
            .filter_map(|(k, v)| Some((k, v.clone()?))),
    );
    if cursor.offset > 0 {
        params.push(("offset", cursor.offset.to_string()));
    }
    if let Some(before) = &query.before {
        params.push((
            "max_id",
            snowflake::parse(before).map_err(anyhow::Error::msg)?,
        ));
    }
    if let Some(after) = &query.after {
        params.push((
            "min_id",
            snowflake::parse(after).map_err(anyhow::Error::msg)?,
        ));
    }
    let raw = host.fetch(&path, params).await?;

    let mut coverage = Coverage::unknown(scope_name);
    coverage.query = Some(fingerprint);
    coverage.state = CoverageState::Partial;
    if raw.status != 200 {
        let state = match raw.status {
            202 => Upstream::Indexing,
            429 => Upstream::Throttled,
            403 | 404 => return Ok(inaccessible(coverage.scope, as_of)),
            400 => Upstream::Unsupported,
            _ => Upstream::Unavailable,
        };
        let cached = match (view.live_store(), query.content.as_deref()) {
            (Some(store), Some(content)) if view.healthy => {
                let scope = channel.map_or_else(
                    || SearchScope::Guild(guild.unwrap_or(0)),
                    SearchScope::Channel,
                );
                store.search(
                    view.session,
                    scope,
                    content,
                    query.author_id.as_deref(),
                    SEARCH_PAGE,
                )?
            }
            _ => Vec::new(),
        };
        let retry = raw.retry_seconds().or((raw.status == 202).then_some(5.0));
        return Ok(Page {
            items: cached
                .iter()
                .map(|b| SearchHit {
                    message: Message::from(b),
                    origin: Source::Cache,
                    context: Vec::new(),
                })
                .collect(),
            next_cursor: None,
            snapshot_id: "none".into(),
            as_of,
            freshness: freshness_of(&view),
            source: Source::Cache,
            coverage,
            retry_after_ms: retry.map(seconds_to_ms),
            upstream: Some(state),
            error: None,
        });
    }

    let mut seen = cursor.seen;
    let mut groups = 0;
    let mut items = Vec::new();
    for (hit, context) in search_hits(&raw.body) {
        groups += 1;
        let hit_channel = hit["channel_id"].snowflake();
        let withdrawn = match &store {
            Some(store) => store
                .scope(hit_channel)?
                .is_some_and(|s| view.verified(&s) && (!s.grants.view || !s.grants.history)),
            None => false,
        };
        let key = format!("{hit_channel}/{}", hit["id"].string());
        if withdrawn || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        items.push(SearchHit {
            message: Message::from(hit),
            origin: Source::DiscordSearch,
            context: context.into_iter().map(Message::from).collect(),
        });
    }
    let offset = cursor.offset + SEARCH_PAGE;
    let next_cursor = match &store {
        Some(store) if groups == SEARCH_PAGE && offset <= MAX_SEARCH_OFFSET => {
            let state = SearchCursor { offset, seen };
            Some(save_cursor(
                host,
                store,
                &binding,
                channel,
                &serde_json::to_value(state)?,
            )?)
        }
        _ => None,
    };
    Ok(Page {
        items,
        next_cursor,
        snapshot_id: "none".into(),
        as_of,
        freshness: freshness_of(&view),
        source: Source::DiscordSearch,
        coverage,
        retry_after_ms: None,
        upstream: Some(Upstream::Ok),
        error: None,
    })
}

/// After READY: recent mentions, then the newest page of unread DMs and
/// channels with mentions, one request at a time.
pub async fn preload<H: Host>(host: &H) -> Result<()> {
    let view = host.view();
    let Some(store) = view.live_store().filter(|_| view.healthy) else {
        return Ok(());
    };
    let query = vec![
        ("limit", "25".to_owned()),
        ("roles", "true".to_owned()),
        ("everyone", "true".to_owned()),
    ];
    let raw = host.fetch("/users/@me/mentions", query).await?;
    if raw.status == 200 {
        let mut by_channel: BTreeMap<u64, Vec<Value>> = BTreeMap::new();
        for message in raw.body.items() {
            by_channel
                .entry(message["channel_id"].snowflake())
                .or_default()
                .push(message.clone());
        }
        for (channel_id, bodies) in by_channel {
            if let Some(fence) = fence_for(store, &view, channel_id)? {
                store.merge_page(channel_id, fence, &bodies, None, true)?;
            }
        }
        host.set_preloaded(view.session);
    }
    for channel_id in store.preload_targets(view.session, PRELOAD_CHANNELS)? {
        let Some(fence) = fence_for(store, &view, channel_id)? else {
            continue;
        };
        let head = store.scope(channel_id)?.map_or(0, |s| s.last_message_id);
        if coverage::below(&store.coverage(channel_id)?, head.saturating_add(1)).is_some() {
            continue;
        }
        host.pause().await;
        if let Fetched::Page { bodies, exhausted } =
            fetch_history(host, channel_id, None, 25).await?
        {
            let ids: Vec<u64> = bodies.iter().map(|b| b["id"].snowflake()).collect();
            let through = ids.iter().copied().max().unwrap_or(head).max(head);
            let interval = Interval::from_page(&ids, through, exhausted);
            store.merge_page(channel_id, fence, &bodies, interval, false)?;
        }
    }
    Ok(())
}

/// One page of channel history from Discord, newest first.
async fn fetch_history<H: Host>(
    host: &H,
    channel_id: u64,
    before: Option<u64>,
    limit: usize,
) -> Result<Fetched> {
    let mut query = vec![("limit", limit.to_string())];
    if let Some(before) = before {
        query.push(("before", before.to_string()));
    }
    let raw = host
        .fetch(&format!("/channels/{channel_id}/messages"), query)
        .await?;
    Ok(match raw.status {
        200 => {
            let bodies: Vec<Value> = raw.body.items().cloned().collect();
            let exhausted = bodies.len() < limit;
            Fetched::Page { bodies, exhausted }
        }
        403 | 404 => Fetched::Inaccessible,
        status => Fetched::Upstream {
            state: if status == 429 {
                Upstream::Throttled
            } else {
                Upstream::Unavailable
            },
            retry_after_ms: raw.retry_seconds().map(seconds_to_ms),
        },
    })
}

/// Each search result is a group: the matching message, marked `"hit":
/// true`, possibly with context around it. Yields the hit and the rest of
/// its group; an unmarked group counts only when it holds a single message.
pub fn search_hits(result: &Value) -> impl Iterator<Item = (&Value, Vec<&Value>)> {
    result["messages"].items().filter_map(|group| {
        let Some(messages) = group.as_array() else {
            return Some((group, Vec::new())); // M274-M275, T55-T56: search hit selection.
        };
        let at = messages
            .iter()
            .position(|m| m["hit"] == true)
            .or_else(|| (messages.len() == 1).then_some(0))?;
        let context = messages
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != at)
            .map(|(_, m)| m)
            .collect();
        Some((&messages[at], context))
    })
}

/// Whether the live session currently vouches for reading the channel.
fn still_readable<H: Host>(host: &H, channel_id: u64) -> Result<bool> {
    let view = host.view(); // N81, N108
    let Some(store) = view.store.as_ref() else {
        return Ok(false);
    };
    Ok(store
        .scope(channel_id)?
        .is_some_and(|s| view.verified(&s) && s.grants.view && s.grants.history))
}

fn fence_for<B: Backend>(
    store: &Store<B>, // N81
    view: &View<B>,
    channel_id: u64,
) -> Result<Option<Fence>> {
    let Some(scope) = store.scope(channel_id)? else {
        return Ok(None);
    };
    if !(view.verified(&scope) && scope.grants.view && scope.grants.history) {
        return Ok(None);
    }
    Ok(Some(Fence {
        session: view.session,
        acl_generation: scope.acl_generation,
        start_revision: store.revision()?,
    }))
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

fn save_cursor<H: Host>(
    host: &H, // N127-N129, T103-T104
    store: &Store<H::Backend>,
    binding: &str,
    channel_id: Option<u64>,
    state: &Value,
) -> Result<String> {
    let id = host.random_id();
    store.put_cursor(
        &id,
        binding,
        channel_id,
        state,
        host.now_ms() + CURSOR_TTL_MS,
    )?;
    Ok(id)
}

/// The session's trust level; a page fetched from Discord was authorized by
/// Discord itself even when the session can't vouch for the cache.
fn freshness_of<B>(view: &View<B>) -> Freshness {
    if view.live_store().is_none() {
        Freshness::Syncing // N117
    } else if view.healthy {
        Freshness::Current
    } else {
        Freshness::Stale
    }
}

fn expired<T>(scope: impl Into<String>, as_of: String) -> Page<T> {
    Page::failed(
        DomainError::new(
            ErrorCode::CursorExpired,
            "the cursor expired or doesn't match this query; repeat the request without cursor",
        ),
        scope,
        as_of,
    )
}

fn inaccessible<T>(scope: impl Into<String>, as_of: String) -> Page<T> {
    Page::failed(
        DomainError::new(ErrorCode::Inaccessible, "not found or not accessible"),
        scope,
        as_of,
    )
}

fn invalid<T>(message: &str, as_of: String) -> Page<T> {
    Page::failed(
        DomainError::new(ErrorCode::InvalidRequest, message),
        "request",
        as_of,
    )
}

pub fn parse_id(id: &str) -> Option<u64> {
    id.parse().ok().filter(|&id| id > 0)
}

pub fn seconds_to_ms(seconds: f64) -> u64 {
    std::time::Duration::try_from_secs_f64(seconds)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn as_of<H: Host>(host: &H) -> String {
    snowflake::rfc3339(host.now_ms())
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use std::{cell::RefCell, collections::VecDeque};

    use serde_json::json;

    use super::*;
    use crate::inbox::{State, native_db::NativeDb, tracker::Tracker};

    const NOW: u64 = 1 << 60;

    /// A host with scripted Discord responses that records every request.
    struct Fixture {
        tracker: Tracker<NativeDb>,
        responses: RefCell<VecDeque<Raw>>,
        requests: RefCell<Vec<String>>,
        ids: RefCell<u64>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                tracker: Tracker::new(),
                responses: RefCell::default(),
                requests: RefCell::default(),
                ids: RefCell::new(0),
            }
        }

        fn dispatch(&self, seq: Option<u64>, ops: &[crate::inbox::Op]) {
            let open = |account| Store::new(NativeDb::in_memory()?, account);
            self.tracker.dispatch(seq, ops, open);
        }

        fn respond(&self, status: u16, body: Value) {
            self.responses.borrow_mut().push_back(Raw {
                status,
                body,
                retry_after: None,
                message: None,
            });
        }
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the fixture answers at once; real hosts await the network"
    )]
    impl Host for Fixture {
        type Backend = NativeDb;

        fn view(&self) -> View<NativeDb> {
            self.tracker.view()
        }

        fn now_ms(&self) -> i64 {
            1_800_000_000_000
        }

        fn random_id(&self) -> String {
            *self.ids.borrow_mut() += 1;
            format!("c{}", self.ids.borrow())
        }

        async fn fetch(&self, path: &str, query: Vec<(&'static str, String)>) -> Result<Raw> {
            let query: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
            self.requests
                .borrow_mut()
                .push(format!("GET {path}?{}", query.join("&")));
            self.responses
                .borrow_mut()
                .pop_front()
                .ok_or_else(|| anyhow::anyhow!("unexpected request"))
        }

        async fn guild_of(&self, _channel_id: u64) -> Result<Option<u64>> {
            Ok(Some(10))
        }

        async fn pause(&self) {}

        fn set_preloaded(&self, session: i64) {
            self.tracker.set_preloaded(session);
        }
    }

    fn ready() -> Value {
        json!({
            "user": {"id": "1"},
            "users": [{"id": "2", "username": "bob"}],
            "guilds": [{"id": "10", "properties": {"name": "G", "owner_id": "9"},
                "roles": [{"id": "10", "permissions": "68608"}],
                "channels": [
                    {"id": "100", "name": "general", "type": 0, "last_message_id": "500"},
                    {"id": "101", "name": "read", "type": 0, "last_message_id": "300"},
                ]}],
            "private_channels": [{"id": "200", "type": 1, "recipient_ids": ["2"], "last_message_id": "700"}],
            "read_state": {"entries": [
                {"id": "100", "last_message_id": "400", "mention_count": 1},
                {"id": "101", "last_message_id": "300"},
                {"id": "200", "last_message_id": "650"},
            ]},
        })
    }

    fn connected() -> (Fixture, State) {
        let host = Fixture::new();
        let mut state = State::default();
        host.dispatch(Some(1), &state.apply("READY", &ready(), NOW));
        (host, state)
    }

    fn page_of(ids: std::ops::RangeInclusive<u64>) -> Value {
        Value::Array(
            ids.rev()
                .map(|id| json!({"id": id.to_string(), "channel_id": "100", "content": format!("m{id}"), "author": {"id": "2", "username": "bob"}}))
                .collect(),
        )
    }

    fn ids(page: &Page<HistoryItem>) -> Vec<&str> {
        page.items.iter().map(|i| i.message.id.as_str()).collect()
    }

    fn names(page: &Page<InboxItem>) -> Vec<(InboxKind, &str)> {
        page.items
            .iter()
            .map(|i| (i.kind, i.channel_id.as_str()))
            .collect()
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn cold_warm_stale_and_resumed_inbox_with_zero_requests() {
        let host = Fixture::new();
        let query = InboxQuery::default();
        let cold = inbox(&host, &query).unwrap();
        assert_eq!((cold.freshness, cold.items.len()), (Freshness::Syncing, 0));
        assert_eq!(cold.coverage.state, CoverageState::Unknown);

        let mut state = State::default();
        host.dispatch(Some(1), &state.apply("READY", &ready(), NOW));
        let warm = inbox(&host, &query).unwrap();
        assert_eq!(warm.freshness, Freshness::Current);
        // Newest activity first; the fully read channel is left out.
        assert_eq!(
            names(&warm),
            [(InboxKind::Dm, "200"), (InboxKind::Channel, "100")]
        );
        assert_eq!(warm.items[1].mention_count, Some(1));
        assert_eq!(warm.items[0].unread, Some(true));

        let message = json!({"id": "800", "channel_id": "200", "author": {"id": "2", "username": "bob"}, "content": "lunch?"});
        host.dispatch(Some(2), &state.apply("MESSAGE_CREATE", &message, NOW));
        let warm = inbox(&host, &query).unwrap();
        assert_eq!(
            warm.items[0].kind,
            InboxKind::Mention,
            "the DM message counts as a mention"
        );
        assert_eq!(warm.items[1].preview.as_deref(), Some("bob: lunch?"));

        host.tracker.disconnected();
        let withheld = inbox(&host, &query).unwrap();
        assert_eq!(
            (withheld.freshness, withheld.items.len()),
            (Freshness::Stale, 0)
        );
        host.tracker.resumed();
        assert_eq!(inbox(&host, &query).unwrap().items.len(), 3);

        // A skipped sequence makes the session untrustworthy until READY.
        host.dispatch(Some(9), &[]);
        assert_eq!(inbox(&host, &query).unwrap().freshness, Freshness::Stale);
        assert!(
            host.requests.borrow().is_empty(),
            "inbox reads never reach Discord"
        );
    }

    #[test]
    fn manifest_pages_keep_order_and_drop_revoked_rows() {
        let (host, mut state) = connected();
        let first = inbox(
            &host,
            &InboxQuery {
                limit: Some(1),
                ..InboxQuery::default()
            },
        )
        .unwrap();
        assert_eq!(names(&first), [(InboxKind::Dm, "200")]);
        let cursor = first.next_cursor.clone().unwrap();
        let revoke = json!({"id": "100", "guild_id": "10", "name": "general", "type": 0,
            "permission_overwrites": [{"id": "10", "type": 0, "allow": "0", "deny": "1024"}]});
        host.dispatch(Some(2), &state.apply("CHANNEL_UPDATE", &revoke, NOW));
        let next = inbox(
            &host,
            &InboxQuery {
                limit: Some(1),
                cursor: Some(cursor),
                ..InboxQuery::default()
            },
        )
        .unwrap();
        assert!(
            next.items.is_empty(),
            "revoked rows are not released from an older manifest"
        );
        let expired = inbox(
            &host,
            &InboxQuery {
                cursor: Some("nope".into()),
                ..InboxQuery::default()
            },
        )
        .unwrap();
        assert_eq!(
            expired.error.map(|e| e.code),
            Some(ErrorCode::CursorExpired)
        );
    }

    #[test]
    fn history_fetches_recent_first_then_resumes_from_cache_and_cursor() {
        let (host, _) = connected();
        let first_query = HistoryQuery {
            channel_id: "100".into(),
            limit: Some(3),
            cursor: None,
        };
        host.respond(200, page_of(498..=500));
        let first = block_on(history(&host, &first_query)).unwrap();
        assert_eq!(ids(&first), ["500", "499", "498"]);
        assert_eq!(first.source, Source::DiscordHistory);
        assert_eq!(first.coverage.state, CoverageState::Partial);

        // The same page again comes from the store with no request.
        let again = block_on(history(&host, &first_query)).unwrap();
        assert_eq!(
            (again.source, ids(&again)),
            (Source::Cache, vec!["500", "499", "498"])
        );
        assert_eq!(host.requests.borrow().len(), 1);

        // Older pages continue below the oldest examined ID, exclusive; a
        // short page with confirmed history access marks the start.
        host.respond(200, page_of(496..=497));
        let older = HistoryQuery {
            cursor: first.next_cursor.clone(),
            ..first_query
        };
        let older_page = block_on(history(&host, &older)).unwrap();
        assert_eq!(ids(&older_page), ["497", "496"]);
        assert!(host.requests.borrow()[1].contains("before=498"));
        assert!(older_page.next_cursor.is_none());
        assert_eq!(older_page.coverage.state, CoverageState::Complete);

        // Replaying the first page's cursor after an interruption is served
        // from the committed range, without duplicates or a request.
        let replay = block_on(history(&host, &older)).unwrap();
        assert_eq!(
            (replay.source, ids(&replay)),
            (Source::Cache, vec!["497", "496"])
        );
        assert_eq!(host.requests.borrow().len(), 2);
        assert!(host.requests.borrow().iter().all(|r| !r.contains("/ack")));
    }

    #[test]
    fn history_of_a_revoked_or_missing_channel_is_inaccessible() {
        let (host, mut state) = connected();
        let revoke = json!({"id": "100", "guild_id": "10", "name": "general", "type": 0,
            "permission_overwrites": [{"id": "10", "type": 0, "allow": "0", "deny": "1024"}]});
        host.dispatch(Some(2), &state.apply("CHANNEL_UPDATE", &revoke, NOW));
        let page = block_on(history(
            &host,
            &HistoryQuery {
                channel_id: "100".into(),
                ..HistoryQuery::default()
            },
        ))
        .unwrap();
        assert_eq!(page.error.map(|e| e.code), Some(ErrorCode::Inaccessible));
        assert!(host.requests.borrow().is_empty());

        host.respond(404, Value::Null);
        let page = block_on(history(
            &host,
            &HistoryQuery {
                channel_id: "999".into(),
                ..HistoryQuery::default()
            },
        ))
        .unwrap();
        assert_eq!(page.freshness, Freshness::Inaccessible);
    }

    #[test]
    fn search_reports_indexing_with_cached_matches_then_marked_hits() {
        let (host, mut state) = connected();
        let create = json!({"id": "600", "channel_id": "100", "guild_id": "10", "content": "deploy plan", "author": {"id": "2", "username": "bob"}});
        host.dispatch(Some(2), &state.apply("MESSAGE_CREATE", &create, NOW));
        let query = SearchQuery {
            guild_id: Some("10".into()),
            content: Some("deploy".into()),
            ..SearchQuery::default()
        };

        host.respond(202, json!({"code": 110_000, "retry_after": 2}));
        let indexing = block_on(search(&host, &query)).unwrap();
        assert_eq!(indexing.upstream, Some(Upstream::Indexing));
        assert_eq!(indexing.retry_after_ms, Some(2_000));
        assert_eq!((indexing.source, indexing.items.len()), (Source::Cache, 1));
        assert_eq!(indexing.coverage.state, CoverageState::Partial);

        host.respond(429, json!({"retry_after": 1.5}));
        let throttled = block_on(search(&host, &query)).unwrap();
        assert_eq!(
            (throttled.upstream, throttled.retry_after_ms),
            (Some(Upstream::Throttled), Some(1_500))
        );

        host.respond(
            200,
            json!({"total_results": 1, "messages": [[
                {"id": "599", "channel_id": "100", "content": "before"},
                {"id": "600", "channel_id": "100", "content": "deploy plan", "hit": true},
            ]]}),
        );
        let found = block_on(search(&host, &query)).unwrap();
        assert_eq!(found.items[0].message.id, "600");
        assert_eq!(found.items[0].context[0].id, "599");
        assert_eq!(found.source, Source::DiscordSearch);
    }

    #[test]
    fn preload_records_mentions_and_recent_pages() {
        let (host, _) = connected();
        host.respond(200, json!([{"id": "450", "channel_id": "100", "guild_id": "10", "content": "@you", "author": {"id": "2", "username": "bob"}}]));
        // Newest page of the unread DM, then of the channel with a mention.
        host.respond(200, json!([{"id": "700", "channel_id": "200", "content": "hey", "author": {"id": "2", "username": "bob"}}]));
        host.respond(200, page_of(499..=500));
        block_on(preload(&host)).unwrap();
        assert!(host.requests.borrow()[1].starts_with("GET /channels/200/messages"));
        let page = inbox(&host, &InboxQuery::default()).unwrap();
        assert_eq!(page.coverage.state, CoverageState::Complete);
        assert!(
            page.items
                .iter()
                .any(|i| i.kind == InboxKind::Mention && i.message_id.as_deref() == Some("450"))
        );
    }
}
