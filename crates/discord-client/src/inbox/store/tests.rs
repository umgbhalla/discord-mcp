use super::{Fence, Op, Reserved, SearchScope, Store};
use crate::inbox::{
    coverage::Interval,
    native_db::NativeDb,
    reduce::{Grants, Reaction, ScopeRecord},
};
use serde_json::json;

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
        send_after_ms: None,
        muted: false,
        mute_until: None,
        pin: None,
        inbox_visible: true,
        metadata: serde_json::Value::Null,
        mentions_only: false,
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
fn rest_backfill_preserves_gateway_fields_and_matches_mentioned_members_by_id() {
    let store = memory();
    let session = baseline(&store);
    let gateway = json!({"id":"601","channel_id":"100","channel_type":0,"content":"original",
        "member":{"nick":"author"},"metadata":{"task":"42"},"mentions":[
            {"id":"2","member":{"nick":"second"}},{"id":"3","member":{"nick":"third"}}]});
    store
        .apply(
            session,
            &[Op::Message {
                channel_id: 100,
                message_id: 601,
                body: gateway,
                mentions_me: false,
                own_nonce: None,
            }],
        )
        .unwrap();
    let mut rest = json!({"id":"601","channel_id":"100","content":"original","embeds":[],
        "mentions":[{"id":"3","username":"three"},{"id":"2","username":"two"}]});
    for edited in [false, true] {
        if edited {
            rest["edited_timestamp"] = json!("2026-01-01T00:00:00Z");
            rest["content"] = json!("edited");
            rest["mentions"] = json!([{"id":"3","username":"three"}]);
        }
        store
            .merge_page(
                100,
                fence_now(&store, session),
                std::slice::from_ref(&rest),
                None,
                false,
            )
            .unwrap();
        let body = &store.history(100, 0, u64::MAX, 1).unwrap()[0];
        assert_eq!(body["content"], rest["content"]);
        assert_eq!(body["channel_type"], 0);
        assert_eq!(body["member"]["nick"], "author");
        assert_eq!(body["metadata"]["task"], "42");
        assert_eq!(body["embeds"], json!([]));
        if edited {
            assert_eq!(
                body["mentions"],
                json!([{"id":"3","username":"three","member":{"nick":"third"}}])
            );
        } else {
            assert_eq!(
                body["mentions"],
                json!([{"id":"2","username":"two","member":{"nick":"second"}},{"id":"3","username":"three","member":{"nick":"third"}}])
            );
        }
    }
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

#[test]
fn checkpoint_commits_even_empty_dispatches_and_rolls_back_on_failure() {
    use crate::gateway_protocol::GatewaySession;
    let store = memory();
    let mut gateway = GatewaySession::default();
    let data =
        json!({"user":{"id":"1"},"session_id":"s","resume_gateway_url":"wss://gateway.discord.gg"});
    let mut session = 0;
    gateway
        .dispatch("READY", &data, 5, 4, 1, |c| {
            session = store.commit(
                0,
                &[
                    Op::Baseline {
                        account_id: "1".into(),
                    },
                    scope(100, true),
                ],
                Some(5),
                c,
            )?;
            Ok::<_, anyhow::Error>(())
        })
        .unwrap();
    let commit = |seq, ops: &[Op]| store.commit(session, ops, Some(seq), None);
    assert_eq!(
        store.gateway_checkpoint().unwrap(),
        gateway.checkpoint().cloned()
    );
    store
        .fail_after_ops
        .store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(commit(6, &[message(600, "hi")]).is_err());
    assert!(commit(7, &[]).is_err());
    assert_eq!(store.gateway_checkpoint().unwrap().unwrap().sequence(), 5);
    gateway
        .dispatch("UNKNOWN", &json!({}), 6, 4, 1, |c| {
            store.commit(session, &[], Some(6), c).map(drop)
        })
        .unwrap();
    assert_eq!(store.gateway_checkpoint().unwrap().unwrap().sequence(), 6);
    let rev = store.revision().unwrap();
    commit(6, &[]).unwrap();
    assert_eq!(rev, store.revision().unwrap());
}

#[test]
fn expired_job_and_duplicate_completion_apply_once() {
    let store = memory();
    let session = baseline(&store);
    let crash = store.claim_job(session, 10, "first").unwrap().unwrap();
    assert!(
        store
            .claim_job(session, 11, "concurrent")
            .unwrap()
            .is_none()
    );
    let retry = store.claim_job(session, 70_000, "second").unwrap().unwrap();
    let page = [json!({"id":"600","channel_id":"100","content":"mention"})];
    store.finish_job(&crash, &page, None, None, None).unwrap();
    assert!(store.message(100, 600).unwrap().is_none());
    store.finish_job(&retry, &page, None, None, None).unwrap();
    let rev = store.revision().unwrap();
    store.finish_job(&retry, &page, None, None, None).unwrap();
    assert_eq!(rev, store.revision().unwrap());
    assert!(store.next_job_due(session).unwrap().is_none());
}

#[test]
fn persisted_reducer_resumes_with_only_committed_state() {
    use crate::{
        gateway_protocol::GatewaySession,
        inbox::{State, tracker::Tracker},
    };
    let mut store = memory();
    let (cred, writer) = store.claim_writer("fixture").unwrap();
    let mut gateway = GatewaySession::default();
    let mut state = State::default();
    let ready = json!({"user":{"id":"1"},"session_id":"s","resume_gateway_url":"wss://gateway.discord.gg",
        "private_channels":[{"id":"100","type":1}],"read_state":{"entries":[{"id":"100","last_message_id":"42","mention_count":0}]}});
    let mut session = 0;
    for (seq, event, data) in [
        (1, "READY", ready),
        (
            2,
            "MESSAGE_CREATE",
            json!({"id":"600","channel_id":"100","author":{"id":"2","username":"bob"}}),
        ),
    ] {
        gateway
            .dispatch(event, &data, seq, cred, writer, |checkpoint| {
                let mut ops = state.apply(event, &data, 0);
                ops.extend(state.recovery_op(event, &data, &ops)?);
                session = store.commit(session, &ops, Some(seq), checkpoint)?;
                Ok::<_, anyhow::Error>(())
            })
            .unwrap();
    }
    let (cred, next_writer) = store.claim_writer("fixture").unwrap();
    let tracker = Tracker::new();
    let (restored, reducer) = tracker
        .attach(store, 1, cred, next_writer)
        .unwrap()
        .unwrap();
    assert_eq!(restored.sequence(), Some(2));
    assert!(!tracker.view().healthy);
    assert_eq!(reducer.unread(false, 0)[0].mentions, Some(1));
}

#[test]
fn populated_v1_migrates_after_an_interrupted_upgrade() {
    use crate::inbox::sql::{Backend, key};
    let db = NativeDb::in_memory().unwrap();
    db.transaction(&mut |tx| {
        tx.query(super::schema::META, &[])?;
        for statement in super::schema::V1 {
            tx.query(statement, &[])?;
        }
        super::checkpoint::set_meta(tx, "schema_version", 1)?;
        tx.query("INSERT INTO owner VALUES (?1)", &[key(ME)])?;
        tx.query(
            "INSERT INTO message(channel_id,message_id,body,revision) VALUES(?1,?2,'{}',1)",
            &[key(100), key(600)],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(
        db.transaction(&mut |tx| {
            super::migrate::apply(tx)?;
            anyhow::bail!("interrupted");
        })
        .is_err()
    );
    db.transaction(&mut |tx| {
        assert_eq!(super::checkpoint::meta(tx, "schema_version")?, 1);
        assert!(
            tx.query(
                "SELECT 1 FROM sqlite_master WHERE name='sync_checkpoint'",
                &[]
            )?
            .is_empty()
        );
        Ok(())
    })
    .unwrap();
    let store = Store::new(db, ME).unwrap();
    store
        .tx(|tx| {
            assert!(super::checkpoint::meta(tx, "schema_version")? > 1);
            assert_eq!(
                tx.query("SELECT message_id FROM message", &[])?[0][0],
                key(600)
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn recent_mentions_respect_read_marker_suppression_and_dismissal() {
    let store = memory();
    let session = baseline(&store);
    store
        .tx(|db| {
            db.query(
                "UPDATE scope SET metadata=?1",
                &[json!({"suppress_everyone":true}).to_string().into()],
            )?;
            Ok(())
        })
        .unwrap();
    store
        .apply(
            session,
            &[
                Op::MentionGone { message_id: 603 },
                Op::MentionRoles {
                    guild_id: 10,
                    roles: vec!["8".into()],
                },
            ],
        )
        .unwrap();
    let page = [
        json!({"id":"600","mention_everyone":true}),
        json!({"id":"601","mention_roles":["8"]}),
        json!({"id":"602","mention_everyone":true,"mentions":[{"id":"1"}]}),
        json!({"id":"603","mentions":[{"id":"1"}]}),
    ];
    store
        .merge_page(100, fence_now(&store, session), &page, None, true)
        .unwrap();
    assert_eq!(
        store.mentions(session, 10).unwrap(),
        [(100, 602), (100, 601)]
    );
}

#[test]
fn replayed_job_completion_cannot_advance_the_next_page_twice() {
    let store = memory();
    let session = baseline(&store);
    let first = store.claim_job(session, 0, "page1").unwrap().unwrap();
    store
        .finish_job(&first, &[], None, None, Some(500))
        .unwrap();
    store
        .finish_job(&first, &[], None, None, Some(300))
        .unwrap();
    let interrupted = store.claim_job(session, 1, "page2").unwrap().unwrap();
    assert_eq!(interrupted.before, Some(500));
    let replacement = store
        .claim_job(session, 61_000, "page2-again")
        .unwrap()
        .unwrap();
    assert_eq!(replacement.before, interrupted.before);
    store
        .finish_job(&interrupted, &[], None, None, Some(250))
        .unwrap();
    store
        .finish_job(&replacement, &[], None, None, None)
        .unwrap();
    assert!(store.pending_job_deadline().unwrap().is_none());
}

#[test]
fn message_update_repairs_a_partial_body_and_preserves_nested_identity() {
    let store = memory();
    let session = baseline(&store);
    let patch = |fields| Op::MessagePatch {
        channel_id: 100,
        message_id: 601,
        fields,
    };
    store
        .apply(
            session,
            &[patch(json!({"content":"edited","member":{"nick":"first"}}))],
        )
        .unwrap();
    let job = store.claim_job(session, 10, "repair").unwrap().unwrap();
    assert_eq!((job.channel, job.target), (100, Some(601)));
    let rest = json!({"id":"601","channel_id":"100","content":"original","author":{"id":"2","username":"bob","global_name":"Bob"},
        "mentions":[{"id":"3","username":"cat","member":{"nick":"c"}}],"embeds":[{"title":"old"}]});
    store.finish_job(&job, &[rest], None, None, None).unwrap();
    store.apply(session,&[patch(json!({"author":{"global_name":null},"member":{"roles":["77"]},"mentions":[{"id":"3","username":"kitten"}],"embeds":[]}))]).unwrap();
    let body = store.message(100, 601).unwrap().unwrap();
    assert_eq!(body["content"], "edited");
    assert_eq!(
        body["author"],
        json!({"id":"2","username":"bob","global_name":null})
    );
    assert_eq!(body["member"], json!({"nick":"first","roles":["77"]}));
    assert_eq!(
        body["mentions"],
        json!([{"id":"3","username":"kitten","member":{"nick":"c"}}])
    );
    assert_eq!(body["embeds"], json!([]));
}

#[test]
fn credential_rotation_bumps_generations_wipes_resume_and_rejects_late_pages() {
    let mut store = memory();
    let (cred_a, writer_a) = store.claim_writer("digest-a").unwrap();
    let session = baseline(&store);
    let late = fence_now(&store, session);
    let checkpoint: crate::gateway_protocol::SessionCheckpoint = serde_json::from_value(json!({
        "account_id": 1, "credential_generation": cred_a, "writer_generation": writer_a,
        "session_id": "s", "resume_gateway_url": "wss://gateway.discord.gg", "sequence": 3,
    }))
    .unwrap();
    store
        .commit(session, &[], Some(3), Some(&checkpoint))
        .unwrap();
    assert!(store.gateway_checkpoint().unwrap().is_some());

    // Same digest: a new writer, same credential generation, resume kept.
    let (cred_same, writer_same) = store.claim_writer("digest-a").unwrap();
    assert_eq!(cred_same, cred_a);
    assert!(writer_same > writer_a);

    // Rotated digest: new credential generation, resume and jobs wiped.
    let (cred_b, writer_b) = store.claim_writer("digest-b").unwrap();
    assert!(cred_b > cred_a, "rotation bumps the credential generation");
    assert!(writer_b > writer_same);
    assert!(
        store.gateway_checkpoint().unwrap().is_none(),
        "resume cursor is void"
    );
    let page = [json!({"id": "700", "content": "fetched before rotation"})];
    assert!(
        !store.merge_page(100, late, &page, None, false).unwrap(),
        "a page fetched under the old credential is rejected"
    );
}

#[test]
fn halts_persist_until_their_condition_clears() {
    use super::halt::{Halt, HaltKind};
    let mut store = memory();
    store.claim_writer("digest-a").unwrap();
    assert_eq!(store.active_halt(0).unwrap(), None);

    let rejected = Halt {
        kind: HaltKind::Credential,
        retry_at: 0,
        reason: "Discord closed the gateway (4004)".into(),
    };
    store.persist_halt(&rejected).unwrap();
    // A restart with the same credential still sees the halt.
    store.claim_writer("digest-a").unwrap();
    assert_eq!(store.active_halt(i64::MAX).unwrap(), Some(rejected));
    // A new credential clears it.
    store.claim_writer("digest-b").unwrap();
    assert_eq!(store.active_halt(0).unwrap(), None);

    let cooldown = Halt {
        kind: HaltKind::Cooldown,
        retry_at: 5_000,
        reason: "Discord rate limit exceeded".into(),
    };
    store.persist_halt(&cooldown).unwrap();
    assert_eq!(store.active_halt(4_999).unwrap(), Some(cooldown));
    assert_eq!(store.active_halt(5_000).unwrap(), None, "a cooldown lapses");
    assert_eq!(store.active_halt(0).unwrap(), None, "and is removed");
}

#[test]
fn throttled_job_stays_queued_until_its_cooldown() {
    let store = memory();
    let session = baseline(&store);
    let job = store.claim_job(session, 10, "first").unwrap().unwrap();
    store
        .finish_job(&job, &[], None, Some(5_000), None)
        .unwrap();
    assert!(
        store.claim_job(session, 4_999, "early").unwrap().is_none(),
        "no claim inside the cooldown"
    );
    let retry = store.claim_job(session, 5_000, "after").unwrap();
    assert_eq!(
        retry.map(|j| j.channel),
        Some(job.channel),
        "the throttled job runs again after the cooldown"
    );
}

/// L6: under `serve`, every local client shares one store, so concurrent
/// clients sending the same reply request reserve it exactly once.
#[test]
fn concurrent_clients_reserve_one_reply() {
    let store = std::sync::Arc::new(memory());
    baseline(&store);
    let handles: Vec<_> = (0..8)
        .map(|client| {
            let store = store.clone();
            std::thread::spawn(move || {
                store
                    .reserve_reply("shared", 100, 500, "f", &format!("n{client}"), 0)
                    .unwrap()
            })
        })
        .collect();
    let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let new = outcomes
        .iter()
        .filter(|o| matches!(o, Reserved::New { .. }))
        .count();
    assert_eq!(new, 1, "exactly one client may send");
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, Reserved::New { .. } | Reserved::Existing(_))),
        "the others see the reserved attempt"
    );
}
