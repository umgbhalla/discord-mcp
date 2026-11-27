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
    /// Claim a durable writer before reconnecting. A new credential invalidates
    /// the resume cursor and jobs even if it belongs to the same account.
    pub fn claim_writer(&mut self, digest: &str) -> Result<(u64, u64)> {
        let (credential, writer) = self.tx(|db| {
            let old = db.query(
                "SELECT credential_digest FROM writer_identity WHERE singleton=1",
                &[],
            )?;
            if old.first().and_then(|r| r[0].text()) != Some(digest) {
                db.query(
                    "INSERT OR REPLACE INTO writer_identity VALUES(1,?1)",
                    &[digest.into()],
                )?;
                for table in [
                    "sync_checkpoint",
                    "reducer_projection",
                    "preload_job",
                    "message_repair",
                    "halt",
                ] {
                    db.query(&format!("DELETE FROM {table}"), &[])?;
                }
                increment(db, "credential")?;
                increment(db, "session")?;
            }
            db.query(
                "UPDATE preload_job SET lease=NULL,lease_until=0 WHERE lease IS NOT NULL",
                &[],
            )?;
            db.query(
                "UPDATE message_repair SET lease=NULL,lease_until=0 WHERE lease IS NOT NULL",
                &[],
            )?;
            Ok((meta(db, "credential")?, increment(db, "writer")?))
        })?;
        self.writer = Some(writer);
        Ok((u64::try_from(credential)?, u64::try_from(writer)?))
    }

    pub(crate) fn resume_state(
        &self,
    ) -> Result<
        Option<(
            i64,
            crate::gateway_protocol::SessionCheckpoint,
            crate::inbox::State,
        )>,
    > {
        const CHECKPOINT: &str = "SELECT session,gateway FROM sync_checkpoint WHERE singleton=1 AND gateway IS NOT NULL AND session=(SELECT value FROM meta WHERE key='session')";
        self.tx(|db| {
            anyhow::ensure!(self.owns_writer(db)?, "inbox writer was replaced");
            let rows = db.query(CHECKPOINT, &[])?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            let saved: crate::gateway_protocol::SessionCheckpoint =
                serde_json::from_str(row[1].text().unwrap_or(""))?;
            let entries = db.query("SELECT field,id,body FROM reducer_projection", &[])?;
            let fields = entries
                .into_iter()
                .map(|r| {
                    (
                        r[0].string().unwrap_or_default(),
                        r[1].string().unwrap_or_default(),
                        r[2].string().unwrap_or_default(),
                    )
                })
                .collect();
            let state = crate::inbox::State::restore(fields)?;
            if state.my_id().parse::<u64>().ok() != Some(saved.account_id()) {
                return Ok(None);
            }
            Ok(Some((row[0].int(), saved, state)))
        })
    }

    pub fn invalidate_gateway(&self) -> Result<()> {
        self.tx(|db| {
            db.query("UPDATE sync_checkpoint SET gateway=NULL WHERE ?1 IS NULL OR ?1=(SELECT value FROM meta WHERE key='writer')",&[self.writer.into()])?;
            Ok(())
        })
    }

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
