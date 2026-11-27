use super::Store;

use crate::inbox::sql::{Arg, Backend, count};
use anyhow::Result;

impl<B: Backend> Store<B> {
    /// Channels worth preloading: unread DMs and channels with mentions.
    pub fn preload_targets(&self, session: i64, limit: usize) -> Result<Vec<u64>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT s.channel_id FROM scope s JOIN read_state r ON r.channel_id = s.channel_id
                 WHERE s.session = ?1 AND s.visible = 1 AND s.history = 1
                   AND s.last_message_id > r.last_acked_id
                   AND (s.guild_id IS NULL OR r.mention_count > 0)
                 ORDER BY s.last_message_id DESC LIMIT ?2",
                &[Arg::Int(session), count(limit)],
            )?;
            Ok(rows.iter().map(|r| r[0].id()).collect())
        })
    }
}
