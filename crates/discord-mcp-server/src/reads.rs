//! Read tools implemented once for every surface, over the portable REST client
//! and any host's `Http` port. The native rmcp handlers and the hosted Worker
//! both call these; each surface only maps errors and adds what it alone has
//! (the native live cache names mentions).

use anyhow::{Result, anyhow};
use discord_client::{platform::Http, rest::Rest};

use discord_client::{Message, Query, User};
use serde_json::Value;

use crate::params::{
    AuditLog, AuditLogParams, Bans, BansParams, ChannelDetails, ChannelParams, Channels,
    ChannelsParams, DmChannel, DmParams, Dms, DmsParams, FindUserParams, GetMessage, GuildDetails,
    GuildPage, GuildParams, Guilds, Member, MemberParams, MentionsParams, Messages, PinPage,
    PinsParams, PollVotersParams, ReactionUsersParams, ReadParams, Roles, RolesParams, SearchPage,
    SearchParams, ThreadDetails, Threads, ThreadsParams, UserList, Users, found_user,
};

fn query(pairs: Vec<(&'static str, String)>) -> Query {
    pairs
        .into_iter()
        .fold(Query::new(), |query, (key, value)| query.set(key, value))
}

fn models(body: &Value) -> Vec<Message> {
    body.as_array()
        .into_iter()
        .flatten()
        .map(Message::from)
        .collect()
}

fn id(raw: &str, field: &str) -> Result<u64> {
    crate::contract::discord_id(raw, field).map_err(|e| anyhow!(e))
}

fn optional_id(raw: Option<&str>, field: &str) -> Result<Option<u64>> {
    raw.map(|raw| id(raw, field)).transpose()
}

/// `discord_get_channel`.
pub async fn get_channel<H: Http>(rest: &Rest<'_, H>, p: &ChannelParams) -> Result<ChannelDetails> {
    let channel = rest.channel(id(&p.channel_id, "channel_id")?).await?;
    Ok(ChannelDetails::from(channel.raw))
}

/// `discord_get_guild`.
pub async fn get_guild<H: Http>(rest: &Rest<'_, H>, p: &GuildParams) -> Result<GuildDetails> {
    let guild = rest
        .guild_details(id(&p.guild_id, "guild_id")?, p.with_counts)
        .await?;
    Ok(GuildDetails::from(guild.raw))
}

fn user_page(
    after: Option<&str>,
    limit: Option<u8>,
) -> Result<discord_client::rest::messages::UserPage> {
    Ok(discord_client::rest::messages::UserPage {
        after: after.map(|a| id(a, "after")).transpose()?,
        limit,
    })
}

fn opt_id(value: Option<&str>, name: &str) -> Result<Option<u64>> {
    value.map(|v| id(v, name)).transpose()
}

/// `discord_get_dm`.
pub async fn get_dm<H: Http>(rest: &Rest<'_, H>, p: &DmParams) -> Result<DmChannel> {
    let dm = rest.dm_channel(id(&p.user_id, "user_id")?).await?;
    Ok(DmChannel { channel: dm.raw })
}

/// `discord_list_bans`.
pub async fn list_bans<H: Http>(rest: &Rest<'_, H>, p: &BansParams) -> Result<Bans> {
    use discord_client::rest::guilds::SnowflakeCursor;
    let cursor = match (
        opt_id(p.before.as_deref(), "before")?,
        opt_id(p.after.as_deref(), "after")?,
    ) {
        (Some(_), Some(_)) => anyhow::bail!("pass before or after, not both"),
        (Some(before), None) => Some(SnowflakeCursor::Before(before)),
        (None, Some(after)) => Some(SnowflakeCursor::After(after)),
        (None, None) => None,
    };
    let bans = rest
        .guild_bans(id(&p.guild_id, "guild_id")?, cursor, p.limit.unwrap_or(100))
        .await?;
    Ok(Bans { bans })
}

/// `discord_get_audit_log`.
pub async fn get_audit_log<H: Http>(rest: &Rest<'_, H>, p: &AuditLogParams) -> Result<AuditLog> {
    let query = discord_client::rest::guilds::AuditLogQuery {
        before: opt_id(p.before.as_deref(), "before")?,
        after: opt_id(p.after.as_deref(), "after")?,
        limit: p.limit,
        user_id: opt_id(p.user_id.as_deref(), "user_id")?,
        target_id: opt_id(p.target_id.as_deref(), "target_id")?,
        action_type: p.action_type,
    };
    let audit_log = rest
        .guild_audit_log(id(&p.guild_id, "guild_id")?, &query)
        .await?;
    Ok(AuditLog { audit_log })
}

/// `discord_list_reaction_users`.
pub async fn list_reaction_users<H: Http>(
    rest: &Rest<'_, H>,
    p: &ReactionUsersParams,
) -> Result<UserList> {
    use discord_client::rest::messages::ReactionType;
    let kind = p.burst.map(|burst| {
        if burst {
            ReactionType::Burst
        } else {
            ReactionType::Regular
        }
    });
    let users = rest
        .reaction_users(
            id(&p.channel_id, "channel_id")?,
            id(&p.message_id, "message_id")?,
            &p.emoji,
            kind,
            &user_page(p.after.as_deref(), p.limit)?,
        )
        .await?;
    Ok(UserList {
        users: users.into_iter().map(|u| u.model).collect(),
    })
}

/// `discord_list_poll_voters`.
pub async fn list_poll_voters<H: Http>(
    rest: &Rest<'_, H>,
    p: &PollVotersParams,
) -> Result<UserList> {
    let users = rest
        .poll_voters(
            id(&p.channel_id, "channel_id")?,
            id(&p.message_id, "message_id")?,
            p.answer_id,
            &user_page(p.after.as_deref(), p.limit)?,
        )
        .await?;
    Ok(UserList {
        users: users.into_iter().map(|u| u.model).collect(),
    })
}

/// `discord_list_roles`.
pub async fn list_roles<H: Http>(rest: &Rest<'_, H>, p: &RolesParams) -> Result<Roles> {
    let guild = id(&p.guild_id, "guild_id")?;
    let roles = rest.guild_roles(guild).await?;
    let member_counts = if p.with_member_counts.unwrap_or(false) {
        rest.guild_role_member_counts(guild).await?
    } else {
        std::collections::BTreeMap::new()
    };
    Ok(Roles {
        roles,
        member_counts,
    })
}

/// `discord_get_member`.
pub async fn get_member<H: Http>(rest: &Rest<'_, H>, p: &MemberParams) -> Result<Member> {
    let guild = id(&p.guild_id, "guild_id")?;
    let member = match p.user_id.as_deref() {
        Some(user) => rest.guild_member(guild, id(user, "user_id")?).await?,
        None => rest.current_guild_member(guild).await?,
    };
    Ok(Member { member })
}

/// `discord_list_guilds`.
pub async fn list_guilds<H: Http>(rest: &Rest<'_, H>, p: &GuildPage) -> Result<Guilds> {
    let page = discord_client::rest::guilds::GuildPage {
        limit: Some(p.limit()),
        before: optional_id(p.before.as_deref(), "before")?,
        after: optional_id(p.after.as_deref(), "after")?,
        with_counts: p.with_counts,
    };
    let guilds = rest.guild_page(&page).await?;
    Ok(Guilds {
        guilds: guilds
            .into_iter()
            .map(|guild| GuildDetails::from(guild.raw))
            .collect(),
    })
}

/// `discord_list_channels`.
pub async fn list_channels<H: Http>(rest: &Rest<'_, H>, p: &ChannelsParams) -> Result<Channels> {
    let guild = id(&p.guild_id, "guild_id")?;
    let channels = rest
        .guild_channels(guild, None)
        .await?
        .into_iter()
        .map(|channel| channel.raw)
        .collect();
    Ok(p.listing(channels))
}

/// `discord_list_dms`.
pub async fn list_dms<H: Http>(rest: &Rest<'_, H>, p: &DmsParams) -> Result<Dms> {
    if p.limit == Some(0) {
        return Ok(Dms { dms: Vec::new() });
    }
    let channels = rest.private_channels().await?;
    Ok(p.listing(channels.into_iter().map(|channel| channel.raw).collect()))
}

/// `discord_list_pins`. Mentions are returned as Discord wrote them; the
/// native surface names them from its live cache afterwards.
pub async fn list_pins<H: Http>(rest: &Rest<'_, H>, p: &PinsParams) -> Result<PinPage> {
    let channel = id(&p.channel_id, "channel_id")?;
    let page = discord_client::rest::messages::PinQuery {
        limit: Some(p.limit()),
        before: p.before.clone(),
    };
    let pins = rest.pin_page(channel, &page).await?;
    PinPage::from_items(
        pins.items
            .into_iter()
            .map(|pin| (pin.message.raw, pin.pinned_at))
            .collect(),
        pins.has_more,
        p.before.as_deref(),
    )
    .map_err(|e| anyhow!(e))
}

/// `discord_get_account`.
pub async fn get_account<H: Http>(rest: &Rest<'_, H>) -> Result<User> {
    Ok(rest.current_user().await?.model)
}

/// `discord_read_messages`: oldest first unless the caller asks for newest
/// first. Mentions are returned as Discord wrote them.
pub async fn read_messages<H: Http>(rest: &Rest<'_, H>, p: &ReadParams) -> Result<Messages> {
    let body = rest.list_messages(&p.channel_id, &query(p.query())).await?;
    let mut messages = models(&body);
    if !p.newest_first() {
        messages.reverse(); // Discord returns newest first
    }
    Ok(Messages { messages })
}

/// `discord_get_message`, through the channel history window around the
/// message (the direct message endpoint is application-only).
pub async fn get_message<H: Http>(rest: &Rest<'_, H>, p: &GetMessage) -> Result<Message> {
    let around = Query::new().set("around", &p.message_id).set("limit", 1);
    let body = rest.list_messages(&p.channel_id, &around).await?;
    models(&body)
        .into_iter()
        .find(|m| p.matches(&m.channel_id, &m.id))
        .ok_or_else(|| anyhow!("Discord could not find that message in the requested channel"))
}

/// `discord_recent_mentions`, newest first.
pub async fn recent_mentions<H: Http>(rest: &Rest<'_, H>, p: &MentionsParams) -> Result<Messages> {
    let messages = rest.fetch_mentions(&query(p.query())).await?;
    Ok(Messages {
        messages: messages.into_iter().map(|message| message.model).collect(),
    })
}

/// `discord_list_threads`.
pub async fn list_threads<H: Http>(rest: &Rest<'_, H>, p: &ThreadsParams) -> Result<Threads> {
    let pairs = p.query().map_err(|e| anyhow!(e))?;
    let page = rest
        .search_thread_page(&p.channel_id, &query(pairs))
        .await?;
    Ok(Threads {
        threads: page
            .threads
            .into_iter()
            .map(|thread| ThreadDetails {
                raw: thread.thread.raw,
                thread: thread.thread.model,
            })
            .collect(),
        has_more: page.has_more,
        total_results: page.total_results,
        members: page.raw["members"].as_array().cloned().unwrap_or_default(),
    })
}

/// `discord_search_messages`. `guild_of` resolves a channel's guild (the
/// native host answers from its live cache; the hosted one asks Discord).
pub async fn search_messages<H: Http>(
    rest: &Rest<'_, H>,
    p: &SearchParams,
    guild_of: impl AsyncFnOnce(&str) -> Result<Option<String>>,
) -> Result<SearchPage> {
    let mut pairs = p.query().map_err(|e| anyhow!(e))?;
    if pairs
        .iter()
        .any(|(key, value)| *key == "mentions" && value == "me")
    {
        let me = rest.current_user().await?.model.id;
        for (key, value) in &mut pairs {
            if *key == "mentions" && value == "me" {
                value.clone_from(&me);
            }
        }
    }
    let guild_id = match (p.guild_id.clone(), p.channel_id.as_deref()) {
        (None, Some(channel)) => guild_of(channel).await?,
        (guild_id, _) => guild_id,
    };
    let channel_filter = guild_id.as_ref().and(p.channel_id.as_deref());
    let query = query(pairs).set_opt("channel_id", channel_filter);
    let page = rest
        .message_search_page(guild_id.as_deref(), p.channel_id.as_deref(), &query)
        .await?;
    let mut context = std::collections::BTreeMap::new();
    let mut messages = Vec::with_capacity(page.hits.len());
    for hit in page.hits {
        if !hit.context.is_empty() {
            context.insert(
                hit.message.model.id.clone(),
                hit.context.into_iter().map(|around| around.model).collect(),
            );
        }
        messages.push(hit.message.model);
    }
    Ok(SearchPage {
        messages,
        total_results: page.total_results,
        context,
        threads: page.threads.into_iter().map(|t| t.model).collect(),
        channels: page.channels.into_iter().map(|c| c.model).collect(),
        members: page.members,
        doing_deep_historical_index: page.doing_deep_historical_index,
        documents_indexed: page.documents_indexed,
    })
}

/// `discord_find_user` for a host with no live session: friends and DM
/// recipients over REST. Guild member search needs the Gateway (native).
pub async fn find_user_without_session<H: Http>(
    rest: &Rest<'_, H>,
    p: &FindUserParams,
) -> Result<Users> {
    anyhow::ensure!(
        !p.searches_members(),
        "Use stdio for Discord guild member searches"
    );
    let relationships = rest.relationships().await?;
    let channels = rest.private_channels().await?;
    let friends = relationships
        .iter()
        .filter(|relation| relation["type"] == 1)
        .filter_map(|relation| found_user(&relation["user"], None));
    let recipients = channels
        .iter()
        .flat_map(|channel| channel.raw["recipients"].as_array().into_iter().flatten())
        .filter_map(|user| found_user(user, None));
    Ok(p.results(friends.chain(recipients).collect()))
}

/// A channel's guild from Discord, for hosts with no live cache.
pub async fn channel_guild<H: Http>(
    rest: &Rest<'_, H>,
    channel_id: &str,
) -> Result<Option<String>> {
    let channel = rest.channel(id(channel_id, "channel_id")?).await?;
    Ok(channel.raw["guild_id"].as_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use std::future::Future;

    use discord_client::platform::{Raw, Request};
    use serde_json::{Value, json};

    use super::*;

    /// Answers every GET with one canned Discord body.
    struct Fixture(Value);

    impl Http for Fixture {
        fn send(&self, _request: Request) -> impl Future<Output = Result<Raw>> {
            std::future::ready(Ok(Raw {
                status: 200,
                body: self.0.clone(),
                retry_after: None,
                message: None,
            }))
        }
    }

    fn ready<F: Future>(future: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut future = std::pin::pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("fixture Http is always ready"),
        }
    }

    /// Every required top-level field of the tool's advertised output schema
    /// is present in what the shared implementation returns.
    fn matches_contract(tool: &str, output: &impl serde::Serialize) {
        let output = serde_json::to_value(output).unwrap();
        let definition = crate::contract::tool(tool).unwrap().definition();
        let schema = &definition["outputSchema"];
        for field in schema["required"].as_array().into_iter().flatten() {
            let field = field.as_str().unwrap();
            assert!(
                output.get(field).is_some(),
                "{tool} output lacks required `{field}`: {output}"
            );
        }
        assert!(output.is_object(), "{tool} output must be an object");
    }

    fn message_hit() -> Value {
        json!({"id": "11", "channel_id": "20", "content": "hi", "type": 0, "hit": true,
            "author": {"id": "5", "username": "a"}, "timestamp": "2026-01-01T00:00:00Z"})
    }

    fn args<P: serde::de::DeserializeOwned>(value: Value) -> P {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn search_keeps_marked_hits_and_their_context() {
        let body = json!({"total_results": 3, "messages": [
            [
                {"id": "1", "channel_id": "6", "hit": false},
                {"id": "2", "channel_id": "6", "hit": true}
            ],
            [{"id": "3", "channel_id": "6", "hit": false}],
            [{"id": "4", "channel_id": "6"}]
        ]});
        let page = ready(search_messages(
            &Rest::new(&Fixture(body)),
            &args(json!({"guild_id": "10", "content": "x"})),
            async |_| Ok(None),
        ))
        .unwrap();
        let ids: Vec<_> = page.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            ["2", "4"],
            "only marked hits, and unmarked singletons, are results"
        );
        assert_eq!(
            page.context["2"][0].id, "1",
            "neighbours are kept as context"
        );
        assert_eq!(page.total_results, 3);
    }

    #[test]
    fn threads_keep_discords_object_paging_and_membership() {
        let body = json!({
            "threads": [{"id": "300", "type": 11, "name": "t", "parent_id": "6",
                "owner_id": "9", "message_count": 4, "rate_limit_per_user": 5, "flags": 2,
                "applied_tags": ["77"],
                "thread_metadata": {"archived": false, "locked": true, "auto_archive_duration": 1440}}],
            "members": [{"id": "300", "user_id": "1", "flags": 1}],
            "has_more": true, "total_results": 12, "first_messages": []
        });
        let page = ready(list_threads(
            &Rest::new(&Fixture(body)),
            &args(json!({"channel_id": "6"})),
        ))
        .unwrap();
        assert_eq!(page.has_more, Some(true));
        assert_eq!(page.total_results, Some(12));
        assert_eq!(page.members.len(), 1);
        let raw = &page.threads[0].raw;
        assert_eq!(raw["applied_tags"][0], "77");
        assert_eq!(raw["thread_metadata"]["locked"], true);
        assert_eq!(raw["owner_id"], "9");
        matches_contract("discord_list_threads", &page);
    }

    #[test]
    fn search_keeps_threads_members_and_indexing_state() {
        let body = json!({"total_results": 1, "messages": [[{"id": "2", "channel_id": "300", "hit": true}]],
            "threads": [{"id": "300", "type": 11, "name": "t", "parent_id": "6"}],
            "members": [{"id": "300", "user_id": "1"}],
            "doing_deep_historical_index": true, "documents_indexed": 42});
        let page = ready(search_messages(
            &Rest::new(&Fixture(body)),
            &args(json!({"guild_id": "10", "content": "x"})),
            async |_| Ok(None),
        ))
        .unwrap();
        assert_eq!(page.threads.len(), 1);
        assert_eq!(page.members.len(), 1);
        assert_eq!(page.doing_deep_historical_index, Some(true));
        assert_eq!(page.documents_indexed, Some(42));
        matches_contract("discord_search_messages", &page);
    }

    #[test]
    fn shared_reads_return_their_advertised_shapes() {
        let guild = json!([{"id": "10", "name": "Guild", "icon": null, "owner": false,
            "permissions": "0", "features": []}]);
        let out = ready(list_guilds(&Rest::new(&Fixture(guild)), &args(json!({})))).unwrap();
        matches_contract("discord_list_guilds", &out);

        let channels =
            json!([{"id": "20", "type": 0, "name": "general", "guild_id": "10", "position": 0}]);
        let out = ready(list_channels(
            &Rest::new(&Fixture(channels)),
            &args(json!({"guild_id": "10"})),
        ))
        .unwrap();
        matches_contract("discord_list_channels", &out);

        let dms = json!([{"id": "30", "type": 1, "last_message_id": "99",
            "recipients": [{"id": "5", "username": "a"}]}]);
        let out = ready(list_dms(&Rest::new(&Fixture(dms)), &args(json!({})))).unwrap();
        matches_contract("discord_list_dms", &out);

        let channel = json!({"id": "20", "type": 0, "name": "general", "guild_id": "10"});
        let out = ready(get_channel(
            &Rest::new(&Fixture(channel)),
            &args(json!({"channel_id": "20"})),
        ))
        .unwrap();
        matches_contract("discord_get_channel", &out);

        let guild = json!({"id": "10", "name": "G", "owner_id": "9", "icon": "i",
            "features": ["COMMUNITY"], "approximate_member_count": 5});
        let out = ready(get_guild(
            &Rest::new(&Fixture(guild)),
            &args(json!({"guild_id": "10", "with_counts": true})),
        ))
        .unwrap();
        matches_contract("discord_get_guild", &out);

        let roles = json!([{"id": "10", "name": "@everyone", "permissions": "0", "position": 0}]);
        let out = ready(list_roles(
            &Rest::new(&Fixture(roles)),
            &args(json!({"guild_id": "10"})),
        ))
        .unwrap();
        matches_contract("discord_list_roles", &out);

        let member = json!({"user": {"id": "1"}, "nick": "n", "roles": ["77"], "joined_at": "2030-01-01T00:00:00+00:00"});
        let out = ready(get_member(
            &Rest::new(&Fixture(member)),
            &args(json!({"guild_id": "10"})),
        ))
        .unwrap();
        matches_contract("discord_get_member", &out);

        let users = json!([{"id": "1", "username": "a"}]);
        let out = ready(list_reaction_users(
            &Rest::new(&Fixture(users.clone())),
            &args(json!({"channel_id": "20", "message_id": "11", "emoji": "👍"})),
        ))
        .unwrap();
        matches_contract("discord_list_reaction_users", &out);
        let out = ready(list_poll_voters(
            &Rest::new(&Fixture(json!({"users": users}))),
            &args(json!({"channel_id": "20", "message_id": "11", "answer_id": 1})),
        ))
        .unwrap();
        matches_contract("discord_list_poll_voters", &out);

        let dm = json!({"id": "200", "type": 1, "recipients": [{"id": "2", "username": "bob"}]});
        let out = ready(get_dm(
            &Rest::new(&Fixture(dm)),
            &args(json!({"user_id": "2"})),
        ))
        .unwrap();
        matches_contract("discord_get_dm", &out);
        let bans = json!([{"user": {"id": "3", "username": "c"}, "reason": "spam"}]);
        let out = ready(list_bans(
            &Rest::new(&Fixture(bans)),
            &args(json!({"guild_id": "10"})),
        ))
        .unwrap();
        matches_contract("discord_list_bans", &out);
        let log = json!({"audit_log_entries": [], "users": [], "webhooks": []});
        let out = ready(get_audit_log(
            &Rest::new(&Fixture(log)),
            &args(json!({"guild_id": "10"})),
        ))
        .unwrap();
        matches_contract("discord_get_audit_log", &out);

        let user = json!({"id": "5", "username": "a", "global_name": null, "discriminator": "0"});
        let out = ready(get_account(&Rest::new(&Fixture(user)))).unwrap();
        matches_contract("discord_get_account", &out);

        let message = json!({"id": "11", "channel_id": "20", "content": "hi", "type": 0,
            "author": {"id": "5", "username": "a"}, "timestamp": "2026-01-01T00:00:00Z"});
        let history = json!([message.clone()]);
        let out = ready(read_messages(
            &Rest::new(&Fixture(history.clone())),
            &args(json!({"channel_id": "20"})),
        ))
        .unwrap();
        matches_contract("discord_read_messages", &out);
        let out = ready(get_message(
            &Rest::new(&Fixture(history.clone())),
            &args(json!({"channel_id": "20", "message_id": "11"})),
        ))
        .unwrap();
        matches_contract("discord_get_message", &out);
        let out = ready(recent_mentions(
            &Rest::new(&Fixture(history)),
            &args(json!({})),
        ))
        .unwrap();
        matches_contract("discord_recent_mentions", &out);

        let threads = json!({"threads": [], "members": [], "has_more": false, "total_results": 0});
        let out = ready(list_threads(
            &Rest::new(&Fixture(threads)),
            &args(json!({"channel_id": "20"})),
        ))
        .unwrap();
        matches_contract("discord_list_threads", &out);

        let search = json!({"total_results": 1, "messages": [[message_hit()]]});
        let out = ready(search_messages(
            &Rest::new(&Fixture(search)),
            &args(json!({"guild_id": "10", "content": "hi"})),
            async |_| Ok(None),
        ))
        .unwrap();
        matches_contract("discord_search_messages", &out);

        let pins = json!({"items": [], "has_more": false});
        let out = ready(list_pins(
            &Rest::new(&Fixture(pins)),
            &args(json!({"channel_id": "20"})),
        ))
        .unwrap();
        matches_contract("discord_list_pins", &out);
    }
}
