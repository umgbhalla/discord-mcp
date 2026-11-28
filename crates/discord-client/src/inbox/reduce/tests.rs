use serde_json::json;

use super::*;
use crate::inbox::perms;

const NOW: u64 = 1 << 60;

fn ready_with_roles() -> Value {
    json!({
        "user": {"id": "1"},
        "guilds": [{"id": "10", "properties": {"name": "G", "owner_id": "9"},
            "roles": [
                {"id": "10", "name": "@everyone", "permissions": (perms::VIEW_CHANNEL | perms::READ_MESSAGE_HISTORY | perms::SEND_MESSAGES).to_string()},
                {"id": "77", "name": "Mods", "permissions": "0"},
            ],
            "channels": [
                {"id": "100", "name": "general", "type": 0, "last_message_id": "500"},
                {"id": "101", "name": "secret", "type": 0, "permission_overwrites": [
                    {"id": "10", "type": 0, "allow": "0", "deny": (perms::VIEW_CHANNEL).to_string()},
                    {"id": "77", "type": 0, "allow": (perms::VIEW_CHANNEL).to_string(), "deny": "0"},
                ]},
            ]}],
        "merged_members": [[{"user_id": "1", "roles": ["77"]}]],
        "private_channels": [{"id": "200", "type": 1, "recipients": [{"id": "2", "username": "bob"}]}],
        "read_state": {"entries": [{"id": "100", "last_message_id": "400", "mention_count": 2}]},
    })
}

fn scope_of(ops: &[Op], id: u64) -> Option<&ScopeRecord> {
    ops.iter().find_map(|op| match op {
        Op::Scope(s) if s.channel_id == id => Some(s),
        _ => None,
    })
}

#[test]
fn ready_states_every_scope_with_access() {
    let mut state = State::default();
    let ops = state.apply("READY", &ready_with_roles(), NOW);
    assert_eq!(
        ops[0],
        Op::Baseline {
            account_id: "1".into()
        }
    );
    assert!(scope_of(&ops, 100).unwrap().access.unwrap().history);
    // The role overwrite opens the channel @everyone can't see.
    assert!(scope_of(&ops, 101).unwrap().access.unwrap().view);
    assert_eq!(scope_of(&ops, 200).unwrap().kind, "dm");
    assert!(ops.contains(&Op::ReadState {
        channel_id: 100,
        last_acked_id: Some(400),
        mention_count: Some(2),
        flags: None,
        last_viewed: None,
        pin: None,
    }));

    // Losing the role revokes the private channel only.
    let ops = state.apply(
        "GUILD_MEMBER_UPDATE",
        &json!({"guild_id": "10", "user": {"id": "1"}, "roles": []}),
        NOW,
    );
    assert!(!scope_of(&ops, 101).unwrap().access.unwrap().view);
    assert!(scope_of(&ops, 100).unwrap().access.unwrap().view);
}

#[test]
fn guild_without_roles_is_unknown_not_denied() {
    let mut state = State::default();
    let ops = state.apply(
        "READY",
        &json!({"user": {"id": "1"}, "guilds": [{"id": "10", "channels": [{"id": "100", "name": "x"}]}]}),
        NOW,
    );
    assert_eq!(scope_of(&ops, 100).unwrap().access, None);
}

