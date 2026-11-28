use std::{cell::RefCell, collections::VecDeque, future::Future};

use anyhow::Result;
use serde_json::{Value, json};

use super::{Host, Raw, history, inbox, preload, search};
use crate::inbox::{
    State,
    model::{
        CoverageState, ErrorCode, Freshness, HistoryItem, HistoryQuery, InboxItem, InboxKind,
        InboxQuery, Page, SearchQuery, Source, Upstream,
    },
    native_db::NativeDb,
    store::Store,
    tracker::{Tracker, View},
};

const NOW: u64 = 1 << 60;

/// A host with scripted Discord responses that records every request.
struct Fixture {
    tracker: Tracker<NativeDb>,
    responses: RefCell<VecDeque<Raw>>,
    requests: RefCell<Vec<String>>,
    ids: RefCell<u64>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            tracker: Tracker::new(),
            responses: RefCell::default(),
            requests: RefCell::default(),
            ids: RefCell::new(0),
        }
    }

    fn dispatch(&self, seq: Option<u64>, ops: &[crate::inbox::Op]) {
        let open = |account| Store::new(NativeDb::in_memory()?, account);
        self.tracker.dispatch(seq, ops, open);
    }

    fn respond(&self, status: u16, body: Value) {
        self.responses.borrow_mut().push_back(Raw {
            status,
            body,
            retry_after: None,
            message: None,
        });
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the fixture answers at once; real hosts await the network"
)]
impl Host for Fixture {
    type Backend = NativeDb;

    fn view(&self) -> View<NativeDb> {
        self.tracker.view()
    }

    fn now_ms(&self) -> i64 {
        1_800_000_000_000
    }

    fn random_id(&self) -> String {
        *self.ids.borrow_mut() += 1;
        format!("c{}", self.ids.borrow())
    }

