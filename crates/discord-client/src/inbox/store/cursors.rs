use super::{Store, messages::bodies};

use crate::inbox::sql::{Arg, Backend, opt_key};
use anyhow::Result;
use serde_json::Value;

/// Expired cursors are dropped once they are this much older than a new one.
const CURSOR_HORIZON_MS: i64 = 24 * 3_600 * 1_000;

impl<B: Backend> Store<B> {
    pub fn put_cursor(
        &self,
        id: &str,
        binding: &str,
        channel_id: Option<u64>,
        state: &Value,
        expires_at: i64,
    ) -> Result<()> {
        self.tx(|db| {
            db.query(
                "DELETE FROM cursor WHERE expires_at < ?1",
                &[Arg::Int(expires_at - CURSOR_HORIZON_MS)],
            )?;
            // Replaying any live continuation extends its shared snapshot.
            if let Some(handle) = state["stored"]["id"].as_str() {
                db.query("UPDATE inbox_manifest SET expires_at=?2 WHERE id=?1 AND expires_at<?2", &[handle.into(),expires_at.into()])?;
            }
            db.query(
                "INSERT INTO cursor (id, binding, channel_id, state, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                &[
                    id.into(),
                    binding.into(),
                    opt_key(channel_id),
                    state.to_string().into(),
                    Arg::Int(expires_at),
                ],
            )?;
            Ok(())
        })
    }

    /// The state of a live cursor issued for exactly `binding`.
    pub fn cursor(&self, id: &str, binding: &str, now_ms: i64) -> Result<Option<Value>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT state FROM cursor WHERE id = ?1 AND binding = ?2 AND expires_at > ?3",
                &[id.into(), binding.into(), Arg::Int(now_ms)],
            )?;
            Ok(bodies(&rows).into_iter().next())
        })
    }
}