#[test]
fn reactions_update_cached_counts() {
    let mut state = State {
        my_id: "1".into(),
        ..State::default()
    };
    let thumbs = json!({"id": null, "name": "👍"});
    let custom = json!({"id": "9", "name": "blob"});
    let mut body = json!({"id": "5", "reactions": [
        {"emoji": thumbs, "count": 1, "count_details": {"normal": 1, "burst": 0}, "me": false, "me_burst": false}
    ]});
    let event = |state: &mut State, t: &str, d: Value| match state.apply(t, &d, 0).as_slice() {
        [
            Op::Reaction {
                channel_id: 2,
                message_id: 5,
                change,
            },
        ] => change.clone(),
        other => panic!("{other:?}"),
    };
    event(
        &mut state,
        "MESSAGE_REACTION_ADD",
        json!({"channel_id": "2", "message_id": "5", "user_id": "1", "emoji": thumbs}),
    )
    .apply_to(&mut body);
    assert_eq!(body["reactions"][0]["count"], 2);
    assert_eq!(body["reactions"][0]["me"], true);
    event(&mut state, "MESSAGE_REACTION_ADD", json!({"channel_id": "2", "message_id": "5", "user_id": "3", "emoji": custom, "burst": true}))
        .apply_to(&mut body);
    assert_eq!(body["reactions"][1]["count_details"]["burst"], 1);
    assert_eq!(body["reactions"][1]["me_burst"], false);
    event(&mut state, "MESSAGE_REACTION_REMOVE", json!({"channel_id": "2", "message_id": "5", "user_id": "3", "emoji": custom, "burst": true}))
        .apply_to(&mut body);
    assert_eq!(
        body["reactions"].as_array().unwrap().len(),
        1,
        "a reaction at zero disappears"
    );
    event(
        &mut state,
        "MESSAGE_REACTION_REMOVE_EMOJI",
        json!({"channel_id": "2", "message_id": "5", "emoji": thumbs}),
    )
    .apply_to(&mut body);
    assert_eq!(body["reactions"], json!([]));
    event(
        &mut state,
        "MESSAGE_REACTION_REMOVE",
        json!({"channel_id": "2", "message_id": "5", "user_id": "1", "emoji": thumbs}),
    )
    .apply_to(&mut body);
    assert_eq!(
        body["reactions"],
        json!([]),
        "removing an absent reaction is a no-op"
    );
}

#[test]
fn messages_edits_and_deletes_become_ops() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let ops = state.apply(
        "MESSAGE_CREATE",
        &json!({"id": "600", "channel_id": "100", "guild_id": "10", "author": {"id": "2"}, "mentions": [{"id": "1"}]}),
        NOW,
    );
    assert!(matches!(
        ops[0],
        Op::Message {
            message_id: 600,
            mentions_me: true,
            ..
        }
    ));
    assert!(ops.contains(&Op::ReadState {
        channel_id: 100,
        last_acked_id: Some(400),
        mention_count: Some(3),
        flags: None,
        last_viewed: None,
        pin: None,
    }));
    let own = state.apply(
        "MESSAGE_CREATE",
        &json!({"id": "601", "channel_id": "100", "guild_id": "10", "author": {"id": "1"}, "nonce": "n1"}),
        NOW,
    );
    assert!(matches!(&own[0], Op::Message { own_nonce: Some(n), .. } if n == "n1"));
    let ops = state.apply(
        "MESSAGE_DELETE_BULK",
        &json!({"channel_id": "100", "ids": ["600", "601"]}),
        NOW,
    );
    assert_eq!(
        ops,
        [
            Op::MessageDelete {
                channel_id: 100,
                message_ids: vec![600, 601]
            },
            Op::DeletedHead {
                channel_id: 100,
                previous: 601,
                remaining: 500
            }
        ]
    );
    let gone = state.apply("GUILD_DELETE", &json!({"id": "10"}), NOW);
    assert!(gone.contains(&Op::GuildGone { guild_id: 10 }));
    assert!(
        state
            .apply("GUILD_DELETE", &json!({"id":"11","unavailable":true}), NOW)
            .contains(&Op::ScopeUncertain { guild_id: 11 })
    );
}

#[test]
fn private_thread_removal_and_guild_outage_withhold_unread() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let thread = json!({"id":"102","guild_id":"10","parent_id":"100","type":12,"member":{"user_id":"1"},"last_message_id":"500"});
    state.apply("THREAD_CREATE", &thread, NOW);
    state.apply(
        "MESSAGE_ACK",
        &json!({"channel_id":"102","message_id":"400"}),
        NOW,
    );
    assert!(
        state
            .unread(false, NOW)
            .iter()
            .any(|r| r.channel_id == "102")
    );
    let ops = state.apply(
        "THREAD_MEMBERS_UPDATE",
        &json!({"id":"102","removed_member_ids":["1"]}),
        NOW,
    );
    assert!(!scope_of(&ops, 102).unwrap().access.unwrap().view);
    assert!(
        !state
            .unread(false, NOW)
            .iter()
            .any(|r| r.channel_id == "102")
    );
    state.apply("GUILD_DELETE", &json!({"id":"10","unavailable":true}), NOW);
    assert!(state.unread(true, NOW).is_empty());
    assert!(
        state
            .apply(
                "GUILD_MEMBER_REMOVE",
                &json!({"guild_id":"10","user":{"id":"1"}}),
                NOW
            )
            .contains(&Op::GuildGone { guild_id: 10 })
    );
}