    async fn fetch(&self, path: &str, query: Vec<(&'static str, String)>) -> Result<Raw> {
        let query: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.requests
            .borrow_mut()
            .push(format!("GET {path}?{}", query.join("&")));
        self.responses
            .borrow_mut()
            .pop_front()
            .ok_or_else(|| anyhow::anyhow!("unexpected request"))
    }

    async fn guild_of(&self, _channel_id: u64) -> Result<Option<u64>> {
        Ok(Some(10))
    }

    async fn pause(&self) {}

    fn set_preloaded(&self, session: i64) {
        self.tracker.set_preloaded(session);
    }
}

fn ready() -> Value {
    json!({
        "user": {"id": "1"},
        "users": [{"id": "2", "username": "bob"}],
        "guilds": [{"id": "10", "properties": {"name": "G", "owner_id": "9"},
            "roles": [{"id": "10", "permissions": "68608"}],
            "channels": [
                {"id": "100", "name": "general", "type": 0, "last_message_id": "500"},
                {"id": "101", "name": "read", "type": 0, "last_message_id": "300"},
            ]}],
        "private_channels": [{"id": "200", "type": 1, "recipient_ids": ["2"], "last_message_id": "700"}],
        "read_state": {"entries": [
            {"id": "100", "last_message_id": "400", "mention_count": 1},
            {"id": "101", "last_message_id": "300"},
            {"id": "200", "last_message_id": "650"},
        ]},
    })
}

fn connected() -> (Fixture, State) {
    let host = Fixture::new();
    let mut state = State::default();
    host.dispatch(Some(1), &state.apply("READY", &ready(), NOW));
    (host, state)
}

fn page_of(ids: std::ops::RangeInclusive<u64>) -> Value {
    Value::Array(
        ids.rev()
            .map(|id| json!({"id": id.to_string(), "channel_id": "100", "content": format!("m{id}"), "author": {"id": "2", "username": "bob"}}))
            .collect(),
    )
}

fn ids(page: &Page<HistoryItem>) -> Vec<&str> {
    page.items.iter().map(|i| i.message.id.as_str()).collect()
}

fn names(page: &Page<InboxItem>) -> Vec<(InboxKind, &str)> {
    page.items
        .iter()
        .map(|i| (i.kind, i.channel_id.as_str()))
        .collect()
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn cold_warm_stale_and_resumed_inbox_with_zero_requests() {
    let host = Fixture::new();
    let query = InboxQuery::default();
    let cold = inbox(&host, &query).unwrap();
    assert_eq!((cold.freshness, cold.items.len()), (Freshness::Syncing, 0));
    assert_eq!(cold.coverage.state, CoverageState::Unknown);

    let mut state = State::default();
    host.dispatch(Some(1), &state.apply("READY", &ready(), NOW));
    let view = host.view();
    assert!(
        view.live_store()
            .unwrap()
            .next_job_due(view.session)
            .unwrap()
            .is_some()
    );
    let warm = inbox(&host, &query).unwrap();
    assert_eq!(warm.freshness, Freshness::Current);
    // Newest activity first; the fully read channel is left out.
    assert_eq!(
        names(&warm),
        [(InboxKind::Dm, "200"), (InboxKind::Channel, "100")]
    );
    assert_eq!(warm.items[1].mention_count, Some(1));
    assert_eq!(warm.items[0].unread, Some(true));

    let message = json!({"id": "800", "channel_id": "200", "author": {"id": "2", "username": "bob"}, "content": "lunch?"});
    host.dispatch(Some(2), &state.apply("MESSAGE_CREATE", &message, NOW));
    let warm = inbox(&host, &query).unwrap();
    assert_eq!(
        warm.items[0].kind,
        InboxKind::Mention,
        "the DM message counts as a mention"
    );
    assert_eq!(warm.items[1].preview.as_deref(), Some("bob: lunch?"));

    host.tracker.disconnected();
    let withheld = inbox(&host, &query).unwrap();
    assert_eq!(
        (withheld.freshness, withheld.items.len()),
        (Freshness::Stale, 0)
    );
    host.tracker.resumed();
    assert_eq!(inbox(&host, &query).unwrap().items.len(), 3);

    // A skipped sequence makes the session untrustworthy until READY.
    host.dispatch(Some(9), &[]);
    assert_eq!(inbox(&host, &query).unwrap().freshness, Freshness::Stale);
    assert!(
        host.requests.borrow().is_empty(),
        "inbox reads never reach Discord"
    );
}

#[test]
fn manifest_pages_keep_order_and_drop_revoked_rows() {
    let (host, mut state) = connected();
    let first = inbox(
        &host,
        &InboxQuery {
            limit: Some(1),
            ..InboxQuery::default()
        },
    )
    .unwrap();
    assert_eq!(names(&first), [(InboxKind::Dm, "200")]);
    let cursor = first.next_cursor.clone().unwrap();
    let revoke = json!({"id": "100", "guild_id": "10", "name": "general", "type": 0,
        "permission_overwrites": [{"id": "10", "type": 0, "allow": "0", "deny": "1024"}]});
    host.dispatch(Some(2), &state.apply("CHANNEL_UPDATE", &revoke, NOW));
    let next = inbox(
        &host,
        &InboxQuery {
            limit: Some(1),
            cursor: Some(cursor),
            ..InboxQuery::default()
        },
    )
    .unwrap();
    assert!(
        next.items.is_empty(),
        "revoked rows are not released from an older manifest"
    );
    let expired = inbox(
        &host,
        &InboxQuery {
            cursor: Some("nope".into()),
            ..InboxQuery::default()
        },
    )
    .unwrap();
    assert_eq!(
        expired.error.map(|e| e.code),
        Some(ErrorCode::CursorExpired)
    );
}

#[test]
fn history_fetches_recent_first_then_resumes_from_cache_and_cursor() {
    let (host, _) = connected();
    let first_query = HistoryQuery {
        channel_id: "100".into(),
        limit: Some(3),
        cursor: None,
    };
    // A miss fetches the shared page size (25), not the caller's limit, and
    // returns only the newest `limit` messages.
    host.respond(200, page_of(476..=500));
    let first = block_on(history(&host, &first_query)).unwrap();
    assert_eq!(ids(&first), ["500", "499", "498"]);
    assert_eq!(first.source, Source::DiscordHistory);
    assert_eq!(first.coverage.state, CoverageState::Partial);
    assert!(host.requests.borrow()[0].contains("limit=25"));

    // The same page again comes from the store with no request.
    let again = block_on(history(&host, &first_query)).unwrap();
    assert_eq!(
        (again.source, ids(&again)),
        (Source::Cache, vec!["500", "499", "498"])
    );
    // So does the older page: the miss already cached it.
    let older = HistoryQuery {
        channel_id: "100".into(),
        limit: Some(3),
        cursor: first.next_cursor.clone(),
    };
    let older_page = block_on(history(&host, &older)).unwrap();
    assert_eq!(
        (older_page.source, ids(&older_page)),
        (Source::Cache, vec!["497", "496", "495"])
    );
    // Replaying a cursor after an interruption is served from the committed
    // range, without duplicates or a request.
    let replay = block_on(history(&host, &older)).unwrap();
    assert_eq!(ids(&replay), ["497", "496", "495"]);
    assert_eq!(host.requests.borrow().len(), 1);
    assert!(host.requests.borrow().iter().all(|r| !r.contains("/ack")));
}

/// A short page with confirmed history access proves the channel's start.
#[test]
fn a_short_history_page_marks_the_start() {
    let (host, _) = connected();
    let query = HistoryQuery {
        channel_id: "100".into(),
        limit: Some(3),
        cursor: None,
    };
    host.respond(200, page_of(499..=500));
    let page = block_on(history(&host, &query)).unwrap();
    assert_eq!(ids(&page), ["500", "499"]);
    assert!(page.next_cursor.is_none());
    assert_eq!(page.coverage.state, CoverageState::Complete);
}

#[test]
fn history_of_a_revoked_or_missing_channel_is_inaccessible() {
    let (host, mut state) = connected();
    let revoke = json!({"id": "100", "guild_id": "10", "name": "general", "type": 0,
        "permission_overwrites": [{"id": "10", "type": 0, "allow": "0", "deny": "1024"}]});
    host.dispatch(Some(2), &state.apply("CHANNEL_UPDATE", &revoke, NOW));
    let page = block_on(history(
        &host,
        &HistoryQuery {
            channel_id: "100".into(),
            ..HistoryQuery::default()
        },
    ))
    .unwrap();
    assert_eq!(page.error.map(|e| e.code), Some(ErrorCode::Inaccessible));
    assert!(host.requests.borrow().is_empty());

    host.respond(404, Value::Null);
    let page = block_on(history(
        &host,
        &HistoryQuery {
            channel_id: "999".into(),
            ..HistoryQuery::default()
        },
    ))
    .unwrap();
    assert_eq!(page.freshness, Freshness::Inaccessible);
}

#[test]
fn search_reports_indexing_with_cached_matches_then_marked_hits() {
    let (host, mut state) = connected();
    let create = json!({"id": "600", "channel_id": "100", "guild_id": "10", "content": "deploy plan", "author": {"id": "2", "username": "bob"}});
    host.dispatch(Some(2), &state.apply("MESSAGE_CREATE", &create, NOW));
    let query = SearchQuery {
        guild_id: Some("10".into()),
        content: Some("deploy".into()),
        ..SearchQuery::default()
    };

    host.respond(202, json!({"code": 110_000, "retry_after": 2}));
    let indexing = block_on(search(&host, &query)).unwrap();
    assert_eq!(indexing.upstream, Some(Upstream::Indexing));
    assert_eq!(indexing.retry_after_ms, Some(2_000));
    assert_eq!((indexing.source, indexing.items.len()), (Source::Cache, 1));
    assert_eq!(indexing.coverage.state, CoverageState::Partial);

    host.respond(429, json!({"retry_after": 1.5}));
    let throttled = block_on(search(&host, &query)).unwrap();
    assert_eq!(
        (throttled.upstream, throttled.retry_after_ms),
        (Some(Upstream::Throttled), Some(1_500))
    );

    host.respond(
        200,
        json!({"total_results": 1, "messages": [[
            {"id": "599", "channel_id": "100", "content": "before"},
            {"id": "600", "channel_id": "100", "content": "deploy plan", "hit": true},
        ]]}),
    );
    let found = block_on(search(&host, &query)).unwrap();
    assert_eq!(found.items[0].message.id, "600");
    assert_eq!(found.items[0].context[0].id, "599");
    assert_eq!(found.source, Source::DiscordSearch);
}

#[test]
fn preload_records_mentions_and_recent_pages() {
    let (host, _) = connected();
    host.respond(200, json!([{"id": "450", "channel_id": "100", "guild_id": "10", "content": "@you", "author": {"id": "2", "username": "bob"}}]));
    // Newest page of the unread DM, then of the channel with a mention.
    host.respond(200, json!([{"id": "700", "channel_id": "200", "content": "hey", "author": {"id": "2", "username": "bob"}}]));
    host.respond(200, page_of(499..=500));
    block_on(preload(&host)).unwrap();
    assert!(host.requests.borrow()[1].starts_with("GET /channels/200/messages"));
    let page = inbox(&host, &InboxQuery::default()).unwrap();
    assert_eq!(page.coverage.state, CoverageState::Partial);
    assert!(
        page.items
            .iter()
            .any(|i| i.kind == InboxKind::Mention && i.message_id.as_deref() == Some("450"))
    );
}

#[test]
fn pin_only_unread_clears_after_versioned_pin_ack() {
    let (host, mut state) = connected();
    let pin = "2026-11-26T01:20:30.005+00:00";
    host.dispatch(
        Some(2),
        &state.apply(
            "CHANNEL_PINS_UPDATE",
            &json!({"channel_id":"101","last_pin_timestamp":pin}),
            NOW,
        ),
    );
    let page = inbox(&host, &InboxQuery::default()).unwrap();
    assert!(
        page.items
            .iter()
            .any(|i| i.channel_id == "101" && i.pins_unread && i.unread == Some(true))
    );
    host.dispatch(
        Some(3),
        &state.apply(
            "CHANNEL_PINS_ACK",
            &json!({"channel_id":"101","timestamp":pin,"version":3}),
            NOW,
        ),
    );
    assert!(
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .items
            .iter()
            .all(|i| i.channel_id != "101")
    );
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn pages_non_channel_badges_and_applies_feature_ack() {
    let host = Fixture::new();
    let mut state = State::default();
    let mut data = ready();
    data["read_state"]["entries"]
        .as_array_mut()
        .unwrap()
        .extend([
            json!({"id":"1","read_state_type":2,"last_acked_id":"30","badge_count":0}),
            json!({"id":"10","read_state_type":1,"last_acked_id":"40","badge_count":2}),
        ]);
    data["guilds"][0]["guild_scheduled_events"] = json!([{"id":"42"}]);
    host.dispatch(Some(1), &state.apply("READY", &data, NOW));
    host.dispatch(
        Some(2),
        &state.apply("RELATIONSHIP_ADD", &json!({"id":"2","type":3}), NOW),
    );
    let query = InboxQuery {
        include_feature_states: true,
        ..InboxQuery::default()
    };
    let page = inbox(&host, &query).unwrap();
    assert_eq!(page.feature_read_states[0].badge_count, Some(1));
    assert_eq!(page.feature_read_states[1].unread, Some(true));
    host.dispatch(
        Some(3),
        &state.apply(
            "GUILD_FEATURE_ACK",
            &json!({"resource_id":"10","entity_id":"42","version":9,"ack_type":1}),
            NOW,
        ),
    );
    let page = inbox(&host, &query).unwrap();
    assert_eq!(page.feature_read_states[1].unread, Some(false));
    assert!(
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .feature_read_states
            .is_empty()
    );
}

#[test]
fn requests_are_opt_in_and_keep_discord_classification() {
    let mut state = State::default();
    let host = Fixture::new();
    let mut data = ready();
    data["private_channels"][0]["is_message_request"] = json!(true);
    data["private_channels"][0]["is_spam"] = json!(true);
    data["private_channels"][0]["safety_warnings"] = json!([{"id":"88","type":2}]);
    host.dispatch(Some(1), &state.apply("READY", &data, NOW));
    assert!(
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .items
            .iter()
            .all(|i| i.channel_id != "200")
    );
    let page = inbox(
        &host,
        &InboxQuery {
            include_requests: true,
            ..InboxQuery::default()
        },
    )
    .unwrap();
    let request = page.items.iter().find(|i| i.channel_id == "200").unwrap();
    assert_eq!(request.kind, InboxKind::SpamRequest);
    assert_eq!(request.channel_metadata["safety_warnings"][0]["id"], "88");
}

#[test]
fn edits_and_bulk_deletes_keep_the_badge_and_inbox_mentions_in_sync() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event: &str, fields: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &fields, NOW));
    };
    let view = host.view();
    let store = view.live_store().unwrap();
    let count = || store.read_state(100).unwrap().unwrap().mention_count;
    let mentions = || store.mentions(view.session, 5).unwrap();
    let message = json!({"id":"600","channel_id":"100","author":{"id":"2"},"tts":true});
    dispatch("MESSAGE_CREATE", message);
    let edit = json!({"id":"600","channel_id":"100","mentions":[{"id":"1"}],
        "tts":false,"edited_timestamp":"2025-01-01T11:00:00Z"});
    dispatch("MESSAGE_UPDATE", edit.clone());
    dispatch("MESSAGE_UPDATE", edit);
    assert_eq!(count(), Some(2));
    assert_eq!(mentions(), [(100, 600)]);
    assert_eq!(store.message(100, 600).unwrap().unwrap()["tts"], true);
    dispatch(
        "MESSAGE_UPDATE",
        json!({"id":"600","channel_id":"100","mentions":[],
        "edited_timestamp":"2025-01-01T10:00:00Z"}),
    );
    assert_eq!(count(), Some(2));
    dispatch(
        "MESSAGE_UPDATE",
        json!({"id":"600","channel_id":"100","mentions":[],
        "edited_timestamp":"2025-01-01T12:00:00Z"}),
    );
    assert_eq!(count(), Some(1));
    assert!(mentions().is_empty());
    dispatch(
        "MESSAGE_CREATE",
        json!({"id":"601","channel_id":"100","author":{"id":"2"},"mentions":[{"id":"1"}]}),
    );
    for _ in 0..2 {
        dispatch(
            "MESSAGE_DELETE_BULK",
            json!({"ids":["600","601"],"channel_id":"100","guild_id":"10"}),
        );
    }
    assert_eq!(count(), Some(1));
    assert!(mentions().is_empty());
    assert_eq!(store.scope(100).unwrap().unwrap().last_message_id, 500);
    dispatch("MESSAGE_DELETE", json!({"id":"450","channel_id":"100"}));
    assert_eq!(count(), None);
}

