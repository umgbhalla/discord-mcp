//! Wraps the gateway [`State`] for the async tools: waits for READY and
//! routes gateway commands (member searches) from tools to the connection.
//! The state itself, and the inbox operations it derives, are portable and
//! live in [`crate::inbox`].

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use rsa::rand_core::{OsRng, RngCore};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::inbox::{FoundUser, Unread};
use crate::{
    inbox::{Op, State},
    json::ValueExt,
    snowflake,
};

use super::members::{self, MemberChunks, MemberFilter};

struct PendingMemberSearch {
    until: Instant,
    chunks: MemberChunks,
    reply: oneshot::Sender<Result<Vec<Value>>>,
}

#[derive(Clone)]
enum Availability {
    Waiting,
    Ready,
    Rejected,
    Failed(String),
}

pub struct Live {
    state: Mutex<State>,
    ready: watch::Sender<(Availability, u64)>,
    commands: mpsc::Sender<Value>,
    member_requests: Mutex<HashMap<String, PendingMemberSearch>>,
    /// The process is shutting down: close the session resumably.
    draining: std::sync::atomic::AtomicBool,
}

impl Live {
    pub(crate) fn drain(&self) {
        self.draining
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn draining(&self) -> bool {
        self.draining.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn new() -> (Self, mpsc::Receiver<Value>) {
        let (commands, command_rx) = mpsc::channel(120);
        (
            Self {
                state: Mutex::default(),
                ready: watch::Sender::new((Availability::Waiting, 0)),
                commands,
                member_requests: Mutex::default(),
                draining: std::sync::atomic::AtomicBool::new(false),
            },
            command_rx,
        )
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session ended (logout, other account, disconnect): forget it all.
    pub fn reset(&self) {
        self.disconnected();
        *self.state() = State::default();
    }

    pub fn disconnected(&self) {
        self.ready.send_modify(|(state, epoch)| {
            *state = Availability::Waiting;
            *epoch += 1;
        });
        self.member_requests().clear();
    }

    pub fn reject(&self) {
        self.ready
            .send_modify(|(state, _)| *state = Availability::Rejected);
    }

    pub fn fail(&self, reason: String) {
        self.ready
            .send_modify(|(state, _)| *state = Availability::Failed(reason));
    }

    #[cfg(test)]
    pub fn mark_ready(&self) {
        self.ready
            .send_modify(|(state, _)| *state = Availability::Ready);
    }

    pub fn pending(&self, command: &Value) -> bool {
        command["d"]["nonce"].as_str().is_some_and(|nonce| {
            self.member_requests()
                .get(nonce)
                .is_some_and(|r| Instant::now() < r.until && !r.reply.is_closed())
        })
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.ready.borrow().0, Availability::Ready)
    }

    /// Keep the READY observation valid for the entire synchronous read.
    pub fn when_ready<T>(&self, read: impl FnOnce(u64) -> T) -> Result<T> {
        let state = self.ready.borrow();
        if !matches!(state.0, Availability::Ready) {
            bail!("Discord gateway is reconnecting");
        }
        Ok(read(state.1))
    }

    /// Waits until the gateway's READY has been processed.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let mut ready = self.ready.subscribe();
        let result = tokio::time::timeout(
            timeout,
            ready.wait_for(|(state, _)| !matches!(state, Availability::Waiting)),
        )
        .await;
        match result {
            Ok(Ok(state)) => match &state.0 {
                Availability::Ready => Ok(()),
                Availability::Rejected => Err(crate::AuthError::Rejected.into()),
                Availability::Failed(reason) => bail!("{reason}"),
                Availability::Waiting => unreachable!(),
            },
            _ => bail!("the Discord gateway didn't become ready in time; try again"),
        }
    }

    /// Hold the readiness write lock through the projection commit. Readers
    /// can observe the new state only after SQLite accepts the same sequence.
    pub fn commit(
        &self,
        event: &str,
        data: &Value,
        recoverable: bool,
        persist: impl FnOnce(&[Op]) -> Result<()>,
    ) -> Result<()> {
        let mut result = Ok(());
        self.ready.send_if_modified(|(availability, epoch)| {
            let mut state = self.state();
            let mut ops = state.apply(event, data, snowflake::now());
            result = (|| {
                if recoverable && let Some(delta) = state.recovery_op(event, data, &ops)? {
                    ops.push(delta);
                }
                persist(&ops)
            })();
            if result.is_err() {
                *state = State::default();
                *availability = Availability::Waiting;
                *epoch += 1;
                return true;
            }
            drop(state);
            self.deliver_member_reply(event, data);
            if matches!(event, "READY" | "RESUMED") {
                *availability = Availability::Ready;
                return true;
            }
            false
        });
        result
    }

    pub fn restore(&self, committed: State) {
        *self.state() = committed;
    }

    #[cfg(test)]
    fn handle(&self, event: &str, data: &Value) {
        self.commit(event, data, false, |_| Ok(())).unwrap();
    }

    fn deliver_member_reply(&self, event: &str, data: &Value) {
        if event == "RATE_LIMITED"
            && data["opcode"] == 8
            && let Some(request) = data["meta"]["nonce"]
                .as_str()
                .and_then(|n| self.member_requests().remove(n))
        {
            let wait = data["retry_after"]
                .as_f64()
                .map_or_else(|| "unknown".to_owned(), |s| format!("{s}s"));
            let _ = request.reply.send(Err(anyhow::anyhow!(
                "Discord rate limited the member request (retry_after {wait})"
            )));
        }
        if event == "GUILD_MEMBERS_CHUNK"
            && let Some(nonce) = data["nonce"].as_str()
        {
            let mut requests = self.member_requests();
            if let std::collections::hash_map::Entry::Occupied(mut entry) =
                requests.entry(nonce.to_owned())
            {
                let accepted = entry.get_mut().chunks.accept(data);
                if !matches!(accepted, Ok(false)) {
                    let request = entry.remove();
                    drop(requests);
                    let _ = request
                        .reply
                        .send(accepted.map(|_| request.chunks.finish()));
                }
            }
        }
    }

    /// See [`State::unread`].
    pub fn unread(&self, include_muted: bool) -> Vec<Unread> {
        self.state().unread(include_muted, snowflake::now())
    }

    /// See [`State::resolve_mentions`].
    pub fn resolve_mentions(&self, text: &str) -> String {
        self.state().resolve_mentions(text)
    }

    pub fn guild_of(&self, channel_id: &str) -> Option<String> {
        self.state().guild_of(channel_id)
    }

    pub fn find_known_users(&self, query: &str) -> Vec<FoundUser> {
        self.state().find_known_users(query)
    }

    /// Members of a guild whose username or nickname starts with `query`,
    /// asked over the gateway as the client's member search does (the REST
    /// equivalent is closed to user accounts).
    pub async fn query_members(&self, guild_id: &str, query: &str) -> Result<Vec<FoundUser>> {
        let chunks = self
            .member_chunks(
                &[guild_id],
                MemberFilter::Prefix { query, limit: 10 },
                false,
            )
            .await?;
        Ok(chunks
            .iter()
            .flat_map(|c| c["members"].items())
            .map(|member| FoundUser {
                id: member["user"]["id"].string(),
                username: member["user"]["username"].string(),
                display_name: member["user"]["global_name"].opt_string(),
                nick: member["nick"].opt_string(),
            })
            .collect())
    }

    pub async fn member_chunks(
        &self,
        guilds: &[&str],
        filter: MemberFilter<'_>,
        presences: bool,
    ) -> Result<Vec<Value>> {
        let timeout = Duration::from_secs(10);
        let nonce = format!("{:x}", OsRng.next_u64());
        let command = members::request(guilds, filter, presences, &nonce)?;
        let (reply_tx, reply_rx) = oneshot::channel();
        self.when_ready(|_| {
            let mut pending = self.member_requests();
            pending
                .retain(|_, request| Instant::now() < request.until && !request.reply.is_closed());
            pending.insert(
                nonce.clone(),
                PendingMemberSearch {
                    until: Instant::now() + timeout,
                    reply: reply_tx,
                    chunks: MemberChunks::new(guilds),
                },
            );
        })?;
        if self.commands.try_send(command).is_err() {
            self.member_requests().remove(&nonce);
            bail!("Discord gateway command queue is unavailable");
        }
        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => bail!("Discord gateway disconnected during the member request"),
            Err(_) => {
                self.member_requests().remove(&nonce);
                bail!("Discord didn't answer the member search in time");
            }
        }
    }