#[test]
fn unknown_counts_and_versioned_manual_acks() {
    let mut data = ready_with_roles();
    data["read_state"] = json!({"version":5,"entries":[{"id":"100","last_message_id":"400"}]});
    let mut state = State::default();
    state.apply("READY", &data, NOW);
    assert_eq!(state.unread(false, NOW)[0].mentions, None);
    state.apply(
        "MESSAGE_ACK",
        &json!({"channel_id":"100","message_id":"500","mention_count":0,"version":6}),
        NOW,
    );
    state.apply(
        "MESSAGE_ACK",
        &json!({"channel_id":"100","message_id":"400","manual":true,"version":5}),
        NOW,
    );
    assert!(state.unread(true, NOW).is_empty());
    state.apply(
        "MESSAGE_ACK",
        &json!({"channel_id":"100","message_id":"400","manual":true,"version":7}),
        NOW,
    );
    assert_eq!(state.unread(true, NOW)[0].mentions, Some(0));
}

#[test]
fn timed_mutes_respect_offsets_and_fractional_seconds() {
    use crate::inbox::timestamp::micros;
    assert_eq!(
        micros("2026-10-31T20:45:26.001Z"),
        micros("2026-11-01T02:15:26.001000+05:30")
    );
    assert!(micros("2026-02-30T00:00:00Z").is_none());
}

#[test]
fn notification_overrides_and_low_importance_mentions() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["notification_settings"] = json!({"flags":48});
    data["read_state"]["entries"][0]["mention_count"] = json!(0);
    data["user_guild_settings"] =
        json!([{"guild_id":"10","version":3,"flags":4096,"message_notifications":0}]);
    state.apply("READY", &data, NOW);
    assert!(state.unread(true, NOW).is_empty());
    state.apply(
        "USER_GUILD_SETTINGS_UPDATE",
        &json!({"guild_id":"10","version":2,"flags":2048}),
        NOW,
    );
    assert!(state.unread(true, NOW).is_empty());
    let m = json!({"id":"600","channel_id":"100","guild_id":"10","author":{"id":"2"}});
    state.apply("MESSAGE_CREATE", &m, NOW);
    let row = &state.unread(false, NOW)[0];
    assert_eq!((row.mentions, row.flags), (Some(1), Some(4)));
}

#[test]
fn a_passive_head_without_bodies_invalidates_the_known_count() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let ops = state.apply(
        "PASSIVE_UPDATE_V2",
        &json!({"guild_id":"10","updated_channels":[{"id":"100","last_message_id":"600"}]}),
        NOW,
    );
    assert!(ops.iter().any(|op| matches!(
        op,
        Op::ReadState {
            channel_id: 100,
            mention_count: None,
            ..
        }
    )));
    assert_eq!(state.unread(true, NOW)[0].mentions, None);
}