#[test]
fn missing_deletes_fence_guild_until_reconciled_and_recheck_surviving_roles() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |t: &str, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(t, &data, NOW));
    };
    let view = host.view();
    let store = view.live_store().unwrap();
    dispatch(
        "MESSAGE_CREATE",
        json!({"id":"800","channel_id":"100","content":"guild content"}),
    );
    assert!(store.message(100, 800).unwrap().is_some());
    dispatch(
        "GUILD_CREATE",
        json!({"id":"10","unable_to_sync_deletes":true}),
    );
    assert!(store.message(100, 800).unwrap().is_none());
    dispatch(
        "DELETED_ENTITY_IDS",
        json!({"guild_id":"10","channels":["101"]}),
    );
    assert!(!store.scope(100).unwrap().unwrap().grants.view);
    assert!(store.scope(101).unwrap().unwrap().grants.view);
    assert!(store.message(100, 800).unwrap().is_none());
    dispatch(
        "GUILD_CREATE",
        json!({"id":"10","partial_updates":{"deleted_role_ids":["10"]}}),
    );
    assert_eq!(store.scope(101).unwrap().unwrap().session, 0);
}

#[test]
fn losing_age_eligibility_purges_cached_history() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |t: &str, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(t, &data, NOW));
    };
    let view = host.view();
    let store = view.live_store().unwrap();
    dispatch("USER_UPDATE", json!({"id":"1","nsfw_allowed":true}));
    dispatch("CHANNEL_UPDATE", json!({"id":"100","nsfw":true}));
    dispatch(
        "MESSAGE_CREATE",
        json!({"id":"800","channel_id":"100","content":"guild content"}),
    );
    assert!(store.message(100, 800).unwrap().is_some());
    dispatch("USER_UPDATE", json!({"id":"1","nsfw_allowed":false}));
    assert!(store.message(100, 800).unwrap().is_none());
    dispatch("USER_UPDATE", json!({"id":"1","nsfw_allowed":true}));
    assert!(store.message(100, 800).unwrap().is_none());
}

#[test]
fn first_inbox_page_reports_only_current_outage_metadata_even_without_rows() {
    let host = Fixture::new();
    let mut state = State::default();
    host.dispatch(Some(1), &state.apply("READY", &json!({"user":{"id":"1"},"guilds":[{"id":"10","unavailable":true,"name":"not authorized"}]}), NOW));
    let page = || inbox(&host, &InboxQuery::default()).unwrap();
    assert!(page().items.is_empty());
    assert_eq!(page().coverage.unavailable_guilds[0].name, None);
    host.dispatch(Some(2), &state.apply("GUILD_DELETE", &json!({"id":"10","unavailable":true,"geo_restricted":true,"name":"Restricted","icon":"hash"}), NOW));
    assert!(page().coverage.unavailable_guilds[0].geo_restricted);
    assert_eq!(
        page().coverage.unavailable_guilds[0].name.as_deref(),
        Some("Restricted")
    );
    host.dispatch(
        Some(3),
        &state.apply("GUILD_DELETE", &json!({"id":"10"}), NOW),
    );
    assert!(page().coverage.unavailable_guilds.is_empty());
}

