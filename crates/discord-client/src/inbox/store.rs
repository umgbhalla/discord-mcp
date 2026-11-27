//! The account's inbox database, on any [`Backend`]: native SQLite or a
//! Durable Object's SQLite. Every gateway dispatch and every fetched page
//! commits in one transaction together with what it fences, so a crash on
//! either side of a commit leaves projection and checkpoint consistent.
//!
//! Access evidence is the `session` a scope was last stated in: only the
//! live session's statements authorize cached reads. A revoked or deleted
//! scope loses its cached messages, mentions, coverage and cursors in the
//! same transaction that records the change.

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use super::{
    coverage::{self, Interval},
    reduce::{Grants, Op, Reaction, ScopeRecord},
    sql::{Arg, Backend, Db, Row, count, key, opt_key},
};

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL)",
    "CREATE TABLE IF NOT EXISTS scope (
        channel_id TEXT PRIMARY KEY,
        guild_id TEXT,
        guild_name TEXT,
        parent_id TEXT,
        kind TEXT NOT NULL,
        name TEXT NOT NULL,
        last_message_id TEXT NOT NULL,
        visible INTEGER NOT NULL,
        history INTEGER NOT NULL,
        can_send INTEGER NOT NULL,
        muted INTEGER NOT NULL,
        session INTEGER NOT NULL,
        acl_generation INTEGER NOT NULL DEFAULT 0,
        revision INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS owner (account_id TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS scope_activity ON scope (session, last_message_id DESC)",
    "CREATE TABLE IF NOT EXISTS read_state (
        channel_id TEXT PRIMARY KEY,
        last_acked_id TEXT NOT NULL,
        mention_count INTEGER,
        revision INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS message (
        channel_id TEXT NOT NULL,
        message_id TEXT NOT NULL,
        body TEXT NOT NULL,
        partial INTEGER NOT NULL DEFAULT 0,
        deleted INTEGER NOT NULL DEFAULT 0,
        revision INTEGER NOT NULL,
        PRIMARY KEY (channel_id, message_id)
    ) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS mention (
        channel_id TEXT NOT NULL,
        message_id TEXT NOT NULL,
        revision INTEGER NOT NULL,
        PRIMARY KEY (channel_id, message_id)
    ) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS coverage (
        channel_id TEXT NOT NULL,
        lo TEXT NOT NULL,
        hi TEXT NOT NULL,
        terminal INTEGER NOT NULL,
        PRIMARY KEY (channel_id, lo)
    ) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS cursor (
        id TEXT PRIMARY KEY,
        binding TEXT NOT NULL,
        channel_id TEXT,
        state TEXT NOT NULL,
        expires_at INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS reply (
        request_id TEXT PRIMARY KEY,
        channel_id TEXT NOT NULL,
        parent_id TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        nonce TEXT NOT NULL UNIQUE,
        state TEXT NOT NULL,
        message_id TEXT,
        reason TEXT,
        updated_at INTEGER NOT NULL
    )",
];

/// A scope as stored, with the session that last stated it.
#[derive(Clone, Debug)]
pub struct ScopeRow {
    pub channel_id: u64,
    pub guild_id: Option<u64>,
    pub guild_name: Option<String>,
    pub kind: String,
    pub name: String,
    pub last_message_id: u64,
    pub grants: Grants,
    pub muted: bool,
    pub session: i64,
    pub acl_generation: i64,
}

/// Unread state as last observed from Discord.
#[derive(Clone, Copy, Debug)]
pub struct ReadRow {
    pub last_acked_id: u64,
    pub mention_count: Option<u64>,
}

/// What a page commit must still match: the scope's access as of the
/// fetch, and the store revision when the fetch started.
#[derive(Clone, Copy, Debug)]
pub struct Fence {
    pub session: i64,
    pub acl_generation: i64,
    pub start_revision: i64,
}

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

#[derive(Clone, Copy)]
pub enum SearchScope {
    Guild(u64),
    Channel(u64),
}

/// Expired cursors are dropped once they are this much older than a new one.
const CURSOR_HORIZON_MS: i64 = 24 * 3_600 * 1_000;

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
            db.query(SCHEMA[0], &[])?;
            let version = meta(db, "schema_version")?;
            if version > SCHEMA_VERSION {
                bail!(
                    "the inbox database has schema {version}, newer than this build supports ({SCHEMA_VERSION})"
                );
            }
            for statement in &SCHEMA[1..] {
                db.query(statement, &[])?;
            }
            set_meta(db, "schema_version", SCHEMA_VERSION)?;
            let stored = db.query("SELECT account_id FROM owner", &[])?;
            match stored.first().map(|r| r[0].id()) {
                Some(id) if id != account_id => bail!("inbox database belongs to another account"),
                Some(_) => Ok(()),
                None => {
                    db.query("INSERT INTO owner (account_id) VALUES (?1)", &[key(account_id)])?;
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

    pub fn revision(&self) -> Result<i64> {
        self.tx(|db| meta(db, "revision"))
    }

    // ---- gateway ----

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

    // ---- reads ----

    pub fn scope(&self, channel_id: u64) -> Result<Option<ScopeRow>> {
        self.tx(|db| {
            let rows = db.query(
                &format!("SELECT {SCOPE_COLUMNS} FROM scope s WHERE s.channel_id = ?1"),
                &[key(channel_id)],
            )?;
            Ok(rows.first().map(scope_row))
        })
    }

    pub fn read_state(&self, channel_id: u64) -> Result<Option<ReadRow>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT last_acked_id, mention_count FROM read_state WHERE channel_id = ?1",
                &[key(channel_id)],
            )?;
            Ok(rows.first().map(|r| read_row(&r[0], &r[1])))
        })
    }

    /// Visible scopes of the session: guild channels with unread messages
    /// and DMs with any activity, newest first.
    pub fn inbox_scopes(
        &self,
        session: i64,
        limit: usize,
    ) -> Result<Vec<(ScopeRow, Option<ReadRow>)>> {
        self.tx(|db| {
            let rows = db.query(
                &format!(
                    "SELECT {SCOPE_COLUMNS}, r.last_acked_id, r.mention_count
                     FROM scope s LEFT JOIN read_state r ON r.channel_id = s.channel_id
                     WHERE s.session = ?1 AND s.visible = 1 AND s.last_message_id > ?3
                       AND (s.guild_id IS NULL OR s.last_message_id > r.last_acked_id)
                     ORDER BY s.last_message_id DESC LIMIT ?2"
                ),
                &[Arg::Int(session), count(limit), key(0)],
            )?;
            Ok(rows
                .iter()
                .map(|r| {
                    let read = (r[12] != Arg::Null).then(|| read_row(&r[12], &r[13]));
                    (scope_row(r), read)
                })
                .collect())
        })
    }

    /// Mentions in scopes the session can read, newest first.
    pub fn mentions(&self, session: i64, limit: usize) -> Result<Vec<(u64, u64)>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT m.channel_id, m.message_id FROM mention m
                 JOIN scope s ON s.channel_id = m.channel_id
                 JOIN message g ON g.channel_id = m.channel_id AND g.message_id = m.message_id
                 WHERE s.session = ?1 AND s.visible = 1 AND s.history = 1 AND g.deleted = 0
                 ORDER BY m.message_id DESC LIMIT ?2",
                &[Arg::Int(session), count(limit)],
            )?;
            Ok(rows.iter().map(|r| (r[0].id(), r[1].id())).collect())
        })
    }

    /// A message's current body, unless deleted or only partly known.
    pub fn message(&self, channel_id: u64, message_id: u64) -> Result<Option<Value>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT body FROM message WHERE channel_id = ?1 AND message_id = ?2
                   AND deleted = 0 AND partial = 0",
                &[key(channel_id), key(message_id)],
            )?;
            Ok(bodies(&rows).into_iter().next())
        })
    }

    /// The newest complete message of a channel.
    pub fn latest(&self, channel_id: u64) -> Result<Option<Value>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT body FROM message WHERE channel_id = ?1 AND deleted = 0 AND partial = 0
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
                "SELECT body FROM message
                 WHERE channel_id = ?1 AND message_id > ?2 AND message_id < ?3
                   AND deleted = 0 AND partial = 0
                 ORDER BY message_id DESC LIMIT ?4",
                &[key(channel_id), key(lo), key(before), count(limit)],
            )?;
            Ok(bodies(&rows))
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
                     WHERE {column} = ?1 AND s.session = ?2 AND s.visible = 1 AND s.history = 1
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

    // ---- fetched pages ----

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
            let current = db.query(
                "SELECT session, acl_generation, visible FROM scope WHERE channel_id = ?1",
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
                upsert_fetched(db, channel_id, message_id, body, fence.start_revision, revision)?;
                if mentions {
                    db.query(
                        "INSERT OR IGNORE INTO mention (channel_id, message_id, revision) VALUES (?1, ?2, ?3)",
                        &[key(channel_id), key(message_id), Arg::Int(revision)],
                    )?;
                }
            }
            if let Some(interval) = interval {
                let mut all = coverage_of(db, channel_id)?;
                coverage::merge(&mut all, interval);
                db.query("DELETE FROM coverage WHERE channel_id = ?1", &[key(channel_id)])?;
                for i in all {
                    db.query(
                        "INSERT INTO coverage (channel_id, lo, hi, terminal) VALUES (?1, ?2, ?3, ?4)",
                        &[key(channel_id), key(i.lo), key(i.hi), i.terminal.into()],
                    )?;
                }
            }
            Ok(true)
        })
    }

    // ---- cursors ----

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

    // ---- replies ----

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