    fn member_requests(&self) -> MutexGuard<'_, HashMap<String, PendingMemberSearch>> {
        self.member_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rate_limited_member_request_returns_the_delay_without_resending() {
        let (live, mut commands) = Live::new();
        live.mark_ready();
        let request = live.query_members("42", "fi");
        let answer = async {
            let cmd = commands.recv().await.unwrap();
            live.handle("RATE_LIMITED", &json!({"opcode":8,"retry_after":1.25,"meta":{"guild_id":"42","nonce":cmd["d"]["nonce"]}}));
        };
        let (result, ()) = tokio::join!(request, answer);
        let Err(error) = result else {
            panic!("a rate-limited request succeeded")
        };
        assert!(error.to_string().contains("retry_after 1.25s"));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn tracks_unread_users_and_names_from_gateway_events() {
        let (live, _commands) = Live::new();
        live.handle(
            "READY",
            &json!({
                "user": {"id": "1"},
                "users": [{"id": "2", "username": "bob"}],
                "guilds": [{"id": "10", "properties": {"name": "G", "owner_id":"9"},
                    "roles":[{"id":"10","name":"@everyone","permissions":"66560"},
                             {"id":"77","name":"Members","permissions":"0"}],
                    "channels": [
                    {"id": "100", "name": "general", "type": 0, "last_message_id": "500"},
                    {"id": "101", "name": "quiet", "type": 0, "last_message_id": "600"},
                ]}],
                "merged_members": [[{"user_id":"1","roles":[]}]],
                "private_channels": [{"id": "200", "type": 1, "recipient_ids": ["2"], "last_message_id": "700"}],
                "read_state": {"entries": [
                    {"id": "100", "last_message_id": "400", "mention_count": 0},
                    {"id": "101", "last_message_id": "500"},
                    {"id": "200", "last_message_id": "700", "mention_count": 0},
                ]},
                "user_guild_settings": {"entries": [
                    {"guild_id": "10", "channel_overrides": [{"channel_id": "101", "muted": true}]},
                ]},
            }),
        );
        let names = |unread: Vec<Unread>| unread.into_iter().map(|u| u.name).collect::<Vec<_>>();
        assert_eq!(names(live.unread(false)), ["#general"]);
        assert_eq!(live.unread(true).len(), 2);

        // A DM mention makes the DM unread and sorts it first.
        live.handle(
            "MESSAGE_CREATE",
            &json!({"id": "800", "channel_id": "200", "author": {"id": "2", "username": "bob"}, "mentions": [{"id": "1"}]}),
        );
        let unread = live.unread(false);
        assert_eq!(
            (unread[0].name.as_str(), unread[0].mentions),
            ("@bob", Some(1))
        );

        live.handle(
            "MESSAGE_ACK",
            &json!({"channel_id": "200", "message_id": "800", "mention_count": 0}),
        );
        assert_eq!(names(live.unread(false)), ["#general"]);
        assert_eq!(live.find_known_users("BO")[0].id, "2");

        live.handle(
            "GUILD_ROLE_CREATE",
            &json!({"guild_id": "10", "role": {"id": "55", "name": "Miners", "permissions":"0"}}),
        );
        assert_eq!(
            live.resolve_mentions("hey <@&55> see <#100>, not <@&99> or <3"),
            "hey @Miners see #general, not <@&99> or <3"
        );
    }

    #[test]
    fn follows_mutes_and_mention_rules() {
        let (live, _commands) = Live::new();
        live.handle(
            "READY",
            &json!({
                "user": {"id": "1"},
                "guilds": [{"id": "10", "properties": {"name": "G", "owner_id":"9"},
                    "roles":[{"id":"10","name":"@everyone","permissions":"66560"},
                             {"id":"77","name":"Members","permissions":"0"}],
                    "channels": [
                    {"id": "90", "name": "cat", "type": 4},
                    {"id": "100", "name": "in-cat", "type": 0, "parent_id": "90", "last_message_id": "500"},
                    {"id": "101", "name": "big", "type": 0, "last_message_id": "400"},
                ]}],
                "merged_members": [[{"user_id": "1", "roles": ["77"]}]],
                "read_state": {"entries": [
                    {"id": "100", "last_message_id": "400"},
                    {"id": "101", "last_message_id": "400"},
                ]},
                "user_guild_settings": {"entries": [
                    {"guild_id": "10", "suppress_everyone": true, "channel_overrides": [
                        {"channel_id": "90", "muted": true, "mute_config": null},
                    ]},
                ]},
            }),
        );
        let names = || {
            live.unread(false)
                .into_iter()
                .map(|u| u.name)
                .collect::<Vec<_>>()
        };
        // Muted through its category.
        assert_eq!(names(), Vec::<String>::new());

        // A large guild reports new messages as passive updates.
        live.handle(
            "PASSIVE_UPDATE_V2",
            &json!({"guild_id": "10", "updated_channels": [{"id": "101", "last_message_id": "600"}]}),
        );
        assert_eq!(names(), ["#big"]);

        // A mute that already ended doesn't count.
        live.handle(
            "USER_GUILD_SETTINGS_UPDATE",
            &json!({"guild_id": "10", "suppress_everyone": true, "channel_overrides": [
                {"channel_id": "90", "muted": true, "mute_config": {"end_time": "2020-01-01T00:00:00+00:00"}},
            ]}),
        );
        assert_eq!(names().len(), 2);

        // The passive head update left its mention count unknown. Discord
        // reports the new baseline before the two messages below.
        live.handle(
            "MESSAGE_ACK",
            &json!({"channel_id":"101","message_id":"600","mention_count":0}),
        );
        // Suppressed @everyone doesn't count; a mention of the user's role does.
        let message = |id: &str, extra: Value| {
            let mut message =
                json!({"id": id, "channel_id": "101", "guild_id": "10", "author": {"id": "2"}});
            message
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            live.handle("MESSAGE_CREATE", &message);
        };
        message("700", json!({"mention_everyone": true}));
        message("701", json!({"mention_roles": ["77"]}));
        let big = |live: &Live| {
            live.unread(false)
                .into_iter()
                .find(|u| u.name == "#big")
                .unwrap()
                .mentions
        };
        assert_eq!(big(&live), Some(1));

        // An ack without mention_count keeps it.
        live.handle(
            "MESSAGE_ACK",
            &json!({"channel_id": "101", "message_id": "650"}),
        );
        assert_eq!(big(&live), Some(1));
    }
}
