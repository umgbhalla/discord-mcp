//! Project typed MCP reads onto the hosted client's read-only transport.

use discord_client::{Channel, Guild, Message, Thread, inbox::read::search_hits};
use discord_mcp_server::{
    contract,
    params::{
        ChannelDetails, ChannelParams, Channels, ChannelsParams, GetMessage, GuildPage, Guilds,
        MentionsParams, Messages, PinPage, PinsParams, SearchPage, SearchParams, Threads,
        ThreadsParams,
    },
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use worker::Env;

use crate::discord::DiscordNetwork;

type Result<T> = std::result::Result<T, String>;

pub(crate) async fn read(
    env: &Env,
    token: &str,
    name: &str,
    args: &Value,
) -> Result<Option<Value>> {
    if !matches!(
        name,
        contract::GET_MESSAGE
            | contract::GET_CHANNEL
            | "discord_list_guilds"
            | "discord_list_channels"
            | "discord_search_messages"
            | "discord_list_pins"
            | "discord_recent_mentions"
            | "discord_list_threads"
    ) {
        return Ok(None);
    }
    let client = ReadClient {
        network: DiscordNetwork::from_env(env)?,
        token,
    };
    let response = match name {
        contract::GET_MESSAGE => client.exact_message(&parse(args)?).await,
        contract::GET_CHANNEL => client.channel(&parse(args)?).await,
        "discord_list_guilds" => client.guilds(&parse(args)?).await,
        "discord_list_channels" => client.channels(&parse(args)?).await,
        "discord_search_messages" => client.search(&parse(args)?).await,
        "discord_list_pins" => client.pins(&parse(args)?).await,
        "discord_recent_mentions" => client.mentions(&parse(args)?).await,
        "discord_list_threads" => client.threads(&parse(args)?).await,
        _ => unreachable!("handled tool names were checked above"),
    }?;
    Ok(Some(response))
}

struct ReadClient<'a> {
    network: DiscordNetwork,
    token: &'a str,
}