#[test]
fn forum_overrides_and_partial_thread_members_update_only_supplied_fields() {
    let mut data = ready_with_roles();
    data["guilds"][0]["channels"][0]["type"] = json!(15);
    data["user_guild_settings"] = json!([{"guild_id":"10","message_notifications":1,
        "hide_muted_channels":true,"mobile_push":false,"notify_highlights":2,
        "channel_overrides":[{"channel_id":"100","flags":18432,"collapsed":false,
        "mute_config":{"selected_time_window":-1}}]}]);
    let mut state = State::default();
    state.apply("READY", &data, NOW);
    let forum = state.scope("100", NOW).unwrap();
    assert!(!forum.mentions_only);
    let settings = &forum.metadata["notification_settings"];
    assert_eq!(settings["favorited"], true);
    assert_eq!(
        settings["channel_override"]["mute_config"]["selected_time_window"],
        -1
    );
    assert_eq!(settings["mobile_push"], false);
    assert_eq!(settings["hide_muted_channels"], true);
    assert_eq!(settings["notify_highlights"], 2);
    state.apply(
        "THREAD_CREATE",
        &json!({"id":"102","guild_id":"10","parent_id":"100","type":12,
        "applied_tags":["55"],"message_count":10,"member":{"flags":4,"muted":true}}),
        NOW,
    );
    assert!(state.scope("102", NOW).unwrap().mentions_only);
    let ops = state.apply("THREAD_MEMBER_UPDATE", &json!({"id":"102","flags":2}), NOW);
    let thread = scope_of(&ops, 102).unwrap();
    assert!(!thread.mentions_only);
    assert!(thread.muted);
    assert_eq!(thread.metadata["applied_tags"], json!(["55"]));
    assert_eq!(
        thread.metadata["notification_settings"]["parent_collapsed"],
        false
    );
    let ops = state.apply(
        "THREAD_MEMBERS_UPDATE",
        &json!({"id":"102","member_count":3}),
        NOW,
    );
    assert_eq!(scope_of(&ops, 102).unwrap().metadata["member_count"], 3);
}

#[test]
fn relationship_and_keyed_settings_updates_preserve_unmentioned_data() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let ops = state.apply(
        "RELATIONSHIP_ADD",
        &json!({"id":"2","type":3,"since":"yesterday","stranger_request":true}),
        NOW,
    );
    assert_eq!(
        scope_of(&ops, 200).unwrap().metadata["relationship"]["stranger_request"],
        true
    );
    let ops = state.apply(
        "RELATIONSHIP_UPDATE",
        &json!({"id":"2","is_spam_request":true}),
        NOW,
    );
    assert_eq!(
        scope_of(&ops, 200).unwrap().metadata["relationship"]["since"],
        "yesterday"
    );
    assert_eq!(
        scope_of(&ops, 200).unwrap().metadata["relationship"]["is_spam_request"],
        true
    );
    let ops = state.apply("RELATIONSHIP_ADD", &json!({"id":"2","type":1}), NOW);
    assert!(
        scope_of(&ops, 200).unwrap().metadata["relationship"]
            .get("stranger_request")
            .is_none()
    );
    state.apply("USER_GUILD_SETTINGS_UPDATE",&json!({"guild_id":"10","mobile_push":false,"channel_overrides":[{"channel_id":"100","muted":true},{"channel_id":"101","muted":true}]}),NOW);
    state.apply(
        "USER_GUILD_SETTINGS_UPDATE",
        &json!({"guild_id":"10","channel_overrides":{"100":{"collapsed":true},"101":null}}),
        NOW,
    );
    let scope = state.scope("100", NOW).unwrap();
    assert!(scope.muted);
    assert_eq!(
        scope.metadata["notification_settings"]["channel_override"]["collapsed"],
        true
    );
    assert_eq!(
        scope.metadata["notification_settings"]["mobile_push"],
        false
    );
    assert!(!state.scope("101", NOW).unwrap().muted);
}

#[test]
fn a_partial_own_member_timeout_preserves_roles_and_expires() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let deadline = "2030-01-01T00:00:00Z";
    let snowflake =
        u64::try_from(crate::inbox::timestamp::micros(deadline).unwrap() / 1000).unwrap() << 22;
    let ops = state.apply(
        "GUILD_MEMBER_UPDATE",
        &json!({"guild_id":"10","user":{"id":"1"},"communication_disabled_until":deadline}),
        snowflake - 1,
    );
    let c = scope_of(&ops, 101).unwrap();
    assert!(c.access.unwrap().view);
    assert!(!c.access.unwrap().send);
    assert!(c.send_after_ms.is_some());
    assert!(state.scope("101", snowflake).unwrap().access.unwrap().send);
    state.apply(
        "GUILD_MEMBER_UPDATE",
        &json!({"guild_id":"10","user":{"id":"1"},"pending":true}),
        snowflake,
    );
    assert!(!state.scope("101", snowflake).unwrap().access.unwrap().send);
}

