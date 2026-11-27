use std::{cmp::Reverse, collections::HashSet, future::Future, time::Duration};

use chrono::{DateTime, NaiveDate};
use futures::{
    StreamExt,
    future::{Either, select},
    pin_mut,
};
use serde::Serialize;
use serde_json::{Value, json};
use wasm_bindgen::prelude::wasm_bindgen;
use worker::{
    AbortController, AbortSignal, Delay, Env, Fetch, Fetcher, Headers, Method, Request,
    RequestInit, RequestRedirect, Response, Url, WebSocket, web_sys,
};

pub(crate) use discord_client as model;
use discord_client::ValueExt;
use model::{Dm, Guild, Message, SearchResult, Thread, inbox::read::Raw};

type Result<T> = std::result::Result<T, String>;

const API: &str = "https://discord.com/api/v9";
const GATEWAY: &str = "wss://gateway.discord.gg/";
const REST_BUDGET: Duration = Duration::from_secs(5);
const UPGRADE_BUDGET: Duration = Duration::from_secs(5);
const STATUS_BODY_BUDGET: Duration = Duration::from_millis(500);
const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_STATUS_BYTES: usize = 64 * 1024;

#[wasm_bindgen(raw_module = "cloudflare:workers")]
extern "C" {
    #[wasm_bindgen(thread_local_v2, js_name = env)]
    static WORKER_ENV: Env;
}

pub(crate) struct DiscordNetwork {
    api: Url,
    gateway: Url,
    binding: Option<Fetcher>,
    fixture: bool,
}

impl DiscordNetwork {
    pub(crate) fn from_env(env: &Env) -> Result<Self> {
        let value = js_sys::Reflect::get(env.as_ref(), &"DISCORD_NETWORK_ROUTE".into())
            .map_err(|_| "Could not read DISCORD_NETWORK_ROUTE")?;
        let mode = if value.is_undefined() {
            "public".to_owned()
        } else {
            value
                .as_string()
                .ok_or("DISCORD_NETWORK_ROUTE must be a string")?
        };
        let (api, gateway, binding, fixture) = match mode.as_str() {
            "public" => {
                if env.var("DISCORD_API_ORIGIN").is_ok() || env.var("DISCORD_GATEWAY_URL").is_ok() {
                    return Err(
                        "Discord endpoint overrides require DISCORD_NETWORK_ROUTE=fixture".into(),
                    );
                }
                (API.to_owned(), GATEWAY.to_owned(), None, false)
            }
            "binding" => {
                let binding = env.service("DISCORD_EGRESS").map_err(
                    |_| "Discord network route 'binding' requires a DISCORD_EGRESS service binding",
                )?;
                (API.to_owned(), GATEWAY.to_owned(), Some(binding), false)
            }
            "fixture" => (
                fixture_var(env, "DISCORD_API_ORIGIN")?,
                fixture_var(env, "DISCORD_GATEWAY_URL")?,
                None,
                true,
            ),
            _ => return Err("DISCORD_NETWORK_ROUTE must be public, binding, or fixture".into()),
        };
        let api = Url::parse(&api).map_err(|_| "Invalid DISCORD_API_ORIGIN URL")?;
        let gateway = Url::parse(&gateway).map_err(|_| "Invalid DISCORD_GATEWAY_URL")?;
        if fixture && (!loopback_url(&api, "http") || !loopback_url(&gateway, "ws")) {
            return Err(
                "Discord fixture URLs must use HTTP and WS on loopback IP addresses".into(),
            );
        }
        Ok(Self {
            api,
            gateway,
            binding,
            fixture,
        })
    }

