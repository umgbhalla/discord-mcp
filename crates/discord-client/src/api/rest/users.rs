use super::Rest;
use std::collections::BTreeMap;

use anyhow::Result;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Query, ReadObject, decode, limit};
#[cfg(feature = "native")]
use crate::Discord;
use crate::model::{Message, User};

#[derive(Debug, Clone, Copy)]
pub enum ProfileView {
    Popout,
    Modal,
    Sidebar,
    AccountPopout,
    ActionSheet,
    YouScreen,
}

impl ProfileView {
    const fn wire(self) -> &'static str {
        match self {
            Self::Popout => "popout",
            Self::Modal => "modal",
            Self::Sidebar => "sidebar",
            Self::AccountPopout => "account_popout",
            Self::ActionSheet => "action_sheet",
            Self::YouScreen => "you_screen",
        }
    }
}

#[derive(Debug, Default)]
pub struct ProfileQuery {
    pub with_mutual_guilds: Option<bool>,
    pub with_mutual_friends: Option<bool>,
    pub with_mutual_friends_count: Option<bool>,
    pub guild_id: Option<u64>,
    pub connections_role_id: Option<u64>,
    pub join_request_id: Option<u64>,
    pub view: Option<ProfileView>,
}

impl ProfileQuery {
    pub fn query(&self) -> Query {
        Query::new()
            .set_opt("with_mutual_guilds", self.with_mutual_guilds)
            .set_opt("with_mutual_friends", self.with_mutual_friends)
            .set_opt("with_mutual_friends_count", self.with_mutual_friends_count)
            .set_opt("guild_id", self.guild_id)
            .set_opt("connections_role_id", self.connections_role_id)
            .set_opt("join_request_id", self.join_request_id)
            .set_opt("type", self.view.map(ProfileView::wire))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum AffinityTarget {
    Users,
    UsersV2,
    Guilds,
    Channels,
}

impl AffinityTarget {
    const fn path(self) -> &'static str {
        match self {
            Self::Users => "/users/@me/affinities/users",
            Self::UsersV2 => "/users/@me/affinities/v2/users",
            Self::Guilds => "/users/@me/affinities/guilds",
            Self::Channels => "/users/@me/affinities/channels",
        }
    }
}

#[derive(Deserialize)]
pub struct UserNote {
    pub note: String,
    pub note_user_id: String,
    pub user_id: String,
}

#[derive(Deserialize)]
pub struct SavedMessageData {
    pub message_id: String,
    pub channel_id: String,
    pub saved_at: String,
    pub due_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub struct SavedMessage {
    pub message: Option<ReadObject<Message>>,
    pub save_data: SavedMessageData,
    pub extra: Map<String, Value>,
}

#[derive(Deserialize)]
struct WireSavedMessage {
    message: Option<Value>,
    save_data: SavedMessageData,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Deserialize)]
struct WireSavedMessages {
    results: Box<[WireSavedMessage]>,
}

#[derive(Debug, Default)]
pub struct NotificationQuery {
    pub after: Option<u64>,
    pub with_mentions: Option<bool>,
    pub roles_filter: Option<bool>,
    pub everyone_filter: Option<bool>,
    pub limit: Option<u8>,
}

impl NotificationQuery {
    pub fn query(&self) -> Result<Query> {
        Ok(Query::new()
            .set_opt("after", self.after)
            .set_opt("with_mentions", self.with_mentions)
            .set_opt("roles_filter", self.roles_filter)
            .set_opt("everyone_filter", self.everyone_filter)
            .set_opt("limit", limit(self.limit, 1, 100)?))
    }
}

#[derive(Deserialize)]
pub struct NotificationPage {
    pub items: Vec<Value>,
    pub cursor: Option<String>,
    pub limit: u8,
    pub has_more: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Deserialize)]
pub struct ProtobufSettings {
    pub settings: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[cfg(feature = "native")]
impl Discord {
    pub async fn whoami(&self) -> Result<User> {
        Ok(self.rest().current_user().await?.model)
    }
}

impl<H: crate::platform::Http> Rest<'_, H> {
    pub async fn current_user(&self) -> Result<ReadObject<User>> {
        Ok(ReadObject::new(
            self.get("/users/@me", &Query::new()).await?,
        ))
    }

