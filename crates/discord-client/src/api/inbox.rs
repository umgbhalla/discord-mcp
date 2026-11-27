//! The inbox on the native client: [`Discord`] as the read [`Host`], and
//! the journaled reply, which only the native surface offers.

use std::{path::PathBuf, sync::Arc};

use anyhow::Result;
use serde_json::json;
use sha2::{Digest, Sha256};
use wreq::Method;

use super::rest::Query;
use crate::{
    Discord,
    inbox::{
        model::{
            DomainError, ErrorCode, HistoryItem, HistoryQuery, InboxItem, InboxQuery, Page,
            ReplyOutcome, ReplyRequest, ReplyState, SearchHit, SearchQuery,
        },
        read::{self, Raw, parse_id},
        store::Reserved,
    },
    json::ValueExt,
    snowflake,
};

const MAX_CONTENT_CHARS: usize = 2000;
const MAX_REQUEST_ID_CHARS: usize = 64;

/// The native client is its own platform: its REST transport, Gateway
/// connector, system clock, in-process wake slot and saved credential.
impl crate::platform::Platform for Discord {
    type Http = Discord;
    type Gateway = crate::platform::native::NativeGateway;
    type Clock = crate::platform::native::SystemClock;
    type Scheduler = crate::platform::native::WakeSlot;
    type Credentials = Discord;

    fn http(&self) -> &Discord {
        self
    }
    fn gateway(&self) -> &crate::platform::native::NativeGateway {
        &self.connector
    }
    fn clock(&self) -> &crate::platform::native::SystemClock {
        &crate::platform::native::SystemClock
    }
    fn scheduler(&self) -> &crate::platform::native::WakeSlot {
        &self.wake
    }
    fn credentials(&self) -> &Discord {
        self
    }
}

impl crate::engine::Runtime for Discord {
    type Platform = Discord;
    type Backend = crate::inbox::native_db::NativeDb;

    fn platform(&self) -> &Discord {
        self
    }
    fn view(&self) -> crate::inbox::tracker::View<Self::Backend> {
        self.inbox.view()
    }
    fn set_preloaded(&self, session: i64) {
        self.inbox.set_preloaded(session);
    }
    fn cached_guild(&self, channel_id: u64) -> Option<Option<u64>> {
        self.gateway
            .guild_of(&channel_id.to_string())
            .map(|guild| guild.parse().ok())
    }
}

impl crate::platform::CredentialSource for Discord {
    fn current(&self) -> Result<Option<crate::platform::Credential>> {
        Ok(self
            .credentials
            .current()
            .map(|token| crate::platform::Credential {
                digest: crate::platform::token_digest(&token),
                token,
            }))
    }
}

impl Discord {
    /// Turns on the inbox, storing account databases under `dir`, and
    /// starts its background preloading.
    pub fn enable_inbox(self: &Arc<Self>, dir: PathBuf) {
        self.inbox.enable(dir);
        tokio::spawn(self.clone().preload_loop());
    }

    pub fn inbox_enabled(&self) -> bool {
        self.inbox.enabled()
    }

    /// See [`read::inbox`].
    pub fn inbox(&self, query: &InboxQuery) -> Result<Page<InboxItem>> {
        self.connect_gateway()?;
        read::inbox(self, query)
    }

    /// See [`read::history`].
    pub async fn inbox_history(&self, query: &HistoryQuery) -> Result<Page<HistoryItem>> {
        self.connect_gateway()?;
        read::history(self, query).await
    }

    /// See [`read::search`].
    pub async fn inbox_search(&self, query: &SearchQuery) -> Result<Page<SearchHit>> {
        self.connect_gateway()?;
        read::search(self, query).await
    }

