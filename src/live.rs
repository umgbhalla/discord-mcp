//! State the gateway keeps current, for what REST can't answer: unread
//! channels (read states), known users, and role and channel names. Also
//! routes gateway commands (member searches) from tools to the connection.
//! <https://docs.discord.food/topics/read-state>

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Result, bail};
use rsa::rand_core::{OsRng, RngCore};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::json::ValueExt;

/// Gateway opcode for Request Guild Members.
const REQUEST_GUILD_MEMBERS: u8 = 8;

pub struct Live {
    state: Mutex<State>,
    ready: watch::Sender<bool>,
    commands: mpsc::UnboundedSender<Value>,
    /// Drained by the gateway connection while it runs.
    pub command_rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    member_requests: Mutex<HashMap<String, oneshot::Sender<Value>>>,
}

#[derive(Default)]
struct State {
    my_id: String,
    guild_names: HashMap<String, String>,
    channels: HashMap<String, ChannelInfo>,
    read_states: HashMap<String, ReadState>,
    /// Muted guild and channel IDs.
    muted: HashSet<String>,
    users: HashMap<String, KnownUser>,
    /// Role ID -> name, across all guilds (snowflakes are globally unique).
    role_names: HashMap<String, String>,
}

struct ChannelInfo {
    /// `#name` for guild channels, `@user` for DMs.
    name: String,
    guild_id: Option<String>,
    last_message_id: u64,
}

#[derive(Clone, Copy, Default)]
struct ReadState {
    last_acked_id: u64,
    mention_count: u64,
}

struct KnownUser {
    username: String,
    display_name: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct Unread {
    pub channel_id: String,
    pub name: String,
    /// Server name; absent for DMs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    /// Unread mentions of the user.
    pub mentions: u64,
    /// The last message the user has seen; read after it to catch up.
    pub last_read_message_id: String,
}

#[derive(Serialize, JsonSchema)]
pub struct FoundUser {
    pub id: String,
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Server nickname, for members found in a server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
}

impl Live {
    pub fn new() -> Self {
        let (commands, command_rx) = mpsc::unbounded_channel();
        Self {
            state: Mutex::default(),
            ready: watch::Sender::new(false),
            commands,
            command_rx: tokio::sync::Mutex::new(command_rx),
            member_requests: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session ended (logout, other account, disconnect): forget it all.
    pub fn reset(&self) {
        self.ready.send_replace(false);
        *self.state() = State::default();
    }

    pub fn is_ready(&self) -> bool {
        *self.ready.borrow()
    }

    /// Waits until the gateway's READY has been processed.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let mut ready = self.ready.subscribe();
        match tokio::time::timeout(timeout, ready.wait_for(|r| *r)).await {
            Ok(Ok(_)) => Ok(()),
            _ => bail!("the Discord gateway didn't become ready in time; try again"),
        }
    }

    /// Applies a gateway dispatch event.
    pub fn handle(&self, event: &str, data: &Value) {
        match event {
            "READY" => {
                *self.state() = State::from_ready(data);
                self.ready.send_replace(true);
            }
            "GUILD_CREATE" => self.state().add_guild(data),
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => {
                let role = &data["role"];
                self.state()
                    .role_names
                    .insert(role["id"].string(), role["name"].string());
            }
            "CHANNEL_CREATE" | "THREAD_CREATE" => {
                self.state()
                    .add_channel(data, data["guild_id"].opt_string());
            }
            "MESSAGE_CREATE" => self.state().on_message(data),
            "MESSAGE_ACK" => {
                let read = ReadState {
                    last_acked_id: data["message_id"].snowflake(),
                    mention_count: data["mention_count"].as_u64().unwrap_or(0),
                };
                self.state()
                    .read_states
                    .insert(data["channel_id"].string(), read);
            }
            "GUILD_MEMBERS_CHUNK" => {
                let waiter = data["nonce"]
                    .as_str()
                    .and_then(|nonce| self.member_requests().remove(nonce));
                if let Some(waiter) = waiter {
                    let _ = waiter.send(data.clone());
                }
            }
            _ => {}
        }
    }

    /// Channels with messages after the last acknowledged one, those with
    /// mentions first, then most recent. Muted ones only if `include_muted`
    /// or they mention the user.
    pub fn unread(&self, include_muted: bool) -> Vec<Unread> {
        let state = self.state();
        let mut unread: Vec<(u64, Unread)> = state
            .channels
            .iter()
            .filter_map(|(id, channel)| {
                let read = state.read_states.get(id)?;
                let muted = state.muted.contains(id)
                    || channel
                        .guild_id
                        .as_ref()
                        .is_some_and(|g| state.muted.contains(g));
                let visible = include_muted || !muted || read.mention_count > 0;
                (channel.last_message_id > read.last_acked_id && visible).then(|| {
                    let unread = Unread {
                        channel_id: id.clone(),
                        name: channel.name.clone(),
                        guild: channel
                            .guild_id
                            .as_ref()
                            .and_then(|g| state.guild_names.get(g).cloned()),
                        guild_id: channel.guild_id.clone(),
                        mentions: read.mention_count,
                        last_read_message_id: read.last_acked_id.to_string(),
                    };
                    (channel.last_message_id, unread)
                })
            })
            .collect();
        unread.sort_by(|(a_last, a), (b_last, b)| {
            b.mentions.cmp(&a.mentions).then(b_last.cmp(a_last))
        });
        unread.into_iter().map(|(_, u)| u).collect()
    }

    /// Replaces `<@&role>` and `<#channel>` mentions with names it knows.
    pub fn resolve_mentions(&self, text: &str) -> String {
        let state = self.state();
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            rest = &rest[start..];
            if let Some((name, tag_len)) = state.mention_name(rest) {
                out.push_str(&name);
                rest = &rest[tag_len..];
            } else {
                out.push('<');
                rest = &rest[1..];
            }
        }
        out.push_str(rest);
        out
    }

