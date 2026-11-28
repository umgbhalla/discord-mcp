//! Durable activity written in the same transaction as a Gateway checkpoint.

use crate::inbox::sql::{Db, count, key, opt_key};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Credential and access generations captured by the account writer.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct ScopeFence {
    pub credential_generation: u64,
    pub access_generation: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    MessageCreated,
    MessageUpdated,
    MessageDeleted,
    MentionObserved,
    ObservationGap,
}

/// Observed activity deliberately contains IDs and event types only.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Event {
    pub event_id: String,
    pub kind: Kind,
    pub observed_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

impl Event {
    /// Derive observations from an accepted dispatch. The caller supplies
    /// whether this dispatch newly added a mention under the account's rules.
    pub fn from_dispatch(
        stream: &str,
        sequence: u64,
        received_at_ms: i64,
        name: &str,
        data: &Value,
        mention: bool,
    ) -> Vec<Self> {
        let Some(channel) = snowflake(&data["channel_id"]) else {
            return Vec::new();
        };
        if name == "MESSAGE_DELETE_BULK" {
            return data["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(snowflake)
                .map(|message| {
                    Self::new(
                        stream,
                        sequence,
                        received_at_ms,
                        Kind::MessageDeleted,
                        Some((channel, message)),
                        true,
                    )
                })
                .collect();
        }
        let kind = match name {
            "MESSAGE_CREATE" => Kind::MessageCreated,
            "MESSAGE_UPDATE" => Kind::MessageUpdated,
            "MESSAGE_DELETE" => Kind::MessageDeleted,
            _ => return Vec::new(),
        };
        let Some(message) = snowflake(&data["id"]) else {
            return Vec::new();
        };
        let mut events = vec![Self::new(
            stream,
            sequence,
            received_at_ms,
            kind,
            Some((channel, message)),
            false,
        )];
        if mention && matches!(kind, Kind::MessageCreated | Kind::MessageUpdated) {
            events.push(Self::new(
                stream,
                sequence,
                received_at_ms,
                Kind::MentionObserved,
                Some((channel, message)),
                false,
            ));
        }
        events
    }

    /// Report a gap after a missed dispatch or a failed resume, preserving the
    /// gap independently of later history fetches. Use the last committed sequence.
    pub fn gap(stream: &str, last_sequence: u64, observed_at_ms: i64) -> Self {
        Self::new(
            stream,
            last_sequence,
            observed_at_ms,
            Kind::ObservationGap,
            None,
            false,
        )
    }

    fn new(
        stream: &str,
        sequence: u64,
        observed_at_ms: i64,
        kind: Kind,
        scope: Option<(u64, u64)>,
        bulk: bool,
    ) -> Self {
        let mut digest = Sha256::new();
        // A message is created, deleted or mentions the account once, so those
        // events are keyed by the message: a replay, a new session (sequence
        // numbers restart at 1) or a restored store yields the same ID, and two
        // messages never share one. Updates and gaps recur, so they stay keyed
        // by the session-scoped stream and its sequence.
        let once = matches!(
            kind,
            Kind::MessageCreated | Kind::MessageDeleted | Kind::MentionObserved
        );
        if let Some((channel, message)) = scope.filter(|_| once) {
            digest.update(b"discord-mcp/activity/v2/message\0");
            digest.update([match kind {
                Kind::MessageCreated => 0,
                Kind::MessageDeleted => 2,
                _ => 3,
            }]);
            digest.update(channel.to_be_bytes());
            digest.update(message.to_be_bytes());
            return Self {
                event_id: format!("{:x}", digest.finalize()),
                kind,
                observed_at_ms,
                channel_id: Some(channel.to_string()),
                message_id: Some(message.to_string()),
            };
        }
        digest.update(b"discord-mcp/activity/v1\0");
        digest.update(sequence.to_be_bytes());
        digest.update([match kind {
            Kind::MessageCreated => 0,
            Kind::MessageUpdated => 1,
            Kind::MessageDeleted => 2,
            Kind::MentionObserved => 3,
            Kind::ObservationGap => 4,
        }]);
        digest.update(stream.as_bytes());
        if let Some((channel, message)) = scope.filter(|_| bulk) {
            digest.update(b"\0bulk\0");
            digest.update(channel.to_be_bytes());
            digest.update(message.to_be_bytes());
        }
        Self {
            event_id: format!("{:x}", digest.finalize()),
            kind,
            observed_at_ms,
            channel_id: scope.map(|(channel, _)| channel.to_string()),
            message_id: scope.map(|(_, message)| message.to_string()),
        }
    }
}

pub(super) fn snowflake(value: &Value) -> Option<u64> {
    value.as_str()?.parse::<u64>().ok().filter(|id| *id != 0)
}

#[derive(Clone, Debug)]
pub struct GuardedEvent {
    pub event: Event,
    pub fence: ScopeFence,
}

/// Create the activity and outbox tables on an existing account database.
/// Call this once while opening the account, within its migration transaction.
pub fn migrate(db: &mut dyn Db) -> Result<()> {
    db.query(
        "CREATE TABLE IF NOT EXISTS activity_event (
            id TEXT PRIMARY KEY,
            credential TEXT NOT NULL,
            scope TEXT,
            access TEXT NOT NULL,
            observed INTEGER NOT NULL,
            event TEXT NOT NULL
        )",
        &[],
    )?;
    db.query(
        "CREATE INDEX IF NOT EXISTS activity_recent
         ON activity_event(credential, observed DESC, id DESC)",
        &[],
    )?;
    db.query(
        "CREATE INDEX IF NOT EXISTS activity_scope ON activity_event(scope)",
        &[],
    )?;
    db.query(
        "CREATE TABLE IF NOT EXISTS activity_delivery (
            event_id TEXT NOT NULL,
            destination TEXT NOT NULL,
            state INTEGER NOT NULL DEFAULT 0,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_attempt INTEGER NOT NULL,
            failure TEXT,
            PRIMARY KEY(event_id, destination)
        )",
        &[],
    )?;
    db.query(
        "CREATE INDEX IF NOT EXISTS delivery_due
         ON activity_delivery(destination, state, next_attempt, event_id)",
        &[],
    )?;
    Ok(())
}

