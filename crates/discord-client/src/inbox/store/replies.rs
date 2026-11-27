use super::Store;

use crate::inbox::sql::{Arg, Backend, Db, key, opt_key};
use anyhow::Context;
use anyhow::Result;

/// A recorded reply attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyRow {
    pub fingerprint: String,
    pub nonce: String,
    pub state: String,
    pub message_id: Option<u64>,
    pub reason: Option<String>,
}

pub enum Reserved {
    /// Recorded as pending; dispatch exactly once.
    New {
        nonce: String,
    },
    Existing(ReplyRow),
    Conflict,
}

impl<B: Backend> Store<B> {
    /// Records a reply attempt before it is sent, or returns the earlier
    /// attempt with the same request ID. A pending earlier attempt was
    /// interrupted or is in flight, so it becomes ambiguous.
    pub fn reserve_reply(
        &self,
        request_id: &str,
        channel_id: u64,
        parent_id: u64,
        fingerprint: &str,
        nonce: &str,
        now_ms: i64,
    ) -> Result<Reserved> {
        self.tx(|db| {
            if let Some(found) = existing_reply(db, request_id, fingerprint, now_ms)? {
                return Ok(found);
            }
            db.query(
                "INSERT INTO reply (request_id, channel_id, parent_id, fingerprint, nonce, state, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
                &[
                    request_id.into(),
                    key(channel_id),
                    key(parent_id),
                    fingerprint.into(),
                    nonce.into(),
                    Arg::Int(now_ms),
                ],
            )?;
            Ok(Reserved::New {
                nonce: nonce.to_owned(),
            })
        })
    }

    /// The earlier attempt with this request ID, if any, as
    /// [`Self::reserve_reply`] reports it, without reserving.
    pub fn find_reply(
        &self,
        request_id: &str,
        fingerprint: &str,
        now_ms: i64,
    ) -> Result<Option<Reserved>> {
        self.tx(|db| existing_reply(db, request_id, fingerprint, now_ms))
    }

    /// Records the outcome of a dispatched reply. A confirmation that
    /// already arrived through the gateway is kept.
    pub fn resolve_reply(
        &self,
        request_id: &str,
        state: &str,
        message_id: Option<u64>,
        reason: Option<&str>,
        now_ms: i64,
    ) -> Result<ReplyRow> {
        self.tx(|db| {
            db.query(
                "UPDATE reply SET state = ?2, message_id = ?3, reason = ?4, updated_at = ?5
                 WHERE request_id = ?1 AND state != 'confirmed'",
                &[
                    request_id.into(),
                    state.into(),
                    opt_key(message_id),
                    reason.into(),
                    Arg::Int(now_ms),
                ],
            )?;
            reply_row(db, request_id)?.context("reply journal entry vanished")
        })
    }
}

fn existing_reply(
    db: &mut dyn Db,
    request_id: &str,
    fingerprint: &str,
    now_ms: i64,
) -> Result<Option<Reserved>> {
    Ok(match reply_row(db, request_id)? {
        Some(row) if row.fingerprint != fingerprint => Some(Reserved::Conflict),
        Some(mut row) => {
            if row.state == "pending" {
                db.query(
                    "UPDATE reply SET state = 'ambiguous', updated_at = ?2 WHERE request_id = ?1",
                    &[request_id.into(), Arg::Int(now_ms)],
                )?;
                "ambiguous".clone_into(&mut row.state);
            }
            Some(Reserved::Existing(row))
        }
        None => None,
    })
}

fn reply_row(db: &mut dyn Db, request_id: &str) -> Result<Option<ReplyRow>> {
    let rows = db.query(
        "SELECT fingerprint, nonce, state, message_id, reason FROM reply WHERE request_id = ?1",
        &[request_id.into()],
    )?;
    Ok(rows.first().map(|r| ReplyRow {
        fingerprint: r[0].string().unwrap_or_default(),
        nonce: r[1].string().unwrap_or_default(),
        state: r[2].string().unwrap_or_default(),
        message_id: r[3].opt_id(),
        reason: r[4].string(),
    }))
}