#[test]
fn a_large_inbox_pages_past_500_with_frozen_order_and_current_access() {
    let host = Fixture::new();
    let mut state = State::default();
    let channels: Vec<_> = (1..=520)
        .map(|id| json!({"type":1,"id":id.to_string(),"last_message_id":(1000+id).to_string()}))
        .collect();
    host.dispatch(
        Some(1),
        &state.apply(
            "READY",
            &json!({"user":{"id":"1"},"private_channels":channels}),
            NOW,
        ),
    );
    let mut query = InboxQuery {
        limit: Some(100),
        ..InboxQuery::default()
    };
    let mut found = Vec::new();
    loop {
        let page = inbox(&host, &query).unwrap();
        found.extend(
            page.items
                .iter()
                .map(|r| r.channel_id.parse::<u64>().unwrap()),
        );
        if query.cursor.is_none() {
            host.dispatch(
                Some(2),
                &state.apply("CHANNEL_DELETE", &json!({"id":"2"}), NOW),
            );
            host.dispatch(
                Some(3),
                &state.apply(
                    "CHANNEL_CREATE",
                    &json!({"id":"999","type":1,"last_message_id":"5000"}),
                    NOW,
                ),
            );
        }
        query.cursor = page.next_cursor;
        if query.cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        found,
        (1..=520).rev().filter(|id| *id != 2).collect::<Vec<_>>()
    );
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn a_history_denial_purges_cached_pages_and_survives_passive_activity() {
    let (host, mut state) = connected();
    host.dispatch(
        Some(2),
        &state.apply(
            "MESSAGE_CREATE",
            &json!({"id":"600","channel_id":"100","content":"withheld"}),
            NOW,
        ),
    );
    let view = host.view();
    let store = view.live_store().unwrap();
    assert!(store.message(100, 600).unwrap().is_some());
    host.respond(403, json!({}));
    let page = block_on(history(
        &host,
        &HistoryQuery {
            channel_id: "100".into(),
            limit: Some(5),
            cursor: None,
        },
    ))
    .unwrap();
    assert_eq!(page.freshness, Freshness::Inaccessible);
    host.dispatch(
        Some(3),
        &state.apply(
            "PASSIVE_UPDATE_V2",
            &json!({"guild_id":"10","updated_channels":[{"id":"100","last_message_id":"701"}]}),
            NOW,
        ),
    );
    assert!(store.message(100, 600).unwrap().is_none());
    assert!(!store.scope(100).unwrap().unwrap().grants.view);
    let mut unread = state.unread(true, NOW);
    store.verified_unread(view.session, &mut unread).unwrap();
    assert!(unread.iter().all(|r| r.channel_id != "100"));
    assert!(unread.iter().any(|r| r.channel_id == "200"));
}

#[test]
fn edits_of_backfilled_messages_reindex_the_stored_body_without_guessing_the_count() {
    let (host, mut state) = connected();
    host.respond(200, page_of(450..=450));
    block_on(history(
        &host,
        &HistoryQuery {
            channel_id: "100".into(),
            limit: Some(1),
            cursor: None,
        },
    ))
    .unwrap();
    let view = host.view();
    let store = view.live_store().unwrap();
    for (seq, mentions, expected) in [(2, json!([{"id":"1"}]), true), (3, json!([]), false)] {
        host.dispatch(
            Some(seq),
            &state.apply(
                "MESSAGE_UPDATE",
                &json!({"id":"450","channel_id":"100","mentions":mentions}),
                NOW,
            ),
        );
        assert_eq!(
            store
                .mentions(view.session, 5)
                .unwrap()
                .contains(&(100, 450)),
            expected
        );
        assert_eq!(store.read_state(100).unwrap().unwrap().mention_count, None);
    }
}

#[test]
fn full_preload_pages_continue_from_the_committed_boundary_and_stop_on_429() {
    let (host, _) = connected();
    host.respond(200, page_of(476..=500));
    host.respond(200, json!([]));
    host.respond(200, page_of(476..=500));
    host.respond(200, json!([]));
    host.respond(429, json!({"retry_after":12.5}));
    assert!(
        block_on(preload(&host))
            .unwrap_err()
            .to_string()
            .contains("12500")
    );
    let calls = host.requests.borrow();
    assert!(calls[3].starts_with("GET /users/@me/mentions?"));
    assert!(calls[3].contains("before=476"));
    assert!(calls[4].contains("/channels/100/messages?") && calls[4].contains("before=476"));
    block_on(preload(&host)).unwrap();
    assert_eq!(calls.len(), 5);
}

#[test]
fn vote_and_debounced_reaction_dispatches_update_cached_results_once() {
    let (host, mut state) = connected();
    let view = host.view();
    let store = view.live_store().unwrap();
    let mut seq = 1;
    let mut event = |t: &str, d: Value| {
        seq += 1;
        let ops = state.apply(t, &d, NOW);
        host.dispatch(Some(seq), &ops);
        host.dispatch(Some(seq), &ops);
    };
    event(
        "MESSAGE_CREATE",
        json!({"id":"600","channel_id":"100","poll":{"results":{"is_finalized":false,"answer_counts":[]}},"reactions":[]}),
    );
    let vote = json!({"message_id":"600","channel_id":"100","answer_id":2,"user_id":"1"});
    event("MESSAGE_POLL_VOTE_ADD", vote.clone());
    let body = || store.message(100, 600).unwrap().unwrap();
    assert_eq!(
        body()["poll"]["results"]["answer_counts"][0],
        json!({"id":2,"count":1,"me_voted":true})
    );
    event("MESSAGE_POLL_VOTE_REMOVE", vote);
    assert_eq!(body()["poll"]["results"]["answer_counts"][0]["count"], 0);
    let emoji = json!({"name":"a","id":null});
    event(
        "MESSAGE_REACTION_ADD_MANY",
        json!({"message_id":"600","channel_id":"100","reactions":[{"emoji":emoji,"users":["2","1","2"]}]}),
    );
    event(
        "MESSAGE_REACTION_ADD",
        json!({"message_id":"600","channel_id":"100","emoji":emoji,"type":1,"burst_colors":["#aaa"],"user_id":"1"}),
    );
    let entry = body()["reactions"][0].clone();
    assert_eq!(entry["count_details"], json!({"normal":2,"burst":1}));
    assert_eq!(entry["burst_colors"], json!(["#aaa"]));
    assert_eq!(
        (entry["me"].as_bool(), entry["me_burst"].as_bool()),
        (Some(true), Some(true))
    );
}

#[test]
fn full_preview_projects_the_forwarded_text_with_mentions_and_author() {
    let (host, mut state) = connected();
    let text = format!("{} <@2>", "é".repeat(130));
    host.dispatch(Some(2),&state.apply("MESSAGE_CREATE",&json!({"id":"801","channel_id":"200",
        "author":{"username":"bob","global_name":"B","id":"2"},"content":"outer",
        "message_snapshots":[{"message":{"content":text,"mentions":[{"id":"2","username":"bob"}],"embeds":[{"description":"omit"}]}}]}),NOW));
    let small = inbox(&host, &InboxQuery::default()).unwrap();
    assert!(small.items[0].preview.as_deref().unwrap().ends_with("..."));
    let full = inbox(
        &host,
        &InboxQuery {
            preview_length: crate::inbox::model::PreviewLength::Full,
            ..InboxQuery::default()
        },
    )
    .unwrap();
    let expected = format!("B (@bob): {} @bob", "é".repeat(130));
    assert_eq!(full.items[0].preview.as_deref(), Some(expected.as_str()));
}

#[test]
fn inbox_views_page_empty_scopes_unread_channels_and_mentions_separately() {
    use crate::inbox::model::InboxView;
    let (host, mut state) = connected();
    host.dispatch(
        Some(2),
        &state.apply(
            "CHANNEL_CREATE",
            &json!({"id":"201","type":1,"recipient_ids":["2"]}),
            NOW,
        ),
    );
    host.dispatch(
        Some(3),
        &state.apply(
            "MESSAGE_ACK",
            &json!({"channel_id":"200","message_id":"700"}),
            NOW,
        ),
    );
    host.dispatch(Some(4), &state.apply("MESSAGE_CREATE", &json!({"id":"701","channel_id":"100","guild_id":"10","author":{"id":"2"},"mentions":[{"id":"1"}]}), NOW));
    let rows = |view| {
        inbox(
            &host,
            &InboxQuery {
                view,
                ..InboxQuery::default()
            },
        )
        .unwrap()
        .items
    };
    let unread = rows(InboxView::UnreadChannels);
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].channel_id, "100");
    let mentions = rows(InboxView::Mentions);
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].message_id.as_deref(), Some("701"));
    let all = rows(InboxView::AllChannels);
    assert_eq!(all.len(), 4);
    let empty = all.iter().find(|row| row.channel_id == "201").unwrap();
    assert_eq!((empty.unread, empty.mention_count), (None, None));
    assert!(empty.latest_message_id.is_none());
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn incoming_call_updates_the_dm_without_opening_voice() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &data, NOW));
    };
    let metadata = || {
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .items
            .into_iter()
            .find(|r| r.channel_id == "200")
            .unwrap()
            .channel_metadata
    };
    dispatch(
        "CALL_CREATE",
        json!({"channel_id":"200","message_id":"720","region":"india","ringing":["1"],
        "voice_states":[{"user_id":"2","session_id":"private"}]}),
    );
    assert_eq!(
        metadata()["call"],
        json!({"message_id":"720","region":"india","ringing":["1"],"participant_ids":["2"]})
    );
    dispatch(
        "CALL_UPDATE",
        json!({"channel_id":"200","message_id":"720","region":"india","ringing":[]}),
    );
    assert_eq!(metadata()["call"]["ringing"], json!([]));
    dispatch("CALL_DELETE", json!({"channel_id":"200"}));
    assert!(metadata().get("call").is_none());
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn required_action_is_visible_on_an_empty_inbox_and_clears() {
    let host = Fixture::new();
    let mut state = State::default();
    let notice = || {
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .coverage
            .required_action
    };
    host.dispatch(
        Some(1),
        &state.apply(
            "READY",
            &json!({"user":{"id":"1"},"required_action":"REQUIRE_VERIFIED_EMAIL"}),
            NOW,
        ),
    );
    assert_eq!(notice().as_deref(), Some("REQUIRE_VERIFIED_EMAIL"));
    host.dispatch(
        Some(2),
        &state.apply(
            "USER_REQUIRED_ACTION_UPDATE",
            &json!({"required_action":"REQUIRE_VERIFIED_PHONE"}),
            NOW,
        ),
    );
    assert_eq!(notice().as_deref(), Some("REQUIRE_VERIFIED_PHONE"));
    host.dispatch(
        Some(3),
        &state.apply(
            "USER_REQUIRED_ACTION_UPDATE",
            &json!({"required_action":null}),
            NOW,
        ),
    );
    assert_eq!(notice(), None);
}

