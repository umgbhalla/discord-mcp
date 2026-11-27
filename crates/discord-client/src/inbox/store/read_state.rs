use super::Store;
use crate::inbox::model::InboxQuery;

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
    pub last_acked_id: Option<u64>,
    pub mention_count: Option<u64>,
}

/// A frozen row identity together with the current access-checked contents.
pub(crate) struct InboxRow {
    pub save_data: Option<serde_json::Value>,
    pub flags: Option<u64>,
    pub last_viewed: Option<u64>,
    pub pins_unread: bool,
    pub metadata: serde_json::Value,
    pub position: usize,
    pub scope: ScopeRow,
    pub read: ReadRow,
    pub body: Option<serde_json::Value>,
}

pub(crate) struct ManifestKey {
    pub channel: u64,
    pub message: Option<u64>,
    pub activity: u64,
    pub kind: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredManifest {
    pub id: String,
    pub total: usize,
}

pub(crate) struct FirstPage {
    pub stored: Option<StoredManifest>,
    pub required_action: Option<String>,
    pub outages: Vec<crate::inbox::model::UnavailableGuild>,
    pub keys: Vec<ManifestKey>,
    pub rows: Vec<InboxRow>,
    pub revision: i64,
}

const CANDIDATES:&str="channels AS (
                    SELECT s.channel_id, NULL AS message_id, s.last_message_id AS activity, s.kind,
                           CASE s.kind WHEN 'dm' THEN 1 WHEN 'group_dm' THEN 2 ELSE 3 END AS rank
                    FROM scope s LEFT JOIN read_state r USING(channel_id)
                    WHERE s.session=?1 AND s.session=(SELECT value FROM meta WHERE key='session') AND (s.inbox_visible OR (?7 AND s.kind IN ('message_request','spam_request'))) AND s.visible AND s.history AND ?8 NOT IN ('mentions','saved_messages') AND (?8='all_channels' OR s.last_message_id>?5 OR s.pin IS NOT NULL)
                      AND (?8='all_channels' OR (?8='activity' AND (s.guild_id IS NULL OR r.last_acked_id IS NULL OR r.last_acked_id=''))
                           OR (r.last_acked_id!='' AND s.last_message_id>r.last_acked_id) OR s.pin>coalesce(r.pin,-1))
                      AND (?8='all_channels' OR NOT s.mentions_only OR r.mention_count>0 OR (?8='activity' AND (s.guild_id IS NULL OR (coalesce(r.last_acked_id,'')='' AND r.mention_count IS NULL))))
                      AND (?2 OR NOT s.muted OR s.mute_until<=?3 OR r.mention_count>0)
                    ORDER BY activity DESC, rank, s.channel_id LIMIT ?4
                ), mentions AS (
                    SELECT m.channel_id, m.message_id, m.message_id AS activity, 'mention', 0
                    FROM mention m JOIN scope s USING(channel_id)
                    JOIN message g USING(channel_id,message_id)
                    LEFT JOIN read_state r USING(channel_id)
                    WHERE ?8 IN ('activity','mentions') AND s.session=?1 AND s.session=(SELECT value FROM meta WHERE key='session') AND s.inbox_visible AND s.visible AND s.history AND NOT g.partial AND NOT g.deleted
                      AND (r.last_acked_id IS NULL OR m.message_id>r.last_acked_id)
                    ORDER BY m.message_id DESC, m.channel_id LIMIT ?4
                ), saved AS (
                    SELECT b.channel_id,b.message_id,b.activity,'saved_message' AS kind,0 AS rank
                    FROM bookmark b JOIN scope s USING(channel_id)
                    WHERE ?8='saved_messages' AND s.session=?1 AND s.session=(SELECT value FROM meta WHERE key='session')
                    AND s.inbox_visible AND s.visible AND s.history ORDER BY b.activity DESC,b.channel_id,b.message_id LIMIT ?4
                ), candidates AS (SELECT * FROM channels UNION ALL SELECT * FROM mentions UNION ALL SELECT * FROM saved
                  ORDER BY activity DESC, rank, channel_id, message_id LIMIT ?4)";
