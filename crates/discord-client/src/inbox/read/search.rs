use crate::inbox::model::{
    Coverage, CoverageState, MAX_SEARCH_OFFSET, Page, SEARCH_PAGE, SearchHit, SearchQuery, Source,
    Upstream,
};
use crate::inbox::store::SearchScope;
use crate::json::ValueExt;
use crate::model::Message;
use crate::snowflake;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Host, as_of, expired, freshness_of, inaccessible, invalid, parse_id, save_cursor, seconds_to_ms,
};

#[derive(Serialize, Deserialize)]
struct SearchCursor {
    offset: usize, // T103-T114
    seen: Vec<String>,
}

/// Searches Discord within an explicit guild or channel scope. While Discord
/// indexes or throttles, readable cached matches come back labeled partial
/// with the retry delay.
pub async fn search<H: Host>(host: &H, query: &SearchQuery) -> Result<Page<SearchHit>> {
    let as_of = as_of(host);
    let guild = query.guild_id.as_deref().map(parse_id);
    let channel = query.channel_id.as_deref().map(parse_id);
    if matches!(guild, Some(None)) || matches!(channel, Some(None)) {
        return Ok(invalid("guild_id and channel_id must be IDs", as_of));
    }
    let (guild, channel) = (guild.flatten(), channel.flatten());
    let view = host.view();
    let store = view.store.clone();
    let start_revision = store
        .as_ref()
        .map(|s| s.revision())
        .transpose()?
        .unwrap_or(0);
    if let (Some(store), Some(channel)) = (&store, channel)
        && let Some(scope) = store.scope(channel)?
        && (!view.verified(&scope) || !scope.grants.view || !scope.grants.history)
    {
        return Ok(inaccessible(format!("channel:{channel}"), as_of));
    }
    let guild = match (guild, channel) {
        (None, Some(channel)) => host.guild_of(channel).await?,
        (guild, _) => guild,
    };
    let (path, scope_name) = match (guild, channel) {
        (Some(guild), Some(channel)) => (
            format!("/guilds/{guild}/messages/search"),
            format!("channel:{channel}"),
        ),
        (Some(guild), None) => (
            format!("/guilds/{guild}/messages/search"),
            format!("guild:{guild}"),
        ),
        (None, Some(channel)) => (
            format!("/channels/{channel}/messages/search"),
            format!("channel:{channel}"),
        ),
        (None, None) => return Ok(invalid("search needs guild_id or channel_id", as_of)),
    };
    let fingerprint = query.fingerprint(guild, channel);
    let binding = format!("search|{fingerprint}");
    let cursor = match (&query.cursor, &store) {
        (Some(cursor), Some(store)) => match store.cursor(cursor, &binding, host.now_ms())? {
            Some(state) => serde_json::from_value::<SearchCursor>(state)?,
            None => return Ok(expired(scope_name, as_of)),
        },
        (Some(_), None) => return Ok(expired(scope_name, as_of)),
        (None, _) => SearchCursor {
            offset: 0,
            seen: Vec::new(),
        },
    };

    let mut params = vec![("limit", SEARCH_PAGE.to_string())];
    if let (Some(_), Some(channel)) = (guild, channel) {
        params.push(("channel_id", channel.to_string()));
    }
    let filters = [
        ("content", &query.content),
        ("author_id", &query.author_id),
        ("has", &query.has),
        ("mentions", &query.mentions),
    ];
    params.extend(
        filters
            .into_iter()
            .filter_map(|(k, v)| Some((k, v.clone()?))),
    );
    if cursor.offset > 0 {
        params.push(("offset", cursor.offset.to_string()));
    }
    if let Some(before) = &query.before {
        params.push((
            "max_id",
            snowflake::search_bound(before).map_err(anyhow::Error::msg)?,
        ));
    }
    if let Some(after) = &query.after {
        params.push((
            "min_id",
            snowflake::search_bound(after).map_err(anyhow::Error::msg)?,
        ));
    }
    let raw = host.fetch(&path, params).await?;
    if !view.matches(&host.view()) {
        return Ok(inaccessible(scope_name, as_of));
    }

    let mut coverage = Coverage::unknown(scope_name);
    coverage.query = Some(fingerprint);
    coverage.state = CoverageState::Partial;
    if raw.status != 200 {
        let state = match raw.status {
            202 => Upstream::Indexing,
            429 => Upstream::Throttled,
            403 | 404 => return Ok(inaccessible(coverage.scope, as_of)),
            400 => Upstream::Unsupported,
            _ => Upstream::Unavailable,
        };
        let cached = match (view.live_store(), query.content.as_deref()) {
            (Some(store), Some(content)) if view.healthy => {
                let scope = channel.map_or_else(
                    || SearchScope::Guild(guild.unwrap_or(0)),
                    SearchScope::Channel,
                );
                store.search(
                    view.session,
                    scope,
                    content,
                    query.author_id.as_deref(),
                    SEARCH_PAGE,
                )?
            }
            _ => Vec::new(),
        };
        let retry = raw.retry_seconds().or((raw.status == 202).then_some(5.0));
        return Ok(Page {
            notification_items: Vec::new(),
            feature_read_states: Vec::new(),
            items: cached
                .iter()
                .map(|b| SearchHit {
                    message: Message::from(b),
                    origin: Source::Cache,
                    context: Vec::new(),
                })
                .collect(),
            next_cursor: None,
            snapshot_id: "none".into(),
            as_of,
            freshness: freshness_of(&view),
            source: Source::Cache,
            coverage,
            retry_after_ms: retry.map(seconds_to_ms),
            upstream: Some(state),
            error: None,
        });
    }

    let mut seen = cursor.seen;
    let mut groups = 0;
    let mut items = Vec::new();
    let hits: Vec<_> = search_hits(&raw.body).collect();
    let readable = if let Some(store) = view.live_store() {
        let ids: Vec<_> = hits
            .iter()
            .map(|(hit, _)| format!("{:020}", hit["channel_id"].snowflake()))
            .collect();
        Some(store.readable_channels(&ids, view.session, start_revision)?)
    } else {
        None
    };
    for (hit, context) in hits {
        groups += 1;
        let hit_channel = hit["channel_id"].snowflake();
        let withdrawn = readable
            .as_ref()
            .is_some_and(|allowed| !view.healthy || !allowed.contains(&hit_channel));
        let key = format!("{hit_channel}/{}", hit["id"].string());
        if withdrawn || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        items.push(SearchHit {
            message: Message::from(hit),
            origin: Source::DiscordSearch,
            context: context
                .into_iter()
                .filter(|m| m["channel_id"].snowflake() == hit_channel)
                .map(Message::from)
                .collect(),
        });
    }
    let offset = cursor.offset + SEARCH_PAGE;
    let next_cursor = match &store {
        Some(store) if groups == SEARCH_PAGE && offset <= MAX_SEARCH_OFFSET => {
            let state = SearchCursor { offset, seen };
            Some(save_cursor(
                host,
                store,
                &binding,
                channel,
                &serde_json::to_value(state)?,
            )?)
        }
        _ => None,
    };
    Ok(Page {
        notification_items: Vec::new(),
        feature_read_states: Vec::new(),
        items,
        next_cursor,
        snapshot_id: "none".into(),
        as_of,
        freshness: freshness_of(&view),
        source: Source::DiscordSearch,
        coverage,
        retry_after_ms: None,
        upstream: Some(Upstream::Ok),
        error: None,
    })
}

/// Each search result is a group: the matching message, marked `"hit":
/// true`, possibly with context around it. Yields the hit and the rest of
/// its group; an unmarked group counts only when it holds a single message.
pub fn search_hits(result: &Value) -> impl Iterator<Item = (&Value, Vec<&Value>)> {
    result["messages"].items().filter_map(|group| {
        let Some(messages) = group.as_array() else {
            return Some((group, Vec::new())); // M274-M275, T55-T56: search hit selection.
        };
        let at = messages
            .iter()
            .position(|m| m["hit"] == true)
            .or_else(|| (messages.len() == 1).then_some(0))?;
        let context = messages
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != at)
            .map(|(_, m)| m)
            .collect();
        Some((&messages[at], context))
    })
}
