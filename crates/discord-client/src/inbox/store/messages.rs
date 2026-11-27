use super::{
    Store,
    checkpoint::{Fence, bump},
};
use crate::inbox::coverage;

use crate::inbox::coverage::Interval;
use crate::inbox::sql::{Arg, Backend, Db, Row, count, key};
use anyhow::Result;
use serde_json::Value;

#[derive(Clone, Copy)]
pub enum SearchScope {
    Guild(u64),
    Channel(u64),
}

impl<B: Backend> Store<B> {
    /// Confirm which reducer unread rows still pass the durable access fence.
    pub fn verified_unread(
        &self,
        session: i64,
        rows: &mut Vec<crate::inbox::Unread>,
    ) -> Result<()> {
        self.filter_unread(session, rows, &mut Vec::new())
    }

    /// Recheck the same access fence for confirmed unread rows and unknown
    /// markers. A REST denial can arrive before the reducer observes it.
    pub fn filter_unread(
        &self,
        session: i64,
        rows: &mut Vec<crate::inbox::Unread>,
        missing_markers: &mut Vec<String>,
    ) -> Result<()> {
        let ids: Vec<_> = rows
            .iter()
            .map(|r| &r.channel_id)
            .chain(missing_markers.iter())
            .filter_map(|id| id.parse::<u64>().ok())
            .map(|id| format!("{id:020}"))
            .collect();
        let allowed = self.readable_channels(&ids, session, i64::MAX)?;
        let readable = |id: &str| id.parse::<u64>().is_ok_and(|id| allowed.contains(&id));
        rows.retain(|r| readable(&r.channel_id));
        missing_markers.retain(|id| readable(id));
        Ok(())
    }

    /// A message's current body, unless deleted or only partly known.
    pub fn message(&self, channel_id: u64, message_id: u64) -> Result<Option<Value>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT body FROM message JOIN scope s USING(channel_id)
                 WHERE s.session=(SELECT value FROM meta WHERE key='session') AND s.visible AND s.history AND channel_id = ?1 AND message_id = ?2
                   AND deleted = 0 AND partial = 0",
                &[key(channel_id), key(message_id)],
            )?;
            Ok(bodies(&rows).into_iter().next())
        })
    }

    pub(crate) async fn share_history(
        &self,
        scope: &super::ScopeRow,
        before: Option<u64>,
        limit: usize,
        fetch: impl std::future::Future<Output = Result<crate::inbox::model::Raw>>,
    ) -> Result<std::sync::Arc<crate::inbox::model::Raw>> {
        let key = crate::inbox::requests::PageKey {
            session: scope.session,
            access: scope.acl_generation,
            channel: scope.channel_id,
            before,
            limit,
        };
        self.requests.share(key, fetch).await
    }

    /// The newest complete message of a channel.
    pub fn latest(&self, channel_id: u64) -> Result<Option<Value>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT body FROM message JOIN scope s USING(channel_id)
                 WHERE s.session=(SELECT value FROM meta WHERE key='session') AND s.visible AND s.history AND channel_id = ?1 AND deleted = 0 AND partial = 0
                 ORDER BY message_id DESC LIMIT 1",
                &[key(channel_id)],
            )?;
            Ok(bodies(&rows).into_iter().next())
        })
    }

    /// Up to `limit` complete messages with `lo < id < before`, newest
    /// first.
    pub fn history(
        &self,
        channel_id: u64,
        lo: u64,
        before: u64,
        limit: usize,
    ) -> Result<Vec<Value>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT body FROM message JOIN scope s USING(channel_id)
                 WHERE s.session=(SELECT value FROM meta WHERE key='session') AND s.visible AND s.history AND channel_id = ?1 AND message_id > ?2 AND message_id < ?3
                   AND deleted = 0 AND partial = 0
                 ORDER BY message_id DESC LIMIT ?4",
                &[key(channel_id), key(lo), key(before), count(limit)],
            )?;
            Ok(bodies(&rows))
        })
    }

    pub(crate) fn recorded_page(
        &self,
        channel_id: u64,
        fence: Fence,
        ids: &[u64],
    ) -> Result<Vec<Value>> {
        let keys: Vec<_> = ids.iter().map(|id| format!("{id:020}")).collect();
        self.tx(|db| Ok(bodies(&db.query("SELECT m.body FROM json_each(?1) j JOIN message m ON m.message_id=j.value
            JOIN scope s ON s.channel_id=m.channel_id WHERE m.channel_id=?2 AND NOT m.partial AND NOT m.deleted
            AND s.session=?3 AND s.session=(SELECT value FROM meta WHERE key='session') AND s.visible AND s.history AND s.acl_generation=?4
            AND coalesce((SELECT value FROM meta WHERE key='writer'),0)=?5 ORDER BY j.key",
            &[serde_json::to_string(&keys)?.into(), key(channel_id), fence.session.into(),fence.acl_generation.into(),self.writer.unwrap_or(0).into()])?)))
    }

    pub(crate) fn readable_channels(
        &self,
        ids: &[String],
        session: i64,
        start: i64,
    ) -> Result<std::collections::HashSet<u64>> {
        self.tx(|db|{
            let rows=db.query("SELECT s.channel_id FROM json_each(?1) j JOIN scope s ON s.channel_id=j.value
                WHERE s.session=?2 AND s.session=(SELECT value FROM meta WHERE key='session') AND s.visible AND s.history AND s.acl_revision<=?3
                AND coalesce((SELECT value FROM meta WHERE key='writer'),0)=?4",
                &[serde_json::to_string(ids)?.into(),session.into(),start.into(),self.writer.unwrap_or(0).into()])?;
            Ok(rows.iter().map(|r|r[0].id()).collect())
        })
    }

    pub fn coverage(&self, channel_id: u64) -> Result<Vec<Interval>> {
        self.tx(|db| coverage_of(db, channel_id))
    }

    /// Cached messages in readable scopes whose text contains `content`,
    /// newest first.
    pub fn search(
        &self,
        session: i64,
        scope: SearchScope,
        content: &str,
        author_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Value>> {
        let (column, id) = match scope {
            SearchScope::Guild(id) => ("s.guild_id", id),
            SearchScope::Channel(id) => ("s.channel_id", id),
        };
        self.tx(|db| {
            let rows = db.query(
                &format!(
                    "SELECT g.body FROM message g JOIN scope s ON s.channel_id = g.channel_id
                     WHERE {column} = ?1 AND s.session = ?2 AND s.session=(SELECT value FROM meta WHERE key='session') AND s.visible = 1 AND s.history = 1
                       AND g.deleted = 0 AND g.partial = 0
                       AND instr(lower(json_extract(g.body, '$.content')), lower(?3)) > 0
                       AND (?4 IS NULL OR json_extract(g.body, '$.author.id') = ?4)
                     ORDER BY g.message_id DESC LIMIT ?5"
                ),
                &[
                    key(id),
                    Arg::Int(session),
                    content.into(),
                    author_id.into(),
                    count(limit),
                ],
            )?;
            Ok(bodies(&rows))
        })
    }

    /// Merges a fetched newest-first page and the coverage it establishes,
    /// if the scope's access still matches `fence`. Rows changed since the
    /// fetch started keep their newer fields; deletions are never undone.
    /// Returns whether the page was committed.
    pub fn merge_page(
        &self,
        channel_id: u64,
        fence: Fence,
        pages: &[Value],
        interval: Option<Interval>,
        mentions: bool,
    ) -> Result<bool> {
        self.tx(|db| {
            if !self.owns_writer(db)? {
                return Ok(false);
            }
            merge_page(db, channel_id, fence, pages, interval, mentions)
        })
    }
}

