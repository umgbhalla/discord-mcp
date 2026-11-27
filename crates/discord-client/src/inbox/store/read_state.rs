use super::Store;

use crate::inbox::reduce::{Grants, ScopeRecord};
use crate::inbox::sql::{Arg, Backend, Db, Row, count, key, opt_key};
use anyhow::Result;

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

impl<B: Backend> Store<B> {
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

pub(super) fn upsert_scope(
    db: &mut dyn Db,
    session: i64,
    revision: i64,
    scope: &ScopeRecord,
) -> Result<()> {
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
pub(super) fn purge(db: &mut dyn Db, channel_id: u64) -> Result<()> {
    for table in ["message", "mention", "coverage", "cursor"] {
        db.query(
            &format!("DELETE FROM {table} WHERE channel_id = ?1"),
            &[key(channel_id)],
        )?;
    }
    Ok(())
}