    pub(crate) async fn get(
        &self,
        token: &str,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Raw> {
        let mut url = self.api.clone();
        url.set_path(&format!("{}{path}", self.api.path().trim_end_matches('/')));
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let headers = Headers::new();
        headers
            .set("Authorization", token)
            .map_err(|_| "Invalid Discord authorization header")?;
        headers
            .set("Accept", "application/json")
            .map_err(|_| "Could not set Discord request headers")?;
        let controller = AbortController::default();
        let signal = controller.signal();
        let mut deadline = Delay::from(REST_BUDGET);
        let timeout = "Discord REST request timed out";
        let operation = async {
            let mut response =
                within_budget(self.request(&url, headers, &signal), &mut deadline, timeout).await?;
            let status = response.status_code();
            let (retry_after, body) = match status {
                200 => (
                    None,
                    within_budget(
                        read_json(&mut response, MAX_JSON_BYTES),
                        &mut deadline,
                        timeout,
                    )
                    .await?,
                ),
                202 | 429 => status_body(&mut response, &mut deadline).await,
                _ => (None, Value::Null),
            };
            Ok(Raw {
                status,
                retry_after,
                message: (status >= 400).then(|| status_message(status)),
                body,
            })
        };
        // The fetch and consumption of its body share one wall-time budget.
        // Abort also closes unused error bodies after the response status is known.
        let result = operation.await;
        controller.abort();
        result
    }

    async fn request(&self, url: &Url, headers: Headers, signal: &AbortSignal) -> Result<Response> {
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        let web_init: web_sys::RequestInit = (&init).into();
        web_init.set_signal(Some(signal));
        let request: Request = web_sys::Request::new_with_str_and_init(url.as_str(), &web_init)
            .map_err(|_| "Could not create Discord request")?
            .into();
        if let Some(binding) = &self.binding {
            return binding
                .fetch_request(request)
                .await
                .map_err(|_| "Could not reach Discord via DISCORD_EGRESS".into());
        }
        Fetch::Request(request)
            .send_with_signal(signal)
            .await
            .map_err(|_| "Could not reach Discord".into())
    }

    // The account/session owner registers its event listener before calling accept().
    #[allow(
        dead_code,
        reason = "AccountInbox connector exercised by the network emulation target"
    )]
    pub(crate) async fn connect_gateway(&self, resume_url: Option<&str>) -> Result<WebSocket> {
        let mut url = if let Some(resume_url) = resume_url {
            let url = Url::parse(resume_url).map_err(|_| "Invalid Discord Gateway resume URL")?;
            if !self.valid_resume_url(&url) {
                return Err("Invalid Discord Gateway resume URL".into());
            }
            url
        } else {
            self.gateway.clone()
        };
        let scheme = if url.scheme() == "wss" {
            "https"
        } else {
            "http"
        };
        url.set_scheme(scheme)
            .map_err(|()| "Invalid Discord Gateway scheme")?;
        url.query_pairs_mut()
            .clear()
            .append_pair("encoding", "json")
            .append_pair("v", "9");

        let headers = Headers::new();
        headers
            .set("Upgrade", "websocket")
            .map_err(|_| "Could not set Gateway upgrade header")?;
        let controller = AbortController::default();
        let signal = controller.signal();
        let mut deadline = Delay::from(UPGRADE_BUDGET);
        let operation = async {
            let mut response = within_budget(
                self.request(&url, headers, &signal),
                &mut deadline,
                "Discord Gateway upgrade timed out",
            )
            .await?;
            let status = response.status_code();
            if status == 101 {
                return response
                    .websocket()
                    .ok_or_else(|| "Discord Gateway upgrade returned no WebSocket".into());
            }
            if status == 429 {
                let (retry_after, _) = status_body(&mut response, &mut deadline).await;
                return Err(rate_limit(retry_after));
            }
            Err(status_message(status))
        };
        let result = operation.await;
        if result.is_err() {
            controller.abort();
        }
        result
    }

    fn valid_resume_url(&self, url: &Url) -> bool {
        if !clean_url(url) || url.path() != self.gateway.path() {
            return false;
        }
        if self.fixture {
            return url.scheme() == "ws" && url.origin() == self.gateway.origin();
        }
        url.scheme() == "wss"
            && url.port().is_none()
            && url.host_str().is_some_and(|host| {
                host == "gateway.discord.gg"
                    || host
                        .strip_prefix("gateway-")
                        .and_then(|host| host.strip_suffix(".discord.gg"))
                        .is_some_and(|region| !region.is_empty() && !region.contains('.'))
            })
    }
}

