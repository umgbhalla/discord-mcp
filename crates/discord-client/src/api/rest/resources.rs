use super::Rest;
use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Query, bounded, decode, limit};

#[derive(Debug, Default)]
pub struct InviteQuery {
    pub with_counts: Option<bool>,
    pub with_permissions: Option<bool>,
    pub guild_scheduled_event_id: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub enum InviteScope {
    Guild(u64),
    Channel(u64),
    CurrentUser,
}

#[derive(Debug, Clone, Copy)]
pub enum WebhookScope {
    Guild(u64),
    Channel(u64),
    Single(u64),
}

/// Catalog routes for guild expressions and Discord's built-in expressions.
#[derive(Debug, Clone, Copy)]
pub enum ExpressionRead {
    GuildEmojis(u64),
    GuildEmoji { guild_id: u64, emoji_id: u64 },
    TopGuildEmojis(u64),
    EmojiGuild(u64),
    EmojiSource(u64),
    StickerPacks,
    StickerPack(u64),
    Sticker(u64),
    StickerGuild(u64),
    GuildStickers(u64),
    GuildSticker { guild_id: u64, sticker_id: u64 },
    DefaultSoundboard,
    GuildSounds(u64),
    GuildSound { guild_id: u64, sound_id: u64 },
    SoundGuild { sound_id: u64, guild_id: u64 },
}

impl ExpressionRead {
    fn path(self) -> String {
        match self {
            Self::GuildEmojis(id) => format!("/guilds/{id}/emojis"),
            Self::GuildEmoji { guild_id, emoji_id } => {
                format!("/guilds/{guild_id}/emojis/{emoji_id}")
            }
            Self::TopGuildEmojis(id) => format!("/guilds/{id}/top-emojis"),
            Self::EmojiGuild(id) => format!("/emojis/{id}/guild"),
            Self::EmojiSource(id) => format!("/emojis/{id}/source"),
            Self::StickerPacks => "/sticker-packs".to_owned(),
            Self::StickerPack(id) => format!("/sticker-packs/{id}"),
            Self::Sticker(id) => format!("/stickers/{id}"),
            Self::StickerGuild(id) => format!("/stickers/{id}/guild"),
            Self::GuildStickers(id) => format!("/guilds/{id}/stickers"),
            Self::GuildSticker {
                guild_id,
                sticker_id,
            } => format!("/guilds/{guild_id}/stickers/{sticker_id}"),
            Self::DefaultSoundboard => "/soundboard-default-sounds".to_owned(),
            Self::GuildSounds(id) => format!("/guilds/{id}/soundboard-sounds"),
            Self::GuildSound { guild_id, sound_id } => {
                format!("/guilds/{guild_id}/soundboard-sounds/{sound_id}")
            }
            Self::SoundGuild { sound_id, guild_id } => {
                format!("/soundboard-sounds/{sound_id}/guild/{guild_id}")
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct EventUserQuery {
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub with_member: Option<bool>,
    pub limit: Option<u8>,
}

impl EventUserQuery {
    pub fn query(&self) -> Result<Query> {
        Ok(Query::new()
            .set_opt("before", self.before)
            .set_opt("after", self.after)
            .set_opt("with_member", self.with_member)
            .set_opt("limit", limit(self.limit, 1, 100)?))
    }
}

#[derive(Deserialize)]
pub struct EventUserCounts {
    pub guild_scheduled_event_count: u64,
    pub guild_scheduled_event_exception_counts: BTreeMap<String, u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Copy)]
pub enum StreamKey {
    Guild {
        guild_id: u64,
        channel_id: u64,
        user_id: u64,
    },
    Call {
        channel_id: u64,
        user_id: u64,
    },
}

impl StreamKey {
    fn wire(self) -> String {
        match self {
            Self::Guild {
                guild_id,
                channel_id,
                user_id,
            } => format!("guild:{guild_id}:{channel_id}:{user_id}"),
            Self::Call {
                channel_id,
                user_id,
            } => format!("call:{channel_id}:{user_id}"),
        }
    }
}

#[derive(Deserialize)]
pub struct StreamPreview {
    pub url: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Deserialize)]
pub struct VoiceRegion {
    pub id: String,
    pub name: String,
    pub optimal: bool,
    pub deprecated: bool,
    pub custom: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl<H: crate::platform::Http> Rest<'_, H> {
    pub async fn invite(&self, code: &str, params: &InviteQuery) -> Result<Value> {
        validate_invite_code(code)?;
        let query = Query::new()
            .set_opt("with_counts", params.with_counts)
            .set_opt("with_permissions", params.with_permissions)
            .set_opt("guild_scheduled_event_id", params.guild_scheduled_event_id);
        self.get(&format!("/invites/{code}"), &query).await
    }

    pub async fn invites(&self, scope: InviteScope) -> Result<Vec<Value>> {
        let path = match scope {
            InviteScope::Guild(id) => format!("/guilds/{id}/invites"),
            InviteScope::Channel(id) => format!("/channels/{id}/invites"),
            InviteScope::CurrentUser => "/users/@me/invites".to_owned(),
        };
        decode(self.get(&path, &Query::new()).await?)
    }

    pub async fn invite_friend_members(&self, code: &str) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct FriendMembers {
            friend_member_ids: Box<[String]>,
        }
        validate_invite_code(code)?;
        let result: FriendMembers = decode(
            self.get(&format!("/invites/{code}/friend-members"), &Query::new())
                .await?,
        )?;
        Ok(result.friend_member_ids.into_vec())
    }

    /// Returns webhook metadata with execution credentials removed.
    pub async fn webhooks(&self, scope: WebhookScope) -> Result<Value> {
        let path = match scope {
            WebhookScope::Guild(id) => format!("/guilds/{id}/webhooks"),
            WebhookScope::Channel(id) => format!("/channels/{id}/webhooks"),
            WebhookScope::Single(id) => format!("/webhooks/{id}"),
        };
        let mut body = self.get(&path, &Query::new()).await?;
        redact_webhook_credentials(&mut body)?;
        Ok(body)
    }

    pub async fn expressions(&self, resource: ExpressionRead) -> Result<Value> {
        self.get(&resource.path(), &Query::new()).await
    }

    pub async fn guild_scheduled_events(
        &self,
        guild_id: u64,
        with_user_count: Option<bool>,
    ) -> Result<Vec<Value>> {
        let query = Query::new().set_opt("with_user_count", with_user_count);
        decode(
            self.get(&format!("/guilds/{guild_id}/scheduled-events"), &query)
                .await?,
        )
    }

    pub async fn guild_scheduled_event(
        &self,
        guild_id: u64,
        event_id: u64,
        with_user_count: Option<bool>,
    ) -> Result<Value> {
        let query = Query::new().set_opt("with_user_count", with_user_count);
        self.get(
            &format!("/guilds/{guild_id}/scheduled-events/{event_id}"),
            &query,
        )
        .await
    }

    pub async fn scheduled_event_users(
        &self,
        guild_id: u64,
        event_id: u64,
        exception_id: Option<u64>,
        params: &EventUserQuery,
    ) -> Result<Vec<Value>> {
        let root = format!("/guilds/{guild_id}/scheduled-events/{event_id}");
        let (path, query) = match exception_id {
            Some(id) => (format!("{root}/{id}/users"), params.query()?),
            None => (
                format!("{root}/users"),
                params.query()?.set("upgrade_response_type", true),
            ),
        };
        decode(self.get(&path, &query).await?)
    }

    pub async fn scheduled_event_user_counts(
        &self,
        guild_id: u64,
        event_id: u64,
        exception_ids: &[u64],
    ) -> Result<EventUserCounts> {
        bounded("exception_ids", exception_ids.len(), 10)?;
        let query = Query::new().set_each("guild_scheduled_event_exception_ids", exception_ids);
        decode(
            self.get(
                &format!("/guilds/{guild_id}/scheduled-events/{event_id}/users/counts"),
                &query,
            )
            .await?,
        )
    }

    pub async fn current_user_scheduled_events(&self, guild_id: u64) -> Result<Vec<Value>> {
        let query = Query::new().set("guild_ids", guild_id);
        decode(self.get("/users/@me/scheduled-events", &query).await?)
    }

    pub async fn channel_integrations(&self, channel_id: u64) -> Result<Value> {
        self.get(
            &format!("/channels/{channel_id}/integrations"),
            &Query::new(),
        )
        .await
    }

    pub async fn integration_application_ids(&self) -> Result<Value> {
        self.get(
            "/users/@me/guilds/integration-application-ids",
            &Query::new(),
        )
        .await
    }

    /// Discord requires a supported bot credential for voice state REST reads.
    pub async fn voice_state(&self, guild_id: u64, user_id: Option<u64>) -> Result<Value> {
        let user = user_id.map_or_else(|| "@me".to_owned(), |id| id.to_string());
        self.get(
            &format!("/guilds/{guild_id}/voice-states/{user}"),
            &Query::new(),
        )
        .await
    }

    pub async fn voice_regions(&self, guild_id: Option<u64>) -> Result<Vec<VoiceRegion>> {
        let path = guild_id.map_or_else(
            || "/voice/regions".to_owned(),
            |id| format!("/guilds/{id}/regions"),
        );
        decode(self.get(&path, &Query::new()).await?)
    }

    pub async fn stream_preview(
        &self,
        stream: StreamKey,
        version: Option<u64>,
    ) -> Result<StreamPreview> {
        let query = Query::new().set_opt("version", version);
        decode(
            self.get(&format!("/streams/{}/preview", stream.wire()), &query)
                .await?,
        )
    }

    pub async fn stage_instance(&self, channel_id: u64) -> Result<Value> {
        self.get(&format!("/stage-instances/{channel_id}"), &Query::new())
            .await
    }
}

fn redact_webhook_credentials(body: &mut Value) -> Result<()> {
    fn redact(object: &mut Map<String, Value>) {
        object.remove("token");
        object.remove("url");
    }
    match body {
        Value::Object(webhook) => redact(webhook),
        Value::Array(webhooks) => {
            for webhook in webhooks {
                redact(
                    webhook
                        .as_object_mut()
                        .context("expected a webhook object")?,
                );
            }
        }
        _ => bail!("unexpected Discord webhook response"),
    }
    Ok(())
}

fn validate_invite_code(code: &str) -> Result<()> {
    ensure!(
        !code.is_empty()
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invite code must contain only letters, digits, '-' or '_'"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn webhook_reads_keep_metadata_without_execution_credentials() {
        let expected = json!({"id": "10", "name": "build", "application_id": null});
        let mut webhook = json!({
            "id": "10",
            "name": "build",
            "application_id": null,
            "token": "example",
            "url": "https://fixture.invalid/webhooks/10/example"
        });
        let mut list = json!([webhook]);
        redact_webhook_credentials(&mut webhook).unwrap();
        redact_webhook_credentials(&mut list).unwrap();
        assert_eq!(webhook, expected);
        assert_eq!(list, json!([expected]));
    }
}
