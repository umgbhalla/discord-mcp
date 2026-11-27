//! Missing message bodies are fetched by ID via List Messages, outside the dispatch transaction.
use super::super::{Db, key, messages};
use super::Job;
use crate::inbox::sql::Arg;
use anyhow::Result;
use serde_json::Value;

pub(in crate::inbox::store) fn queue(
    db: &mut dyn Db,
    channel: u64,
    message: u64,
    revision: i64,
) -> Result<()> {
    db.query(
        "INSERT INTO message_repair(message_id,channel_id,session,changed)
         SELECT ?2,channel_id,session,?3 FROM scope WHERE channel_id=?1 AND visible AND history AND session>0
           AND session=(SELECT value FROM meta WHERE key='session')
           AND NOT EXISTS(SELECT 1 FROM message WHERE channel_id=?1 AND message_id=?2 AND (deleted OR NOT partial))
         ON CONFLICT(message_id) DO UPDATE SET changed=excluded.changed",
        &[key(channel),key(message),revision.into()],
    )?;
    Ok(())
}

pub(super) fn claim(
    db: &mut dyn Db,
    session: i64,
    now: i64,
    token: &str,
    until: i64,
) -> Result<Option<Job>> {
    let rows = db.query(
        "UPDATE message_repair SET lease=?3,lease_until=?4 WHERE message_id=(
        SELECT message_id FROM message_repair WHERE session=?1 AND lease_until<=?2
        ORDER BY changed,message_id LIMIT 1) RETURNING channel_id,message_id",
        &[session.into(), now.into(), token.into(), until.into()],
    )?;
    rows.first()
        .map(|row| {
            Ok(Job {
                channel: row[0].id(),
                target: Some(row[1].id()),
                before: None,
                session,
                token: token.into(),
                start_revision: super::super::checkpoint::meta(db, "revision")?,
            })
        })
        .transpose()
}

pub(super) fn finish(
    db: &mut dyn Db,
    job: &Job,
    target: u64,
    pages: &[Value],
    cooldown: Option<i64>,
) -> Result<()> {
    let rows = db.query("DELETE FROM message_repair WHERE message_id=?1 AND channel_id=?2 AND session=?3 AND lease=?4 RETURNING changed",
        &[key(target),key(job.channel),job.session.into(),job.token.as_str().into()])?;
    let Some(row) = rows.first() else {
        return Ok(());
    };
    if let Some(deadline) = cooldown {
        super::set_cooldown(db, deadline)?;
    }
    let Some(body) = pages.iter().find(|m| {
        messages::id_of(&m["id"]) == target && messages::id_of(&m["channel_id"]) == job.channel
    }) else {
        return Ok(());
    };
    // A reaction arriving mid-fetch may already be reflected in the response.
    // Obtain a fresh baseline instead of double-applying that delta.
    let changed = row[0].int();
    if changed > job.start_revision {
        return queue(db, job.channel, target, changed);
    }
    let access = db.query("SELECT acl_generation FROM scope WHERE channel_id=?1 AND session=?2 AND visible AND history AND acl_revision<=?3",
        &[key(job.channel),Arg::Int(job.session),Arg::Int(job.start_revision)])?;
    if let Some(row) = access.first() {
        let fence = super::super::Fence {
            session: job.session,
            acl_generation: row[0].int(),
            start_revision: job.start_revision,
        };
        messages::merge_page(
            db,
            job.channel,
            fence,
            std::slice::from_ref(body),
            None,
            false,
        )?;
    }
    Ok(())
}
