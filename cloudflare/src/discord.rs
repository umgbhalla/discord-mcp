use std::{cmp::Reverse, collections::HashSet};

use chrono::{DateTime, NaiveDate};
use serde::Serialize;
use serde_json::{Value, json};
use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect, Url};

pub(crate) use discord_client as model;
use discord_client::ValueExt;
use model::{Dm, Guild, Message, SearchResult, Thread};

type Result<T> = std::result::Result<T, String>;

const API: &str = "https://discord.com/api/v9";

pub async fn read(name: &str, args: &Value, token: &str) -> Result<Value> {
    if !args.is_object() {
        return Err("Discord tool arguments must be an object".into());
    }
    let auth = Discord { token };
    match name {
        "discord_get_account" => serialize(model::User::from(&auth.get("/users/@me", &[]).await?)),
        "discord_get_message" => {
            let channel = required_id(args, "channel_id")?;
            let message = required_id(args, "message_id")?;
            auth.get(&format!("/channels/{channel}/messages/{message}"), &[])
                .await
        }
        "discord_list_guilds" => auth.guilds(args).await,
        "discord_list_channels" => auth.channels(args).await,
        "discord_list_dms" => auth.dms(args).await,
        "discord_read_messages" => auth.messages(args).await,
        "discord_search_messages" => auth.search(args).await,
        "discord_list_pins" => auth.pins(args).await,
        "discord_recent_mentions" => auth.mentions(args).await,
        "discord_list_threads" => auth.threads(args).await,
        "discord_find_user" => auth.find_user(args).await,
        "discord_unread" => crate::unread::unread(token, args).await,
        _ => Err("Unknown Discord read tool".into()),
    }
}

struct Discord<'a> {
    token: &'a str,
}