const SCOPE_COLUMNS: &str = "s.channel_id, s.guild_id, s.guild_name, s.kind, s.name, s.last_message_id, \
     s.visible, s.history, s.can_send, s.muted, s.session, s.acl_generation";

fn scope_row(r: &Row) -> ScopeRow {
    ScopeRow {
        channel_id: r[0].id(),
        guild_id: r[1].opt_id(),
        guild_name: r[2].string(),
        kind: r[3].string().unwrap_or_default(),
        name: r[4].string().unwrap_or_default(),
        last_message_id: r[5].id(),
        grants: Grants {
            view: r[6].bool(),
            history: r[7].bool(),
            send: r[8].bool(),
        },
        muted: r[9].bool(),
        session: r[10].int(),
        acl_generation: r[11].int(),
    }
}

fn read_row(last_acked: &Arg, mentions: &Arg) -> ReadRow {
    ReadRow {
        last_acked_id: last_acked.id(),
        mention_count: mentions.opt_int().and_then(|n| u64::try_from(n).ok()),
    }
}

fn bodies(rows: &[Row]) -> Vec<Value> {
    rows.iter()
        .filter_map(|r| serde_json::from_str(r[0].text()?).ok())
        .collect()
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

fn meta(db: &mut dyn Db, name: &str) -> Result<i64> {
    let rows = db.query("SELECT value FROM meta WHERE key = ?1", &[name.into()])?;
    Ok(rows.first().map_or(0, |r| r[0].int()))
}

fn set_meta(db: &mut dyn Db, name: &str, value: i64) -> Result<()> {
    db.query(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        &[name.into(), Arg::Int(value)],
    )?;
    Ok(())
}

/// Advances a counter and returns its new value.
fn increment(db: &mut dyn Db, name: &str) -> Result<i64> {
    let rows = db.query(
        "INSERT INTO meta (key, value) VALUES (?1, 1)
         ON CONFLICT (key) DO UPDATE SET value = value + 1 RETURNING value",
        &[name.into()],
    )?;
    Ok(rows.first().map_or(0, |r| r[0].int()))
}

/// Advances and returns the commit revision.
fn bump(db: &mut dyn Db) -> Result<i64> {
    increment(db, "revision")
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

fn apply_op(db: &mut dyn Db, session: i64, revision: i64, op: &Op) -> Result<i64> {
    let rev = Arg::Int(revision);
    match op {
        Op::Baseline { .. } => return increment(db, "session"),
        Op::Scope(scope) => upsert_scope(db, session, revision, scope)?,
        Op::ScopeGone { channel_id } => {
            purge(db, *channel_id)?;
            db.query(
                "UPDATE scope SET visible = 0, history = 0, can_send = 0, session = ?2,
                   acl_generation = acl_generation + 1, revision = ?3 WHERE channel_id = ?1",
                &[key(*channel_id), Arg::Int(session), rev],
            )?;
        }
        Op::ScopeUncertain { guild_id } => {
            db.query(
                "UPDATE scope SET session = 0, revision = ?2 WHERE guild_id = ?1",
                &[key(*guild_id), rev],
            )?;
        }
        Op::ReadState {
            channel_id,
            last_acked_id,
            mention_count,
        } => {
            let mentions = mention_count.and_then(|n| i64::try_from(n).ok());
            db.query(
                "INSERT INTO read_state (channel_id, last_acked_id, mention_count, revision)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (channel_id) DO UPDATE SET last_acked_id = excluded.last_acked_id,
                   mention_count = excluded.mention_count, revision = excluded.revision",
                &[key(*channel_id), key(*last_acked_id), mentions.into(), rev],
            )?;
        }
        Op::Activity {
            channel_id,
            message_id,
        } => {
            db.query(
                "UPDATE scope SET last_message_id = max(last_message_id, ?2), revision = ?3
                 WHERE channel_id = ?1",
                &[key(*channel_id), key(*message_id), rev],
            )?;
        }
        Op::Message {
            channel_id,
            message_id,
            body,
            mentions_me,
            own_nonce,
        } => {
            let (channel, message) = (key(*channel_id), key(*message_id));
            // A create right after the known head keeps the newest
            // observed range contiguous.
            db.query(
                "UPDATE coverage SET hi = ?2 WHERE channel_id = ?1 AND hi < ?2
                   AND hi = (SELECT last_message_id FROM scope WHERE channel_id = ?1)",
                &[channel.clone(), message.clone()],
            )?;
            db.query(
                "UPDATE scope SET last_message_id = max(last_message_id, ?2), revision = ?3
                 WHERE channel_id = ?1",
                &[channel.clone(), message.clone(), rev.clone()],
            )?;
            upsert_fetched(db, *channel_id, *message_id, body, revision, revision)?;
            if *mentions_me {
                db.query(
                    "INSERT OR IGNORE INTO mention (channel_id, message_id, revision) VALUES (?1, ?2, ?3)",
                    &[channel.clone(), message.clone(), rev],
                )?;
            }
            if let Some(nonce) = own_nonce {
                let parent = id_of(&body["message_reference"]["message_id"]);
                db.query(
                    "UPDATE reply SET state = 'confirmed', message_id = ?2, reason = NULL
                     WHERE nonce = ?1 AND channel_id = ?3 AND parent_id = ?4
                       AND state IN ('pending', 'ambiguous')",
                    &[nonce.as_str().into(), message, channel, key(parent)],
                )?;
            }
        }
        Op::MessagePatch {
            channel_id,
            message_id,
            fields,
        } => patch_message(db, *channel_id, *message_id, fields, revision)?,
        Op::Reaction {
            channel_id,
            message_id,
            change,
        } => react(db, *channel_id, *message_id, change, revision)?,
        Op::MessageDelete {
            channel_id,
            message_ids,
        } => {
            for message_id in message_ids {
                db.query(
                    "INSERT INTO message (channel_id, message_id, body, deleted, revision)
                     VALUES (?1, ?2, '{}', 1, ?3)
                     ON CONFLICT (channel_id, message_id) DO UPDATE SET body = '{}', deleted = 1,
                       revision = excluded.revision",
                    &[key(*channel_id), key(*message_id), rev.clone()],
                )?;
                db.query(
                    "DELETE FROM mention WHERE channel_id = ?1 AND message_id = ?2",
                    &[key(*channel_id), key(*message_id)],
                )?;
            }
        }
    }
    Ok(session)
}

fn upsert_scope(db: &mut dyn Db, session: i64, revision: i64, scope: &ScopeRecord) -> Result<()> {
    let channel_id = scope.channel_id;
    let before = db
        .query(
            "SELECT visible, history FROM scope WHERE channel_id = ?1",
            &[key(channel_id)],
        )?
        .first()
        .map(|r| (r[0].bool(), r[1].bool()));
    // Unknown access keeps the row but leaves it unverified.
    let (stated_in, access) = match scope.access {
        Some(grants) => (session, grants),
        None => (0, Grants::default()),
    };
    let lost =
        |(view, history): (bool, bool)| (view && !access.view) || (history && !access.history);
    let changed =
        scope.access.is_some() && before.is_some_and(|b| b != (access.view, access.history));
    if scope.access.is_some() && before.is_some_and(lost) {
        purge(db, channel_id)?;
    }
    db.query(
        "INSERT INTO scope (channel_id, guild_id, guild_name, parent_id, kind, name, last_message_id,
           visible, history, can_send, muted, session, acl_generation, revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13)
         ON CONFLICT (channel_id) DO UPDATE SET guild_id = excluded.guild_id,
           guild_name = excluded.guild_name, parent_id = excluded.parent_id, kind = excluded.kind,
           name = excluded.name, last_message_id = max(scope.last_message_id, excluded.last_message_id),
           visible = excluded.visible, history = excluded.history, can_send = excluded.can_send,
           muted = excluded.muted, session = excluded.session,
           acl_generation = scope.acl_generation + ?14, revision = excluded.revision",
        &[
            key(channel_id),
            opt_key(scope.guild_id),
            scope.guild_name.clone().into(),
            opt_key(scope.parent_id),
            scope.kind.into(),
            scope.name.clone().into(),
            key(scope.last_message_id),
            access.view.into(),
            access.history.into(),
            access.send.into(),
            scope.muted.into(),
            Arg::Int(stated_in),
            Arg::Int(revision),
            changed.into(),
        ],
    )?;
    Ok(())
}

/// Forgets everything cached for a scope the account lost.
fn purge(db: &mut dyn Db, channel_id: u64) -> Result<()> {
    for table in ["message", "mention", "coverage", "cursor"] {
        db.query(
            &format!("DELETE FROM {table} WHERE channel_id = ?1"),
            &[key(channel_id)],
        )?;
    }
    Ok(())
}

/// Writes a complete message body. A row changed after `start_revision`
/// (an edit seen while the page was in flight) keeps its fields and only
/// gains missing ones; a deleted row stays deleted.
fn upsert_fetched(
    db: &mut dyn Db,
    channel_id: u64,
    message_id: u64,
    body: &Value,
    start_revision: i64,
    revision: i64,
) -> Result<()> {
    let existing = db.query(
        "SELECT body, deleted, partial, revision FROM message WHERE channel_id = ?1 AND message_id = ?2",
        &[key(channel_id), key(message_id)],
    )?;
    let merged = match existing.first() {
        Some(r) if r[1].bool() => return Ok(()),
        Some(r) if r[2].bool() || r[3].int() > start_revision => {
            let mut newer: Value = r[0]
                .text()
                .and_then(|t| serde_json::from_str(t).ok())
                .unwrap_or_default();
            fill_missing(&mut newer, body);
            newer
        }
        _ => body.clone(),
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
fn patch_message(
    db: &mut dyn Db,
    channel_id: u64,
    message_id: u64,
    fields: &Value,
    revision: i64,
) -> Result<()> {
    let existing = db.query(
        "SELECT body, deleted FROM message WHERE channel_id = ?1 AND message_id = ?2",
        &[key(channel_id), key(message_id)],
    )?;
    let (body, partial) = match existing.first() {
        Some(r) if r[1].bool() => return Ok(()),
        Some(r) => {
            let mut body: Value = r[0]
                .text()
                .and_then(|t| serde_json::from_str(t).ok())
                .unwrap_or_default();
            if let (Some(body), Some(fields)) = (body.as_object_mut(), fields.as_object()) {
                body.extend(fields.clone());
            }
            (body, false)
        }
        None => (fields.clone(), true),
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
    Ok(())
}

/// Applies a reaction change to a cached, undeleted message; reactions on
/// messages the store never saw are dropped.
fn react(
    db: &mut dyn Db,
    channel_id: u64,
    message_id: u64,
    change: &Reaction,
    revision: i64,
) -> Result<()> {
    let rows = db.query(
        "SELECT body FROM message WHERE channel_id = ?1 AND message_id = ?2 AND deleted = 0",
        &[key(channel_id), key(message_id)],
    )?;
    let Some(mut body) = rows
        .first()
        .and_then(|r| r[0].text())
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
    else {
        return Ok(());
    };
    change.apply_to(&mut body);
    db.query(
        "UPDATE message SET body = ?3, revision = ?4 WHERE channel_id = ?1 AND message_id = ?2",
        &[
            key(channel_id),
            key(message_id),
            body.to_string().into(),
            Arg::Int(revision),
        ],
    )?;
    Ok(())
}

fn fill_missing(target: &mut Value, source: &Value) {
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    if let (Some(target), Some(source)) = (target.as_object_mut(), source.as_object()) {
        for (key, value) in source {
            target.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}

fn id_of(value: &Value) -> u64 {
    value.as_str().and_then(|s| s.parse().ok()).unwrap_or(0)
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::inbox::{native_db::NativeDb, reduce::Grants};

    const ME: u64 = 1;
    type TestStore = Store<NativeDb>;

    fn memory() -> TestStore {
        Store::new(NativeDb::in_memory().unwrap(), ME).unwrap()
    }

    fn scope(channel_id: u64, view: bool) -> Op {
        Op::Scope(ScopeRecord {
            channel_id,
            guild_id: Some(10),
            guild_name: Some("G".into()),
            parent_id: None,
            kind: "text",
            name: "#general".into(),
            last_message_id: 500,
            access: Some(Grants {
                view,
                history: view,
                send: view,
            }),
            muted: false,
        })
    }

    fn message(id: u64, content: &str) -> Op {
        Op::Message {
            channel_id: 100,
            message_id: id,
            body: json!({"id": id.to_string(), "channel_id": "100", "content": content, "author": {"id": "2", "username": "bob"}}),
            mentions_me: true,
            own_nonce: None,
        }
    }

    fn baseline(store: &TestStore) -> i64 {
        let ops = [
            Op::Baseline {
                account_id: ME.to_string(),
            },
            scope(100, true),
        ];
        store.apply(0, &ops).unwrap()
    }

    fn fence_now(store: &TestStore, session: i64) -> Fence {
        Fence {
            session,
            acl_generation: store.scope(100).unwrap().unwrap().acl_generation,
            start_revision: store.revision().unwrap(),
        }
    }

    #[test]
    fn ids_beyond_2_pow_53_round_trip_and_order() {
        let store = memory();
        let session = baseline(&store);
        let (low, high) = (1_568_252_501_185_003_621_u64, 1_568_252_501_185_003_622_u64);
        store
            .apply(session, &[message(high, "b"), message(low, "a")])
            .unwrap();
        let newest = store.history(100, 0, u64::MAX, 1).unwrap();
        assert_eq!(newest[0]["id"], high.to_string());
        assert_eq!(store.mentions(session, 1).unwrap(), [(100, high)]);
    }

    #[test]
    fn duplicate_dispatch_keeps_one_message_and_mention() {
        let store = memory();
        let session = baseline(&store);
        store.apply(session, &[message(600, "hi")]).unwrap();
        store.apply(session, &[message(600, "hi")]).unwrap();
        assert_eq!(store.mentions(session, 10).unwrap(), [(100, 600)]);
        assert_eq!(store.history(100, 0, u64::MAX, 10).unwrap().len(), 1);
    }

    #[test]
    fn failed_dispatch_rolls_back_projection_and_revision() {
        let store = memory();
        let session = baseline(&store);
        let revision = store.revision().unwrap();
        store
            .fail_after_ops
            .store(1, std::sync::atomic::Ordering::Relaxed);
        assert!(
            store
                .apply(session, &[message(600, "a"), message(601, "b")])
                .is_err()
        );
        assert_eq!(store.revision().unwrap(), revision);
        assert!(store.message(100, 600).unwrap().is_none());
    }

    #[test]
    fn late_page_never_resurrects_or_reverts() {
        let store = memory();
        let session = baseline(&store);
        let fence = fence_now(&store, session);
        // While the page is in flight: an edit of 601 and a delete of 602.
        store
            .apply(
                session,
                &[
                    Op::MessagePatch {
                        channel_id: 100,
                        message_id: 601,
                        fields: json!({"content": "edited"}),
                    },
                    Op::MessageDelete {
                        channel_id: 100,
                        message_ids: vec![602],
                    },
                ],
            )
            .unwrap();
        let page = [
            json!({"id": "602", "content": "old", "author": {"id": "2"}}),
            json!({"id": "601", "content": "old", "author": {"id": "2", "username": "bob"}}),
        ];
        let interval = Interval::from_page(&[602, 601], 602, false);
        assert!(
            store
                .merge_page(100, fence, &page, interval, false)
                .unwrap()
        );
        assert!(store.message(100, 602).unwrap().is_none());
        let edited = store.message(100, 601).unwrap().unwrap();
        assert_eq!(edited["content"], "edited");
        assert_eq!(edited["author"]["username"], "bob");
        let thumbs = json!({"id": null, "name": "👍"});
        let reaction = |message_id| Op::Reaction {
            channel_id: 100,
            message_id,
            change: Reaction::Add {
                emoji: thumbs.clone(),
                me: true,
                burst: false,
            },
        };
        store
            .apply(session, &[reaction(601), reaction(999)])
            .unwrap();
        let reacted = store.message(100, 601).unwrap().unwrap();
        assert_eq!(reacted["reactions"][0]["count"], 1);
        assert_eq!(reacted["reactions"][0]["me"], true);
        assert!(
            store.message(100, 999).unwrap().is_none(),
            "no row for an uncached message"
        );
        assert_eq!(
            store.coverage(100).unwrap(),
            [Interval {
                lo: 600,
                hi: 602,
                terminal: false
            }]
        );
    }

    #[test]
    fn revocation_purges_and_fences_pages() {
        let store = memory();
        let session = baseline(&store);
        store.apply(session, &[message(600, "secret")]).unwrap();
        let fence = fence_now(&store, session);
        store.apply(session, &[scope(100, false)]).unwrap();
        assert!(store.message(100, 600).unwrap().is_none());
        assert!(store.mentions(session, 10).unwrap().is_empty());
        // A page fetched before the revocation can't restore anything.
        let page = [json!({"id": "600", "content": "secret"})];
        assert!(!store.merge_page(100, fence, &page, None, false).unwrap());
        assert!(store.message(100, 600).unwrap().is_none());
        assert!(
            store
                .search(session, SearchScope::Guild(10), "secret", None, 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn new_session_unverifies_old_scopes_and_head_extends_coverage() {
        let store = memory();
        let first = baseline(&store);
        let fence = Fence {
            start_revision: 0,
            ..fence_now(&store, first)
        };
        let page = [json!({"id": "500", "content": "x"})];
        store
            .merge_page(
                100,
                fence,
                &page,
                Interval::from_page(&[500], 500, false),
                false,
            )
            .unwrap();
        store.apply(first, &[message(600, "next")]).unwrap();
        assert_eq!(store.coverage(100).unwrap()[0].hi, 600);
        assert_eq!(
            store
                .search(first, SearchScope::Channel(100), "NEX", None, 5)
                .unwrap()
                .len(),
            1
        );

        let second = store
            .apply(
                first,
                &[Op::Baseline {
                    account_id: ME.to_string(),
                }],
            )
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(store.scope(100).unwrap().unwrap().session, first);
        assert!(store.inbox_scopes(second, 10).unwrap().is_empty());
    }

    #[test]
    fn replies_are_journaled_once_and_reconciled_by_echo() {
        let store = memory();
        let session = baseline(&store);
        let reserve = |fingerprint: &str| {
            store
                .reserve_reply("r1", 100, 500, fingerprint, "n1", 0)
                .unwrap()
        };
        assert!(matches!(reserve("f"), Reserved::New { .. }));
        assert!(matches!(reserve("other"), Reserved::Conflict));
        // A retry while the first is unresolved is ambiguous, never re-sent.
        assert!(matches!(reserve("f"), Reserved::Existing(row) if row.state == "ambiguous"));
        let echo = Op::Message {
            channel_id: 100,
            message_id: 700,
            body: json!({"id": "700", "content": "ok", "message_reference": {"message_id": "500"}}),
            mentions_me: false,
            own_nonce: Some("n1".into()),
        };
        store.apply(session, &[echo]).unwrap();
        let row = store
            .resolve_reply("r1", "ambiguous", None, Some("timeout"), 1)
            .unwrap();
        assert_eq!(
            (row.state.as_str(), row.message_id),
            ("confirmed", Some(700))
        );
    }

    #[test]
    fn cursors_bind_to_their_query_and_expire() {
        let store = memory();
        store
            .put_cursor(
                "c1",
                "history|100",
                Some(100),
                &json!({"before": "5"}),
                1_000,
            )
            .unwrap();
        assert_eq!(
            store.cursor("c1", "history|100", 10).unwrap(),
            Some(json!({"before": "5"}))
        );
        assert_eq!(store.cursor("c1", "history|101", 10).unwrap(), None);
        assert_eq!(store.cursor("c1", "history|100", 2_000).unwrap(), None);
    }
}