#[test]
fn uncached_reactions_repair_the_exact_message_once_and_leave_tombstones_alone() {
    let (host, mut state) = connected();
    let store = host.view().store.unwrap();
    let delta = json!({"channel_id":"100","message_id":"444","guild_id":"10","user_id":"2","emoji":{"name":"👍"}});
    host.dispatch(Some(2), &state.apply("MESSAGE_REACTION_ADD", &delta, NOW));
    host.dispatch(
        Some(3),
        &state.apply("MESSAGE_REACTION_REMOVE", &delta, NOW),
    );
    host.respond(
        200,
        json!([{"id":"444","channel_id":"100","content":"target","reactions":[{"count":2}]},
                            {"id":"445","channel_id":"100","content":"neighbor"}]),
    );
    for _ in 0..3 {
        host.respond(200, json!([]));
    }
    block_on(preload(&host)).unwrap();
    assert_eq!(
        store.message(100, 444).unwrap().unwrap()["reactions"][0]["count"],
        2
    );
    assert!(store.message(100, 445).unwrap().is_none());
    let calls = host.requests.borrow().len();
    assert_eq!(
        host.requests
            .borrow()
            .iter()
            .filter(|path| path.contains("around=444"))
            .count(),
        1
    );
    host.dispatch(
        Some(4),
        &state.apply(
            "MESSAGE_DELETE",
            &json!({"id":"444","channel_id":"100"}),
            NOW,
        ),
    );
    host.dispatch(Some(5), &state.apply("MESSAGE_REACTION_ADD", &delta, NOW));
    block_on(preload(&host)).unwrap();
    assert_eq!(host.requests.borrow().len(), calls);
    assert!(store.message(100, 444).unwrap().is_none());
}