impl Discord<'_> {
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let mut url = Url::parse(&format!("{API}{path}"))
            .map_err(|_| "Invalid Discord request URL".to_owned())?;
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(k, v)| (*k, v)));
        }
        let headers = Headers::new();
        headers
            .set("Authorization", self.token)
            .map_err(|_| "Invalid Discord authorization header".to_owned())?;
        headers
            .set("Accept", "application/json")
            .map_err(|_| "Could not set Discord request headers".to_owned())?;
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        let request = Request::new_with_init(url.as_str(), &init)
            .map_err(|_| "Could not create Discord request".to_owned())?;
        let mut response = Fetch::Request(request)
            .send()
            .await
            .map_err(|_| "Could not reach Discord".to_owned())?;
        match response.status_code() {
            200 => response
                .json()
                .await
                .map_err(|_| "Discord returned invalid JSON".to_owned()),
            202 => {
                Err("Discord is still indexing these messages. Retry the search shortly.".into())
            }
            401 => Err("Discord rejected the account token (HTTP 401)".into()),
            403 => Err("Discord denied access to this resource (HTTP 403)".into()),
            404 => Err("Discord could not find this resource (HTTP 404)".into()),
            429 => {
                let retry = response
                    .headers()
                    .get("Retry-After")
                    .ok()
                    .flatten()
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|seconds| seconds.is_finite() && *seconds >= 0.0);
                Err(retry.map_or_else(
                    || "Discord rate limit exceeded (HTTP 429)".into(),
                    |seconds| {
                        format!(
                            "Discord rate limit exceeded (HTTP 429). Retry after {seconds} seconds."
                        )
                    },
                ))
            }
            status => Err(format!("Discord request failed (HTTP {status})")),
        }
    }

    async fn guilds(&self, args: &Value) -> Result<Value> {
        let mut query = vec![("limit", "200".into())];
        if let Some(after) = optional_id(args, "after")? {
            query.push(("after", after.into()));
        }
        let result = self.get("/users/@me/guilds", &query).await?;
        list("guilds", array(&result)?.iter().map(Guild::from))
    }

    async fn channels(&self, args: &Value) -> Result<Value> {
        let guild = required_id(args, "guild_id")?;
        let result = self.get(&format!("/guilds/{guild}/channels"), &[]).await?;
        let channels = model::sidebar_order(array(&result)?, optional_str(args, "query")?);
        list("channels", channels)
    }

    async fn dms(&self, args: &Value) -> Result<Value> {
        let limit = limit(args, 50)?;
        let result = self.get("/users/@me/channels", &[]).await?;
        let mut channels: Vec<_> = array(&result)?.iter().collect();
        channels.sort_by_key(|c| Reverse(c["last_message_id"].snowflake()));
        list("dms", channels.into_iter().take(limit).map(Dm::from))
    }

    async fn messages(&self, args: &Value) -> Result<Value> {
        let channel = required_id(args, "channel_id")?;
        let mut query = vec![("limit", limit(args, 50)?.clamp(1, 100).to_string())];
        for key in ["before", "after", "around"] {
            if let Some(id) = optional_id(args, key)? {
                query.push((key, id.into()));
            }
        }
        if query.len() > 2 {
            return Err("Supply only one of before, after, or around".into());
        }
        let result = self
            .get(&format!("/channels/{channel}/messages"), &query)
            .await?;
        list("messages", array(&result)?.iter().rev().map(Message::from))
    }

    async fn search(&self, args: &Value) -> Result<Value> {
        let channel = optional_id(args, "channel_id")?;
        let mut guild = optional_id(args, "guild_id")?.map(str::to_owned);
        if guild.is_none() {
            let channel = channel.ok_or("Search needs guild_id or channel_id")?;
            let result = self.get(&format!("/channels/{channel}"), &[]).await?;
            guild = optional_id(&result, "guild_id")?.map(str::to_owned);
        }
        let mut query = vec![("limit", "25".into()), ("include_nsfw", "true".into())];
        let path = if let Some(guild) = guild {
            if let Some(channel) = channel {
                query.push(("channel_id", channel.into()));
            }
            format!("/guilds/{guild}/messages/search")
        } else {
            format!(
                "/channels/{}/messages/search",
                channel.ok_or("Search needs channel_id")?
            )
        };
        for key in ["content", "has"] {
            if let Some(value) = optional_str(args, key)? {
                query.push((key, value.into()));
            }
        }
        if let Some(author) = optional_id(args, "author_id")? {
            query.push(("author_id", author.into()));
        }
        if let Some(mentions) = optional_str(args, "mentions")? {
            let id = if mentions == "me" {
                required_id(&self.get("/users/@me", &[]).await?, "id")?.to_owned()
            } else {
                checked_id(mentions, "mentions")?.to_owned()
            };
            query.push(("mentions", id));
        }
        for (field, parameter) in [("before", "max_id"), ("after", "min_id")] {
            if let Some(value) = optional_str(args, field)? {
                query.push((parameter, date_or_id(value, field)?));
            }
        }
        add_bool(&mut query, args, "pinned")?;
        add_offset(&mut query, args)?;
        let result = self.get(&path, &query).await?;
        let total_results = result["total_results"]
            .as_u64()
            .ok_or("Discord returned an invalid search count")?;
        let messages = array(&result["messages"])?
            .iter()
            .map(|hit| Message::from(hit.get(0).unwrap_or(hit)))
            .collect();
        serialize(SearchResult {
            total_results,
            messages,
        })
    }

    async fn pins(&self, args: &Value) -> Result<Value> {
        let channel = required_id(args, "channel_id")?;
        let path = format!("/channels/{channel}/messages/pins");
        let mut query = vec![("limit", "50".into())];
        let mut messages = Vec::new();
        let mut cursors = HashSet::new();
        loop {
            let result = self.get(&path, &query).await?;
            let pins = array(&result["items"])?;
            messages.extend(pins.iter().map(|pin| Message::from(&pin["message"])));
            let has_more = result["has_more"]
                .as_bool()
                .ok_or("Discord returned an invalid pins page")?;
            if !has_more {
                return list("messages", messages);
            }
            let cursor = pins
                .last()
                .and_then(|pin| pin["pinned_at"].as_str())
                .ok_or("Discord omitted the next pins cursor")?;
            if !cursors.insert(cursor.to_owned()) {
                return Err("Discord repeated a pins cursor".into());
            }
            query.truncate(1);
            query.push(("before", cursor.into()));
        }
    }

    async fn mentions(&self, args: &Value) -> Result<Value> {
        let mut query = vec![
            ("limit", limit(args, 25)?.clamp(1, 100).to_string()),
            ("roles", "true".into()),
            ("everyone", "true".into()),
        ];
        for key in ["guild_id", "before"] {
            if let Some(id) = optional_id(args, key)? {
                query.push((key, id.into()));
            }
        }
        let result = self.get("/users/@me/mentions", &query).await?;
        list("messages", array(&result)?.iter().map(Message::from))
    }

    async fn threads(&self, args: &Value) -> Result<Value> {
        let channel = required_id(args, "channel_id")?;
        let mut query = vec![
            ("sort_by", "last_message_time".into()),
            ("sort_order", "desc".into()),
            ("limit", "25".into()),
        ];
        if let Some(name) = optional_str(args, "query")? {
            query.push(("name", name.into()));
        }
        add_bool(&mut query, args, "archived")?;
        add_offset(&mut query, args)?;
        let result = self
            .get(&format!("/channels/{channel}/threads/search"), &query)
            .await?;
        list(
            "threads",
            array(&result["threads"])?
                .iter()
                .map(|thread| Thread::new(thread, &result["first_messages"])),
        )
    }

    async fn find_user(&self, args: &Value) -> Result<Value> {
        let query = optional_str(args, "query")?.ok_or("query is required")?;
        if query.trim().is_empty() {
            return Err("query must contain a name".into());
        }
        let guild = optional_id(args, "guild_id")?;
        let name = query.to_lowercase();
        let relationships = self.get("/users/@me/relationships", &[]).await?;
        let dms = self.get("/users/@me/channels", &[]).await?;
        let members = if let Some(guild) = guild {
            let q = [("query", query.into()), ("limit", "25".into())];
            self.get(&format!("/guilds/{guild}/members/search"), &q)
                .await?
        } else {
            json!([])
        };
        let friends = array(&relationships)?
            .iter()
            .filter(|r| r["type"] == 1)
            .map(|r| (&r["user"], None));
        let partners = array(&dms)?
            .iter()
            .flat_map(|dm| dm["recipients"].items())
            .map(|user| (user, None));
        let members = array(&members)?
            .iter()
            .map(|member| (&member["user"], member["nick"].as_str()));
        let mut seen = HashSet::new();
        let users = friends
            .chain(partners)
            .chain(members)
            .filter_map(|(user, nick)| {
                let id = user["id"].as_str()?;
                let username = user["username"].as_str()?;
                let display = user["global_name"].as_str();
                if [Some(username), display, nick]
                    .into_iter()
                    .flatten()
                    .any(|value| value.to_lowercase().starts_with(&name))
                    && seen.insert(id)
                {
                    Some(FoundUser {
                        id,
                        username,
                        display_name: display,
                        nick,
                    })
                } else {
                    None
                }
            });
        list("users", users.take(25))
    }
}