const HYDRATE:&str="SELECT s.channel_id, s.guild_id, s.guild_name, s.kind, s.name, s.last_message_id, s.visible, s.history, s.can_send, s.muted, s.session, s.acl_generation, r.last_acked_id, r.mention_count, w.position,
                      CASE WHEN g.body IS NOT NULL THEN json_object(
                        'author',json_object('username',g.body->>'$.author.username','global_name',g.body->>'$.author.global_name'),
                        'content',CASE WHEN json_type(g.body,'$.message_snapshots[0].message')='object'
                            THEN g.body->>'$.message_snapshots[0].message.content' ELSE g.body->>'content' END,
                        'mentions',json(CASE WHEN json_type(g.body,'$.message_snapshots[0].message')='object'
                            THEN g.body->'$.message_snapshots[0].message.mentions' ELSE g.body->'mentions' END),
                        'sticker_items',json(CASE WHEN json_type(g.body,'$.message_snapshots[0].message')='object'
                            THEN g.body->'$.message_snapshots[0].message.sticker_items' ELSE g.body->'sticker_items' END)) END,
                      s.muted AND (s.mute_until IS NULL OR s.mute_until>?3) AS muted_now, r.flags,r.last_viewed,s.pin>coalesce(r.pin,-1) AS pins_unread,
                      CASE WHEN notice.body IS NULL THEN s.metadata ELSE json_set(coalesce(s.metadata,'{}'),'$.latest_reaction_notification',json(notice.body)) END, b.save_data
                    FROM wanted w CROSS JOIN scope s ON s.channel_id=w.channel_id
                    LEFT JOIN read_state r ON r.channel_id=s.channel_id
                    LEFT JOIN bookmark b ON ?8='saved_messages' AND b.channel_id=w.channel_id AND b.message_id=w.message_id
                    LEFT JOIN latest_reaction_notice notice ON notice.channel_id=s.channel_id
                      AND NOT EXISTS(SELECT 1 FROM excluded_author ex WHERE ex.user_id=notice.reactor_id)
                    LEFT JOIN message g ON g.channel_id=s.channel_id AND NOT g.partial AND NOT g.deleted
                      AND g.message_id=COALESCE(w.message_id,(SELECT message_id FROM message
                          WHERE channel_id=s.channel_id AND partial=0 AND deleted=0 ORDER BY message_id DESC LIMIT 1))
                    WHERE s.session=?1 AND s.session=(SELECT value FROM meta WHERE key='session') AND (s.inbox_visible OR (?7 AND w.message_id IS NULL AND s.kind IN ('message_request','spam_request'))) AND s.visible AND s.history
                      AND ((w.message_id IS NULL
                          AND (?8!='unread_channels' OR (r.last_acked_id!='' AND s.last_message_id>r.last_acked_id) OR s.pin>coalesce(r.pin,-1)) AND (?8='all_channels' OR NOT s.mentions_only OR r.mention_count>0 OR (?8='activity' AND (s.guild_id IS NULL OR (coalesce(r.last_acked_id,'')='' AND r.mention_count IS NULL)))) AND (?2 OR NOT s.muted OR s.mute_until<=?3 OR r.mention_count>0))
                        OR b.message_id IS NOT NULL
                        OR (?8!='saved_messages' AND g.message_id=w.message_id AND (r.last_acked_id IS NULL OR g.message_id>r.last_acked_id)
                            AND EXISTS (SELECT 1 FROM mention m WHERE m.channel_id=s.channel_id AND m.message_id=g.message_id)))";

fn inbox_row(row: &Row) -> Result<InboxRow> {
    Ok(InboxRow {
        save_data: row[21].text().map(serde_json::from_str).transpose()?,
        position: usize::try_from(row[14].int())?,
        scope: ScopeRow {
            muted: row[16].bool(),
            ..scope_row(row)
        },
        read: read_row(&row[12], &row[13]),
        body: row[15].text().map(serde_json::from_str).transpose()?,
        flags: row[17].opt_id(),
        last_viewed: row[18].opt_id(),
        pins_unread: row[19].bool(),
        metadata: row[20]
            .text()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default(),
    })
}