#[test]
fn received_ack_filters_mentions_and_preserves_versioned_badge_fields() {
    use crate::inbox::model::InboxView;
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event: &str, data: Value| {
        seq += 1;
        let ops = state.apply(event, &data, NOW);
        host.dispatch(Some(seq), &ops);
        ops
    };
    let mentions = || {
        inbox(
            &host,
            &InboxQuery {
                view: InboxView::Mentions,
                ..InboxQuery::default()
            },
        )
        .unwrap()
        .items
        .into_iter()
        .map(|i| i.message_id.unwrap())
        .collect::<Vec<_>>()
    };
    for id in ["601", "602"] {
        dispatch(
            "MESSAGE_CREATE",
            json!({"id":id,"channel_id":"100","author":{"id":"2"},"mentions":[{"id":"1"}]}),
        );
    }
    assert_eq!(mentions(), ["602", "601"]);
    dispatch(
        "MESSAGE_ACK",
        json!({"channel_id":"100","message_id":"601","flags":4,"last_viewed":123,"version":5,"mention_count":1}),
    );
    let channel = || {
        inbox(
            &host,
            &InboxQuery {
                view: InboxView::UnreadChannels,
                ..InboxQuery::default()
            },
        )
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.channel_id == "100")
        .unwrap()
    };
    assert_eq!(mentions(), ["602"]);
    let row = channel();
    assert_eq!(row.last_read_message_id.as_deref(), Some("601"));
    assert_eq!(
        (row.read_state_flags, row.last_viewed, row.mention_count),
        (Some(4), Some(123), Some(1))
    );
    for invalid in [
        json!({"channel_id":"900","message_id":"900","version":6}),
        json!({"channel_id":"100","message_id":"599","version":6}),
        json!({"channel_id":"100","message_id":"599","version":4,"manual":true}),
        json!({"channel_id":"100","message_id":"602","ack_type":2}),
    ] {
        let ops = dispatch("MESSAGE_ACK", invalid);
        assert!(
            !ops.iter()
                .any(|op| matches!(op, crate::inbox::Op::ReadState { .. }))
        );
    }
    assert_eq!(mentions(), ["602"]);
    dispatch(
        "MESSAGE_ACK",
        json!({"channel_id":"100","message_id":"600","manual":true,"version":7,"flags":0,"last_viewed":null,"mention_count":null}),
    );
    let row = channel();
    assert_eq!(row.last_read_message_id.as_deref(), Some("600"));
    assert_eq!(
        (row.read_state_flags, row.last_viewed, row.mention_count),
        (Some(0), None, Some(1))
    );
    assert_eq!(mentions(), ["602", "601"]);
    dispatch(
        "MESSAGE_CREATE",
        json!({"id":"603","channel_id":"100","author":{"id":"1"}}),
    );
    assert!(mentions().is_empty());
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn guild_age_restrictions_gate_cached_and_upstream_inbox_search() {
    let query = SearchQuery {
        guild_id: Some("10".into()),
        content: Some("restricted".into()),
        ..SearchQuery::default()
    };
    let hit = json!({"id":"800","channel_id":"100","content":"restricted","author":{"id":"2"}});
    for (field, value) in [
        ("nsfw_level", json!(3)),
        ("nsfw_level", json!(1)),
        ("nsfw", json!(true)),
    ] {
        let (host, mut state) = connected();
        host.dispatch(
            Some(2),
            &state.apply("USER_UPDATE", &json!({"id":"1","nsfw_allowed":true}), NOW),
        );
        let mut guild = json!({"id":"10"});
        guild[field] = value.clone();
        host.dispatch(Some(3), &state.apply("GUILD_UPDATE", &guild, NOW));
        host.dispatch(Some(4), &state.apply("MESSAGE_CREATE", &hit, NOW));
        host.respond(202, json!({}));
        let cached = block_on(search(&host, &query)).unwrap();
        assert_eq!(cached.items[0].message.id, "800");
        host.respond(200, json!({"messages":[[hit]]}));
        assert_eq!(
            block_on(search(&host, &query)).unwrap().items[0].message.id,
            "800"
        );

        host.dispatch(
            Some(5),
            &state.apply("USER_UPDATE", &json!({"id":"1","nsfw_allowed":false}), NOW),
        );
        for (status, body) in [(202, json!({})), (200, json!({"messages":[[hit]]}))] {
            host.respond(status, body);
            assert!(
                block_on(search(&host, &query)).unwrap().items.is_empty(),
                "{field}={value}"
            );
        }
    }
}

#[test]
fn missing_guild_read_markers_are_unknown_and_withheld_after_denial() {
    let host = Fixture::new();
    let mut state = State::default();
    let mut data = ready();
    data["read_state"]["entries"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    data["user_guild_settings"] = json!([{"guild_id":"10","message_notifications":1}]);
    host.dispatch(Some(1), &state.apply("READY", &data, NOW));
    let projected = || {
        let view = host.view();
        let mut coverage = state.unread_coverage(false, NOW);
        let mut unread = state.unread(false, NOW);
        view.live_store()
            .unwrap()
            .filter_unread(
                view.session,
                &mut unread,
                &mut coverage.missing_read_marker_channel_ids,
            )
            .unwrap();
        coverage
    };
    assert_eq!(projected().missing_read_marker_channel_ids, ["100"]);
    let rows = inbox(&host, &InboxQuery::default()).unwrap().items;
    let row = rows.iter().find(|row| row.channel_id == "100").unwrap();
    assert_eq!(
        (
            row.unread,
            row.mention_count,
            row.last_read_message_id.as_ref()
        ),
        (None, None, None)
    );
    let view = host.view();
    let store = view.live_store().unwrap();
    store
        .deny_history(&store.scope(100).unwrap().unwrap())
        .unwrap();
    assert!(projected().missing_read_marker_channel_ids.is_empty());
    assert!(
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .items
            .iter()
            .all(|i| i.channel_id != "100")
    );
}

#[test]
fn a_partial_guild_cannot_restore_cached_access_after_an_outage() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &data, NOW));
    };
    let view = host.view();
    let store = view.live_store().unwrap();
    let body = || store.message(100, 800).unwrap();
    dispatch(
        "MESSAGE_CREATE",
        json!({"id":"800","channel_id":"100","content":"private"}),
    );
    assert!(body().is_some());
    dispatch("GUILD_DELETE", json!({"id":"10","unavailable":true}));
    dispatch(
        "GUILD_CREATE",
        json!({"id":"10","partial_updates":{"channels":[{"id":"100","name":"private"}]}}),
    );
    assert!(body().is_none());
    let unavailable = inbox(&host, &InboxQuery::default()).unwrap();
    assert_eq!(unavailable.coverage.unavailable_guilds[0].guild_id, "10");
    assert!(
        unavailable
            .items
            .iter()
            .all(|r| r.guild_id.as_deref() != Some("10"))
    );
    dispatch(
        "GUILD_CREATE",
        json!({"id":"10","name":"restored","roles":[{"id":"10","permissions":"68608"}],
        "channels":[{"id":"100","type":0,"last_message_id":"800","name":"general",
        "permission_overwrites":[{"id":"10","type":0,"deny":"1024","allow":"0"}]}]}),
    );
    assert!(body().is_none());
    assert!(
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .coverage
            .unavailable_guilds
            .is_empty()
    );
    dispatch(
        "CHANNEL_UPDATE",
        json!({"id":"100","permission_overwrites":[]}),
    );
    assert!(
        body().is_none(),
        "restoring access must not restore a purged body"
    );
}

#[test]
fn channel_flags_hide_scheduled_channels_and_fence_obfuscated_parent_history() {
    use crate::inbox::model::InboxView;
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &data, NOW));
    };
    let rows = || {
        inbox(
            &host,
            &InboxQuery {
                view: InboxView::AllChannels,
                ..InboxQuery::default()
            },
        )
        .unwrap()
        .items
    };
    dispatch(
        "THREAD_CREATE",
        json!({"id":"102","guild_id":"10","type":11,"parent_id":"100","flags":2,"member":{"user_id":"1"}}),
    );
    let row = rows().into_iter().find(|r| r.channel_id == "102").unwrap();
    assert_eq!(row.channel_metadata["pinned"], true);
    assert_eq!(row.channel_metadata["channel_type"], 11);
    for flag in [1 << 7, 1 << 9] {
        dispatch("CHANNEL_UPDATE", json!({"id":"100","flags":flag}));
        assert!(
            rows()
                .iter()
                .all(|r| r.channel_id != "100" && r.channel_id != "102")
        );
    }
    dispatch("CHANNEL_UPDATE", json!({"id":"100","flags":0}));
    dispatch(
        "MESSAGE_CREATE",
        json!({"id":"900","channel_id":"102","content":"private"}),
    );
    let view = host.view();
    let store = view.live_store().unwrap();
    assert!(store.message(102, 900).unwrap().is_some());
    dispatch("CHANNEL_UPDATE", json!({"id":"100","flags":1 << 17}));
    assert!(
        rows()
            .iter()
            .all(|r| r.channel_id != "100" && r.channel_id != "102")
    );
    dispatch("CHANNEL_UPDATE", json!({"id":"100","flags":0}));
    assert!(store.message(102, 900).unwrap().is_none());
}