/// Add an observation and any enabled subscriptions to the account's current
/// dispatch transaction. A replay of the same ID retains the original job state.
pub fn record(db: &mut dyn Db, event: &GuardedEvent, destinations: &[&str]) -> Result<()> {
    let scope = event
        .event
        .channel_id
        .as_deref()
        .map(str::parse)
        .transpose()?;
    let id = event.event.event_id.as_str();
    let inserted = db.query(
        "INSERT INTO activity_event(id, credential, scope, access, observed, event)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO NOTHING RETURNING id",
        &[
            id.into(),
            key(event.fence.credential_generation),
            opt_key(scope),
            key(event.fence.access_generation),
            event.event.observed_at_ms.into(),
            serde_json::to_string(&event.event)?.into(),
        ],
    )?;
    if !inserted.is_empty() {
        for destination in destinations {
            db.query(
                "INSERT INTO activity_delivery(event_id, destination, next_attempt)
                 VALUES (?1, ?2, ?3) ON CONFLICT(event_id, destination) DO NOTHING",
                &[
                    id.into(),
                    (*destination).into(),
                    event.event.observed_at_ms.into(),
                ],
            )?;
        }
    }
    Ok(())
}

/// Delete scoped activity and every queued delivery in the same transaction
/// that commits a loss of history access or removes the channel.
pub fn revoke_scope(db: &mut dyn Db, channel_id: u64) -> Result<()> {
    let scope = [key(channel_id)];
    db.query(
        "DELETE FROM activity_delivery WHERE event_id IN
         (SELECT id FROM activity_event WHERE scope = ?1)",
        &scope,
    )?;
    db.query("DELETE FROM activity_event WHERE scope = ?1", &scope)?;
    Ok(())
}

/// Discard data and delivery jobs created by earlier credential generations.
pub fn fence_credentials(db: &mut dyn Db, current: u64) -> Result<()> {
    let current = [key(current)];
    db.query(
        "DELETE FROM activity_delivery WHERE event_id IN
         (SELECT id FROM activity_event WHERE credential <> ?1)",
        &current,
    )?;
    db.query(
        "DELETE FROM activity_event WHERE credential <> ?1",
        &current,
    )?;
    Ok(())
}

/// Return recent authorized events. The caller supplies the current scope
/// check and must recheck before emitting the response after any await.
pub fn recent(
    db: &mut dyn Db,
    generation: u64,
    limit: usize,
    allowed: impl Fn(&GuardedEvent) -> bool,
) -> Result<Vec<Event>> {
    let rows = db.query(
        "SELECT event, credential, access FROM activity_event WHERE credential = ?1
         ORDER BY observed DESC, id DESC LIMIT ?2",
        &[key(generation), count(limit.clamp(1, 100))],
    )?;
    let events = rows
        .iter()
        .map(|row| decode(row))
        .collect::<Result<Vec<_>>>()?;
    Ok(events
        .into_iter()
        .filter(allowed)
        .map(|item| item.event)
        .collect())
}

pub fn decode(row: &[crate::inbox::sql::Arg]) -> Result<GuardedEvent> {
    Ok(GuardedEvent {
        event: serde_json::from_str(row[0].text().context("activity payload missing")?)?,
        fence: ScopeFence {
            credential_generation: row[1].id(),
            access_generation: row[2].id(),
        },
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn replay_stable_and_gap_distinct() {
        let data = json!({"id":"50","channel_id":"40","content":"not part of the activity"});
        let run =
            |now| Event::from_dispatch("account-session", 12, now, "MESSAGE_CREATE", &data, true);
        let first = run(10);
        let replay = run(20);
        assert_eq!(first[0].event_id, replay[0].event_id);
        assert_ne!(first[0].event_id, first[1].event_id);
        assert_ne!(
            first[0].event_id,
            Event::gap("account-session", 12, 25).event_id
        );
        assert!(!serde_json::to_string(&first).unwrap().contains("content"));
    }

    #[test]
    fn message_events_keep_one_id_across_sessions_and_never_collide() {
        let create = |stream, seq, id: &str| {
            Event::from_dispatch(
                stream,
                seq,
                1,
                "MESSAGE_CREATE",
                &json!({"id": id, "channel_id": "40"}),
                false,
            )[0]
            .event_id
            .clone()
        };
        // The same message seen again in a new session, at another sequence.
        assert_eq!(create("session-a", 2, "50"), create("session-b", 7, "50"));
        // Another message at the same sequence of a new session.
        assert_ne!(create("session-a", 2, "50"), create("session-b", 2, "51"));
    }

    #[test]
    fn bulk_activity_keeps_a_stable_id_for_each_message() {
        let dispatch = |ids| {
            Event::from_dispatch(
                "session",
                13,
                30,
                "MESSAGE_DELETE_BULK",
                &json!({"channel_id":"40","ids":ids}),
                false,
            )
        };
        let original = dispatch(["50", "51"]);
        let replayed = dispatch(["51", "50"]);
        assert_ne!(original[0].event_id, original[1].event_id);
        assert_eq!(original[0].event_id, replayed[1].event_id);
        assert_eq!(original[1].event_id, replayed[0].event_id);
        assert_eq!(original[0].kind, Kind::MessageDeleted);
        assert_eq!(original[0].channel_id.as_deref(), Some("40"));
    }
}
