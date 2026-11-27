//! The headless inbox: an account's unread channels, DMs and mentions,
//! recent-first history with resumable older pages, Discord-first search
//! and an explicit native reply.
//!
//! Everything but the native SQLite backend and the hub that drives it is
//! portable: the contract ([`model`]), the gateway reducer, the store over
//! any SQL [`sql::Backend`], the session [`tracker`] and the [`read`]
//! operations, which take their Discord transport from a [`read::Host`].
//! The native host lives in `api`; the Worker brings its own.

pub mod activity;
pub mod coverage;
#[cfg(feature = "native")]
pub(crate) mod hub;
pub mod model;
#[cfg(feature = "native")]
pub(crate) mod native_db;
mod perms;
pub mod read;
mod reduce;
mod requests;
pub mod sql;
pub mod store;
mod timestamp;
pub mod tracker;
pub mod wake;

#[cfg(feature = "native")]
pub(crate) use self::hub::Inbox;
pub use self::reduce::{FoundUser, Grants, Op, Reaction, ScopeRecord, State, Unread};