    pub async fn user(&self, user_id: u64) -> Result<ReadObject<User>> {
        Ok(ReadObject::new(
            self.get(&format!("/users/{user_id}"), &Query::new())
                .await?,
        ))
    }

    pub async fn user_profile(&self, user_id: u64, params: &ProfileQuery) -> Result<Value> {
        self.get(&format!("/users/{user_id}/profile"), &params.query())
            .await
    }

    pub async fn mutual_friends(&self, user_id: u64) -> Result<Value> {
        self.get(&format!("/users/{user_id}/relationships"), &Query::new())
            .await
    }

    pub async fn relationships(&self) -> Result<Vec<Value>> {
        decode(self.get("/users/@me/relationships", &Query::new()).await?)
    }

    pub async fn friend_suggestions(&self) -> Result<Value> {
        self.get("/friend-suggestions", &Query::new()).await
    }

    pub async fn user_notes(&self) -> Result<BTreeMap<String, String>> {
        decode(self.get("/users/@me/notes", &Query::new()).await?)
    }

    pub async fn user_note(&self, user_id: u64) -> Result<UserNote> {
        decode(
            self.get(&format!("/users/@me/notes/{user_id}"), &Query::new())
                .await?,
        )
    }

    pub async fn user_connections(&self) -> Result<Vec<Value>> {
        decode(self.get("/users/@me/connections", &Query::new()).await?)
    }

    pub async fn linked_user_connections(&self) -> Result<Value> {
        self.get("/users/@me/linked-connections", &Query::new())
            .await
    }

    pub async fn affinities(&self, target: AffinityTarget) -> Result<Value> {
        self.get(target.path(), &Query::new()).await
    }

    pub async fn saved_messages(&self) -> Result<Vec<SavedMessage>> {
        decode_saved_messages(self.get("/users/@me/saved-messages", &Query::new()).await?)
    }

    pub async fn inbox_recommendations(&self) -> Result<Value> {
        let query = Query::new()
            .set("feature", "inbox")
            .set("for_game_profile", false);
        self.get("/content-inventory/users/@me", &query).await
    }

    pub async fn notification_center(
        &self,
        params: &NotificationQuery,
    ) -> Result<NotificationPage> {
        decode(
            self.get("/users/@me/notification-center/items", &params.query()?)
                .await?,
        )
    }

    pub async fn user_settings_proto(&self, kind: u8) -> Result<ProtobufSettings> {
        decode(
            self.get(&format!("/users/@me/settings-proto/{kind}"), &Query::new())
                .await?,
        )
    }

    pub async fn user_settings(&self) -> Result<Value> {
        self.get("/users/@me/settings", &Query::new()).await
    }
}

fn decode_saved_messages(body: Value) -> Result<Vec<SavedMessage>> {
    Ok(decode::<WireSavedMessages>(body)?
        .results
        .into_iter()
        .map(|item| SavedMessage {
            message: item.message.map(ReadObject::new),
            save_data: item.save_data,
            extra: item.extra,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_message_metadata_survives_when_message_is_unavailable() {
        let messages = decode_saved_messages(json!({"results":[{
            "message": null,
            "save_data": {
                "channel_id": "10",
                "message_id": "11",
                "saved_at": "2030-01-01T00:00:00Z",
                "due_at": "2030-01-02T00:00:00Z",
                "notes": "Review",
            }
        }]}))
        .unwrap();
        let saved = &messages[0];
        assert!(saved.message.is_none());
        assert_eq!(saved.save_data.saved_at, "2030-01-01T00:00:00Z");
        assert_eq!(
            saved.save_data.due_at.as_deref(),
            Some("2030-01-02T00:00:00Z")
        );
        assert_eq!(saved.save_data.extra["notes"], "Review");
        assert!(decode_saved_messages(json!([1])).is_err());
    }

    #[test]
    fn notification_query_keeps_cursor_and_mention_filters() {
        let query = NotificationQuery {
            after: Some(12),
            with_mentions: Some(true),
            roles_filter: Some(false),
            everyone_filter: Some(false),
            limit: Some(1),
        }
        .query()
        .unwrap();
        for (key, value) in [
            ("after", "12"),
            ("with_mentions", "true"),
            ("roles_filter", "false"),
            ("everyone_filter", "false"),
            ("limit", "1"),
        ] {
            assert_eq!(query.value(key), Some(value));
        }
    }
}