impl ReadClient<'_> {
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let response = self.network.get(self.token, path, query).await?;
        match response.status {
            200 => Ok(response.body),
            status @ (202 | 429) => {
                let message = if status == 429 {
                    "Discord rate limit exceeded (HTTP 429)"
                } else {
                    "Discord is still indexing these results (HTTP 202)"
                };
                Err(response
                    .retry_after
                    .or_else(|| response.body["retry_after"].as_f64())
                    .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                    .map_or_else(
                        || message.to_owned(),
                        |seconds| format!("{message}. Retry after {seconds} seconds."),
                    ))
            }
            status => Err(response
                .message
                .unwrap_or_else(|| format!("Discord request failed (HTTP {status})"))),
        }
    }

    async fn exact_message(&self, args: &GetMessage) -> Result<Value> {
        let path = format!("/channels/{}/messages", args.channel_id);
        let response = self
            .get(
                &path,
                &[("around", args.message_id.clone()), ("limit", "1".into())],
            )
            .await?;
        let values = array(&response)?;
        values
            .iter()
            .find(
                |value| match (value["channel_id"].as_str(), value["id"].as_str()) {
                    (Some(channel), Some(id)) => args.matches(channel, id),
                    _ => false,
                },
            )
            .cloned()
            .ok_or_else(|| "Discord could not find that message in the requested channel".into())
    }

    async fn channel(&self, args: &ChannelParams) -> Result<Value> {
        let id = contract::discord_id(&args.channel_id, "channel_id")?;
        let raw = self.get(&format!("/channels/{id}"), &[]).await?;
        serialize(ChannelDetails::from(raw))
    }

    async fn guilds(&self, args: &GuildPage) -> Result<Value> {
        let mut query = vec![("limit", args.limit().to_string())];
        query.extend(
            [("after", &args.after), ("before", &args.before)]
                .into_iter()
                .filter_map(|(key, value)| Some((key, value.clone()?))),
        );
        let result = self.get("/users/@me/guilds", &query).await?;
        serialize(Guilds {
            guilds: array(&result)?.iter().map(Guild::from).collect(),
        })
    }

    async fn channels(&self, args: &ChannelsParams) -> Result<Value> {
        let path = format!("/guilds/{}/channels", args.guild_id);
        let result = self.get(&path, &[]).await?;
        let mut channels: Vec<Channel> =
            discord_client::sidebar_order(array(&result)?, args.query.as_deref());
        args.filter(&mut channels);
        serialize(Channels { channels })
    }

    async fn search(&self, args: &SearchParams) -> Result<Value> {
        let mut query = args.query()?;
        if query
            .iter()
            .any(|(key, value)| *key == "mentions" && value == "me")
        {
            let user = self.get("/users/@me", &[]).await?;
            let id = user["id"]
                .as_str()
                .ok_or("Discord omitted the current user ID")?;
            contract::discord_id(id, "user ID")?;
            for (key, value) in &mut query {
                if *key == "mentions" && value == "me" {
                    id.clone_into(value);
                }
            }
        }
        let channel = args.channel_id.as_deref();
        let guild = match (args.guild_id.as_ref(), channel) {
            (None, Some(channel)) => {
                let body = self.get(&format!("/channels/{channel}"), &[]).await?;
                match body.get("guild_id") {
                    Some(Value::String(id)) => {
                        contract::discord_id(id, "guild_id")?;
                        Some(id.clone())
                    }
                    None | Some(Value::Null) if matches!(body["type"].as_u64(), Some(1 | 3)) => {
                        None
                    }
                    _ => {
                        return Err(
                            "Discord did not identify a guild or DM for this channel".into()
                        );
                    }
                }
            }
            (guild, _) => guild.cloned(),
        };
        let path = if let Some(guild) = guild {
            if let Some(channel) = channel {
                query.push(("channel_id", channel.into()));
            }
            format!("/guilds/{guild}/messages/search")
        } else {
            let channel = channel.ok_or("Search needs guild_id or channel_id")?;
            format!("/channels/{channel}/messages/search")
        };
        let result = self.get(&path, &query).await?;
        array(&result["messages"])?;
        let mut page = SearchPage {
            messages: Vec::new(),
            total_results: result["total_results"].as_u64().unwrap_or_default(),
            context: std::collections::BTreeMap::new(),
        };
        for (hit, group) in search_hits(&result) {
            let message = Message::from(hit);
            if !group.is_empty() {
                page.context.insert(
                    message.id.clone(),
                    group.into_iter().map(Message::from).collect(),
                );
            }
            page.messages.push(message);
        }
        serialize(page)
    }

    async fn pins(&self, args: &PinsParams) -> Result<Value> {
        let path = format!("/channels/{}/messages/pins", args.channel_id);
        let mut query = vec![("limit", args.limit.unwrap_or(50).clamp(1, 50).to_string())];
        if let Some(before) = &args.before {
            query.push(("before", before.clone()));
        }
        let result = self.get(&path, &query).await?;
        let pins = array(&result["items"])?;
        let has_more = result["has_more"]
            .as_bool()
            .ok_or("Discord returned an invalid pins page")?;
        let next_cursor = if has_more {
            let cursor = pins
                .last()
                .and_then(|pin| pin["pinned_at"].as_str())
                .ok_or("Discord omitted the next pins cursor")?;
            if args.before.as_deref() == Some(cursor) {
                return Err("Discord repeated a pins cursor".into());
            }
            Some(cursor.to_owned())
        } else {
            None
        };
        let messages: Vec<_> = pins
            .iter()
            .map(|pin| Message::from(&pin["message"]))
            .collect();
        let pinned_at = pins
            .iter()
            .zip(&messages)
            .filter_map(|(pin, message)| {
                Some((message.id.clone(), pin["pinned_at"].as_str()?.to_owned()))
            })
            .collect();
        serialize(PinPage {
            messages,
            pinned_at,
            next_cursor,
            has_more: Some(has_more),
        })
    }

    async fn mentions(&self, args: &MentionsParams) -> Result<Value> {
        let result = self.get("/users/@me/mentions", &args.query()).await?;
        serialize(Messages {
            messages: array(&result)?.iter().map(Message::from).collect(),
        })
    }

    async fn threads(&self, args: &ThreadsParams) -> Result<Value> {
        let path = format!("/channels/{}/threads/search", args.channel_id);
        let result = self.get(&path, &args.query()?).await?;
        serialize(Threads {
            threads: array(&result["threads"])?
                .iter()
                .map(|thread| Thread::new(thread, &result["first_messages"]))
                .collect(),
            has_more: result["has_more"].as_bool(),
            total_results: result["total_results"].as_u64(),
        })
    }
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    T::deserialize(args).map_err(|error| error.to_string())
}

fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Discord returned an unexpected response".into())
}

fn serialize(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}