    /// Sends one reply to a specific message, at most once per request ID.
    pub async fn inbox_reply(&self, request: &ReplyRequest) -> Result<ReplyOutcome> {
        self.connect_gateway()?;
        let outcome = |state, message_id: Option<u64>, reason: Option<String>| ReplyOutcome {
            request_id: request.request_id.clone(),
            state: Some(state),
            message_id: message_id.map(|id| id.to_string()),
            reason,
            error: None,
        };
        let failed = |code, message: &str| ReplyOutcome {
            request_id: request.request_id.clone(),
            state: None,
            message_id: None,
            reason: None,
            error: Some(DomainError::new(code, message)),
        };
        let (Some(channel_id), Some(parent_id)) = (
            parse_id(&request.channel_id),
            parse_id(&request.reply_to_message_id),
        ) else {
            return Ok(failed(
                ErrorCode::InvalidRequest,
                "channel_id and reply_to_message_id must be IDs",
            ));
        };
        let chars = request.content.chars().count();
        if request.content.trim().is_empty() || chars > MAX_CONTENT_CHARS {
            return Ok(failed(
                ErrorCode::InvalidRequest,
                "content must be 1-2000 characters",
            ));
        }
        let id_chars = request.request_id.chars().count();
        if id_chars == 0 || id_chars > MAX_REQUEST_ID_CHARS {
            return Ok(failed(
                ErrorCode::InvalidRequest,
                "request_id must be 1-64 characters",
            ));
        }
        let view = self.inbox.view();
        let Some(store) = view.store.clone() else {
            return Ok(failed(
                ErrorCode::AccessUnverified,
                "the inbox is still connecting; try again shortly",
            ));
        };
        let fingerprint = hex(&Sha256::digest(
            format!("{channel_id}\n{parent_id}\n{}", request.content).as_bytes(),
        ));
        // An earlier attempt answers before any access check.
        if let Some(found) = store.find_reply(&request.request_id, &fingerprint, now_ms())? {
            return Ok(match found {
                Reserved::Conflict => failed(
                    ErrorCode::RequestConflict,
                    "request_id was already used for a different reply",
                ),
                Reserved::Existing(row) => outcome(
                    ReplyState::from_journal(&row.state),
                    row.message_id,
                    row.reason,
                ),
                Reserved::New { .. } => unreachable!("find_reply never reserves"),
            });
        }
        let scope = store.scope(channel_id)?;
        let Some(scope) = scope.filter(|s| view.verified(s)) else {
            return Ok(failed(
                ErrorCode::AccessUnverified,
                "access to the channel could not be verified right now; try again shortly",
            ));
        };
        let nonce = snowflake::now().to_string();
        let reserved = store.reserve_reply(
            &request.request_id,
            channel_id,
            parent_id,
            &fingerprint,
            &nonce,
            now_ms(),
        )?;
        let nonce = match reserved {
            Reserved::Conflict => {
                return Ok(failed(
                    ErrorCode::RequestConflict,
                    "request_id was already used for a different reply",
                ));
            }
            Reserved::Existing(row) => {
                return Ok(outcome(
                    ReplyState::from_journal(&row.state),
                    row.message_id,
                    row.reason,
                ));
            }
            Reserved::New { nonce } => nonce,
        };
        if !(scope.grants.view && scope.grants.send) {
            let row = store.resolve_reply(
                &request.request_id,
                "rejected",
                None,
                Some("no permission to send in this channel"),
                now_ms(),
            )?;
            return Ok(outcome(
                ReplyState::from_journal(&row.state),
                row.message_id,
                row.reason,
            ));
        }

        let body = json!({
            "content": request.content,
            "nonce": nonce,
            "enforce_nonce": true,
            "tts": false,
            "flags": 0,
            "message_reference": {
                "message_id": parent_id.to_string(),
                "channel_id": channel_id.to_string(),
                "fail_if_not_exists": true,
            },
            "allowed_mentions": {"parse": ["users"], "replied_user": false},
        });
        let path = format!("/channels/{channel_id}/messages");
        let (state, message_id, reason) = match self
            .call_once(Method::POST, &path, &Query::new(), Some(&body))
            .await
        {
            Ok(Raw {
                status: 200 | 201,
                body: sent,
                ..
            }) => {
                let matches = sent["channel_id"].snowflake() == channel_id
                    && sent["message_reference"]["message_id"].snowflake() == parent_id
                    && sent["id"].snowflake() != 0;
                if matches {
                    ("confirmed", Some(sent["id"].snowflake()), None)
                } else {
                    (
                        "ambiguous",
                        None,
                        Some("Discord's response did not identify the reply".to_owned()),
                    )
                }
            }
            // Discord answered and did not create the message.
            Ok(raw) if (400..500).contains(&raw.status) => ("rejected", None, raw.message),
            Ok(raw) => ("ambiguous", None, raw.message),
            Err(e) if crate::is_auth_error(&e) => ("rejected", None, Some(format!("{e:#}"))),
            Err(e) => (
                "ambiguous",
                None,
                Some(format!("no response from Discord: {e:#}")),
            ),
        };
        let row = store.resolve_reply(
            &request.request_id,
            state,
            message_id,
            reason.as_deref(),
            now_ms(),
        )?;
        Ok(outcome(
            ReplyState::from_journal(&row.state),
            row.message_id,
            row.reason,
        ))
    }

    async fn preload_loop(self: Arc<Self>) {
        loop {
            self.inbox.preload_requested().await;
            if let Err(e) = read::preload(&*self).await {
                tracing::debug!(target: "discord_mcp::inbox", "inbox preload stopped: {e:#}");
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