pub(super) fn merge_page(
    db: &mut dyn Db,
    channel_id: u64,
    fence: Fence,
    pages: &[Value],
    interval: Option<Interval>,
    mentions: bool,
) -> Result<bool> {
    let current = db.query(
                "SELECT session, acl_generation, visible AND history FROM scope WHERE channel_id = ?1 AND session=(SELECT value FROM meta WHERE key='session')",
                &[key(channel_id)],
            )?;
    let matches = current.first().is_some_and(|r| {
        r[0].int() == fence.session && r[1].int() == fence.acl_generation && r[2].bool()
    });
    if !matches {
        return Ok(false);
    }
    let revision = bump(db)?;
    for body in pages {
        let message_id = id_of(&body["id"]);
        upsert_fetched(db, channel_id, message_id, body, revision)?;
        if mentions {
            index_mention(db, channel_id, message_id, Some(body), None, revision)?;
        }
    }
    if let Some(interval) = interval {
        let mut all = coverage_of(db, channel_id)?;
        coverage::merge(&mut all, interval);
        db.query(
            "DELETE FROM coverage WHERE channel_id = ?1",
            &[key(channel_id)],
        )?;
        for i in all {
            db.query(
                "INSERT INTO coverage (channel_id, lo, hi, terminal) VALUES (?1, ?2, ?3, ?4)",
                &[key(channel_id), key(i.lo), key(i.hi), i.terminal.into()],
            )?;
        }
    }
    Ok(true)
}