#[test]
fn more_than_eight_unread_guild_channels_backfill_over_multiple_wakes() {
    let host = Fixture::new();
    let mut state = State::default();
    let mut data = ready();
    data["private_channels"] = json!([]);
    data["guilds"][0]["channels"] = json!(
        (100..112)
            .map(|id| json!({"id":id.to_string(),"type":0,"last_message_id":"500"}))
            .collect::<Vec<_>>()
    );
    data["read_state"]["entries"] = json!(
        (100..112)
            .map(|id| json!({"id":id.to_string(),"last_message_id":"400","mention_count":0}))
            .collect::<Vec<_>>()
    );
    host.dispatch(Some(1), &state.apply("READY", &data, NOW));
    for _ in 0..13 {
        host.respond(200, json!([]));
    }
    block_on(preload(&host)).unwrap();
    assert_eq!(host.requests.borrow().len(), 8);
    block_on(preload(&host)).unwrap();
    let requests = host.requests.borrow();
    for id in 100..112 {
        assert!(
            requests
                .iter()
                .any(|r| r == &format!("GET /channels/{id}/messages?limit=25"))
        );
    }
    assert_eq!(requests.len(), 13);
    assert_eq!(
        inbox(&host, &InboxQuery::default()).unwrap().coverage.state,
        CoverageState::Partial
    );
}

#[test]
fn mute_filter_precedes_snapshot_limit_and_mentions_page_past_fifty() {
    use crate::inbox::model::InboxView;
    let host = Fixture::new();
    let mut state = State::default();
    let channels: Vec<_> = (1..=520)
        .map(|id| json!({"id":id.to_string(),"type":1,"last_message_id":(600+id).to_string()}))
        .collect();
    let muted: Vec<_> = (2..=520)
        .map(|id| json!({"channel_id":id.to_string(),"muted":true}))
        .collect();
    host.dispatch(
        Some(1),
        &state.apply(
            "READY",
            &json!({"user":{"id":"9999"},"private_channels":channels,
        "user_guild_settings":[{"channel_overrides":muted}]}),
            NOW,
        ),
    );
    let rows = inbox(&host, &InboxQuery::default()).unwrap().items;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].channel_id, "1");
    for n in 0..60 {
        host.dispatch(
            Some(n + 2),
            &state.apply(
                "MESSAGE_CREATE",
                &json!({"id":(2000+n).to_string(),"channel_id":"1",
            "author":{"id":"9000"},"mentions":[{"id":"9999"}]}),
                NOW,
            ),
        );
    }
    let mut query = InboxQuery {
        view: InboxView::Mentions,
        limit: Some(40),
        ..InboxQuery::default()
    };
    let mut ids = Vec::new();
    loop {
        let page = inbox(&host, &query).unwrap();
        ids.extend(page.items.into_iter().map(|r| r.message_id.unwrap()));
        query.cursor = page.next_cursor;
        if query.cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids,
        (2000..2060)
            .rev()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
    );
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn preload_filters_acked_and_suppressed_mentions_before_paging() {
    let host = Fixture::new();
    let mut state = State::default();
    let mut data = ready();
    data["merged_members"] = json!([[{"user_id":"1","roles":["77"]}]]);
    data["user_guild_settings"] = json!([{"guild_id":"10","channel_overrides":[
        {"channel_id":"100","suppress_everyone":true,"suppress_roles":true}]}]);
    host.dispatch(Some(1), &state.apply("READY", &data, NOW));
    host.respond(
        200,
        json!([
            {"id":"490","channel_id":"100","mentions":[{"id":"1"}]},
            {"id":"480","channel_id":"100","mention_everyone":true},
            {"id":"470","channel_id":"100","mention_roles":["77"]},
            {"id":"390","channel_id":"100","mentions":[{"id":"1"}]}
        ]),
    );
    host.respond(200, json!([]));
    host.respond(200, json!([]));
    block_on(preload(&host)).unwrap();
    let mentions = inbox(
        &host,
        &InboxQuery {
            view: crate::inbox::model::InboxView::Mentions,
            ..InboxQuery::default()
        },
    )
    .unwrap();
    assert_eq!(mentions.items.len(), 1);
    assert_eq!(mentions.items[0].message_id.as_deref(), Some("490"));
}

