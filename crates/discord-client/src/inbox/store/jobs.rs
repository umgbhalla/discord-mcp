pub(super) mod repair;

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

/// Channel zero requests the account's recent mentions. Positive channels
/// request missing unread history. Each lease handles exactly one page.
pub(crate) struct Job {
    pub channel: u64,
    pub target: Option<u64>,
    pub session: i64,
    pub before: Option<u64>,
    pub token: String,
    pub start_revision: i64,
}

pub(super) fn seed(db: &mut dyn super::Db, session: i64) -> Result<()> {
    db.query("DELETE FROM preload_job", &[])?;
    db.query("DELETE FROM message_repair", &[])?;
    db.query(
        "INSERT INTO preload_job(channel_id,session,priority) VALUES(?1,?2,0)",
        &[super::key(0), session.into()],
    )?;
    db.query("INSERT INTO preload_job(channel_id,session,priority,before_id)
        SELECT s.channel_id, s.session, row_number() OVER (ORDER BY (c.lo IS NOT NULL),
            (s.guild_id IS NULL OR r.mention_count>0) DESC,s.last_message_id DESC,s.channel_id),
            (SELECT min(m.message_id) FROM message m WHERE m.channel_id=s.channel_id AND m.message_id>c.lo AND m.message_id<=c.hi)
        FROM scope s JOIN read_state r USING(channel_id)
        LEFT JOIN coverage c ON c.channel_id=s.channel_id AND c.hi>=s.last_message_id AND c.lo<s.last_message_id
        WHERE s.session=?1 AND s.visible AND s.history AND s.inbox_visible AND r.last_acked_id!='' AND s.last_message_id>r.last_acked_id
          AND (c.lo IS NULL OR c.lo>r.last_acked_id)", &[session.into()])?;
    Ok(())
}

impl<B: Backend> Store<B> {
    pub fn next_job_due(&self, session: i64) -> Result<Option<i64>> {
        self.job_deadline(Some(session))
    }

    /// The active database session can still have due work after an eviction
    /// that lost the socket or when there is no resumable checkpoint.
    pub fn pending_job_deadline(&self) -> Result<Option<i64>> {
        self.job_deadline(None)
    }

    fn job_deadline(&self, session: Option<i64>) -> Result<Option<i64>> {
        self.tx(|db| {
            let rows = db.query("WITH active AS (SELECT coalesce(?1,(SELECT value FROM meta WHERE key='session')) AS session),
                deadlines AS (SELECT max(due,lease_until) AS at FROM preload_job JOIN active USING(session)
                UNION ALL SELECT lease_until FROM message_repair JOIN active USING(session))
                SELECT max(min(at),coalesce((SELECT value FROM meta WHERE key='preload_after'),0)) FROM deadlines",
                &[session.into()])?;
            Ok(rows.first().and_then(|r| r[0].opt_int()))
        })
    }

    pub(crate) fn claim_job(&self, session: i64, now: i64, token: &str) -> Result<Option<Job>> {
        const CLAIM: &str = "UPDATE preload_job SET lease=?3,lease_until=?4 WHERE channel_id=(
            SELECT channel_id FROM preload_job WHERE session=?1 AND due<=?2 AND lease_until<=?2
            ORDER BY priority,channel_id LIMIT 1) RETURNING channel_id,before_id";
        self.tx(|db| {
            if !self.owns_writer(db)? || now < super::checkpoint::meta(db, "preload_after")? {
                return Ok(None);
            }
            let until = now.saturating_add(60_000);
            if let Some(repair) = repair::claim(db, session, now, token, until)? {
                return Ok(Some(repair));
            }
            let rows = db.query(
                CLAIM,
                &[session.into(), now.into(), token.into(), until.into()],
            )?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            Ok(Some(Job {
                channel: row[0].id(),
                target: None,
                before: row[1].opt_id(),
                session,
                token: token.to_owned(),
                start_revision: super::checkpoint::meta(db, "revision")?,
            }))
        })
    }

    /// Complete the lease and all of its writes in the same transaction.
    pub(crate) fn finish_job(
        &self,
        job: &Job,
        pages: &[serde_json::Value],
        interval: Option<crate::inbox::coverage::Interval>,
        cooldown: Option<i64>,
        next_before: Option<u64>,
    ) -> Result<()> {
        const FINISH: &str = "DELETE FROM preload_job WHERE channel_id=?1 AND session=?2 AND lease=?3 RETURNING channel_id";
        const ACCESS: &str = "SELECT acl_generation FROM scope WHERE channel_id=?1 AND session=?2
            AND visible AND history AND acl_revision<=?3";
        self.tx(|db| {
            if !self.owns_writer(db)? {
                return Ok(());
            }
            if let Some(target) = job.target {
                return repair::finish(db,job,target,pages,cooldown);
            }
            if let Some(deadline) = cooldown {
                // Throttled: keep the job, released, due when the cooldown
                // lapses. Deleting it here lost the backfill for good.
                db.query(
                    "UPDATE preload_job SET lease=NULL,lease_until=0,due=max(due,?4)
                        WHERE channel_id=?1 AND session=?2 AND lease=?3",
                    &[
                        super::key(job.channel),
                        job.session.into(),
                        job.token.as_str().into(),
                        deadline.into(),
                    ],
                )?;
                return set_cooldown(db, deadline);
            }
            let claimed = db.query(
                FINISH,
                &[
                    super::key(job.channel),
                    job.session.into(),
                    job.token.as_str().into(),
                ],
            )?;
            if claimed.is_empty() {
                return Ok(());
            }
            let mut channels = std::collections::BTreeMap::<u64, Vec<serde_json::Value>>::new();
            for body in pages {
                let id = super::messages::id_of(&body["channel_id"]);
                if id != 0 && (job.channel == 0 || id == job.channel) {
                    channels.entry(id).or_default().push(body.clone());
                }
            }
            if job.channel != 0 && interval.is_some() {
                channels.entry(job.channel).or_default();
            }
            for (id, bodies) in channels {
                let rows = db.query(
                    ACCESS,
                    &[
                        super::key(id),
                        job.session.into(),
                        job.start_revision.into(),
                    ],
                )?;
                if let Some(row) = rows.first() {
                    let fence = super::Fence {
                        session: job.session,
                        acl_generation: row[0].int(),
                        start_revision: job.start_revision,
                    };
                    super::messages::merge_page(
                        db,
                        id,
                        fence,
                        &bodies,
                        interval,
                        job.channel == 0,
                    )?;
                }
            }
            if let Some(next) = next_before.filter(|id| *id>0 && job.before.is_none_or(|before|*id<before)) {
                let eligible = if job.channel == 0 {
                    !db.query("SELECT 1 FROM scope s LEFT JOIN read_state r USING(channel_id)
                        WHERE s.session=?1 AND s.inbox_visible AND s.visible AND s.history AND (r.last_acked_id IS NULL OR r.last_acked_id<?2) LIMIT 1",
                        &[job.session.into(),super::key(next)])?.is_empty()
                } else {
                    !db.query("SELECT 1 FROM scope s JOIN read_state r USING(channel_id)
                        WHERE s.channel_id=?1 AND s.session=?2 AND s.inbox_visible AND s.visible AND s.history
                        AND s.acl_revision<=?3 AND r.last_acked_id!='' AND r.last_acked_id<?4",
                        &[super::key(job.channel),job.session.into(),job.start_revision.into(),super::key(next)])?.is_empty()
                };
                if eligible {
                    db.query("INSERT INTO preload_job(channel_id,session,before_id,priority)
                        SELECT ?1,?2,?3,coalesce(max(priority),0)+1 FROM preload_job",
                        &[super::key(job.channel),job.session.into(),super::key(next)])?;
                }
            }
            Ok(())
        })
    }
}

pub(super) fn set_cooldown(db: &mut dyn super::Db, deadline: i64) -> Result<()> {
    let current = super::checkpoint::meta(db, "preload_after")?;
    super::checkpoint::set_meta(db, "preload_after", deadline.max(current))
}