/// Re-evaluate the canonical stored body. A concurrent edit or tombstone can
/// supersede the raw hit returned by the recent-mentions endpoint.
pub(super) fn index_mention(
    db: &mut dyn Db,
    channel: u64,
    id: u64,
    endorsed: Option<&Value>,
    now: Option<u64>,
    revision: i64,
) -> Result<()> {
    const INSERT: &str = "INSERT INTO mention(channel_id,message_id,revision)
        SELECT s.channel_id,?2,?3 FROM scope s LEFT JOIN read_state r USING(channel_id)
        LEFT JOIN mention_roles mr ON mr.guild_id=s.guild_id
        WHERE s.channel_id=?1 AND s.inbox_visible AND (r.last_acked_id IS NULL OR r.last_acked_id<?2)
          AND NOT EXISTS(SELECT 1 FROM dismissed_mention WHERE message_id=?2)
          AND NOT EXISTS(SELECT 1 FROM excluded_author WHERE user_id=?4)
          AND NOT EXISTS(SELECT 1 FROM owner WHERE account_id=?4)
          AND (s.guild_id IS NOT NULL OR coalesce(?5->>'type',0) != 2)
          AND (EXISTS(SELECT 1 FROM json_each(?5,'$.mentions') u JOIN owner o ON u.value->>'id'=ltrim(o.account_id,'0'))
            OR (?6 AND coalesce(?5->>'mention_everyone',0)=0 AND coalesce(json_array_length(?5,'$.mention_roles'),0)=0)
            OR (s.guild_id IS NULL AND ?7 IS NOT NULL AND (NOT s.muted OR s.mute_until<=?7))
            OR (s.guild_id IS NOT NULL AND ?5->>'mention_everyone' AND NOT coalesce(s.metadata->>'suppress_everyone',0))
            OR (s.guild_id IS NOT NULL AND NOT coalesce(s.metadata->>'suppress_roles',0) AND EXISTS
                (SELECT 1 FROM json_each(?5,'$.mention_roles') roles JOIN json_each(mr.roles) own ON own.value=roles.value)))";
    let ids = [key(channel), key(id)];
    db.query(
        "DELETE FROM mention WHERE channel_id=?1 AND message_id=?2",
        &ids,
    )?;
    let rows=db.query("SELECT body FROM message WHERE channel_id=?1 AND message_id=?2 AND NOT deleted AND NOT partial", &ids)?;
    let Some(text) = rows.first().and_then(|r| r[0].text()) else {
        return Ok(());
    };
    let body: Value = serde_json::from_str(text)?;
    let endorsed = endorsed.is_some_and(|hit| {
        [
            "edited_timestamp",
            "mentions",
            "mention_roles",
            "mention_everyone",
        ]
        .iter()
        .all(|k| hit.get(*k) == body.get(*k))
    });
    db.query(
        INSERT,
        &[
            key(channel),
            key(id),
            revision.into(),
            key(id_of(&body["author"]["id"])),
            text.into(),
            endorsed.into(),
            now.map(key).into(),
        ],
    )?;
    Ok(())
}

pub(super) fn bodies(rows: &[Row]) -> Vec<Value> {
    rows.iter()
        .filter_map(|r| serde_json::from_str(r[0].text()?).ok())
        .collect()
}

fn coverage_of(db: &mut dyn Db, channel_id: u64) -> Result<Vec<Interval>> {
    let rows = db.query(
        "SELECT lo, hi, terminal FROM coverage WHERE channel_id = ?1 ORDER BY lo",
        &[key(channel_id)],
    )?;
    Ok(rows
        .iter()
        .map(|r| Interval {
            lo: r[0].id(),
            hi: r[1].id(),
            terminal: r[2].bool(),
        })
        .collect())
}

/// Equal edits describe the same body. Each source can supply fields the
/// other lacks. A later edit owns mutable fields, including the mention list.
pub(super) fn upsert_fetched(
    db: &mut dyn Db,
    channel_id: u64,
    message_id: u64,
    body: &Value,
    revision: i64,
) -> Result<()> {
    let existing = db.query(
        "SELECT body, deleted FROM message WHERE channel_id = ?1 AND message_id = ?2",
        &[key(channel_id), key(message_id)],
    )?;
    let merged = match existing.first() {
        Some(r) if r[1].bool() => return Ok(()),
        Some(r) => {
            let mut previous: Value = serde_json::from_str(r[0].text().unwrap_or("{}"))?;
            if edit_time(&previous) >= edit_time(body) {
                fill_missing(&mut previous, body);
                previous
            } else {
                let mut newer = body.clone();
                for field in ["channel_type", "member", "metadata"] {
                    if newer.get(field).is_none()
                        && let Some(value) = previous.get(field)
                    {
                        newer[field] = value.clone();
                    }
                }
                if let Some(mentions) = newer.get_mut("mentions") {
                    fill_mentioned_users(mentions, &previous["mentions"]);
                }
                newer
            }
        }
        None => body.clone(),
    };
    db.query(
        "INSERT INTO message (channel_id, message_id, body, partial, deleted, revision)
         VALUES (?1, ?2, ?3, 0, 0, ?4)
         ON CONFLICT (channel_id, message_id) DO UPDATE SET body = excluded.body, partial = 0,
           revision = excluded.revision",
        &[
            key(channel_id),
            key(message_id),
            merged.to_string().into(),
            Arg::Int(revision),
        ],
    )?;
    Ok(())
}