#[test]
fn advertise_only_versions_with_a_complete_base_and_merge_partial_feature_markers() {
    let mut data = ready_with_roles();
    let mut state = State::default();
    data["read_state"] = json!({"version":10,"entries":[{"id":"10","read_state_type":1,"last_acked_id":"77","badge_count":2},
        {"id":"100","last_message_id":"400","mention_count":2}]});
    data["user_guild_settings"] =
        json!({"version":5,"entries":[{"guild_id":"10","mobile_push":true}]});
    state.apply("READY", &data, NOW);
    assert_eq!(
        state.client_state(),
        json!({"guild_versions":{},"read_state_version":10,"user_guild_settings_version":5})
    );
    data["guilds"][0]["guild_scheduled_events"] = json!([{"id":"88"}]);
    data["read_state"] =
        json!({"partial":true,"version":9,"entries":[{"id":"100","last_message_id":"1"}]});
    data["user_guild_settings"] = json!({"partial":true,"version":6,"entries":[]});
    state.apply("READY", &data, NOW);
    assert_eq!(state.read_states["100"].last_acked_id, Some(400));
    let feature = &state.features["10"][&1];
    assert_eq!(
        (feature.latest_id.as_deref(), feature.badge_count),
        (Some("88"), Some(2))
    );
    assert_eq!(state.client_state()["read_state_version"], 10);
    let mut cold = State::default();
    cold.apply("READY", &data, NOW);
    assert_eq!(cold.client_state(), json!({"guild_versions":{}}));
}

#[test]
fn passive_heads_wait_for_verified_channel_details() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["read_state"]["entries"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"105","last_message_id":"400","mention_count":1}));
    state.apply("READY", &data, NOW);
    state.apply(
        "PASSIVE_UPDATE_V2",
        &json!({"guild_id":"10","updated_channels":[{"id":"105","last_message_id":"701"}]}),
        NOW,
    );
    assert!(state.scope("105", NOW).is_none());
    let ops = state.apply(
        "CHANNEL_CREATE",
        &json!({"guild_id":"10","type":0,"id":"105","last_message_id":"500"}),
        NOW,
    );
    assert_eq!(scope_of(&ops, 105).unwrap().last_message_id, 701);
    assert_eq!(state.unread(true, NOW)[0].mentions, None);
}

#[test]
fn unresolved_role_membership_invalidates_the_badge_but_a_direct_ping_is_known() {
    let mut data = ready_with_roles();
    data["merged_members"] = json!([]);
    for (direct, expected) in [(false, None), (true, Some(3))] {
        let mut state = State::default();
        state.apply("READY", &data, NOW);
        let mentions = if direct {
            json!([{"id":"1"}])
        } else {
            json!([])
        };
        state.apply("MESSAGE_CREATE",&json!({"id":"701","channel_id":"100","author":{"id":"2"},"mentions":mentions,"mention_roles":["77"]}),NOW);
        assert_eq!(state.read_states["100"].mention_count, expected);
    }
}

#[test]
fn use_the_private_channel_version_only_after_supplemental_inventory() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    assert!(
        state
            .client_state()
            .get("private_channels_version")
            .is_none()
    );
    state.apply(
        "READY_SUPPLEMENTAL",
        &json!({"lazy_private_channels":[{"id":"201","type":3,"last_message_id":"777"}]}),
        NOW,
    );
    assert_eq!(state.client_state()["private_channels_version"], "777");
    state.apply("CHANNEL_DELETE", &json!({"id":"201"}), NOW);
    assert!(
        state
            .client_state()
            .get("private_channels_version")
            .is_none()
    );
}

#[test]
fn role_inventory_revokes_overwrites_and_mention_roles() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let ops = state.apply(
        "GUILD_UPDATE",
        &json!({"id":"10","roles":[
        {"id":"10","name":"@everyone","permissions":"68608"}]}),
        NOW,
    );
    assert!(!scope_of(&ops, 101).unwrap().access.unwrap().view);
    assert!(ops.contains(&Op::MentionRoles {
        guild_id: 10,
        roles: vec![]
    }));
    assert_eq!(state.resolve_mentions("<@&77>"), "<@&77>");
}

