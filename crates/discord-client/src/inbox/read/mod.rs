//! The inbox read operations, shared by every host: native stdio and the
//! Worker's account object run this same code over their own store and
//! Discord transport, so equivalent observations give equivalent pages. Requirement IDs: docs/target/requirements/04-unread-state.md.
//!
//! An inbox read answers from the store alone. History and search go to
//! Discord only for what the store can't cover, with one unretried request
//! each. Nothing here acknowledges a channel.

mod history;
mod inbox;
mod mentions;
mod search;

pub use history::history;
pub use inbox::inbox;
pub use mentions::preload;
pub use search::{search, search_hits};

use crate::inbox::model::{DomainError, ErrorCode, Freshness, Page};
use crate::inbox::sql::Backend;
use crate::inbox::store::{Fence, Store};
use crate::inbox::tracker::View;
use crate::snowflake;
use anyhow::Result;
use serde_json::Value;
use std::future::Future;

/// How long a continuation stays valid.
const CURSOR_TTL_MS: i64 = 15 * 60 * 1_000; // N128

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

impl Raw {
    /// The retry delay in seconds, from the header or Discord's body field.
    fn retry_seconds(&self) -> Option<f64> {
        self.retry_after
            .or_else(|| self.body["retry_after"].as_f64())
            .filter(|s| *s > 0.0)
    }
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
mod tests;