/// Applies the fields an update carries. An update for an unknown message
/// is kept as a partial row until its full body arrives.
pub(super) fn patch_message(
    db: &mut dyn Db,
    channel_id: u64,
    message_id: u64,
    fields: &Value,
    revision: i64,
) -> Result<bool> {
    let existing = db.query(
        "SELECT body, deleted, partial FROM message WHERE channel_id = ?1 AND message_id = ?2",
        &[key(channel_id), key(message_id)],
    )?;
    // Discord reports false for tts on every update. Only a full message establishes it.
    let mut patch = fields.clone();
    if let Some(fields) = patch.as_object_mut() {
        fields.remove("tts");
    }
    let (body, partial) = match existing.first() {
        Some(r) if r[1].bool() => return Ok(false),
        Some(r) => {
            let mut body: Value = r[0]
                .text()
                .and_then(|t| serde_json::from_str(t).ok())
                .unwrap_or_default();
            if fields.get("edited_timestamp").is_some() && edit_time(fields) < edit_time(&body) {
                return Ok(false);
            }
            // An update carries changed fields. Preserve missing identity and
            // thread fields while letting explicit nulls and arrays replace them.
            for field in ["author", "member", "thread"] {
                if let Some(incoming) = patch.get_mut(field) {
                    fill_missing(incoming, &body[field]);
                }
            }
            if let Some(mentions) = patch.get_mut("mentions") {
                fill_mentioned_users(mentions, &body["mentions"]);
            }
            if let (Some(body), Some(fields)) = (body.as_object_mut(), patch.as_object()) {
                body.extend(fields.clone());
            }
            (body, r[2].bool())
        }
        None => (patch, true),
    };
    db.query(
        "INSERT INTO message (channel_id, message_id, body, partial, deleted, revision)
         VALUES (?1, ?2, ?3, ?4, 0, ?5)
         ON CONFLICT (channel_id, message_id) DO UPDATE SET body = excluded.body,
           revision = excluded.revision",
        &[
            key(channel_id),
            key(message_id),
            body.to_string().into(),
            partial.into(),
            Arg::Int(revision),
        ],
    )?;
    Ok(partial)
}

/// Applies a reaction change to a cached, undeleted message; reactions on
/// messages the store never saw are dropped.
pub(super) fn change_cached(
    db: &mut dyn Db,
    channel_id: u64,
    message_id: u64,
    change: impl FnOnce(&mut Value),
    revision: i64,
) -> Result<bool> {
    let rows = db.query(
        "SELECT body FROM message WHERE channel_id = ?1 AND message_id = ?2 AND deleted = 0 AND partial=0",
        &[key(channel_id), key(message_id)],
    )?;
    let Some(mut body) = rows
        .first()
        .and_then(|r| r[0].text())
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
    else {
        return Ok(false);
    };
    change(&mut body);
    db.query(
        "UPDATE message SET body = ?3, revision = ?4 WHERE channel_id = ?1 AND message_id = ?2",
        &[
            key(channel_id),
            key(message_id),
            body.to_string().into(),
            Arg::Int(revision),
        ],
    )?;
    Ok(true)
}

fn edit_time(body: &Value) -> Option<i64> {
    body["edited_timestamp"]
        .as_str()
        .and_then(crate::inbox::timestamp::micros)
}

fn fill_missing(target: &mut Value, source: &Value) {
    if let (Some(target), Some(source)) = (target.as_object_mut(), source.as_object()) {
        for (key, value) in source {
            if let Some(existing) = target.get_mut(key) {
                if key == "mentions" {
                    fill_mentioned_users(existing, value);
                } else if existing.is_object() {
                    fill_missing(existing, value);
                }
            } else {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Mention order can differ across responses. Never attach a member to a
/// different user, or add a mention that a later edit removed.
fn fill_mentioned_users(target: &mut Value, source: &Value) {
    if let (Some(users), Some(others)) = (target.as_array_mut(), source.as_array()) {
        let by_id: std::collections::HashMap<_, _> = others
            .iter()
            .filter_map(|user| Some((user["id"].as_str()?, user)))
            .collect();
        for user in users {
            if let Some(other) = user["id"].as_str().and_then(|id| by_id.get(id)) {
                fill_missing(user, other);
            }
        }
    }
}

pub(super) fn id_of(value: &Value) -> u64 {
    value.as_str().and_then(|s| s.parse().ok()).unwrap_or(0)
}