#[test]
fn stale_delta_cannot_introduce_a_badge_and_null_clears_last_viewed() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["read_state"]["version"] = 7.into();
    data["read_state"]["entries"][0]["last_viewed"] = 30.into();
    state.apply("READY", &data, NOW);
    data["read_state"] = json!({"version":5, "partial":true,"entries":[
        {"id":"1","read_state_type":2,"badge_count":99,"last_acked_id":"3"}
    ]});
    state.apply("READY", &data, NOW);
    assert!(!state.features.get("1").is_some_and(|f| f.contains_key(&2)));
    let ack = json!({"channel_id":"100","message_id":"450","version":8});
    state.apply("MESSAGE_ACK", &ack, NOW);
    assert_eq!(state.read_states["100"].last_viewed, Some(30));
    state.apply(
        "MESSAGE_ACK",
        &json!({"channel_id":"100","message_id":"450","version":9,"last_viewed":null}),
        NOW,
    );
    assert_eq!(state.read_states["100"].last_viewed, None);
}

#[test]
fn recipient_deltas_preserve_named_groups_and_cleared_names_use_members() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    state.apply(
        "CHANNEL_CREATE",
        &json!({"id":"201","type":3,"name":"Friday","recipient_ids":["2"]}),
        NOW,
    );
    let ops = state.apply(
        "CHANNEL_UPDATE",
        &json!({"id":"201","recipients":[{"id":"2","username":"bob"},{"id":"3","username":"mia"}]}),
        NOW,
    );
    assert_eq!(scope_of(&ops, 201).unwrap().name, "Friday");
    let ops = state.apply("CHANNEL_UPDATE", &json!({"id":"201","name":null}), NOW);
    assert_eq!(scope_of(&ops, 201).unwrap().name, "@bob, @mia");
}

#[test]
fn voice_rosters_reconcile_supplemental_passive_and_individual_updates() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["guilds"][0]["roles"][0]["permissions"] =
        (perms::VIEW_CHANNEL | perms::CONNECT | perms::READ_MESSAGE_HISTORY)
            .to_string()
            .into();
    data["guilds"][0]["channels"] = json!([{"id":"101","type":2},{"id":"102","type":13}]);
    state.apply("READY", &data, NOW);
    let members = |s: &State, id: &str| s.scope(id, NOW).unwrap().metadata["voice_members"].clone();
    assert!(members(&state, "101").is_null());
    state.apply(
        "READY_SUPPLEMENTAL",
        &json!({"guilds":[{"id":"10","voice_states":[
        {"user_id":"2","channel_id":"101","session_id":"secret"}]}]}),
        NOW,
    );
    assert_eq!(
        members(&state, "101"),
        json!({"complete":true,"user_ids":["2"]})
    );
    state.apply(
        "VOICE_STATE_UPDATE",
        &json!({"guild_id":"10","user_id":"2","channel_id":"102"}),
        NOW,
    );
    assert_eq!(members(&state, "101")["user_ids"], json!([]));
    assert_eq!(members(&state, "102")["user_ids"], json!(["2"]));
    state.apply(
        "PASSIVE_UPDATE_V2",
        &json!({"guild_id":"10","removed_voice_states":["2"],"updated_voice_states":[
        {"user_id":"3","channel_id":"101"}]}),
        NOW,
    );
    assert_eq!(members(&state, "102")["user_ids"], json!([]));
    assert_eq!(members(&state, "101")["user_ids"], json!(["3"]));
}

