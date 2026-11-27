use super::Rest;
use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use super::validate_id;
use super::{
    Query, ReadObject, bounded, decode, ids, limit, messages::UserPage, search::SortOrder,
};
#[cfg(feature = "native")]
use crate::Discord;
use crate::{
    json::ValueExt,
    model::{Message, Thread},
};

#[derive(Debug, Clone, Copy)]
pub enum ThreadSort {
    LastMessageTime,
    CreationTime,
    ArchiveTime,
    Relevance,
}

impl ThreadSort {
    const fn wire(self) -> &'static str {
        match self {
            Self::LastMessageTime => "last_message_time",
            Self::CreationTime => "creation_time",
            Self::ArchiveTime => "archive_time",
            Self::Relevance => "relevance",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum TagSetting {
    MatchSome,
    MatchAll,
}

impl TagSetting {
    const fn wire(self) -> &'static str {
        match self {
            Self::MatchSome => "match_some",
            Self::MatchAll => "match_all",
        }
    }
}

#[derive(Debug, Default)]
pub struct ThreadSearchQuery {
    pub name: Option<String>,
    pub archived: Option<bool>,
    pub tags: Vec<u64>,
    pub tag_setting: Option<TagSetting>,
    pub slop: Option<u8>,
    pub sort_by: Option<ThreadSort>,
    pub sort_order: Option<SortOrder>,
    pub limit: Option<u8>,
    pub offset: Option<u16>,
    /// Use creation-time sorting to page by thread ID.
    pub before: Option<u64>,
    /// Use creation-time sorting to page by thread ID.
    pub after: Option<u64>,
}

impl ThreadSearchQuery {
    pub fn query(&self) -> Result<Query> {
        let query = Query::new()
            .set_opt("limit", limit(self.limit, 1, 25)?)
            .set_opt("name", self.name.as_deref())
            .set_opt("archived", self.archived)
            .set_each("tag", &self.tags)
            .set_opt("tag_setting", self.tag_setting.map(TagSetting::wire))
            .set_opt("slop", self.slop)
            .set_opt("sort_by", self.sort_by.map(ThreadSort::wire))
            .set_opt("sort_order", self.sort_order.map(SortOrder::wire))
            .set_opt("offset", self.offset)
            .set_opt("max_id", self.before)
            .set_opt("min_id", self.after);
        validate_search(&query)?;
        Ok(query)
    }
}

fn validate_search(query: &Query) -> Result<()> {
    if let Some(name) = query.value("name") {
        bounded("thread name length", name.chars().count(), 100)?;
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
    let tags = query.values("tag");
    bounded("tag", tags.clone().count(), 20)?;
    for tag in tags {
        validate_id(tag)?;
    }
    for bound in ["min_id", "max_id"] {
        if let Some(id) = query.value(bound) {
            validate_id(id)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub enum ArchivedThreads {
    Public { before: Option<String> },
    Private { before: Option<String> },
    JoinedPrivate { before: Option<u64> },
}

impl ArchivedThreads {
    fn request(&self, channel_id: u64, page_size: Option<u8>) -> Result<(String, Query)> {
        ensure!(channel_id > 0, "expected a Discord channel ID");
        let query = Query::new().set_opt("limit", limit(page_size, 2, 100)?);
        let (suffix, query) = match self {
            Self::Public { before } => (
                "threads/archived/public",
                query.set_opt("before", before.as_deref()),
            ),
            Self::Private { before } => (
                "threads/archived/private",
                query.set_opt("before", before.as_deref()),
            ),
            Self::JoinedPrivate { before } => (
                "users/@me/threads/archived/private",
                query.set_opt("before", *before),
            ),
        };
        Ok((format!("/channels/{channel_id}/{suffix}"), query))
    }

    fn next(&self, page: &ThreadPage) -> Result<Option<Self>> {
        if !page
            .has_more
            .context("Discord omitted archive pagination")?
        {
            return Ok(None);
        }
        let last = &page
            .threads
            .last()
            .context("Discord returned an empty archived thread page with has_more")?
            .thread
            .raw;
        let stamp = || {
            last["thread_metadata"]["archive_timestamp"]
                .as_str()
                .context("Discord omitted the archive timestamp")
                .map(str::to_owned)
        };
        Ok(Some(match self {
            Self::Public { .. } => Self::Public {
                before: Some(stamp()?),
            },
            Self::Private { .. } => Self::Private {
                before: Some(stamp()?),
            },
            Self::JoinedPrivate { before } => {
                let id = last["id"].snowflake();
                ensure!(id != 0, "Discord omitted the thread ID");
                ensure!(
                    before.is_none_or(|before| id < before),
                    "Discord did not advance the archive cursor"
                );
                Self::JoinedPrivate { before: Some(id) }
            }
        }))
    }
}

pub struct ArchivedThreadPage {
    pub page: ThreadPage,
    pub next: Option<ArchivedThreads>,
}

pub struct ReadThread {
    pub thread: ReadObject<Thread>,
    pub first_message: Option<ReadObject<Message>>,
}

#[derive(Deserialize)]
pub struct ThreadMember {
    pub id: Option<String>,
    pub user_id: Option<String>,
    pub join_timestamp: Option<String>,
    pub flags: Option<u64>,
    pub member: Option<Value>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

pub struct ThreadPage {
    pub threads: Vec<ReadThread>,
    pub members: Vec<ThreadMember>,
    pub has_more: Option<bool>,
    pub total_results: Option<u64>,
    pub raw: Value,
}

impl ThreadPage {
    fn decode(raw: Value) -> Result<Self> {
        let first_messages = &raw["first_messages"];
        let threads = raw["threads"]
            .as_array()
            .context("Discord omitted threads")?
            .iter()
            .map(|thread| {
                let id = thread["id"].as_str();
                let first_message = first_messages
                    .items()
                    .find(|m| id.is_some() && m["channel_id"].as_str() == id)
                    .cloned()
                    .map(ReadObject::new);
                ReadThread {
                    thread: ReadObject {
                        model: Thread::new(thread, first_messages),
                        raw: thread.clone(),
                    },
                    first_message,
                }
            })
            .collect();
        let members = raw
            .get("members")
            .cloned()
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            threads,
            members,
            has_more: raw["has_more"].as_bool(),
            total_results: raw["total_results"].as_u64(),
            raw,
        })
    }
}

pub struct ForumPost {
    pub owner: Option<Value>,
    pub first_message: Option<ReadObject<Message>>,
    pub raw: Value,
}

#[cfg(feature = "native")]
impl Discord {
    /// Compatibility projection for the existing MCP tool.
    pub async fn threads(&self, channel_id: &str, query: &Query) -> Result<Vec<Thread>> {
        let page = self.thread_page(channel_id, query).await?;
        Ok(page
            .threads
            .into_iter()
            .map(|thread| thread.thread.model)
            .collect())
    }

    /// Search a channel's threads and keep the upstream page metadata and post bodies.
    pub async fn thread_page(&self, channel_id: &str, query: &Query) -> Result<ThreadPage> {
        self.rest().search_thread_page(channel_id, query).await
    }
}

impl<H: crate::platform::Http> Rest<'_, H> {
    pub async fn search_threads(
        &self,
        channel_id: u64,
        query: &ThreadSearchQuery,
    ) -> Result<ThreadPage> {
        self.search_thread_page(&channel_id.to_string(), &query.query()?)
            .await
    }

    /// Search a channel's threads, keeping the page metadata.
    pub async fn search_thread_page(&self, channel_id: &str, query: &Query) -> Result<ThreadPage> {
        validate_id(channel_id)?;
        validate_search(query)?;
        self.fetch_threads(&format!("/channels/{channel_id}/threads/search"), query)
            .await
    }

    pub async fn public_archived_threads(
        &self,
        channel_id: u64,
        before: Option<&str>,
        limit: Option<u8>,
    ) -> Result<ArchivedThreadPage> {
        let kind = ArchivedThreads::Public {
            before: before.map(str::to_owned),
        };
        self.archived_threads(channel_id, &kind, limit).await
    }

    pub async fn private_archived_threads(
        &self,
        channel_id: u64,
        before: Option<&str>,
        limit: Option<u8>,
    ) -> Result<ArchivedThreadPage> {
        let kind = ArchivedThreads::Private {
            before: before.map(str::to_owned),
        };
        self.archived_threads(channel_id, &kind, limit).await
    }

    pub async fn joined_private_archived_threads(
        &self,
        channel_id: u64,
        before: Option<u64>,
        limit: Option<u8>,
    ) -> Result<ArchivedThreadPage> {
        self.archived_threads(
            channel_id,
            &ArchivedThreads::JoinedPrivate { before },
            limit,
        )
        .await
    }

    pub async fn archived_threads(
        &self,
        channel_id: u64,
        kind: &ArchivedThreads,
        limit: Option<u8>,
    ) -> Result<ArchivedThreadPage> {
        let (path, query) = kind.request(channel_id, limit)?;
        let page = self.fetch_threads(&path, &query).await?;
        let next = kind.next(&page)?;
        if let Some(next) = &next {
            let (_, next_query) = next.request(channel_id, limit)?;
            ensure!(
                next_query.value("before") != query.value("before"),
                "Discord repeated the archive cursor"
            );
        }
        Ok(ArchivedThreadPage { page, next })
    }

    /// Active-thread REST endpoints require a supported credential.
    pub async fn active_guild_threads(&self, guild_id: u64) -> Result<ThreadPage> {
        self.fetch_threads(&format!("/guilds/{guild_id}/threads/active"), &Query::new())
            .await
    }

    /// The legacy application-only route still available in API v9.
    pub async fn active_channel_threads(&self, channel_id: u64) -> Result<ThreadPage> {
        self.fetch_threads(
            &format!("/channels/{channel_id}/threads/active"),
            &Query::new(),
        )
        .await
    }

    /// Requires an application credential with access to this thread.
    pub async fn thread_member(
        &self,
        channel_id: u64,
        user_id: u64,
        with_member: Option<bool>,
    ) -> Result<ThreadMember> {
        let query = Query::new().set_opt("with_member", with_member);
        decode(
            self.get(
                &format!("/channels/{channel_id}/thread-members/{user_id}"),
                &query,
            )
            .await?,
        )
    }

    /// Requires an application credential with the guild members intent.
    pub async fn thread_members(
        &self,
        channel_id: u64,
        with_member: Option<bool>,
        page: &UserPage,
    ) -> Result<Vec<ThreadMember>> {
        let query = thread_members_query(with_member, page)?;
        decode(
            self.get(&format!("/channels/{channel_id}/thread-members"), &query)
                .await?,
        )
    }

    pub async fn forum_post_data(
        &self,
        channel_id: u64,
        thread_ids: &[u64],
    ) -> Result<BTreeMap<String, ForumPost>> {
        let path = format!("/channels/{channel_id}/post-data");
        let body = self
            .post_read(&path, json!({"thread_ids": ids(thread_ids)}))
            .await?;
        decode_forum_posts(&body)
    }

    pub async fn media_post_preview(&self, thread_id: u64) -> Result<Value> {
        self.get(
            &format!("/channels/{thread_id}/media-post-preview"),
            &Query::new(),
        )
        .await
    }

    async fn fetch_threads(&self, path: &str, query: &Query) -> Result<ThreadPage> {
        ThreadPage::decode(self.get(path, query).await?)
    }
}

fn thread_members_query(with_member: Option<bool>, page: &UserPage) -> Result<Query> {
    let paginated = page.after.is_some() || page.limit.is_some();
    ensure!(
        !paginated || with_member != Some(false),
        "pagination requires with_member on Discord API v9"
    );
    Ok(page
        .query()?
        .set_opt("with_member", with_member.or(paginated.then_some(true))))
}

fn decode_forum_posts(body: &Value) -> Result<BTreeMap<String, ForumPost>> {
    let posts = body["threads"]
        .as_object()
        .context("Discord omitted forum posts")?;
    Ok(posts
        .iter()
        .map(|(id, raw)| {
            let post = ForumPost {
                owner: raw.get("owner").filter(|v| !v.is_null()).cloned(),
                first_message: raw
                    .get("first_message")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .map(ReadObject::new),
                raw: raw.clone(),
            };
            (id.clone(), post)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forum_threads_preserve_post_bodies_tags_and_members() {
        let raw = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/thread-search.json"
        ))
        .unwrap();
        let page = ThreadPage::decode(raw).unwrap();
        let thread = &page.threads[0];
        assert_eq!(thread.thread.raw["applied_tags"][0], "1985523115622400016");
        assert_eq!(
            thread.first_message.as_ref().unwrap().raw["content"],
            "Fixture forum starter"
        );
        assert!(page.members[0].extra["mute_config"].is_null());
    }

    #[test]
    fn thread_filters_support_creation_time_seek_and_tag_matches() {
        let query = ThreadSearchQuery {
            name: Some("forum".into()),
            archived: Some(false),
            tags: vec![5, 6],
            tag_setting: Some(TagSetting::MatchAll),
            slop: Some(100),
            sort_by: Some(ThreadSort::CreationTime),
            sort_order: Some(SortOrder::Asc),
            limit: Some(1),
            before: Some(100),
            after: Some(50),
            ..ThreadSearchQuery::default()
        }
        .query()
        .unwrap();
        for (key, value) in [
            ("name", "forum"),
            ("archived", "false"),
            ("tag_setting", "match_all"),
            ("slop", "100"),
            ("sort_by", "creation_time"),
            ("sort_order", "asc"),
            ("limit", "1"),
            ("max_id", "100"),
            ("min_id", "50"),
        ] {
            assert_eq!(query.value(key), Some(value));
        }
        assert_eq!(query.values("tag").count(), 2);
        assert!(validate_search(&Query::new().set("offset", 9975)).is_ok());
        assert!(validate_search(&Query::new().set("offset", 9976)).is_err());
    }

    #[test]
    fn thread_members_enable_pagination_before_v11() {
        let page = UserPage {
            after: Some(42),
            limit: Some(10),
        };
        let query = thread_members_query(None, &page).unwrap();
        assert_eq!(query.value("after"), Some("42"));
        assert_eq!(query.value("limit"), Some("10"));
        assert_eq!(query.value("with_member"), Some("true"));
        assert!(thread_members_query(Some(false), &page).is_err());
    }

    #[test]
    fn post_data_keeps_first_message_and_nullable_owner() {
        let body = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/channel-post-data.json"
        ))
        .unwrap();
        let posts = decode_forum_posts(&body).unwrap();
        assert!(posts.values().any(|post| post.first_message.is_some()));
        assert!(posts.values().any(|post| post.raw["owner"].is_null()));
    }

    #[test]
    fn archived_thread_cursor_uses_time_or_id_by_route() {
        let raw = serde_json::from_str(include_str!(
            "../../../tests/fixtures/discord/rest/d3b-archived-thread-page.json"
        ))
        .unwrap();
        let page = ThreadPage::decode(raw).unwrap();
        let public = ArchivedThreads::Public { before: None }
            .next(&page)
            .unwrap()
            .unwrap();
        let (path, query) = public.request(10, Some(2)).unwrap();
        assert_eq!(path, "/channels/10/threads/archived/public");
        assert_eq!(
            query.value("before"),
            Some("2030-01-01T12:00:00.000000+00:00")
        );

        let private = ArchivedThreads::Private { before: None }
            .next(&page)
            .unwrap()
            .unwrap();
        let (path, private_query) = private.request(10, Some(50)).unwrap();
        assert_eq!(path, "/channels/10/threads/archived/private");
        assert_eq!(private_query.value("before"), query.value("before"));

        let joined = ArchivedThreads::JoinedPrivate { before: None }
            .next(&page)
            .unwrap()
            .unwrap();
        let (path, query) = joined.request(10, Some(100)).unwrap();
        assert_eq!(path, "/channels/10/users/@me/threads/archived/private");
        assert_eq!(query.value("before"), Some("1985523115622400006"));
        assert!(joined.next(&page).is_err());
    }
}
