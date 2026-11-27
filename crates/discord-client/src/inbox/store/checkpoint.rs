use super::Store;

use crate::inbox::sql::{Arg, Backend, Db};
use anyhow::Result;

/// What a page commit must still match: the scope's access as of the
/// fetch, and the store revision when the fetch started.
#[derive(Clone, Copy, Debug)]
pub struct Fence {
    pub session: i64,
    pub acl_generation: i64,
    pub start_revision: i64,
}

impl<B: Backend> Store<B> {
    pub fn gateway_checkpoint(&self) -> Result<Option<crate::gateway_protocol::SessionCheckpoint>> {
        self.tx(|db| {
            let rows = db.query("SELECT gateway FROM sync_checkpoint WHERE singleton=1", &[])?;
            Ok(rows
                .first()
                .and_then(|r| r[0].text())
                .map(serde_json::from_str)
                .transpose()?)
        })
    }

    pub fn revision(&self) -> Result<i64> {
        self.tx(|db| meta(db, "revision"))
    }
}

pub(super) fn meta(db: &mut dyn Db, name: &str) -> Result<i64> {
    let rows = db.query("SELECT value FROM meta WHERE key = ?1", &[name.into()])?;
    Ok(rows.first().map_or(0, |r| r[0].int()))
}

pub(super) fn set_meta(db: &mut dyn Db, name: &str, value: i64) -> Result<()> {
    db.query(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        &[name.into(), Arg::Int(value)],
    )?;
    Ok(())
}

/// Advances a counter and returns its new value.
pub(super) fn increment(db: &mut dyn Db, name: &str) -> Result<i64> {
    let rows = db.query(
        "INSERT INTO meta (key, value) VALUES (?1, 1)
         ON CONFLICT (key) DO UPDATE SET value = value + 1 RETURNING value",
        &[name.into()],
    )?;
    Ok(rows.first().map_or(0, |r| r[0].int()))
}

/// Advances and returns the commit revision.
pub(super) fn bump(db: &mut dyn Db) -> Result<i64> {
    increment(db, "revision")
}
