//! Project typed MCP reads onto the hosted client's read-only transport.

use discord_client::{Message, Thread, User, inbox::read::search_hits};
use discord_mcp_server::{
    contract,
    params::{
        ChannelDetails, ChannelParams, ChannelsParams, Dms, DmsParams, FindUserParams, GetMessage,
        GuildDetails, GuildPage, Guilds, MentionsParams, Messages, PinPage, PinsParams, ReadParams,
        SearchPage, SearchParams, Threads, ThreadsParams, found_user,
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
        contract::GET_ACCOUNT
            | contract::GET_MESSAGE
            | contract::GET_CHANNEL
            | "discord_list_guilds"
            | "discord_list_channels"
            | "discord_list_dms"
            | "discord_read_messages"
            | "discord_search_messages"
            | "discord_list_pins"
            | "discord_recent_mentions"
            | "discord_list_threads"
            | "discord_find_user"
    ) {
        return Ok(None);
    }
    let client = ReadClient {
        network: DiscordNetwork::from_env(env)?,
        token,
    };
    let response = match name {
        contract::GET_ACCOUNT => client.account().await,
        contract::GET_MESSAGE => client.exact_message(&parse(args)?).await,
        contract::GET_CHANNEL => client.channel(&parse(args)?).await,
        "discord_list_guilds" => client.guilds(&parse(args)?).await,
        "discord_list_channels" => client.channels(&parse(args)?).await,
        "discord_list_dms" => client.dms(&parse(args)?).await,
        "discord_read_messages" => client.messages(&parse(args)?).await,
        "discord_search_messages" => client.search(&parse(args)?).await,
        "discord_list_pins" => client.pins(&parse(args)?).await,
        "discord_recent_mentions" => client.mentions(&parse(args)?).await,
        "discord_list_threads" => client.threads(&parse(args)?).await,
        "discord_find_user" => client.find_user(&parse(args)?).await,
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

    async fn account(&self) -> Result<Value> {
        let raw = self.get("/users/@me", &[]).await?;
        serialize(User::from(&raw))
    }

    async fn channel(&self, args: &ChannelParams) -> Result<Value> {
        let id = contract::discord_id(&args.channel_id, "channel_id")?;
        let raw = self.get(&format!("/channels/{id}"), &[]).await?;
        serialize(ChannelDetails::from(raw))
    }

    async fn guilds(&self, args: &GuildPage) -> Result<Value> {
        let result = self.get("/users/@me/guilds", &args.query()).await?;
        serialize(Guilds {
            guilds: into_array(result)?
                .into_iter()
                .map(GuildDetails::from)
                .collect(),
        })
    }

    async fn channels(&self, args: &ChannelsParams) -> Result<Value> {
        let path = format!("/guilds/{}/channels", args.guild_id);
        let channels = into_array(self.get(&path, &[]).await?)?;
        serialize(args.listing(channels))
    }

    async fn dms(&self, args: &DmsParams) -> Result<Value> {
        if args.limit == Some(0) {
            return serialize(Dms { dms: Vec::new() });
        }
        let channels = into_array(self.get("/users/@me/channels", &[]).await?)?;
        serialize(args.listing(channels))
    }

    async fn messages(&self, args: &ReadParams) -> Result<Value> {
        let path = format!("/channels/{}/messages", args.channel_id);
        let result = self.get(&path, &args.query()).await?;
        let mut messages: Vec<_> = array(&result)?.iter().map(Message::from).collect();
        if !args.newest_first() {
            messages.reverse();
        }
        serialize(Messages { messages })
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
        serialize(search_page(&self.get(&path, &query).await?)?)
    }

    async fn pins(&self, args: &PinsParams) -> Result<Value> {
        let path = format!("/channels/{}/messages/pins", args.channel_id);
        let result = self.get(&path, &args.query()).await?;
        let has_more = result["has_more"]
            .as_bool()
            .ok_or("Discord returned an invalid pins page")?;
        let pins = array(&result["items"])?
            .iter()
            .map(|pin| {
                let time = pin["pinned_at"]
                    .as_str()
                    .ok_or("Discord omitted a pin timestamp")?;
                let message = Message::from_pin(pin).ok_or("Discord omitted a pinned message")?;
                Ok((message, time.to_owned()))
            })
            .collect::<std::result::Result<Vec<_>, &str>>()?;
        serialize(PinPage::from_items(pins, has_more, args.before.as_deref())?)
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

    async fn find_user(&self, args: &FindUserParams) -> Result<Value> {
        if args.guild_id.is_some() {
            return Err("Use stdio for Discord guild member searches".into());
        }
        let (relationships, channels) = futures::try_join!(
            self.get("/users/@me/relationships", &[]),
            self.get("/users/@me/channels", &[]),
        )?;
        let friends = array(&relationships)?
            .iter()
            .filter(|relation| relation["type"] == 1)
            .filter_map(|relation| found_user(&relation["user"], None));
        let recipients = array(&channels)?
            .iter()
            .flat_map(|channel| channel["recipients"].as_array().into_iter().flatten())
            .filter_map(|user| found_user(user, None));
        serialize(args.results(friends.chain(recipients).collect()))
    }
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    T::deserialize(args).map_err(|error| error.to_string())
}

fn search_page(result: &Value) -> Result<SearchPage> {
    array(&result["messages"])?;
    let mut page = SearchPage {
        messages: Vec::new(),
        total_results: result["total_results"].as_u64().unwrap_or_default(),
        context: std::collections::BTreeMap::new(),
    };
    for (hit, group) in search_hits(result).filter(|(hit, _)| hit["hit"] != false) {
        let message = Message::from(hit);
        let context: Vec<_> = group
            .into_iter()
            .filter(|other| other["channel_id"] == hit["channel_id"])
            .map(Message::from)
            .collect();
        if !context.is_empty() {
            page.context.insert(message.id.clone(), context);
        }
        page.messages.push(message);
    }
    Ok(page)
}

fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Discord returned an unexpected response".into())
}

fn into_array(value: Value) -> Result<Vec<Value>> {
    match value {
        Value::Array(rows) => Ok(rows),
        _ => Err("Discord returned an unexpected response".into()),
    }
}

fn serialize(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hosted_search_returns_marked_hits_and_accepts_missing_count() {
        let page = search_page(&json!({"messages":[
            [
                {"id":"1","channel_id":"6","hit":false},
                {"id":"2","channel_id":"6","hit":true}
            ],
            [{"id":"3","channel_id":"6","hit":false}],
            [{"id":"4","channel_id":"6"}]
        ]}))
        .unwrap();
        let ids: Vec<_> = page
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect();
        assert_eq!(ids, ["2", "4"]);
        assert_eq!(page.context["2"][0].id, "1");
        assert_eq!(page.total_results, 0);
    }
}