fn fixture_var(env: &Env, name: &str) -> Result<String> {
    env.var(name)
        .map(|value| value.to_string())
        .map_err(|_| format!("Discord fixture route requires {name}"))
}

fn clean_url(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
}

fn loopback_url(url: &Url, scheme: &str) -> bool {
    clean_url(url)
        && url.query().is_none()
        && url.scheme() == scheme
        && url.host_str().is_some_and(|host| {
            host == "[::1]"
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

async fn within_budget<T>(
    operation: impl Future<Output = Result<T>>,
    deadline: &mut Delay,
    timeout: &'static str,
) -> Result<T> {
    pin_mut!(operation);
    match select(deadline, operation).await {
        Either::Left(_) => Err(timeout.into()),
        Either::Right((result, _)) => result,
    }
}

async fn read_json(response: &mut Response, limit: usize) -> Result<Value> {
    let mut body = response
        .stream()
        .map_err(|_| "Discord returned no JSON body")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|_| "Discord response connection interrupted")?;
        if chunk.len() > limit - bytes.len() {
            return Err("Discord response exceeded the size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Discord returned invalid JSON".into())
}

async fn status_body(response: &mut Response, deadline: &mut Delay) -> (Option<f64>, Value) {
    let header = response
        .headers()
        .get("Retry-After")
        .ok()
        .flatten()
        .and_then(|value| retry_seconds(value.parse().ok()));
    if header.is_some() {
        return (header, Value::Null);
    }
    // A body that misses either deadline must not hide the HTTP status.
    let read = async {
        within_budget(
            read_json(response, MAX_STATUS_BYTES),
            &mut Delay::from(STATUS_BODY_BUDGET),
            "Discord status body timed out",
        )
        .await
    };
    let body = within_budget(read, deadline, "Discord status body timed out")
        .await
        .unwrap_or(Value::Null);
    (retry_seconds(body["retry_after"].as_f64()), body)
}

fn retry_seconds(seconds: Option<f64>) -> Option<f64> {
    seconds.filter(|value| value.is_finite() && *value >= 0.0)
}

fn rate_limit(retry_after: Option<f64>) -> String {
    retry_after.map_or_else(
        || "Discord rate limit exceeded (HTTP 429)".into(),
        |seconds| format!("Discord rate limit exceeded (HTTP 429). Retry after {seconds} seconds."),
    )
}

fn status_message(status: u16) -> String {
    match status {
        401 => {
            "Discord rejected the account token (HTTP 401). Re-authenticate the Discord account."
                .into()
        }
        403 => "Discord denied access to this resource (HTTP 403)".into(),
        404 => "Discord could not find this resource (HTTP 404)".into(),
        500..=599 => format!("Discord upstream unavailable (HTTP {status})"),
        _ => format!("Discord request failed (HTTP {status})"),
    }
}

pub async fn read(name: &str, args: &Value, token: &str) -> Result<Value> {
    if !args.is_object() {
        return Err("Discord tool arguments must be an object".into());
    }
    let network = WORKER_ENV.with(DiscordNetwork::from_env)?;
    let auth = Discord { token, network };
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
        "discord_unread" if auth.network.binding.is_none() && !auth.network.fixture => {
            crate::unread::unread(token, args).await
        }
        "discord_unread" => {
            Err("The selected Discord network route is unavailable for this Gateway read".into())
        }
        _ => Err("Unknown Discord read tool".into()),
    }
}

struct Discord<'a> {
    token: &'a str,
    network: DiscordNetwork,
}

impl Discord<'_> {
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let response = self.network.get(self.token, path, query).await?;
        match response.status {
            200 => Ok(response.body),
            202 => {
                Err("Discord is still indexing these messages. Retry the search shortly.".into())
            }
            429 => Err(rate_limit(response.retry_after)),
            status => Err(status_message(status)),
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