    /// Users whose username or display name contains `query`: friends, DM
    /// partners and authors seen since connecting.
    pub fn find_known_users(&self, query: &str) -> Vec<FoundUser> {
        let query = query.to_lowercase();
        let contains = |name: &str| name.to_lowercase().contains(&query);
        self.state()
            .users
            .iter()
            .filter(|(_, u)| {
                contains(&u.username) || u.display_name.as_deref().is_some_and(contains)
            })
            .map(|(id, u)| FoundUser {
                id: id.clone(),
                username: u.username.clone(),
                display_name: u.display_name.clone(),
                nick: None,
            })
            .collect()
    }

    /// Members of a guild whose username or nickname starts with `query`,
    /// asked over the gateway as the client's member search does (the REST
    /// equivalent is closed to user accounts).
    pub async fn query_members(&self, guild_id: &str, query: &str) -> Result<Vec<FoundUser>> {
        let nonce = format!("{:x}", OsRng.next_u64());
        let (reply_tx, reply_rx) = oneshot::channel();
        self.member_requests().insert(nonce.clone(), reply_tx);
        let command = json!({ "op": REQUEST_GUILD_MEMBERS, "d": {
            "guild_id": [guild_id], "query": query, "limit": 10, "presences": false, "nonce": nonce,
        }});
        if self.commands.send(command).is_err() {
            bail!("the Discord gateway is not running");
        }
        let Ok(Ok(chunk)) = tokio::time::timeout(Duration::from_secs(10), reply_rx).await else {
            self.member_requests().remove(&nonce);
            bail!("Discord didn't answer the member search in time");
        };
        Ok(chunk["members"]
            .items()
            .map(|member| FoundUser {
                id: member["user"]["id"].string(),
                username: member["user"]["username"].string(),
                display_name: member["user"]["global_name"].opt_string(),
                nick: member["nick"].opt_string(),
            })
            .collect())
    }

    fn member_requests(&self) -> MutexGuard<'_, HashMap<String, oneshot::Sender<Value>>> {
        self.member_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn from_ready(ready: &Value) -> Self {
        let mut state = Self {
            my_id: ready["user"]["id"].string(),
            ..Self::default()
        };
        for user in ready["users"].items() {
            state.add_user(user);
        }
        for relationship in ready["relationships"].items() {
            state.add_user(&relationship["user"]);
        }
        for guild in ready["guilds"].items() {
            state.add_guild(guild);
        }
        for channel in ready["private_channels"].items() {
            for user in channel["recipients"].items() {
                state.add_user(user);
            }
            state.add_channel(channel, None);
        }
        for read in versioned(&ready["read_state"]) {
            // Type 0 is channel messages; others track events, badges, etc.
            if read["read_state_type"].as_u64().unwrap_or(0) == 0 {
                let read_state = ReadState {
                    last_acked_id: read["last_message_id"].snowflake(),
                    mention_count: read["mention_count"].as_u64().unwrap_or(0),
                };
                state.read_states.insert(read["id"].string(), read_state);
            }
        }
        for settings in versioned(&ready["user_guild_settings"]) {
            if settings["muted"] == true
                && let Some(guild_id) = settings["guild_id"].as_str()
            {
                state.muted.insert(guild_id.to_owned());
            }
            for channel in settings["channel_overrides"].items() {
                if channel["muted"] == true {
                    state.muted.insert(channel["channel_id"].string());
                }
            }
        }
        state
    }

    fn add_user(&mut self, user: &Value) {
        if let Some(id) = user["id"].as_str() {
            let known = KnownUser {
                username: user["username"].string(),
                display_name: user["global_name"].opt_string(),
            };
            self.users.insert(id.to_owned(), known);
        }
    }

