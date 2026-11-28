use crate::inbox::coverage;
use crate::inbox::coverage::Interval;
use crate::inbox::model::{
    Coverage, Freshness, HistoryItem, HistoryQuery, Page, Source, Upstream, page_size,
};
use crate::inbox::store::Fence;
use crate::json::ValueExt;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Host, as_of, expired, freshness_of, inaccessible, invalid, parse_id, save_cursor,
    seconds_to_ms, still_readable,
};

#[derive(Serialize, Deserialize)]
struct HistoryCursor {
    high_water: u64, // T103-T107
    before: u64,
}

/// The result of one demanded history page.
pub(super) enum Fetched {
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
    if scope.is_some() && verified.is_none() {
        return Ok(Page::empty(
            Freshness::Stale,
            Coverage::unknown(scope_name),
            as_of,
        ));
    }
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
                    notification_items: Vec::new(),
                    feature_read_states: Vec::new(),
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
    // Fetch at least the preload's page size, so a miss shares one request
    // with an in-flight preload of the same page (H9) and caches a full page;
    // the caller still gets only its `limit` newest messages.
    let page = limit.max(SHARED_PAGE);
    let (bodies, exhausted) = match fetch_history(host, channel_id, before, page).await? {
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
    if !view.matches(&host.view()) {
        return Ok(inaccessible(scope_name, as_of));
    }
    let ids: Vec<u64> = bodies.iter().map(|b| b["id"].snowflake()).collect();
    // Only positive history access lets a short page prove the start.
    let exhausted = exhausted && verified.is_some();
    let through = before.map_or_else(
        || ids.iter().copied().max().unwrap_or(head).max(head),
        |b| b.saturating_sub(1),
    );
    let interval = Interval::from_page(&ids, through, exhausted);
    let truncated = ids.len() > limit;
    let shown_ids: Vec<u64> = ids.iter().copied().take(limit).collect();
    let shown = &bodies[..ids.len().min(limit)];
    let mut items = HistoryItem::from_bodies(shown, Source::DiscordHistory);
    let mut snapshot_id = "none".to_owned();
    let mut coverage = Coverage::unknown(scope_name.clone());
    if let (Some(store), Some(fence)) = (&store, fence) {
        if store.merge_page(channel_id, fence, &bodies, interval, false)? {
            // Serve what was recorded: newer edits and deletions win.
            let current = store.recorded_page(channel_id, fence, &shown_ids)?;
            items = HistoryItem::from_bodies(&current, Source::DiscordHistory);
            snapshot_id = format!("rev-{}", store.revision()?);
            coverage = coverage::describe(
                scope_name.clone(),
                &store.coverage(channel_id)?,
                head.max(through),
            );
        } else {
            // Access changed while the page was in flight: whatever Discord
            // returned before that is not released.
            return Ok(inaccessible(scope_name, as_of));
        }
    }
    let observed_scope = store
        .as_ref()
        .map(|s| s.scope(channel_id))
        .transpose()?
        .flatten();
    if observed_scope.is_some() && !still_readable(host, channel_id)? {
        return Ok(inaccessible(scope_name, as_of));
    }
    let next_cursor = match (&store, shown_ids.iter().copied().min()) {
        (Some(store), Some(oldest)) if (!exhausted || truncated) && shown_ids.len() == limit => {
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
        notification_items: Vec::new(),
        feature_read_states: Vec::new(),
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

/// The history page size the preload uses; misses fetch at least this much.
pub(super) const SHARED_PAGE: usize = 25;

/// One page of channel history from Discord, newest first.
pub(super) async fn fetch_history<H: Host>(
    host: &H,
    channel_id: u64,
    before: Option<u64>,
    limit: usize,
) -> Result<Fetched> {
    let mut query = vec![("limit", limit.to_string())];
    if let Some(before) = before {
        query.push(("before", before.to_string()));
    }
    let view = host.view();
    let path = format!("/channels/{channel_id}/messages");
    let fetch = host.fetch(&path, query);
    let raw = if let Some(store) = view.live_store()
        && let Some(scope) = store.scope(channel_id)?
        && view.verified(&scope)
    {
        let raw = store.share_history(&scope, before, limit, fetch).await?;
        if matches!(raw.status, 403 | 404) && view.matches(&host.view()) {
            store.deny_history(&scope)?;
        }
        raw
    } else {
        std::sync::Arc::new(fetch.await?)
    };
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