#[test]
fn channel_metadata_deltas_stay_in_the_announced_guild() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["guilds"][0]["roles"][0]["permissions"] =
        (perms::VIEW_CHANNEL | perms::CONNECT | perms::READ_MESSAGE_HISTORY)
            .to_string()
            .into();
    data["guilds"][0]["channels"] =
        json!([{"id":"101","type":2,"status":"old"},{"id":"102","type":2,"status":"also old"}]);
    state.apply("READY", &data, NOW);
    state.apply(
        "CHANNEL_STATUSES",
        &json!({"guild_id":"10","channels":[{"id":"102","status":"new"}]}),
        NOW,
    );
    assert!(state.scope("101", NOW).unwrap().metadata["status"].is_null());
    state.apply(
        "VOICE_CHANNEL_STATUS_UPDATE",
        &json!({"guild_id":"99","id":"102","status":null}),
        NOW,
    );
    state.apply(
        "CHANNEL_MEMBER_COUNT_UPDATE",
        &json!({"guild_id":"10","channel_id":"102","member_count":12,"presence_count":3}),
        NOW,
    );
    let meta = state.scope("102", NOW).unwrap().metadata;
    assert_eq!(
        (meta["status"].as_str(), meta["presence_count"].as_u64()),
        (Some("new"), Some(3))
    );
    state.apply(
        "GUILD_CREATE",
        &json!({"id":"10","data_mode":"unavailable"}),
        NOW,
    );
    assert!(state.scope("102", NOW).unwrap().access.is_none());
}

#[test]
fn guild_opt_in_and_channel_unread_flags_filter_verified_unread() {
    let mut state = State::default();
    let mut ready = ready_with_roles();
    ready["read_state"]["entries"][0]["mention_count"] = json!(0);
    ready["notification_settings"] = json!({"flags":16});
    state.apply("READY", &ready, NOW);
    for (guild, channel, expected) in [
        (1 << 13, 0, true),
        (1 << 14, 0, false),
        (1 << 14, 1 << 12, true),
        (1 << 14, (1 << 12) | (1 << 9), false),
        (1 << 14, (1 << 12) | (1 << 10), true),
    ] {
        state.apply(
            "USER_GUILD_SETTINGS_UPDATE",
            &json!({"guild_id":"10","flags":guild,
            "channel_overrides":{"100":{"flags":channel}}}),
            NOW,
        );
        assert_eq!(
            state
                .unread(true, NOW)
                .iter()
                .any(|u| u.channel_id == "100"),
            expected,
            "guild {guild}, channel {channel}"
        );
    }
}

#[test]
fn channel_suppression_overrides_guild_defaults_for_each_ping_source() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["user_guild_settings"] = json!([{"guild_id":"10","suppress_roles":true,
        "suppress_everyone":false,"channel_overrides":[{"channel_id":"100",
        "suppress_everyone":true,"suppress_roles":false}]}]);
    state.apply("READY", &data, NOW);
    for (id, everyone, roles, expected) in [
        ("601", true, json!([]), false),
        ("602", false, json!(["77"]), true),
    ] {
        let ops = state.apply(
            "MESSAGE_CREATE",
            &json!({"id":id,"channel_id":"100",
            "author":{"id":"2"},"mention_roles":roles,"mention_everyone":everyone}),
            NOW,
        );
        assert!(
            ops.iter()
                .any(|op| matches!(op, Op::Message {mentions_me,..} if *mentions_me == expected))
        );
    }
    state.apply(
        "USER_GUILD_SETTINGS_UPDATE",
        &json!({"guild_id":"10",
        "channel_overrides":{"100":{"suppress_roles":true,"suppress_everyone":false}}}),
        NOW,
    );
    for (id, everyone, roles, expected) in [
        ("603", true, json!([]), true),
        ("604", false, json!(["77"]), false),
    ] {
        let ops = state.apply(
            "MESSAGE_CREATE",
            &json!({"id":id,"channel_id":"100",
            "author":{"id":"2"},"mention_roles":roles,"mention_everyone":everyone}),
            NOW,
        );
        assert!(
            ops.iter()
                .any(|op| matches!(op, Op::Message {mentions_me,..} if *mentions_me == expected))
        );
    }
    assert_eq!(state.unread(true, NOW)[0].mentions, Some(4));
}