    fn add_guild(&mut self, guild: &Value) {
        let Some(guild_id) = guild["id"].opt_string() else {
            return;
        };
        // READY puts guild fields under `properties`; GUILD_CREATE may not.
        if let Some(name) = guild["properties"]["name"]
            .as_str()
            .or_else(|| guild["name"].as_str())
        {
            self.guild_names.insert(guild_id.clone(), name.to_owned());
        }
        for role in guild["roles"].items() {
            self.role_names
                .insert(role["id"].string(), role["name"].string());
        }
        for channel in guild["channels"].items().chain(guild["threads"].items()) {
            self.add_channel(channel, Some(guild_id.clone()));
        }
    }

    fn add_channel(&mut self, channel: &Value, guild_id: Option<String>) {
        let Some(id) = channel["id"].opt_string() else {
            return;
        };
        let name = match channel["name"].as_str().filter(|n| !n.is_empty()) {
            Some(name) if guild_id.is_some() => format!("#{name}"),
            Some(name) => name.to_owned(),
            None => self.dm_name(channel),
        };
        let info = ChannelInfo {
            name,
            guild_id,
            last_message_id: channel["last_message_id"].snowflake(),
        };
        self.channels.insert(id, info);
    }

    /// Names a DM after its recipients (`recipient_ids` in READY).
    fn dm_name(&self, channel: &Value) -> String {
        let ids = channel["recipient_ids"]
            .items()
            .map(ValueExt::string)
            .chain(channel["recipients"].items().map(|u| u["id"].string()));
        ids.map(|id| match self.users.get(&id) {
            Some(user) => format!("@{}", user.username),
            None => id,
        })
        .collect::<Vec<_>>()
        .join(", ")
    }

    fn on_message(&mut self, message: &Value) {
        let channel_id = message["channel_id"].string();
        let message_id = message["id"].snowflake();
        self.add_user(&message["author"]);
        let channel = self.channels.entry(channel_id.clone()).or_insert_with(|| {
            let guild_id = message["guild_id"].opt_string();
            let name = if guild_id.is_some() {
                channel_id.clone()
            } else {
                format!("@{}", message["author"]["username"].string())
            };
            ChannelInfo {
                name,
                guild_id,
                last_message_id: 0,
            }
        });
        channel.last_message_id = channel.last_message_id.max(message_id);

        let read = self.read_states.entry(channel_id).or_default();
        let mentions_me = message["mentions"]
            .items()
            .any(|u| u["id"].as_str() == Some(&self.my_id));
        if message["author"]["id"].as_str() == Some(&self.my_id) {
            // Sending a message acknowledges the channel.
            *read = ReadState {
                last_acked_id: message_id,
                mention_count: 0,
            };
        } else if mentions_me || message["mention_everyone"] == true {
            read.mention_count += 1;
        }
    }

    /// If `text` starts with a `<@&role>` or `<#channel>` tag naming
    /// something known, its readable name and the tag's length.
    fn mention_name(&self, text: &str) -> Option<(String, usize)> {
        let (rest, is_role) = text
            .strip_prefix("<@&")
            .map(|rest| (rest, true))
            .or_else(|| text.strip_prefix("<#").map(|rest| (rest, false)))?;
        let (id, _) = rest.split_once('>')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let name = if is_role {
            format!("@{}", self.role_names.get(id)?)
        } else {
            self.channels.get(id)?.name.clone()
        };
        let tag_len = text.len() - rest.len() + id.len() + 1;
        Some((name, tag_len))
    }
}

/// Entries of a READY "versioned array" (`{entries, partial, version}`),
/// which older payloads send as a plain array.
fn versioned(value: &Value) -> std::slice::Iter<'_, Value> {
    value.get("entries").unwrap_or(value).items()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_unread_users_and_names_from_gateway_events() {
        let live = Live::new();
        live.handle(
            "READY",
            &json!({
                "user": {"id": "1"},
                "users": [{"id": "2", "username": "bob"}],
                "guilds": [{"id": "10", "properties": {"name": "G"}, "channels": [
                    {"id": "100", "name": "general", "last_message_id": "500"},
                    {"id": "101", "name": "quiet", "last_message_id": "600"},
                ]}],
                "private_channels": [{"id": "200", "type": 1, "recipient_ids": ["2"], "last_message_id": "700"}],
                "read_state": {"entries": [
                    {"id": "100", "last_message_id": "400", "mention_count": 0},
                    {"id": "101", "last_message_id": "500"},
                    {"id": "200", "last_message_id": "700"},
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
        assert_eq!((unread[0].name.as_str(), unread[0].mentions), ("@bob", 1));

        live.handle(
            "MESSAGE_ACK",
            &json!({"channel_id": "200", "message_id": "800"}),
        );
        assert_eq!(names(live.unread(false)), ["#general"]);
        assert_eq!(live.find_known_users("BO")[0].id, "2");

        live.handle(
            "GUILD_ROLE_CREATE",
            &json!({"guild_id": "10", "role": {"id": "55", "name": "Miners"}}),
        );
        assert_eq!(
            live.resolve_mentions("hey <@&55> see <#100>, not <@&99> or <3"),
            "hey @Miners see #general, not <@&99> or <3"
        );
    }
}
