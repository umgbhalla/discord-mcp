use super::Rest;
use std::collections::BTreeMap;

use super::{Query, ReadObject, bounded, decode, ids, limit, validate_id};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    Discord,
    inbox::read::search_hits,
    json::ValueExt,
    model::{Channel, Message, SearchResult},
    snowflake,
};

#[derive(Debug, Clone, Copy)]
pub enum SearchScope {
    Guild(u64),
    PrivateChannel(u64),
    AllPrivateChannels,
}

impl SearchScope {
    fn path(self) -> String {
        match self {
            Self::Guild(id) => format!("/guilds/{id}/messages/search"),
            Self::PrivateChannel(id) => format!("/channels/{id}/messages/search"),
            Self::AllPrivateChannels => "/users/@me/messages/search".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    pub(super) const fn wire(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSort {
    Timestamp,
    Relevance,
}

#[derive(Debug, Clone, Copy)]
pub enum Mention {
    User(u64),
    Me,
}

#[derive(Debug)]
pub struct SearchTerm {
    pub slop: u8,
    pub text: String,
}

#[derive(Debug)]
pub struct SearchCommand {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Default)]
pub struct SearchFilters {
    pub limit: Option<u8>,
    pub offset: Option<u16>,
    /// A snowflake, date, or RFC 3339 timestamp.
    pub before: Option<String>,
    /// A snowflake, date, or RFC 3339 timestamp.
    pub after: Option<String>,
    pub content: Option<String>,
    pub slop: Option<u8>,
    pub contents: Vec<SearchTerm>,
    /// Values are user, bot, and webhook, optionally prefixed with `-`.
    pub author_type: Vec<String>,
    pub author_ids: Vec<u64>,
    pub mentions: Vec<Mention>,
    pub mentioned_role_ids: Vec<u64>,
    pub mention_everyone: Option<bool>,
    pub replied_to_user_ids: Vec<u64>,
    pub replied_to_message_ids: Vec<u64>,
    pub pinned: Option<bool>,
    /// Supported values include poll and snapshot. Prefix a value with `-` to exclude it.
    pub has: Vec<String>,
    pub embed_type: Vec<String>,
    pub embed_provider: Vec<String>,
    pub link_hostname: Vec<String>,
    pub attachment_filename: Vec<String>,
    pub attachment_extension: Vec<String>,
    pub command: Option<SearchCommand>,
    pub sort_by: Option<SearchSort>,
    pub sort_order: Option<SortOrder>,
}

impl SearchFilters {
    fn validate(&self) -> Result<()> {
        limit(self.limit, 1, 25)?;
        if let Some(offset) = self.offset {
            bounded("offset", usize::from(offset), 9975)?;
        }
        if let Some(slop) = self.slop {
            bounded("slop", usize::from(slop), 100)?;
        }
        if let Some(content) = &self.content {
            bounded("content length", content.chars().count(), 1024)?;
        }
        bounded("contents", self.contents.len(), 100)?;
        for term in &self.contents {
            bounded("term slop", usize::from(term.slop), 100)?;
            bounded("term length", term.text.chars().count(), 1024)?;
        }
        for (key, size) in [
            ("author_id", self.author_ids.len()),
            ("mentions", self.mentions.len()),
            ("mentions_role_id", self.mentioned_role_ids.len()),
            ("replied_to_user_id", self.replied_to_user_ids.len()),
            ("replied_to_message_id", self.replied_to_message_ids.len()),
        ] {
            bounded(key, size, 100)?;
        }
        for (key, values, allowed, can_exclude) in [
            (
                "author_type",
                &self.author_type,
                &["user", "bot", "webhook"][..],
                true,
            ),
            (
                "has",
                &self.has,
                &[
                    "image", "sound", "video", "file", "sticker", "embed", "link", "poll",
                    "snapshot",
                ],
                true,
            ),
            (
                "embed_type",
                &self.embed_type,
                &["image", "video", "gif", "sound", "article"],
                false,
            ),
        ] {
            for value in values {
                let value = if can_exclude {
                    value.strip_prefix('-').unwrap_or(value)
                } else {
                    value
                };
                ensure!(allowed.contains(&value), "invalid {key}: {value}");
            }
        }
        for (key, items, max) in [
            ("embed_provider", &self.embed_provider, 256),
            ("link_hostname", &self.link_hostname, 256),
            ("attachment_filename", &self.attachment_filename, 1024),
            ("attachment_extension", &self.attachment_extension, 256),
        ] {
            bounded(key, items.len(), 100)?;
            for item in items {
                bounded(key, item.chars().count(), max)?;
            }
        }
        if let Some(command) = &self.command {
            ensure!(command.id > 0, "command_id must be a Discord ID");
            bounded("command_name", command.name.chars().count(), 32)?;
            ensure!(!command.name.is_empty(), "command_name cannot be empty");
        }
        Ok(())
    }

    fn wire(&self, own_id: Option<&str>) -> Result<Vec<(&'static str, Value)>> {
        self.validate()?;
        let before = self.before.as_deref().map(search_bound).transpose()?;
        let after = self.after.as_deref().map(search_bound).transpose()?;
        let mentions = self
            .mentions
            .iter()
            .map(|mention| match mention {
                Mention::User(id) => Ok(id.to_string()),
                Mention::Me => {
                    let id = own_id.context("mention filter needs the current user ID")?;
                    validate_id(id)?;
                    Ok(id.to_owned())
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let fields = [
            ("limit", json!(self.limit)),
            ("offset", json!(self.offset)),
            ("max_id", json!(before)),
            ("min_id", json!(after)),
            ("slop", json!(self.slop)),
            ("content", json!(self.content)),
            (
                "contents",
                json!(
                    self.contents
                        .iter()
                        .map(|t| format!("{}|{}", t.slop, t.text))
                        .collect::<Vec<_>>()
                ),
            ),
            ("author_type", json!(self.author_type)),
            ("author_id", json!(ids(&self.author_ids))),
            ("mentions", json!(mentions)),
            ("mentions_role_id", json!(ids(&self.mentioned_role_ids))),
            ("mention_everyone", json!(self.mention_everyone)),
            ("replied_to_user_id", json!(ids(&self.replied_to_user_ids))),
            (
                "replied_to_message_id",
                json!(ids(&self.replied_to_message_ids)),
            ),
            ("pinned", json!(self.pinned)),
            ("has", json!(self.has)),
            ("embed_type", json!(self.embed_type)),
            ("embed_provider", json!(self.embed_provider)),
            ("link_hostname", json!(self.link_hostname)),
            ("attachment_filename", json!(self.attachment_filename)),
            ("attachment_extension", json!(self.attachment_extension)),
            (
                "command_id",
                json!(self.command.as_ref().map(|c| c.id.to_string())),
            ),
            (
                "command_name",
                json!(self.command.as_ref().map(|c| &c.name)),
            ),
            ("sort_by", json!(self.sort_by)),
            ("sort_order", json!(self.sort_order)),
        ];
        Ok(fields
            .into_iter()
            .filter(|(_, value)| !value.is_null() && !value.as_array().is_some_and(Vec::is_empty))
            .collect())
    }

    fn mentions_me(&self) -> bool {
        self.mentions
            .iter()
            .any(|mention| matches!(mention, Mention::Me))
    }

    fn validate_cursor(&self, cursor: &TabCursor) -> Result<()> {
        ensure!(self.offset.is_none(), "use cursor or offset");
        let relevance = matches!(self.sort_by, Some(SearchSort::Relevance));
        ensure!(
            matches!(cursor, TabCursor::Score { .. }) == relevance,
            "cursor type must match sort_by"
        );
        validate_id(match cursor {
            TabCursor::Timestamp { timestamp } => timestamp,
            TabCursor::Score { score } => &score.timestamp,
        })
    }

    pub fn query(&self, own_id: Option<&str>) -> Result<Query> {
        Ok(self
            .wire(own_id)?
            .into_iter()
            .fold(Query::new(), |q, (key, value)| {
                let wire_value = |value: &Value| {
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned)
                };
                if let Some(values) = value.as_array() {
                    q.set_each(key, values.iter().map(wire_value))
                } else {
                    q.set(key, wire_value(&value))
                }
            }))
    }
}

/// Normalize a raw snowflake, UTC date, or RFC 3339 timestamp to the
/// first snowflake in its millisecond. Discord compares bounds as IDs.
pub fn search_bound(input: &str) -> Result<String> {
    if !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(input
            .parse::<u64>()
            .context("invalid snowflake")?
            .to_string());
    }
    let fail = || anyhow::anyhow!("expected a snowflake, YYYY-MM-DD, or RFC 3339 timestamp");
    let number = |part: Option<&str>| {
        part.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(fail)
    };
    let year = number(input.get(..4))?;
    let month = number(input.get(5..7))?;
    let day = number(input.get(8..10))?;
    ensure!(
        input.get(4..5) == Some("-") && input.get(7..8) == Some("-"),
        fail()
    );
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = match month {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return Err(fail()),
    };
    ensure!((1..=month_days).contains(&day), fail());
    let date = &input[..10];
    let day_ms = if date < "2015-01-01" {
        // At most one day can straddle the epoch after the zone adjustment.
        if date == "2014-12-31" {
            -86_400_000
        } else {
            -172_800_000
        }
    } else {
        let midnight = snowflake::parse(date).map_err(anyhow::Error::msg)?;
        let millis = i64::try_from(midnight.parse::<u64>()? >> 22)?;
        ensure!(
            snowflake::rfc3339(1_420_070_400_000 + millis).starts_with(date),
            "date exceeds Discord's snowflake range"
        );
        millis
    };
    if input.len() == 10 {
        return Ok((u64::try_from(day_ms.max(0))? << 22).to_string());
    }
    let hour = number(input.get(11..13))?;
    let minute = number(input.get(14..16))?;
    let second = number(input.get(17..19))?;
    ensure!(
        matches!(input.get(10..11), Some("T" | "t"))
            && input.get(13..14) == Some(":")
            && input.get(16..17) == Some(":")
            && hour <= 23
            && minute <= 59
            && second <= 59,
        fail()
    );
    let tail = input.get(19..).ok_or_else(fail)?;
    let (fraction, zone) = tail.strip_prefix('.').map_or((None, tail), |tail| {
        let end = tail.bytes().take_while(u8::is_ascii_digit).count();
        (Some(&tail[..end]), &tail[end..])
    });
    let fraction_ms = match fraction {
        Some(digits) => {
            let digits = &digits[..digits.len().min(3)];
            number(Some(digits))? * [100, 10, 1][digits.len() - 1]
        }
        None => 0,
    };
    let offset_seconds = match zone.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let hours = number(zone.get(1..3))?;
            let minutes = number(zone.get(4..6))?;
            ensure!(hours <= 23 && minutes <= 59, fail());
            (hours * 60 + minutes) * 60 * if *sign == b'+' { 1 } else { -1 }
        }
        _ => return Err(fail()),
    };
    let delta = day_ms + (hour * 3600 + minute * 60 + second - offset_seconds) * 1000 + fraction_ms;
    let millis = u64::try_from(delta.max(0))?;
    ensure!(
        millis <= u64::MAX >> 22,
        "date exceeds Discord's snowflake range"
    );
    Ok((millis << 22).to_string())
}

pub struct MessageSearchHit {
    pub message: ReadObject<Message>,
    pub context: Vec<ReadObject<Message>>,
}

pub struct MessageSearchPage {
    pub hits: Vec<MessageSearchHit>,
    pub total_results: u64,
    pub threads: Vec<ReadObject<Channel>>,
    pub channels: Vec<ReadObject<Channel>>,
    pub members: Vec<Value>,
    pub documents_indexed: Option<u64>,
    pub doing_deep_historical_index: Option<bool>,
    pub analytics_id: Option<String>,
    pub raw: Value,
}

impl MessageSearchPage {
    fn decode(raw: Value) -> Result<Self> {
        let total_results = raw["total_results"]
            .as_u64()
            .context("search response omitted total_results")?;
        ensure!(
            raw["messages"].is_array(),
            "search response omitted messages"
        );
        let hits = search_hits(&raw)
            .filter(|(hit, _)| hit["hit"] != false)
            .map(|(hit, context)| MessageSearchHit {
                message: ReadObject::new(hit.clone()),
                context: context.into_iter().cloned().map(ReadObject::new).collect(),
            })
            .collect();
        Ok(Self {
            hits,
            total_results,
            threads: raw["threads"]
                .items()
                .cloned()
                .map(ReadObject::new)
                .collect(),
            channels: raw["channels"]
                .items()
                .cloned()
                .map(ReadObject::new)
                .collect(),
            members: raw["members"].items().cloned().collect(),
            documents_indexed: raw["documents_indexed"].as_u64(),
            doing_deep_historical_index: raw["doing_deep_historical_index"].as_bool(),
            analytics_id: raw["analytics_id"].opt_string(),
            raw,
        })
    }
}

#[derive(Debug, Ord, PartialOrd, Eq, PartialEq, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabName {
    Messages,
    Links,
    Media,
    Files,
    Pins,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TabCursor {
    Timestamp { timestamp: String },
    Score { score: CursorScore },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorScore {
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

#[derive(Debug, Default)]
pub struct SearchTab {
    pub filters: SearchFilters,
    pub cursor: Option<TabCursor>,
}

#[derive(Debug, Default)]
pub struct TabSearchQuery {
    pub tabs: BTreeMap<TabName, SearchTab>,
    pub channel_ids: Vec<u64>,
    pub include_nsfw: Option<bool>,
    pub track_exact_total_hits: Option<bool>,
}

impl TabSearchQuery {
    fn mentions_me(&self) -> bool {
        self.tabs.values().any(|tab| tab.filters.mentions_me())
    }

    fn body(&self, scope: SearchScope, own_id: Option<&str>) -> Result<Value> {
        validate_scope(scope, &self.channel_ids)?;
        ensure!(!self.tabs.is_empty(), "search requires at least one tab");
        let tabs = self
            .tabs
            .iter()
            .map(|(&name, tab)| {
                let mut params: Map<String, Value> = tab
                    .filters
                    .wire(own_id)?
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect();
                if let Some(cursor) = &tab.cursor {
                    tab.filters.validate_cursor(cursor)?;
                    params.insert("cursor".to_owned(), serde_json::to_value(cursor)?);
                }
                Ok((name, params))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut body = json!({"tabs": tabs});
        if !self.channel_ids.is_empty() {
            body["channel_ids"] = json!(ids(&self.channel_ids));
        }
        if let Some(include) = self.include_nsfw {
            body["include_nsfw"] = json!(include);
        }
        if let Some(exact) = self.track_exact_total_hits {
            body["track_exact_total_hits"] = json!(exact);
        }
        Ok(body)
    }
}

pub struct TabSearchResults {
    pub tabs: BTreeMap<TabName, TabResult>,
    pub analytics_id: Option<String>,
    pub doing_deep_historical_index: Option<bool>,
    pub documents_indexed: Option<u64>,
    pub raw: Value,
}

pub struct TabResult {
    pub page: MessageSearchPage,
    pub cursor: Option<TabCursor>,
    pub time_spent_ms: Option<u64>,
}

impl TabSearchResults {
    fn decode(raw: Value) -> Result<Self> {
        let tabs = decode::<BTreeMap<TabName, Value>>(raw["tabs"].clone())?
            .into_iter()
            .map(|(name, mut tab)| {
                let cursor = tab["cursor"]
                    .as_object()
                    .filter(|obj| !obj.is_empty())
                    .map(|_| decode(tab["cursor"].clone()))
                    .transpose()?;
                let time_spent_ms = tab["time_spent_ms"].as_u64();
                Ok((
                    name,
                    TabResult {
                        page: MessageSearchPage::decode(tab.take())?,
                        cursor,
                        time_spent_ms,
                    },
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            tabs,
            analytics_id: raw["analytics_id"].opt_string(),
            doing_deep_historical_index: raw["doing_deep_historical_index"].as_bool(),
            documents_indexed: raw["documents_indexed"].as_u64(),
            raw,
        })
    }
}

impl Discord {
    /// Compatibility projection of search results for the existing MCP tool.
    pub async fn search(
        &self,
        guild_id: Option<&str>,
        channel_id: Option<&str>,
        query: &Query,
    ) -> Result<SearchResult> {
        let page = self.search_page(guild_id, channel_id, query).await?;
        Ok(SearchResult {
            total_results: page.total_results,
            messages: page.hits.into_iter().map(|hit| hit.message.model).collect(),
        })
    }

    /// Searches a guild or private channel, keeping any context and page metadata.
    /// Guild channel constraints go in the query as repeated `channel_id` values.
    pub async fn search_page(
        &self,
        guild_id: Option<&str>,
        channel_id: Option<&str>,
        query: &Query,
    ) -> Result<MessageSearchPage> {
        let path = match (guild_id, channel_id) {
            (Some(guild), _) => {
                validate_id(guild)?;
                format!("/guilds/{guild}/messages/search")
            }
            (None, Some(channel)) => {
                validate_id(channel)?;
                format!("/channels/{channel}/messages/search")
            }
            (None, None) => bail!("search needs guild_id or channel_id"),
        };
        let channels = query.0.iter().filter(|(key, _)| *key == "channel_id");
        let count = channels.clone().count();
        ensure!(
            guild_id.is_some() || count == 0,
            "channel filters require guild search"
        );
        bounded("channel_id", count, 500)?;
        for (_, channel) in channels {
            validate_id(channel)?;
        }
        for (key, max) in [("limit", 25), ("offset", 9975), ("slop", 100)] {
            if let Some(value) = query.value(key) {
                let value = value
                    .parse::<usize>()
                    .with_context(|| format!("invalid {key}"))?;
                bounded(key, value, max)?;
                ensure!(key != "limit" || value > 0, "limit must be at least 1");
            }
        }
        if let Some(content) = query.value("content") {
            bounded("content length", content.chars().count(), 1024)?;
        }
        MessageSearchPage::decode(self.get(&path, query).await?)
    }
}

impl Rest<'_> {
    pub async fn search_messages(
        &self,
        scope: SearchScope,
        channel_ids: &[u64],
        include_nsfw: Option<bool>,
        filters: &SearchFilters,
    ) -> Result<MessageSearchPage> {
        ensure!(
            !matches!(scope, SearchScope::AllPrivateChannels),
            "use tab search for all private channels"
        );
        validate_scope(scope, channel_ids)?;
        filters.validate()?;
        let own_id = self.search_own_id(filters.mentions_me()).await?;
        let query = filters
            .query(own_id.as_deref())?
            .set_each("channel_id", channel_ids.iter())
            .set_opt("include_nsfw", include_nsfw);
        MessageSearchPage::decode(self.get(&scope.path(), &query).await?)
    }

    pub async fn search_tabs(
        &self,
        scope: SearchScope,
        query: &TabSearchQuery,
    ) -> Result<TabSearchResults> {
        let own_id = self.search_own_id(query.mentions_me()).await?;
        let body = query.body(scope, own_id.as_deref())?;
        TabSearchResults::decode(
            self.post_read(&format!("{}/tabs", scope.path()), body)
                .await?,
        )
    }

    async fn search_own_id(&self, needed: bool) -> Result<Option<String>> {
        if needed {
            let id = self.current_user().await?.model.id;
            validate_id(&id).context("Discord did not return the current user ID")?;
            Ok(Some(id))
        } else {
            Ok(None)
        }
    }
}

fn validate_scope(scope: SearchScope, channel_ids: &[u64]) -> Result<()> {
    bounded("channel_ids", channel_ids.len(), 500)?;
    ensure!(
        matches!(scope, SearchScope::Guild(_)) || channel_ids.is_empty(),
        "channel filters require guild search"
    );
    ensure!(
        !matches!(
            scope,
            SearchScope::Guild(0) | SearchScope::PrivateChannel(0)
        ) && !channel_ids.contains(&0),
        "expected a Discord ID"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_respect_timezone_milliseconds_and_snowflake_limits() {
        assert_eq!(
            search_bound("2030-02-28T23:59:59.123456-03:30").unwrap(),
            search_bound("2030-03-01T03:29:59.123Z").unwrap()
        );
        assert_eq!(search_bound("2014-12-31T23:00:00-01:00").unwrap(), "0");
        assert_eq!(search_bound("2015-01-01T00:00:00.001Z").unwrap(), "4194304");
        assert!(search_bound("2030-02-29T00:00:00Z").is_err());
        assert!(search_bound("9999-01-01").is_err());
    }

    #[test]
    fn search_serializes_arrays_as_repeated_query_keys_and_resolves_me() {
        let query = SearchFilters {
            limit: Some(1),
            offset: Some(9975),
            pinned: Some(false),
            mentions: vec![Mention::Me, Mention::User(42)],
            has: vec!["poll".into(), "-snapshot".into()],
            contents: vec![SearchTerm {
                slop: 3,
                text: "hello | world".into(),
            }],
            ..Default::default()
        }
        .query(Some("55"))
        .unwrap();
        let client = wreq::Client::new();
        let request = client
            .get("https://fixture.invalid/")
            .query(&query.0)
            .build()
            .unwrap();
        let pairs = request.uri().query().unwrap().split('&');
        assert_eq!(
            pairs
                .filter_map(|pair| pair.strip_prefix("mentions="))
                .collect::<Vec<_>>(),
            ["55", "42"]
        );
        assert_eq!(query.value("pinned"), Some("false"));
        assert_eq!(query.value("contents"), Some("3|hello | world"));
        assert!(
            SearchFilters {
                offset: Some(9976),
                ..Default::default()
            }
            .query(None)
            .is_err()
        );
    }

    #[test]
    fn search_preserves_filter_values_and_scope_limits() {
        let filters = SearchFilters {
            limit: Some(1),
            slop: Some(100),
            before: Some("2030-02-28T23:00:00-01:00".to_owned()),
            after: Some("1".to_owned()),
            author_type: vec!["user".into(), "-webhook".into()],
            author_ids: vec![10, 11],
            mentioned_role_ids: vec![12],
            mention_everyone: Some(false),
            replied_to_user_ids: vec![13],
            replied_to_message_ids: vec![14],
            embed_type: vec!["gif".into()],
            embed_provider: vec!["Tenor".into()],
            link_hostname: vec!["example.com".into()],
            attachment_filename: vec!["report.TXT".into()],
            attachment_extension: vec!["TXT".into()],
            command: Some(SearchCommand {
                id: 16,
                name: "preview".into(),
            }),
            sort_by: Some(SearchSort::Timestamp),
            sort_order: Some(SortOrder::Asc),
            ..SearchFilters::default()
        };
        let query = filters.query(None).unwrap();
        assert_eq!(
            query
                .0
                .iter()
                .filter(|(key, _)| *key == "author_id")
                .count(),
            2
        );
        let before = search_bound("2030-03-01").unwrap();
        for (key, value) in [
            ("limit", "1"),
            ("slop", "100"),
            ("max_id", &before),
            ("min_id", "1"),
            ("author_type", "user"),
            ("mention_everyone", "false"),
            ("mentions_role_id", "12"),
            ("replied_to_user_id", "13"),
            ("replied_to_message_id", "14"),
            ("embed_type", "gif"),
            ("embed_provider", "Tenor"),
            ("link_hostname", "example.com"),
            ("attachment_filename", "report.TXT"),
            ("attachment_extension", "TXT"),
            ("command_id", "16"),
            ("command_name", "preview"),
            ("sort_by", "timestamp"),
            ("sort_order", "asc"),
        ] {
            assert_eq!(query.value(key), Some(value));
        }
        assert!(query.0.contains(&("author_type", "-webhook".into())));
        assert!(validate_scope(SearchScope::Guild(1), &[2; 500]).is_ok());
        assert!(validate_scope(SearchScope::Guild(1), &[2; 501]).is_err());
        assert!(validate_scope(SearchScope::PrivateChannel(1), &[2]).is_err());
    }

    #[test]
    fn search_keeps_marked_hits_and_context() {
        let raw: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/search-legacy-context.json"
        ))
        .unwrap();
        let group = raw["messages"][0].as_array().unwrap();
        let marked = group.iter().find(|m| m["hit"] == true).unwrap();
        assert_ne!(&group[0], marked);
        let page = MessageSearchPage::decode(raw.clone()).unwrap();
        assert_eq!(&page.hits[0].message.raw, marked);
        assert_eq!(page.hits[0].context.len(), group.len() - 1);
        assert_eq!(page.raw, raw);
    }

    #[test]
    fn search_keeps_guild_and_private_response_metadata() {
        let guild = MessageSearchPage::decode(
            serde_json::from_str(include_str!(
                "../../../tests/fixtures/discord/rest/search-indexed.json"
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(guild.total_results, 1);
        assert_eq!(guild.threads.len(), 1);
        assert_eq!(guild.members.len(), 1);
        assert_eq!(guild.documents_indexed, Some(42));
        assert_eq!(guild.doing_deep_historical_index, Some(true));
        assert!(guild.analytics_id.is_some());

        let private = MessageSearchPage::decode(
            serde_json::from_str(include_str!(
                "../../../tests/fixtures/discord/rest/search-indexed-private.json"
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(private.channels.len(), 1);
        assert_eq!(private.documents_indexed, None);
        assert_eq!(private.doing_deep_historical_index, Some(false));
    }

    #[test]
    fn tab_cursors_round_trip_without_an_offset() {
        let raw = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/search-tabs.json"
        ))
        .unwrap();
        let mut result = TabSearchResults::decode(raw).unwrap();
        let cursor = result
            .tabs
            .remove(&TabName::Messages)
            .unwrap()
            .cursor
            .unwrap();
        let mut query = TabSearchQuery {
            tabs: [(
                TabName::Messages,
                SearchTab {
                    filters: SearchFilters::default(),
                    cursor: Some(cursor),
                },
            )]
            .into(),
            track_exact_total_hits: Some(true),
            ..Default::default()
        };
        let body = query.body(SearchScope::AllPrivateChannels, None).unwrap();
        assert_eq!(body["tabs"]["messages"]["cursor"]["type"], "timestamp");
        assert_eq!(body["track_exact_total_hits"], true);
        query
            .tabs
            .get_mut(&TabName::Messages)
            .unwrap()
            .filters
            .offset = Some(0);
        assert!(query.body(SearchScope::AllPrivateChannels, None).is_err());
    }
}
