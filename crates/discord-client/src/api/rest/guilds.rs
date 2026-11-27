use super::Rest;
use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Query, ReadObject, bounded, decode, ids, limit, objects, validate_id};
#[cfg(feature = "native")]
use crate::Discord;
use crate::model::Guild;

#[derive(Debug, Clone, Copy)]
pub enum SnowflakeCursor {
    Before(u64),
    After(u64),
}

impl SnowflakeCursor {
    pub(super) fn apply(cursor: Option<Self>, query: Query) -> Query {
        match cursor {
            Some(Self::Before(id)) => query.set("before", id),
            Some(Self::After(id)) => query.set("after", id),
            None => query,
        }
    }
}

#[derive(Debug, Default)]
pub struct GuildPage {
    pub limit: Option<u8>,
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub with_counts: Option<bool>,
}

impl GuildPage {
    pub fn query(&self) -> Result<Query> {
        Ok(Query::new()
            .set_opt("limit", limit(self.limit, 1, 200)?)
            .set_opt("before", self.before)
            .set_opt("after", self.after)
            .set_opt("with_counts", self.with_counts))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum GuildView {
    Full { with_counts: Option<bool> },
    Basic,
    Preview,
}

#[derive(Debug, Clone, Copy)]
pub enum MemberSort {
    JoinedAtDesc = 1,
    JoinedAtAsc = 2,
    UserIdDesc = 3,
    UserIdAsc = 4,
}

#[derive(Debug, Serialize)]
pub struct MemberCursor {
    pub user_id: String,
    /// Unix milliseconds.
    pub guild_joined_at: i64,
}

/// Discord's member filters accept several nested query and range operators.
#[derive(Debug, Default)]
pub struct MemberSearch {
    pub limit: Option<u16>,
    pub sort: Option<MemberSort>,
    pub or_query: Option<Map<String, Value>>,
    pub and_query: Option<Map<String, Value>>,
    pub before: Option<MemberCursor>,
    pub after: Option<MemberCursor>,
}

impl MemberSearch {
    fn body(&self) -> Result<Value> {
        for cursor in [&self.before, &self.after].into_iter().flatten() {
            validate_id(&cursor.user_id)?;
        }
        let fields = [
            ("limit", json!(limit(self.limit, 1, 1000)?)),
            ("sort", json!(self.sort.map(|sort| sort as u8))),
            ("or_query", json!(self.or_query)),
            ("and_query", json!(self.and_query)),
            ("before", json!(self.before)),
            ("after", json!(self.after)),
        ];
        Ok(Value::Object(
            fields
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        ))
    }
}

#[derive(Deserialize)]
pub struct MemberSearchPage {
    pub guild_id: String,
    pub members: Vec<Value>,
    pub page_result_count: u64,
    pub total_result_count: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Default)]
pub struct AuditLogQuery {
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub limit: Option<u8>,
    pub user_id: Option<u64>,
    pub target_id: Option<u64>,
    pub action_type: Option<u16>,
}

#[derive(Debug, Clone, Copy)]
pub enum GuildResource {
    Onboarding,
    WelcomeScreen,
    MemberVerification,
    NewMemberWelcome,
    NewMemberActions,
    VanityInvite,
    /// The settings read. Fetching widget.json can create an invite.
    WidgetSettings,
    Integrations,
}

impl GuildResource {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Onboarding => "onboarding",
            Self::WelcomeScreen => "welcome-screen",
            Self::MemberVerification => "member-verification",
            Self::NewMemberWelcome => "new-member-welcome",
            Self::NewMemberActions => "new-member-actions",
            Self::VanityInvite => "vanity-url",
            Self::WidgetSettings => "widget",
            Self::Integrations => "integrations",
        }
    }
}

#[cfg(feature = "native")]
impl Discord {
    pub async fn guilds(&self) -> Result<Vec<Guild>> {
        Ok(self
            .rest()
            .guild_page(&GuildPage::default())
            .await?
            .into_iter()
            .map(|g| g.model)
            .collect())
    }

    /// The account's guilds, with explicit paging and optional approximate counts.
    pub async fn guild_overview_page(
        &self,
        page_size: Option<u8>,
        before: Option<u64>,
        after: Option<u64>,
        with_counts: Option<bool>,
    ) -> Result<Vec<ReadObject<Guild>>> {
        let params = GuildPage {
            limit: page_size,
            before,
            after,
            with_counts,
        };
        self.rest().guild_page(&params).await
    }
}