#[derive(Serialize)]
struct FoundUser<'a> {
    id: &'a str,
    username: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nick: Option<&'a str>,
}

fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Discord returned an unexpected response".into())
}

fn serialize(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| "Could not format Discord response".into())
}

fn list<T: Serialize>(key: &str, values: impl IntoIterator<Item = T>) -> Result<Value> {
    Ok(json!({ (key): serialize(values.into_iter().collect::<Vec<_>>())? }))
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match &args[key] {
        Value::Null => Ok(None),
        Value::String(value) => Ok(Some(value)),
        _ => Err(format!("{key} must be a string")),
    }
}

fn checked_id<'a>(value: &'a str, key: &str) -> Result<&'a str> {
    if value.bytes().all(|byte| byte.is_ascii_digit()) && value.parse::<u64>().is_ok() {
        Ok(value)
    } else {
        Err(format!("{key} must be a Discord ID"))
    }
}

fn optional_id<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    optional_str(args, key)?
        .map(|id| checked_id(id, key))
        .transpose()
}

fn required_id<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    optional_id(args, key)?.ok_or_else(|| format!("{key} is required"))
}

fn optional_integer(args: &Value, key: &str) -> Result<Option<u64>> {
    if args[key].is_null() {
        Ok(None)
    } else {
        args[key]
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be a non-negative integer"))
    }
}

fn limit(args: &Value, default: usize) -> Result<usize> {
    optional_integer(args, "limit")?
        .map(|value| usize::try_from(value).map_err(|_| "limit is too large".into()))
        .transpose()
        .map(|value| value.unwrap_or(default))
}

fn add_offset(query: &mut Vec<(&str, String)>, args: &Value) -> Result<()> {
    if let Some(offset) = optional_integer(args, "offset")? {
        let offset = u32::try_from(offset).map_err(|_| "offset is too large")?;
        query.push(("offset", offset.to_string()));
    }
    Ok(())
}

fn add_bool<'a>(query: &mut Vec<(&'a str, String)>, args: &Value, key: &'a str) -> Result<()> {
    if !args[key].is_null() {
        let value = args[key]
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean"))?;
        query.push((key, value.to_string()));
    }
    Ok(())
}

fn date_or_id(value: &str, key: &str) -> Result<String> {
    if let Ok(id) = checked_id(value, key) {
        return Ok(id.into());
    }
    let timestamp = DateTime::parse_from_rfc3339(value)
        .map(|datetime| datetime.timestamp_millis())
        .or_else(|_| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d").map(|date| {
                date.and_time(chrono::NaiveTime::MIN)
                    .and_utc()
                    .timestamp_millis()
            })
        })
        .map_err(|_| {
            format!("{key} must be a message ID, YYYY-MM-DD date, or RFC 3339 timestamp")
        })?;
    let millis = u64::try_from(timestamp - 1_420_070_400_000).unwrap_or_default();
    if millis > (u64::MAX >> 22) {
        return Err(format!("{key} is outside the range of Discord message IDs"));
    }
    Ok((millis << 22).to_string())
}
