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
mod halt;
pub use halt::{Halt, HaltKind};
mod jobs;
mod messages;
mod migrate;
mod notifications;
mod read_state;
mod replies;
mod schema;

use crate::gateway_protocol::SessionCheckpoint;
use crate::inbox::{
    reduce::Op,
    sql::{Backend, Db, key},
};
use anyhow::{Context, Result, bail};
use apply::apply_op;
use checkpoint::bump;

pub use checkpoint::Fence;
pub use messages::SearchScope;
pub(crate) use read_state::{InboxRow, ManifestKey, StoredManifest};
pub use read_state::{ReadRow, ScopeRow};
pub use replies::{ReplyRow, Reserved};

pub struct Store<B> {
    backend: B,
    requests: super::requests::Requests,
    writer: Option<i64>,
    #[cfg(test)]
    fail_after_ops: std::sync::atomic::AtomicUsize,
}

impl<B: Backend> Store<B> {
    /// Opens the account's store on `backend`, creating its tables. Fails
    /// for another account's data or a newer schema.
    pub fn new(backend: B, account_id: u64) -> Result<Self> {
        let store = Self {
            backend,
            requests: super::requests::Requests::default(),
            writer: None,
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

    fn owns_writer(&self, db: &mut dyn Db) -> Result<bool> {
        match self.writer {
            Some(writer) => Ok(writer == checkpoint::meta(db, "writer")?),
            None => Ok(checkpoint::meta(db, "writer")? == 0),
        }
    }

    /// Applies one dispatch's operations atomically. `session` is the live
    /// session the operations come from; a `Baseline` starts a new one, and
    /// the session in effect afterwards is returned.
    pub fn apply(&self, session: i64, ops: &[Op]) -> Result<i64> {
        self.commit(session, ops, None, None)
    }

    /// Commit the projection and the exact gateway cursor together. An absent
    /// resume URL still permits sequence deduplication in the live session.
    pub fn commit(
        &self,
        session: i64,
        ops: &[Op],
        seq: Option<u64>,
        gateway: Option<&SessionCheckpoint>,
    ) -> Result<i64> {
        const PREVIOUS: &str =
            "SELECT sequence FROM sync_checkpoint WHERE singleton=1 AND session=?1";
        const SAVE:&str="INSERT OR REPLACE INTO sync_checkpoint(singleton,session,sequence,gateway,last_sync_ms)
            VALUES(1,?1,?2,?3,CAST(unixepoch('subsec')*1000 AS INTEGER))";
        self.tx(|db| {
            anyhow::ensure!(self.owns_writer(db)?, "inbox writer was replaced");
            let baseline = if let Some(Op::Baseline { account_id }) = ops.first() {
                let owner = db.query("SELECT account_id FROM owner", &[])?;
                anyhow::ensure!(
                    account_id.parse::<u64>().ok() == owner.first().and_then(|r| r[0].opt_id()),
                    "READY belongs to another account"
                );
                true
            } else {
                false
            };
            if !baseline && session != checkpoint::meta(db, "session")? {
                bail!("inbox session was replaced");
            }
            if let Some(seq) = seq {
                if let Some(candidate) = gateway {
                    if let Some(writer) = self.writer {
                        anyhow::ensure!(
                            u64::try_from(writer)? == candidate.writer_generation()
                                && u64::try_from(checkpoint::meta(db, "credential")?)?
                                    == candidate.credential_generation(),
                            "gateway checkpoint generation mismatch"
                        );
                    }
                    anyhow::ensure!(
                        candidate.sequence() == seq,
                        "gateway checkpoint sequence mismatch"
                    );
                    let owner = db.query("SELECT account_id FROM owner", &[])?;
                    anyhow::ensure!(
                        owner
                            .first()
                            .is_some_and(|r| r[0].id() == candidate.account_id()),
                        "gateway checkpoint account mismatch"
                    );
                }
                if !baseline && let Some(row) = db.query(PREVIOUS, &[session.into()])?.first() {
                    let previous = row[0].id();
                    if seq <= previous {
                        return Ok(session);
                    }
                    anyhow::ensure!(
                        previous.checked_add(1) == Some(seq),
                        "inbox dispatch sequence gap"
                    );
                }
            }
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
            if baseline {
                jobs::seed(db, session)?;
            }
            if let Some(seq) = seq {
                let saved = gateway.map(serde_json::to_string).transpose()?;
                db.query(SAVE, &[session.into(), key(seq), saved.into()])?;
            } else if !ops.is_empty() {
                db.query("DELETE FROM sync_checkpoint", &[])?;
            }
            Ok(session)
        })
    }
}

#[cfg(all(test, feature = "native"))]
mod tests;