impl<H: crate::platform::Http> Rest<'_, H> {
    pub async fn guild_page(&self, params: &GuildPage) -> Result<Vec<ReadObject<Guild>>> {
        objects(self.get("/users/@me/guilds", &params.query()?).await?)
    }

    pub async fn guild_details(
        &self,
        guild_id: u64,
        with_counts: Option<bool>,
    ) -> Result<ReadObject<Guild>> {
        self.guild(guild_id, GuildView::Full { with_counts }).await
    }

    pub async fn basic_guild(&self, guild_id: u64) -> Result<ReadObject<Guild>> {
        self.guild(guild_id, GuildView::Basic).await
    }

    pub async fn guild_preview(&self, guild_id: u64) -> Result<ReadObject<Guild>> {
        self.guild(guild_id, GuildView::Preview).await
    }

    pub async fn guild(&self, guild_id: u64, view: GuildView) -> Result<ReadObject<Guild>> {
        let (suffix, with_counts) = match view {
            GuildView::Full { with_counts } => ("", with_counts),
            GuildView::Basic => ("/basic", None),
            GuildView::Preview => ("/preview", None),
        };
        let query = Query::new().set_opt("with_counts", with_counts);
        Ok(ReadObject::new(
            self.get(&format!("/guilds/{guild_id}{suffix}"), &query)
                .await?,
        ))
    }

    /// Requires a credential with access to Discord's bot member-list route.
    pub async fn guild_members(
        &self,
        guild_id: u64,
        after: Option<u64>,
        page_size: Option<u16>,
    ) -> Result<Vec<Value>> {
        let query = Query::new()
            .set_opt("after", after)
            .set_opt("limit", limit(page_size, 1, 1000)?);
        decode(
            self.get(&format!("/guilds/{guild_id}/members"), &query)
                .await?,
        )
    }

    /// Discord only supports this username lookup for bot credentials.
    pub async fn query_guild_members(
        &self,
        guild_id: u64,
        name: &str,
        page_size: Option<u16>,
    ) -> Result<Vec<Value>> {
        let query = Query::new()
            .set("query", name)
            .set_opt("limit", limit(page_size, 1, 1000)?);
        decode(
            self.get(&format!("/guilds/{guild_id}/members/search"), &query)
                .await?,
        )
    }

    pub async fn search_guild_members(
        &self,
        guild_id: u64,
        query: &MemberSearch,
    ) -> Result<MemberSearchPage> {
        decode(
            self.post_read(&format!("/guilds/{guild_id}/members-search"), query.body()?)
                .await?,
        )
    }

    pub async fn guild_members_supplemental(
        &self,
        guild_id: u64,
        user_ids: &[u64],
    ) -> Result<Value> {
        bounded("user_ids", user_ids.len(), 200)?;
        self.post_read(
            &format!("/guilds/{guild_id}/members/supplemental"),
            json!({"user_ids": ids(user_ids)}),
        )
        .await
    }

    pub async fn guild_member(&self, guild_id: u64, user_id: u64) -> Result<Value> {
        self.get(
            &format!("/guilds/{guild_id}/members/{user_id}"),
            &Query::new(),
        )
        .await
    }

    pub async fn current_guild_member(&self, guild_id: u64) -> Result<Value> {
        self.get(
            &format!("/users/@me/guilds/{guild_id}/member"),
            &Query::new(),
        )
        .await
    }

    pub async fn guild_roles(&self, guild_id: u64) -> Result<Vec<Value>> {
        decode(
            self.get(&format!("/guilds/{guild_id}/roles"), &Query::new())
                .await?,
        )
    }

    pub async fn guild_role(&self, guild_id: u64, role_id: u64) -> Result<Value> {
        self.get(
            &format!("/guilds/{guild_id}/roles/{role_id}"),
            &Query::new(),
        )
        .await
    }

    pub async fn guild_role_member_counts(&self, guild_id: u64) -> Result<BTreeMap<String, u64>> {
        decode(
            self.get(
                &format!("/guilds/{guild_id}/roles/member-counts"),
                &Query::new(),
            )
            .await?,
        )
    }

    pub async fn guild_role_member_ids(&self, guild_id: u64, role_id: u64) -> Result<Vec<String>> {
        ensure!(
            role_id != guild_id,
            "the default role has no member ID listing"
        );
        decode(
            self.get(
                &format!("/guilds/{guild_id}/roles/{role_id}/member-ids"),
                &Query::new(),
            )
            .await?,
        )
    }

    pub async fn guild_bans(
        &self,
        guild_id: u64,
        cursor: Option<SnowflakeCursor>,
        page_size: u16,
    ) -> Result<Vec<Value>> {
        let query = SnowflakeCursor::apply(
            cursor,
            Query::new().set_opt("limit", limit(Some(page_size), 1, 1000)?),
        );
        decode(
            self.get(&format!("/guilds/{guild_id}/bans"), &query)
                .await?,
        )
    }

    pub async fn search_guild_bans(
        &self,
        guild_id: u64,
        name: Option<&str>,
        user_ids: &[u64],
        page_size: Option<u8>,
    ) -> Result<Vec<Value>> {
        if let Some(name) = name {
            ensure!(!name.is_empty(), "query cannot be empty");
            bounded("query length", name.chars().count(), 32)?;
        }
        bounded("user_ids", user_ids.len(), 10)?;
        let query = Query::new()
            .set_opt("query", name)
            .set_each("user_ids", user_ids)
            .set_opt("limit", limit(page_size, 1, 10)?);
        decode(
            self.get(&format!("/guilds/{guild_id}/bans/search"), &query)
                .await?,
        )
    }

    pub async fn guild_ban(&self, guild_id: u64, user_id: u64) -> Result<Value> {
        self.get(&format!("/guilds/{guild_id}/bans/{user_id}"), &Query::new())
            .await
    }

    pub async fn guild_audit_log(&self, guild_id: u64, params: &AuditLogQuery) -> Result<Value> {
        let query = Query::new()
            .set_opt("limit", limit(params.limit, 1, 100)?)
            .set_opt("before", params.before)
            .set_opt("after", params.after)
            .set_opt("user_id", params.user_id)
            .set_opt("target_id", params.target_id)
            .set_opt("action_type", params.action_type);
        self.get(&format!("/guilds/{guild_id}/audit-logs"), &query)
            .await
    }

    pub async fn guild_resource(&self, guild_id: u64, kind: GuildResource) -> Result<Value> {
        self.get(
            &format!("/guilds/{guild_id}/{}", kind.suffix()),
            &Query::new(),
        )
        .await
    }

    pub async fn guild_integrations(&self, guild_id: u64) -> Result<Value> {
        self.guild_resource(guild_id, GuildResource::Integrations)
            .await
    }

    pub async fn guild_prune_count(
        &self,
        guild_id: u64,
        days: Option<u8>,
        include_roles: &[u64],
    ) -> Result<u64> {
        #[derive(Deserialize)]
        struct PruneCount {
            pruned: u64,
        }
        let days = limit(days, 1, 30)?;
        let query = Query::new()
            .set_opt("days", days)
            .set_each("include_roles", include_roles);
        let result: PruneCount = decode(
            self.get(&format!("/guilds/{guild_id}/prune"), &query)
                .await?,
        )?;
        Ok(result.pruned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guild_pages_allow_counts_and_both_bounds() {
        let query = GuildPage {
            limit: Some(200),
            before: Some(80),
            after: Some(20),
            with_counts: Some(true),
        }
        .query()
        .unwrap();
        assert_eq!(query.value("with_counts"), Some("true"));
        assert_eq!(query.value("before"), Some("80"));
        assert_eq!(query.value("after"), Some("20"));
    }

    #[test]
    fn moderator_member_search_preserves_filters_and_cursor() {
        let request = MemberSearch {
            limit: Some(200),
            sort: Some(MemberSort::JoinedAtAsc),
            and_query: json!({"role_ids": {"and_query": ["42"]}})
                .as_object()
                .cloned(),
            after: Some(MemberCursor {
                user_id: "99".into(),
                guild_joined_at: 1_893_456_000_000,
            }),
            ..MemberSearch::default()
        };
        assert_eq!(
            request.body().unwrap(),
            json!({
                "limit": 200,
                "sort": 2,
                "and_query": {"role_ids": {"and_query": ["42"]}},
                "after": {"user_id": "99", "guild_joined_at": 1_893_456_000_000_i64}
            })
        );
    }
}