#[test]
fn unread_coverage_distinguishes_absence_partial_and_empty_baselines_and_guild_outages() {
    let mut state = State::default();
    for (marker, complete) in [
        (None, false),
        (
            Some(json!({"entries":[],"partial":true,"version":8})),
            false,
        ),
        (Some(json!({"entries":[],"version":9})), true),
        (
            Some(json!({"entries":[],"partial":true,"version":10})),
            true,
        ),
        (Some(json!([])), true),
    ] {
        let mut data = json!({"user":{"id":"1"},"guilds":[{"id":"10","unavailable":true}]});
        if let Some(marker) = marker {
            data["read_state"] = marker;
        }
        state.apply("READY", &data, NOW);
        assert!(state.unread(true, NOW).is_empty());
        assert_eq!(
            serde_json::to_value(state.unread_coverage(true, NOW)).unwrap(),
            json!({"read_states_complete":complete,"unavailable_guild_ids":["10"],"missing_read_marker_channel_ids":[]})
        );
    }
    state.apply(
        "GUILD_CREATE",
        &json!({"id":"10","channels":[],"roles":[]}),
        NOW,
    );
    assert!(
        state
            .unread_coverage(true, NOW)
            .unavailable_guild_ids
            .is_empty()
    );
}

#[test]
fn channel_info_and_voice_session_updates_replace_and_clear_supplied_fields() {
    let mut state = State::default();
    let mut data = ready_with_roles();
    data["guilds"][0]["channels"][0]["type"] = json!(2);
    state.apply("READY", &data, NOW);
    state.apply("CHANNEL_INFO",&json!({"guild_id":"10","channels":[{"id":"100","status":"question time","voice_start_time":400}]}),NOW);
    let read = |s: &State| s.scope("100", NOW).unwrap().metadata;
    assert_eq!(read(&state)["status"], "question time");
    assert_eq!(read(&state)["voice_start_time"], 400);
    state.apply(
        "VOICE_CHANNEL_START_TIME_UPDATE",
        &json!({"id":"100","guild_id":"10","voice_start_time":null}),
        NOW,
    );
    assert_eq!(read(&state).get("voice_start_time"), Some(&Value::Null));
    state.apply(
        "VOICE_CHANNEL_STATUS_UPDATE",
        &json!({"id":"100","guild_id":"10","status":"closing"}),
        NOW,
    );
    assert_eq!(read(&state)["status"], "closing");
}

/// B1: deleting the role that grants a channel revokes it.
#[test]
fn deleting_the_granting_role_revokes_the_channel() {
    let mut state = State::default();
    let ready = state.apply("READY", &ready_with_roles(), NOW);
    assert!(
        scope_of(&ready, 101).unwrap().access.unwrap().view,
        "role 77 grants #secret"
    );
    let ops = state.apply(
        "GUILD_ROLE_DELETE",
        &json!({"guild_id": "10", "role_id": "77"}),
        NOW,
    );
    assert!(
        ops.iter().any(
            |op| matches!(op, Op::Scope(s) if s.channel_id == 101 && !s.access.unwrap().view)
                || matches!(op, Op::ScopeGone { channel_id: 101 })
        ),
        "role deletion left #secret visible: {ops:?}"
    );
}

/// B1: a role update that removes view revokes every channel it granted.
#[test]
fn a_role_update_removing_view_revokes_its_channels() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let ops = state.apply(
        "GUILD_ROLE_UPDATE",
        &json!({"guild_id": "10", "role": {"id": "10", "name": "@everyone", "permissions": "0"}}),
        NOW,
    );
    assert!(
        ops.iter().any(
            |op| matches!(op, Op::Scope(s) if s.channel_id == 100 && !s.access.unwrap().view)
                || matches!(op, Op::ScopeGone { channel_id: 100 })
        ),
        "@everyone losing view left #general visible: {ops:?}"
    );
}

/// B1: a deleted thread's scope is removed.
#[test]
fn a_deleted_thread_is_gone() {
    let mut state = State::default();
    state.apply("READY", &ready_with_roles(), NOW);
    let thread = json!({"id": "300", "guild_id": "10", "parent_id": "100", "type": 11,
        "name": "t", "last_message_id": "0", "thread_metadata": {"archived": false}});
    state.apply("THREAD_CREATE", &thread, NOW);
    let ops = state.apply(
        "THREAD_DELETE",
        &json!({"id": "300", "guild_id": "10", "parent_id": "100", "type": 11}),
        NOW,
    );
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::ScopeGone { channel_id: 300 })
                || matches!(op, Op::Scope(s) if s.channel_id == 300 && !s.access.unwrap().view)),
        "thread deletion kept its scope: {ops:?}"
    );
}