impl<B: Backend> Store<B> {
    /// Freeze the manifest and hydrate just the requested page in the same SELECT.
    /// Older identities carry no body and cost no message lookups.
    pub(crate) fn first_page(
        &self,
        session: i64,
        query: &InboxQuery,
        now: u64,
        page_limit: usize,
        expires_at: i64,
    ) -> Result<FirstPage> {
        // Small manifests fit in the cursor. Larger snapshots keep their sorted
        // identities in SQLite and hydrate only the current page on demand.
        const INLINE_ROWS: usize = 500;
        self.tx(|db| {
            let sql=format!("WITH {CANDIDATES},
                ordered AS MATERIALIZED (SELECT *, row_number() OVER (ORDER BY activity DESC,rank,channel_id,message_id)-1 AS position FROM candidates),
                wanted AS (SELECT * FROM ordered WHERE position<?6), hydrated AS MATERIALIZED ({HYDRATE})
                SELECT h.*, o.channel_id,o.message_id,o.activity,o.kind,meta.value,
                    CASE WHEN coalesce(o.position,0)=0 THEN
                    (SELECT json_group_array(json(body) ORDER BY guild_id) FROM guild_outage WHERE session=?1 AND session=(SELECT value FROM meta WHERE key='session')) END,
                    CASE WHEN coalesce(o.position,0)=0 THEN (SELECT required_action FROM account_notice WHERE session=?1 AND session=(SELECT value FROM meta WHERE key='session')) END
                FROM meta LEFT JOIN ordered o ON 1 LEFT JOIN hydrated h ON h.position=o.position
                WHERE meta.key='revision' ORDER BY o.position");
            let view = query.view.key();
            let mut args = [session.into(),query.include_muted.into(),key(now),count(INLINE_ROWS + 1),key(0),count(page_limit),query.include_requests.into(),view.into()];
            let records=db.query(&sql,&args)?;
            let mut page=FirstPage{stored:None,required_action:None,outages:Vec::new(),keys:Vec::new(),rows:Vec::new(),revision:0};
            for row in records {
                page.revision=row[26].int();
                if let Some(outages) = row[27].text() {
                    page.outages = serde_json::from_str(outages)?;
                    page.required_action = row[28].string();
                }
                if let Some(channel)=row[22].opt_id() {
                    page.keys.push(ManifestKey{channel,message:row[23].opt_id(),activity:row[24].id(),kind:row[25].string().unwrap_or_default()});
                    if row[14]!=Arg::Null {page.rows.push(inbox_row(&row)?);}
                }
            }
            if page.keys.len() > INLINE_ROWS {
                // A mute expiring changes the candidate set without a dispatch.
                // All reads between two expirations can share this snapshot.
                let boundary = db.query("SELECT max(mute_until) FROM scope WHERE session=?1 AND muted=1 AND mute_until<=?2",
                    &[session.into(),key(now)])?.first().and_then(|r|r[0].opt_id()).unwrap_or(0);
                let id = format!("{session}/{}/{}/{}/{boundary}/{view}",page.revision,query.include_muted,query.include_requests);
                let prior = db.query("SELECT total FROM inbox_manifest WHERE id=?1", &[id.as_str().into()])?;
                let total = if let Some(row) = prior.first() {
                    usize::try_from(row[0].int())?
                } else {
                    let now_ms = i64::try_from(now >> 22)? + 1_420_070_400_000;
                    db.query("DELETE FROM inbox_manifest_item WHERE manifest IN (SELECT id FROM inbox_manifest WHERE expires_at<?1)", &[now_ms.into()])?;
                    db.query("DELETE FROM inbox_manifest WHERE expires_at<?1", &[now_ms.into()])?;
                    args[3] = (-1_i64).into();
                    let mut params = args.to_vec();
                    params.push(id.as_str().into());
                    db.query(&format!("WITH {CANDIDATES}
                        INSERT INTO inbox_manifest_item(manifest,position,channel_id,message_id,activity,kind)
                        SELECT ?9,row_number() OVER (ORDER BY activity DESC,rank,channel_id,message_id)-1,
                            channel_id,message_id,activity,kind FROM candidates"), &params)?;
                    let counts = db.query("SELECT count(*) FROM inbox_manifest_item WHERE manifest=?1", &[id.as_str().into()])?;
                    let total = counts[0][0].int();
                    db.query("INSERT INTO inbox_manifest VALUES(?1,?2,?3)", &[id.as_str().into(),expires_at.into(),total.into()])?;
                    usize::try_from(total)?
                };
                page.keys.truncate(page_limit);
                page.stored=Some(StoredManifest{id,total});
            }
            Ok(page)
        })
    }

    pub(crate) fn stored_inbox_page(
        &self,
        session: i64,
        query: &InboxQuery,
        now: u64,
        id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<(ManifestKey, InboxRow)>> {
        self.tx(|db| {
            let sql = format!(
                "WITH wanted AS MATERIALIZED (
                    SELECT position,channel_id,message_id,activity,kind FROM inbox_manifest_item
                    WHERE manifest=?4 AND position>=?5 ORDER BY position LIMIT ?6
                ), hydrated AS ({HYDRATE})
                SELECT h.*,w.channel_id,w.message_id,w.activity,w.kind FROM hydrated h
                JOIN wanted w ON h.position=w.position ORDER BY w.position"
            );
            let rows = db.query(
                &sql,
                &[
                    session.into(),
                    query.include_muted.into(),
                    key(now),
                    id.into(),
                    count(offset),
                    count(limit),
                    query.include_requests.into(),
                    query.view.key().into(),
                ],
            )?;
            rows.iter()
                .map(|row| {
                    Ok((
                        ManifestKey {
                            channel: row[22].id(),
                            message: row[23].opt_id(),
                            activity: row[24].id(),
                            kind: row[25].string().unwrap_or_default(),
                        },
                        inbox_row(row)?,
                    ))
                })
                .collect()
        })
    }

    /// Bind fixed-width strings so neither SQLite nor JavaScript rounds IDs.
    pub(crate) fn inbox_page(
        &self,
        session: i64,
        keys: &[(String, Option<String>)],
        query: &InboxQuery,
        now: u64,
    ) -> Result<Vec<InboxRow>> {
        self.tx(|db|{
            let sql=format!("WITH wanted AS (SELECT key AS position,value->>0 AS channel_id,value->>1 AS message_id FROM json_each(?4))
                {HYDRATE} ORDER BY w.position");
            db.query(&sql,&[session.into(),query.include_muted.into(),key(now),serde_json::to_string(keys)?.into(),Arg::Null,Arg::Null,query.include_requests.into(),query.view.key().into()])?.iter().map(inbox_row).collect()
        })
    }

    pub(crate) fn feature_page(
        &self,
        session: i64,
        after: (u64, u8),
        limit: usize,
        now: u64,
    ) -> Result<Vec<crate::inbox::model::FeatureReadState>> {
        self.tx(|db|{
            let rows=db.query("SELECT body FROM feature_read_state WHERE session=?1 AND session=(SELECT value FROM meta WHERE key='session') AND (resource_id,kind)>(?2,?3)
                ORDER BY resource_id,kind LIMIT ?4",&[session.into(),key(after.0),i64::from(after.1).into(),count(limit)])?;
            rows.iter().map(|r|{
                let mut state:crate::inbox::model::FeatureReadState=serde_json::from_str(r[0].text().unwrap_or(""))?;
                let ack=state.last_acked_id.as_deref().and_then(|s|s.parse::<u64>().ok());
                state.unread=if state.read_state_type==3 {ack.map(|ack|now.saturating_sub(ack)>(86_400_000u64<<22))}
                else {state.latest_id.as_deref().and_then(|s|s.parse::<u64>().ok()).zip(ack).map(|(last,ack)|last>ack)};
                Ok(state)
            }).collect()
        })
    }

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
                "SELECT last_acked_id, mention_count FROM read_state JOIN scope s USING(channel_id) WHERE channel_id = ?1
                 AND s.visible AND s.history AND s.session>0 AND s.session=(SELECT value FROM meta WHERE key='session')",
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
                     WHERE s.session = ?1 AND s.session>0 AND s.session=(SELECT value FROM meta WHERE key='session') AND s.inbox_visible AND s.visible = 1 AND s.history=1 AND s.last_message_id > ?3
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
                 WHERE s.session = ?1 AND s.session>0 AND s.session=(SELECT value FROM meta WHERE key='session') AND s.inbox_visible AND s.visible = 1 AND s.history = 1 AND g.deleted = 0 AND g.partial=0
                   AND NOT EXISTS (SELECT 1 FROM read_state r WHERE r.channel_id=m.channel_id AND r.last_acked_id>=m.message_id)
                 ORDER BY m.message_id DESC LIMIT ?2",
                &[Arg::Int(session), count(limit)],
            )?;
            Ok(rows.iter().map(|r| (r[0].id(), r[1].id())).collect())
        })
    }
}

const SCOPE_COLUMNS: &str = "s.channel_id, s.guild_id, s.guild_name, s.kind, s.name, s.last_message_id, \
     s.visible, s.history, (s.can_send OR s.send_after_ms<=CAST(unixepoch('subsec')*1000 AS INTEGER)), s.muted, s.session, s.acl_generation";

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
        last_acked_id: last_acked.opt_id(),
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
            "SELECT visible, history, denied_session FROM scope WHERE channel_id = ?1",
            &[key(channel_id)],
        )?
        .first()
        .map(|r| (r[0].bool(), r[1].bool(), r[2].opt_int()));
    // Unknown access keeps the row but leaves it unverified.
    let grants = if before.is_some_and(|(_, _, deny)| deny == Some(session)) {
        Some(Grants::default())
    } else {
        scope.access
    };
    let (stated_in, access) = match grants {
        Some(grants) => (session, grants),
        None => (0, Grants::default()),
    };
    let changed = grants.is_some()
        && before
            .is_some_and(|(view, history, _)| (view, history) != (access.view, access.history));
    let denied = grants.is_some_and(|g| !g.view || !g.history);
    if denied {
        purge(db, channel_id)?;
    }
    db.query(
        "INSERT INTO scope (channel_id, guild_id, guild_name, parent_id, kind, name, last_message_id,
           visible, history, can_send, muted, session, acl_generation, revision, inbox_visible,acl_revision,mute_until,pin,mentions_only,metadata,send_after_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13, ?15,?13,?16,?17,?18,?19,?20)
         ON CONFLICT (channel_id) DO UPDATE SET guild_id = excluded.guild_id,
           guild_name = excluded.guild_name, parent_id = excluded.parent_id, kind = excluded.kind,
           name = excluded.name, last_message_id = CASE WHEN excluded.visible AND excluded.history AND scope.session = excluded.session
               THEN max(scope.last_message_id, excluded.last_message_id) ELSE excluded.last_message_id END,
           visible = excluded.visible, history = excluded.history, can_send = excluded.can_send,
           send_after_ms=excluded.send_after_ms, metadata=excluded.metadata, mentions_only=excluded.mentions_only,pin=excluded.pin, mute_until=excluded.mute_until, inbox_visible=excluded.inbox_visible, muted = excluded.muted, session = excluded.session,
           acl_revision=CASE WHEN ?14 OR scope.session!=excluded.session THEN excluded.revision ELSE scope.acl_revision END, acl_generation = scope.acl_generation + ?14, revision = excluded.revision",
        &[
            key(channel_id),
            opt_key(scope.guild_id),
            scope.guild_name.as_deref().filter(|_| !denied).into(),
            opt_key(scope.parent_id),
            scope.kind.into(),
            if denied { "" } else { scope.name.as_str() }.into(),
            key(if denied { 0 } else { scope.last_message_id }),
            access.view.into(),
            access.history.into(),
            access.send.into(),
            scope.muted.into(),
            Arg::Int(stated_in),
            Arg::Int(revision),
            changed.into(), scope.inbox_visible.into(),opt_key(scope.mute_until),scope.pin.filter(|_|!denied).into(),scope.mentions_only.into(),(!denied && !scope.metadata.is_null()).then(||scope.metadata.to_string()).into(), scope.send_after_ms.filter(|_|!denied).into(),
        ],
    )?;
    Ok(())
}

/// Forgets everything cached for a scope the account lost.
pub(super) fn purge(db: &mut dyn Db, channel_id: u64) -> Result<()> {
    for table in [
        "message",
        "mention",
        "coverage",
        "cursor",
        "read_state",
        "preload_job",
        "message_repair",
        "latest_reaction_notice",
        "notification_item",
        "bookmark",
    ] {
        db.query(
            &format!("DELETE FROM {table} WHERE channel_id = ?1"),
            &[key(channel_id)],
        )?;
    }
    // Unsent activity for a channel that lost access is cancelled in the
    // same transaction (BUILD.md order 4).
    crate::inbox::activity::revoke_scope(db, channel_id)
}