#[test]
fn reaction_notifications_surface_on_own_messages_without_changing_read_markers() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &data, NOW));
    };
    let mut notice = json!({"message":{"channel_id":"100","guild_id":"10","id":"490","author":{"id":"2"}},
        "reactor_user_id":"9","emoji":{"name":"👍"}});
    let channel = || {
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .items
            .into_iter()
            .find(|r| r.channel_id == "100")
            .unwrap()
    };
    dispatch("REACTION_NOTIFICATION_SENT", notice.clone());
    assert!(
        channel()
            .channel_metadata
            .get("latest_reaction_notification")
            .is_none()
    );
    notice["message"]["author"]["id"] = json!("1");
    dispatch("REACTION_NOTIFICATION_SENT", notice.clone());
    let row = channel();
    assert_eq!(
        row.channel_metadata["latest_reaction_notification"],
        json!({"message_id":"490","reactor_user_id":"9","emoji":{"name":"👍"}})
    );
    assert_eq!(row.mention_count, Some(1));
    assert_eq!(row.last_read_message_id.as_deref(), Some("400"));
    dispatch("MESSAGE_DELETE", json!({"channel_id":"100","id":"490"}));
    dispatch("REACTION_NOTIFICATION_SENT", notice);
    assert!(
        channel()
            .channel_metadata
            .get("latest_reaction_notification")
            .is_none()
    );
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn notification_items_page_independently_of_badges_and_lose_access_with_their_channel() {
    let host = Fixture::new();
    let mut state = State::default();
    let mut data = ready();
    data["read_state"]["entries"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"1","read_state_type":2,"last_acked_id":"700","badge_count":0}));
    let mut seq = 0;
    let mut dispatch = |event, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &data, NOW));
    };
    dispatch("READY", data);
    for id in ["801", "802"] {
        dispatch(
            "NOTIFICATION_CENTER_ITEM_CREATE",
            json!({"id":id,"type":"lifecycle_item","item_enum":12,"acked":false,"completed":false,"body":"account notice"}),
        );
    }
    let message_item = json!({"id":"803","type":"recent_mention","acked":false,"completed":false,
        "guild_id":"10","message_channel_id":"100","message_id":"450","body":"private text"});
    dispatch("NOTIFICATION_CENTER_ITEM_CREATE", message_item.clone());
    let query = |cursor| InboxQuery {
        include_notifications: true,
        include_feature_states: true,
        limit: Some(2),
        cursor,
        ..InboxQuery::default()
    };
    let first = inbox(&host, &query(None)).unwrap();
    assert_eq!(
        first
            .notification_items
            .iter()
            .map(|i| i.id.as_str())
            .collect::<Vec<_>>(),
        ["803", "802"]
    );
    assert!(first.notification_items[0].body.is_none());
    assert_eq!(first.feature_read_states[0].badge_count, Some(3));
    dispatch("NOTIFICATION_CENTER_ITEMS_ACK", json!({"id":"801"}));
    dispatch(
        "NOTIFICATION_CENTER_ITEM_COMPLETED",
        json!({"item_enum":12}),
    );
    dispatch(
        "NOTIFICATION_CENTER_ITEM_CREATE",
        json!({"id":"804","type":"system_demo"}),
    );
    let next = inbox(&host, &query(first.next_cursor)).unwrap();
    assert_eq!(next.notification_items.len(), 1);
    assert_eq!(next.notification_items[0].id, "801");
    assert_eq!(
        (
            next.notification_items[0].acked,
            next.notification_items[0].completed
        ),
        (Some(true), Some(true))
    );
    assert_eq!(
        next.notification_items[0].body.as_deref(),
        Some("account notice")
    );
    dispatch(
        "NOTIFICATION_CENTER_ITEM_DELETE",
        json!({"id":"802","user_id":"1"}),
    );
    dispatch(
        "NOTIFICATION_CENTER_ITEM_CREATE",
        json!({"id":"802","type":"lifecycle_item"}),
    );
    dispatch("CHANNEL_DELETE", json!({"id":"100","guild_id":"10"}));
    dispatch("NOTIFICATION_CENTER_ITEM_CREATE", message_item);
    let page = inbox(
        &host,
        &InboxQuery {
            include_notifications: true,
            include_feature_states: true,
            ..InboxQuery::default()
        },
    )
    .unwrap();
    assert_eq!(
        page.notification_items
            .iter()
            .map(|i| i.id.as_str())
            .collect::<Vec<_>>(),
        ["804", "801"]
    );
    assert_eq!(page.feature_read_states[0].badge_count, Some(4));
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn saved_message_pages_handle_missing_bodies_and_recheck_bookmarks_on_replay() {
    let (host, mut state) = connected();
    let mut seq = 1;
    let mut dispatch = |event, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(event, &data, NOW));
    };
    let saved = |id: &str, body: Value, when: &str| {
        json!({"message":body,"save_data":{"message_id":id,"channel_id":"100",
        "saved_at":when,"notes":"later","due_at":null}})
    };
    let first_save = saved(
        "490",
        json!({"id":"490","channel_id":"100","author":{"id":"2","username":"bob"},"content":"check later"}),
        "2026-01-02T00:00:00Z",
    );
    dispatch("SAVED_MESSAGE_CREATE", first_save.clone());
    dispatch("SAVED_MESSAGE_CREATE", first_save.clone());
    dispatch(
        "SAVED_MESSAGE_CREATE",
        saved("491", Value::Null, "2026-01-01T00:00:00Z"),
    );
    let page = |cursor| {
        inbox(
            &host,
            &InboxQuery {
                view: crate::inbox::model::InboxView::SavedMessages,
                limit: Some(1),
                cursor,
                ..InboxQuery::default()
            },
        )
        .unwrap()
    };
    let top = page(None);
    assert_eq!(top.items.len(), 1);
    let first = &top.items[0];
    assert_eq!(first.kind, InboxKind::SavedMessage);
    assert_eq!(first.message_id.as_deref(), Some("490"));
    assert_eq!(first.preview.as_deref(), Some("bob: check later"));
    assert_eq!(first.save_data.as_ref().unwrap()["notes"], "later");
    let next = page(top.next_cursor.clone());
    assert_eq!(next.items[0].message_id.as_deref(), Some("491"));
    assert!(next.items[0].preview.is_none());
    dispatch(
        "SAVED_MESSAGE_DELETE",
        json!({"channel_id":"100","message_id":"491"}),
    );
    assert!(page(top.next_cursor).items.is_empty());
    dispatch("MESSAGE_DELETE", json!({"channel_id":"100","id":"490"}));
    dispatch("SAVED_MESSAGE_CREATE", first_save);
    assert!(page(None).items.is_empty());
    assert!(host.requests.borrow().is_empty());
}

#[test]
fn stage_and_activity_sessions_follow_channel_membership_and_snapshot_replacement() {
    let host = Fixture::new();
    let mut state = State::default();
    let mut data = ready();
    data["guilds"][0]["roles"][0]["permissions"] = json!((0x1_0C00 | (1 << 20)).to_string());
    data["guilds"][0]["channels"][0]["type"] = json!(13);
    data["guilds"][0]["stage_instances"] = json!([{"id":"800","guild_id":"10","channel_id":"100","topic":"questions","privacy_level":2}]);
    let mut seq = 0;
    let mut dispatch = |evt, data: Value| {
        seq += 1;
        host.dispatch(Some(seq), &state.apply(evt, &data, NOW));
    };
    dispatch("READY", data);
    let metadata = || {
        inbox(&host, &InboxQuery::default())
            .unwrap()
            .items
            .into_iter()
            .find(|r| r.channel_id == "100")
            .map(|r| r.channel_metadata)
    };
    assert_eq!(metadata().unwrap()["stage_instance"]["topic"], "questions");
    dispatch(
        "STAGE_INSTANCE_UPDATE",
        json!({"id":"800","guild_id":"10","channel_id":"100","topic":"answers"}),
    );
    assert_eq!(metadata().unwrap()["stage_instance"]["privacy_level"], 2);
    assert_eq!(metadata().unwrap()["stage_instance"]["topic"], "answers");
    dispatch(
        "STAGE_INSTANCE_CREATE",
        json!({"id":"801","guild_id":"10","channel_id":"100","topic":"next"}),
    );
    dispatch(
        "STAGE_INSTANCE_DELETE",
        json!({"id":"800","guild_id":"10","channel_id":"100"}),
    );
    assert_eq!(metadata().unwrap()["stage_instance"]["id"], "801");
    dispatch(
        "STAGE_INSTANCE_DELETE",
        json!({"id":"801","guild_id":"10","channel_id":"100"}),
    );
    assert!(metadata().unwrap().get("stage_instance").is_none());
    let mut activity = json!({"instance_id":"901","launch_id":"902","application_id":"900","location":{"kind":"gc","channel_id":"100","guild_id":"10"},
        "participants":[{"user_id":"2","session_id":"not-for-inbox"}]});
    dispatch(
        "READY_SUPPLEMENTAL",
        json!({"guilds":[{"id":"10","activity_instances":[activity]}]}),
    );
    assert_eq!(
        metadata().unwrap()["activity_instances"]["901"],
        json!({"instance_id":"901","launch_id":"902","application_id":"900","participant_ids":["2"]})
    );
    activity["participants"] = json!([{"user_id":"3"}]);
    dispatch("EMBEDDED_ACTIVITY_UPDATE_V2", activity.clone());
    assert_eq!(
        metadata().unwrap()["activity_instances"]["901"]["participant_ids"],
        json!(["3"])
    );
    dispatch(
        "READY_SUPPLEMENTAL",
        json!({"guilds":[{"id":"10","activity_instances":[]}]}),
    );
    assert!(metadata().unwrap().get("activity_instances").is_none());
    dispatch("EMBEDDED_ACTIVITY_UPDATE_V2", activity);
    dispatch(
        "CHANNEL_UPDATE",
        json!({"id":"100","permission_overwrites":[{"id":"10","type":0,"deny":"1024"}]}),
    );
    assert!(metadata().is_none());
    dispatch(
        "CHANNEL_UPDATE",
        json!({"id":"100","permission_overwrites":[]}),
    );
    let rows = inbox(
        &host,
        &InboxQuery {
            view: crate::inbox::model::InboxView::AllChannels,
            ..InboxQuery::default()
        },
    )
    .unwrap();
    assert!(
        rows.items
            .iter()
            .find(|r| r.channel_id == "100")
            .unwrap()
            .channel_metadata
            .get("activity_instances")
            .is_none()
    );
}
