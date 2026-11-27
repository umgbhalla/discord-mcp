//! The account's inbox database, on any [`Backend`]: native SQLite or a
//! Durable Object's SQLite. Every gateway dispatch and every fetched page
//! commits in one transaction together with what it fences, so a crash on
//! either side of a commit leaves projection and checkpoint consistent.
//!
//! Access evidence is the `session` a scope was last stated in: only the
//! live session's statements authorize cached reads. A revoked or deleted
//! scope loses its cached messages, mentions, coverage and cursors in the
//! same transaction that records the change.

mod apply;
mod checkpoint;
mod cursors;
mod jobs;
mod messages;
mod migrate;
mod read_state;
mod replies;
mod schema;

use crate::inbox::{
    reduce::Op,
    sql::{Backend, Db, key},
};
use anyhow::{Context, Result, bail};
use apply::apply_op;
use checkpoint::bump;

pub use checkpoint::Fence;
pub use messages::SearchScope;
pub use read_state::{ReadRow, ScopeRow};
pub use replies::{ReplyRow, Reserved};

pub struct Store<B> {
    backend: B,
    #[cfg(test)]
    fail_after_ops: std::sync::atomic::AtomicUsize,
}

impl<B: Backend> Store<B> {
    /// Opens the account's store on `backend`, creating its tables. Fails
    /// for another account's data or a newer schema.
    pub fn new(backend: B, account_id: u64) -> Result<Self> {
        let store = Self {
            backend,
            #[cfg(test)]
            fail_after_ops: std::sync::atomic::AtomicUsize::new(usize::MAX),
        };
        store.tx(|db| {
            migrate::apply(db)?;
            let stored = db.query("SELECT account_id FROM owner", &[])?;
            match stored.first().map(|r| r[0].id()) {
                Some(id) if id != account_id => bail!("inbox database belongs to another account"),
                Some(_) => Ok(()),
                None => {
                    db.query(
                        "INSERT INTO owner (account_id) VALUES (?1)",
                        &[key(account_id)],
                    )?;
                    Ok(())
                }
            }
        })?;
        Ok(store)
    }

    fn tx<T>(&self, mut work: impl FnMut(&mut dyn Db) -> Result<T>) -> Result<T> {
        let mut out = None;
        self.backend.transaction(&mut |db| {
            out = Some(work(db)?);
            Ok(())
        })?;
        out.context("inbox transaction returned nothing")
    }

    /// Applies one dispatch's operations atomically. `session` is the live
    /// session the operations come from; a `Baseline` starts a new one, and
    /// the session in effect afterwards is returned.
    pub fn apply(&self, session: i64, ops: &[Op]) -> Result<i64> {
        self.tx(|db| {
            let revision = bump(db)?;
            let mut session = session;
            for (n, op) in ops.iter().enumerate() {
                #[cfg(test)]
                if n >= self
                    .fail_after_ops
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    bail!("injected failure");
                }
                let _ = n;
                session = apply_op(db, session, revision, op)?;
            }
            Ok(session)
        })
    }
}

#[cfg(all(test, feature = "native"))]
mod tests;
