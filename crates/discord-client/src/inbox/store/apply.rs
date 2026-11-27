use super::{
    checkpoint::increment,
    messages::{change_cached, id_of, patch_message, upsert_fetched},
    read_state::{purge, upsert_scope},
};

use crate::inbox::reduce::Op;
use crate::inbox::sql::{Arg, Db, key};
use anyhow::Result;

pub(super) fn apply_op(db: &mut dyn Db, session: i64, revision: i64, op: &Op) -> Result<i64> {
    let protected = match op {
        Op::ReadState { channel_id, .. }
        | Op::ReactionNotice { channel_id, .. }
        | Op::SavedMessage { channel_id, .. }
        | Op::Message { channel_id, .. }
        | Op::DeletedHead { channel_id, .. }
        | Op::ReindexMention { channel_id, .. }
        | Op::MessagePatch { channel_id, .. }
        | Op::MessageDelete { channel_id, .. }
        | Op::PollVote { channel_id, .. }
        | Op::Reaction { channel_id, .. } => Some(channel_id),
        _ => None,
    };
    if let Some(channel) = protected
        && db
            .query(
                "SELECT 1 FROM scope WHERE channel_id=?1 AND visible AND history AND session=?2",
                &[key(*channel), session.into()],
            )?
            .is_empty()
    {
        return Ok(session);
    }
    let rev = Arg::Int(revision);
    match op {
        Op::Observed {
            events,
            destinations,
        } => {
            use crate::inbox::activity::{GuardedEvent, ScopeFence, record};
            let credential = u64::try_from(super::checkpoint::meta(db, "credential")?)?;
            let destinations: Vec<&str> = destinations.iter().map(String::as_str).collect();
            for event in events {
                let access = match event.channel_id.as_deref() {
                    None => Some(0),
                    Some(channel) => db
                        .query(
                            "SELECT acl_generation FROM scope WHERE channel_id=?1 AND visible AND history AND session=?2",
                            &[key(channel.parse()?), session.into()],
                        )?
                        .first()
                        .map(|row| row[0].int()),
                };
                let Some(access) = access else { continue };
                let fence = ScopeFence {
                    credential_generation: credential,
                    access_generation: u64::try_from(access)?,
                };
                record(
                    db,
                    &GuardedEvent {
                        event: event.clone(),
                        fence,
                    },
                    &destinations,
                )?;
            }
        }
        Op::Recovery { full, entries } => {
            if *full {
                db.query("DELETE FROM reducer_projection", &[])?;
            }
            for chunk in entries.chunks(128) {
                db.query(
                    "INSERT OR REPLACE INTO reducer_projection(field,id,body)
                    SELECT value->>0,value->>1,value->>2 FROM json_each(?1)",
                    &[serde_json::to_string(chunk)?.into()],
                )?;
            }
        }
        Op::Baseline { .. } => {
            db.query("DELETE FROM bookmark", &[])?;
            db.query("DELETE FROM notification_item", &[])?;
            db.query("DELETE FROM latest_reaction_notice", &[])?;
            db.query("DELETE FROM account_notice", &[])?;
            db.query("DELETE FROM guild_outage", &[])?;
            db.query("DELETE FROM read_state", &[])?;
            db.query("DELETE FROM mention_roles", &[])?;
            db.query("DELETE FROM excluded_author", &[])?;
            return increment(db, "session");
        }
        Op::RequiredAction(action) => {
            if let Some(action) = action {
                db.query(
                    "INSERT OR REPLACE INTO account_notice VALUES(1,?1,?2)",
                    &[session.into(), action.as_str().into()],
                )?;
            } else {
                db.query("DELETE FROM account_notice", &[])?;
            }
        }
        Op::Scope(scope) => upsert_scope(db, session, revision, scope)?,
        Op::ScopeGone { channel_id } => {
            purge(db, *channel_id)?;
            db.query(
                "UPDATE scope SET visible = 0, history = 0, can_send = 0, session = ?2,
                   name='', guild_name=NULL, metadata=NULL, send_after_ms=NULL, pin=NULL, last_message_id='00000000000000000000',
                   acl_generation = acl_generation + 1, acl_revision=?3, revision = ?3 WHERE channel_id = ?1",
                &[key(*channel_id), Arg::Int(session), rev],
            )?;
        }
        Op::MentionRoles { guild_id, roles } => {
            db.query(
                "INSERT OR REPLACE INTO mention_roles(guild_id,roles) VALUES(?1,?2)",
                &[key(*guild_id), serde_json::to_string(roles)?.into()],
            )?;
        }
        Op::FilterAuthor { user_id, excluded } => {
            let sql = if *excluded {
                "INSERT OR IGNORE INTO excluded_author VALUES(?1)"
            } else {
                "DELETE FROM excluded_author WHERE user_id=?1"
            };
            db.query(sql, &[key(*user_id)])?;
        }
        Op::Feature(state) => {
            db.query("INSERT OR REPLACE INTO feature_read_state(resource_id,kind,session,body) VALUES(?1,?2,?3,?4)",
                &[key(state.resource_id.parse()?),i64::from(state.read_state_type).into(),session.into(),serde_json::to_string(state)?.into()])?;
        }
        Op::ReactionNotice {
            channel_id,
            message_id,
            notice,
        } => {
            db.query("INSERT OR REPLACE INTO latest_reaction_notice(channel_id,message_id,reactor_id,body)
                SELECT ?1,?2,?3,?4 WHERE NOT EXISTS(SELECT 1 FROM message WHERE channel_id=?1 AND message_id=?2 AND deleted)",
                &[key(*channel_id),key(*message_id),key(id_of(&notice["reactor_user_id"])),notice.to_string().into()])?;
        }
        Op::SavedMessage {
            channel_id,
            message_id,
            save_data,
            message,
        } => {
            let activity = save_data["saved_at"]
                .as_str()
                .and_then(crate::inbox::timestamp::micros)
                .map_or(*message_id, |time| {
                    crate::snowflake::from_unix_ms(time / 1000)
                });
            if let Some(body) = message {
                upsert_fetched(db, *channel_id, *message_id, body, revision)?;
            }
            db.query("INSERT OR REPLACE INTO bookmark(channel_id,message_id,activity,save_data)
                SELECT ?1,?2,?3,?4 WHERE NOT EXISTS(SELECT 1 FROM message WHERE channel_id=?1 AND message_id=?2 AND deleted)",
                &[key(*channel_id),key(*message_id),key(activity),save_data.to_string().into()])?;
        }
        Op::BookmarkRemoved {
            channel_id,
            message_id,
        } => {
            db.query(
                "DELETE FROM bookmark WHERE channel_id=?1 AND message_id=?2",
                &[key(*channel_id), key(*message_id)],
            )?;
        }
        Op::NotificationItem(item) => super::notifications::create(db, item, session, revision)?,
        Op::NotificationAcknowledged(id) => {
            db.query(
                "INSERT INTO notification_item(id,revision,acked) VALUES(?1,?2,1)
                ON CONFLICT(id) DO UPDATE SET acked=1",
                &[key(*id), rev],
            )?;
        }
        Op::NotificationDeleted(id) => {
            db.query(
                "INSERT OR REPLACE INTO notification_item(id,revision,deleted) VALUES(?1,?2,1)",
                &[key(*id), rev],
            )?;
        }
        Op::NotificationCompleted(kind) => {
            if let Ok(kind) = i64::try_from(*kind) {
                db.query(
                    "UPDATE notification_item SET completed=1 WHERE item_enum=?1 AND NOT deleted",
                    &[kind.into()],
                )?;
            }
        }
        Op::MentionGone { message_id } => {
            db.query(
                "INSERT OR IGNORE INTO dismissed_mention VALUES(?1)",
                &[key(*message_id)],
            )?;
            db.query(
                "DELETE FROM mention WHERE message_id=?1",
                &[key(*message_id)],
            )?;
        }
        Op::GuildAvailability { guild_id, report } => {
            if let Some(report) = report {
                db.query(
                    "INSERT OR REPLACE INTO guild_outage VALUES(?1,?2,?3)",
                    &[
                        key(*guild_id),
                        session.into(),
                        serde_json::to_string(report)?.into(),
                    ],
                )?;
            } else {
                db.query(
                    "DELETE FROM guild_outage WHERE guild_id=?1",
                    &[key(*guild_id)],
                )?;
            }
        }
        Op::GuildGone { guild_id } => {
            db.query(
                "DELETE FROM notification_item WHERE guild_id=?1",
                &[key(*guild_id)],
            )?;
            db.query(
                "DELETE FROM guild_outage WHERE guild_id=?1",
                &[key(*guild_id)],
            )?;
            db.query(
                "DELETE FROM mention_roles WHERE guild_id=?1",
                &[key(*guild_id)],
            )?;
            db.query(
                "DELETE FROM feature_read_state WHERE resource_id=?1 AND kind IN (1,3,4)",
                &[key(*guild_id)],
            )?;
            for row in db.query(
                "SELECT channel_id FROM scope WHERE guild_id=?1",
                &[key(*guild_id)],
            )? {
                apply_op(
                    db,
                    session,
                    revision,
                    &Op::ScopeGone {
                        channel_id: row[0].id(),
                    },
                )?;
            }
        }
        Op::ScopeUncertain { guild_id } => {
            db.query("DELETE FROM bookmark WHERE channel_id IN (SELECT channel_id FROM scope WHERE guild_id=?1)", &[key(*guild_id)])?;
            db.query("DELETE FROM notification_item WHERE guild_id=?1 OR channel_id IN (SELECT channel_id FROM scope WHERE guild_id=?1)", &[key(*guild_id)])?;
            db.query("DELETE FROM latest_reaction_notice WHERE channel_id IN (SELECT channel_id FROM scope WHERE guild_id=?1)", &[key(*guild_id)])?;
            db.query(
                "UPDATE feature_read_state SET session=0 WHERE resource_id=?1 AND kind IN (1,3,4)",
                &[key(*guild_id)],
            )?;
            db.query(
                "UPDATE scope SET session = 0, acl_generation=acl_generation+1, acl_revision=?2, revision = ?2 WHERE guild_id = ?1",
                &[key(*guild_id), rev],
            )?;
        }
        Op::ReadState {
            channel_id,
            last_acked_id,
            mention_count,
            flags,
            last_viewed,
            pin,
        } => {
            let mentions = mention_count.and_then(|n| i64::try_from(n).ok());
            db.query(
                "INSERT INTO read_state (channel_id, last_acked_id, mention_count, revision,flags,last_viewed,pin)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (channel_id) DO UPDATE SET last_acked_id = excluded.last_acked_id,
                   mention_count = excluded.mention_count, flags=excluded.flags,last_viewed=excluded.last_viewed,pin=excluded.pin, revision = excluded.revision",
                &[
                    key(*channel_id),
                    last_acked_id.map_or_else(|| Arg::from(""), key),
                    mentions.into(),
                    rev,
                    flags.and_then(|n|i64::try_from(n).ok()).into(),
                    last_viewed.and_then(|n|i64::try_from(n).ok()).into(),
                    (*pin).into(),
                ],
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
            // A replayed CREATE may fill absent fields but never replaces a subsequent edit.
            upsert_fetched(db, *channel_id, *message_id, body, revision)?;
            if *mentions_me {
                db.query(
                    "INSERT OR IGNORE INTO mention (channel_id, message_id, revision)
                     SELECT ?1,?2,?3 WHERE NOT EXISTS(SELECT 1 FROM dismissed_mention WHERE message_id=?2)
                     AND EXISTS(SELECT 1 FROM message WHERE channel_id=?1 AND message_id=?2 AND NOT deleted)",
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
        Op::DeletedHead {
            channel_id,
            previous,
            remaining,
        } => {
            db.query("UPDATE scope SET last_message_id=?3, revision=?4 WHERE channel_id=?1 AND last_message_id=?2",
                &[key(*channel_id), key(*previous), key(*remaining), rev])?;
        }
        Op::ReindexMention {
            channel_id,
            message_id,
            now,
        } => {
            super::messages::index_mention(
                db,
                *channel_id,
                *message_id,
                None,
                Some(*now),
                revision,
            )?;
        }
        Op::MessagePatch {
            channel_id,
            message_id,
            fields,
        } => {
            if patch_message(db, *channel_id, *message_id, fields, revision)? {
                super::jobs::repair::queue(db, *channel_id, *message_id, revision)?;
            }
        }
        Op::PollVote {
            channel_id,
            message_id,
            answer,
            add,
            mine,
        } => {
            change_or_queue(
                db,
                *channel_id,
                *message_id,
                |body| apply_vote(body, *answer, *add, *mine),
                revision,
            )?;
        }
        Op::Reaction {
            channel_id,
            message_id,
            change,
        } => change_or_queue(
            db,
            *channel_id,
            *message_id,
            |body| change.apply_to(body),
            revision,
        )?,
        Op::MessageDelete {
            channel_id,
            message_ids,
        } => {
            for message_id in message_ids {
                db.query(
                    "DELETE FROM bookmark WHERE channel_id=?1 AND message_id=?2",
                    &[key(*channel_id), key(*message_id)],
                )?;
                db.query(
                    "DELETE FROM notification_item WHERE channel_id=?1 AND message_id=?2",
                    &[key(*channel_id), key(*message_id)],
                )?;
                db.query(
                    "DELETE FROM latest_reaction_notice WHERE channel_id=?1 AND message_id=?2",
                    &[key(*channel_id), key(*message_id)],
                )?;
                db.query(
                    "DELETE FROM message_repair WHERE channel_id=?1 AND message_id=?2",
                    &[key(*channel_id), key(*message_id)],
                )?;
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

impl<B: crate::inbox::sql::Backend> super::Store<B> {
    /// A scoped REST denial invalidates cached history and outstanding pages.
    /// Only the writer and access generation that issued the request can apply it.
    pub(crate) fn deny_history(&self, scope: &super::ScopeRow) -> Result<()> {
        self.tx(|db| {
            if !self.owns_writer(db)? { return Ok(()); }
            let matches = db.query("SELECT 1 FROM scope WHERE channel_id=?1 AND session=?2
                AND session=(SELECT value FROM meta WHERE key='session') AND visible AND history AND acl_generation=?3",
                &[key(scope.channel_id),scope.session.into(),scope.acl_generation.into()])?;
            if !matches.is_empty() {
                let rev = super::checkpoint::bump(db)?;
                apply_op(db,scope.session,rev,&super::Op::ScopeGone{channel_id:scope.channel_id})?;
                db.query("UPDATE scope SET denied_session=?2 WHERE channel_id=?1",
                    &[key(scope.channel_id),scope.session.into()])?;
            }
            Ok(())
        })
    }
}

fn apply_vote(body: &mut serde_json::Value, answer: u64, add: bool, mine: bool) {
    let Some(results) = body.get_mut("poll").and_then(|p| p.get_mut("results")) else {
        return;
    };
    if results["is_finalized"] == true {
        return;
    }
    let Some(counts) = results
        .get_mut("answer_counts")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    if let Some(entry) = counts.iter_mut().find(|e| e["id"] == answer) {
        if mine && entry["me_voted"].as_bool() == Some(add) {
            return;
        }
        if let Some(count) = entry["count"].as_u64() {
            entry["count"] = if add {
                count.saturating_add(1)
            } else {
                count.saturating_sub(1)
            }
            .into();
        }
        if mine {
            entry["me_voted"] = add.into();
        }
    } else if add {
        counts.push(serde_json::json!({"id":answer,"count":1,"me_voted":mine}));
    }
}

fn change_or_queue(
    db: &mut dyn Db,
    channel: u64,
    message: u64,
    change: impl FnOnce(&mut serde_json::Value),
    revision: i64,
) -> Result<()> {
    if !change_cached(db, channel, message, change, revision)? {
        super::jobs::repair::queue(db, channel, message, revision)?;
    }
    Ok(())
}
