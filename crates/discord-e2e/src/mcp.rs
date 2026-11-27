use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};
use url::Url;

use crate::{
    bot::array,
    config::{BOT_TOKEN, Channel, Config, HOSTED_TOKEN, Snowflake, USER_TOKEN},
    http::{self, Throttled},
};

const PROTOCOL: &str = "2025-11-25";
const DEADLINE: Duration = Duration::from_secs(30);

pub fn hosted_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).ok().context("invalid hosted MCP URL")?;
    ensure!(
        url.scheme() == "https" && url.host().is_some() && url.username().is_empty()
            && url.password().is_none() && url.query().is_none() && url.fragment().is_none(),
        "hosted MCP requires an HTTPS URL without user info, query or fragment"
    );
    Ok(url)
}

#[derive(Clone, Copy, Debug, Serialize, Default)]
pub struct Gateway {
    pub ready: bool,
    pub identify: bool,
    pub parameters: Option<GatewayParameters>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct GatewayParameters {
    pub version: u8,
    pub encoding: &'static str,
    pub compression: &'static str,
}

impl Gateway {
    fn observe(&mut self, line: &str) {
        let Some((_, event)) = line.trim_end().rsplit_once("discord_mcp::gateway: ") else { return; };
        match event {
            "gateway ready" => self.ready = true,
            "send op 2" => self.identify = true,
            _ => {
                // The diagnostic is an allowlisted transport tuple, never a raw Gateway frame.
                let Some(query) = event.strip_prefix("gateway connected: ") else { return; };
                let fields: Vec<_> = query.split(' ').collect();
                if let [version, encoding, compression] = fields.as_slice()
                    && let Some(version) = version.strip_prefix("version=").and_then(|v| v.parse().ok())
                    && let Some(encoding) = ["json", "etf"].into_iter().find(|v| encoding.strip_prefix("encoding=") == Some(v))
                    && let Some(compression) = ["none", "zlib-stream", "zstd-stream"].into_iter().find(|v| compression.strip_prefix("compression=") == Some(v))
                {
                    self.parameters = Some(GatewayParameters { version, encoding, compression });
                }
            }
        }
    }
}

struct Native {
    child: Child,
    input: ChildStdin,
    output: mpsc::Receiver<String>,
    gateway: Arc<Mutex<Gateway>>,
}

impl Native {
    fn spawn(binary: &Path, token: Option<&str>, data: &Path, status: bool) -> Result<Self> {
        let mut command = Command::new(binary);
        if status { command.arg("status"); }
        command.env_remove(BOT_TOKEN).env_remove(HOSTED_TOKEN).env_remove(USER_TOKEN)
            .env_remove("DISCORD_TOKEN")
            .env("DISCORD_MCP_DATA_DIR", data)
            .env("DISCORD_MCP_INBOX", "1")
            .env("DISCORD_MCP_INBOX_REPLY", "0")
            .env("RUST_LOG", "discord_mcp::gateway=debug")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(token) = token { command.env("DISCORD_TOKEN", token); }
        let mut child = command.spawn().context("could not start the client binary")?;
        let input = child.stdin.take().context("client stdin unavailable")?;
        let output = child.stdout.take().context("client stdout unavailable")?;
        let diagnostics = child.stderr.take().context("client stderr unavailable")?;
        let (out_tx, out_rx) = mpsc::channel(8);
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(std::result::Result::ok) {
                if out_tx.blocking_send(line).is_err() { break; }
            }
        });
        let gateway = Arc::new(Mutex::new(Gateway::default()));
        let observer = Arc::clone(&gateway);
        std::thread::spawn(move || {
            for line in BufReader::new(diagnostics).lines().map_while(std::result::Result::ok) {
                if let Ok(mut gateway) = observer.lock() { gateway.observe(&line); }
            }
        });
        Ok(Self { child, input, output: out_rx, gateway })
    }

    async fn line(&mut self) -> Result<String> {
        timeout(DEADLINE, self.output.recv()).await.ok()
            .context("client stdout timed out")?
            .context("client closed stdout")
    }

    fn send(&mut self, body: &Value) -> Result<()> {
        serde_json::to_writer(&mut self.input, body).ok().context("could not write MCP request")?;
        self.input.write_all(b"\n").context("could not finish MCP request")
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Hosted {
    client: wreq::Client,
    endpoint: Url,
    token: String,
    protocol: Option<String>,
    session: Option<String>,
}

impl Hosted {
    async fn send(&mut self, body: &Value) -> Result<Vec<u8>> {
        let mut request = self.client.post(self.endpoint.as_str())
            .bearer_auth(&self.token)
            .header("Accept", "application/json, text/event-stream")
            .json(body);
        if let Some(protocol) = &self.protocol { request = request.header("MCP-Protocol-Version", protocol); }
        if let Some(session) = &self.session { request = request.header("Mcp-Session-Id", session); }
        let reply = http::send(request).await?;
        if let Some(session) = reply.session { self.session = Some(session); }
        Ok(reply.body)
    }
}

enum Transport {
    Native(Native),
    Hosted(Hosted),
}

pub struct Mcp {
    transport: Transport,
    next_id: u64,
    requests: usize,
    inventory: Vec<Value>,
    account_verified: bool,
}

impl Mcp {
    pub async fn native(binary: &Path, token: Option<&str>, data: &Path, pins: &Config) -> Result<Self> {
        let mut status = Native::spawn(binary, token, data, true)?;
        let line = status.line().await?;
        if let Some(throttled) = throttle_text(&line) { return Err(throttled.into()); }
        let id = line.strip_prefix("Logged in as ").and_then(|line| line.rsplit_once(" (id "))
            .and_then(|(_, id)| id.strip_suffix(")."))
            .and_then(|id| Snowflake::parse(id).ok());
        ensure!(id == Some(pins.user()), "native status did not confirm the pinned test account");
        drop(status);
        let native = Native::spawn(binary, token, data, false)?;
        Self::start(Transport::Native(native), pins).await
    }

    pub async fn hosted(endpoint: Url, token: String, pins: &Config) -> Result<Self> {
        Self::start(Transport::Hosted(Hosted {
            client: http::client()?, endpoint, token, protocol: None, session: None,
        }), pins).await
    }

    async fn start(transport: Transport, pins: &Config) -> Result<Self> {
        let mut mcp = Self { transport, next_id: 1, requests: 0, inventory: Vec::new(), account_verified: false };
        let init = mcp.rpc("initialize", json!({
            "protocolVersion":PROTOCOL, "capabilities":{},
            "clientInfo":{"name":"discord-e2e","version":env!("CARGO_PKG_VERSION")}
        })).await?;
        let version = init["protocolVersion"].as_str().context("MCP did not negotiate a protocol version")?;
        ensure!(!version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'),
            "MCP returned an invalid protocol version");
        if let Transport::Hosted(hosted) = &mut mcp.transport { hosted.protocol = Some(version.to_owned()); }
        mcp.notify_initialized().await?;
        mcp.load_tools().await?;
        mcp.verify_account(pins).await?;
        Ok(mcp)
    }

    async fn notify_initialized(&mut self) -> Result<()> {
        let body = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        match &mut self.transport {
            Transport::Native(native) => native.send(&body),
            Transport::Hosted(hosted) => hosted.send(&body).await.map(|_| ()),
        }
    }

    async fn load_tools(&mut self) -> Result<()> {
        let mut params = json!({});
        for _ in 0..20 {
            let page = self.rpc("tools/list", params).await?;
            self.inventory.extend_from_slice(array(&page["tools"])?);
            match page["nextCursor"].as_str() {
                None => return Ok(()),
                Some(cursor) => params = json!({"cursor":cursor}),
            }
        }
        bail!("tools/list did not finish pagination")
    }

    async fn verify_account(&mut self, pins: &Config) -> Result<()> {
        if self.is_hosted() {
            let account = self.call_unchecked("discord_get_account", json!({})).await?;
            ensure!(Snowflake::read(&account["id"])? == pins.user(), "hosted credential differs from the test account");
        }
        let guilds = self.call_unchecked("discord_list_guilds", json!({})).await?;
        let guilds = array(&guilds["guilds"])?;
        ensure!(guilds.len() == 1 && guilds[0]["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case("pantheon")),
            "client account must belong to Pantheon only");
        pins.check_guild(Snowflake::read(&guilds[0]["id"])?)?;
        let dms = self.call_unchecked("discord_list_dms", json!({"limit":2})).await?;
        let dms = array(&dms["dms"])?;
        ensure!(dms.len() <= 1, "client account has other DMs");
        for dm in dms {
            ensure!(dm["kind"] == "dm" && Snowflake::read(&dm["id"])? == pins.channel(Channel::Dm),
                "client account has a DM outside the counterpart scope");
        }
        self.account_verified = true;
        Ok(())
    }

    pub fn is_hosted(&self) -> bool { matches!(self.transport, Transport::Hosted(_)) }
    pub fn requests(&self) -> usize { self.requests }

    pub fn gateway(&self) -> Option<Gateway> {
        match &self.transport {
            Transport::Native(native) => native.gateway.lock().ok().map(|gateway| *gateway),
            Transport::Hosted(_) => None,
        }
    }

    pub fn accepts(&self, tool: &str, param: &str) -> bool {
        self.inventory.iter().any(|entry|
            entry["name"] == tool && entry["inputSchema"]["properties"].get(param).is_some())
    }

    pub async fn call(&mut self, pins: &Config, tool: Tool<'_>) -> Result<Value> {
        ensure!(self.account_verified, "client account was not verified");
        let (name, arguments) = tool.request(pins, self.is_hosted())?;
        let result = self.call_unchecked(name, arguments).await?;
        if matches!(tool, Tool::Inbox | Tool::Unread) {
            let items = if matches!(tool, Tool::Inbox) { &result["items"] } else { &result["channels"] };
            for item in array(items)? {
                if item["guild_id"].is_null() {
                    ensure!(Snowflake::read(&item["channel_id"])? == pins.channel(Channel::Dm),
                        "client returned a private channel outside the counterpart scope");
                } else {
                    pins.check_guild(Snowflake::read(&item["guild_id"])?)?;
                }
            }
        }
        Ok(result)
    }

    async fn call_unchecked(&mut self, name: &'static str, args: Value) -> Result<Value> {
        ensure!(self.inventory.iter().any(|tool| tool["name"] == name), "MCP tool {name} is unavailable");
        let result = self.rpc("tools/call", json!({"name":name,"arguments":args})).await?;
        let value = result.get("structuredContent").cloned().or_else(|| {
            let text = result["content"].as_array()?.first()?["text"].as_str()?;
            serde_json::from_str(text).ok()
        });
        if let Some(throttled) = value.as_ref().and_then(throttle_value).or_else(|| throttle_value(&result)) {
            return Err(throttled.into());
        }
        ensure!(result["isError"] != true, "MCP tool {name} returned an error");
        value.filter(Value::is_object).context("MCP tool returned no structured object")
    }

    async fn rpc(&mut self, method: &'static str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.requests += 1;
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let response = match &mut self.transport {
            Transport::Native(native) => {
                native.send(&message)?;
                timeout(DEADLINE, async {
                    loop {
                        let line = native.line().await?;
                        let frame: Value = serde_json::from_str(&line).ok().context("invalid stdio JSON-RPC frame")?;
                        if frame.get("id").is_none() && frame["method"].as_str().is_some_and(|method| method.starts_with("notifications/")) {
                            continue;
                        }
                        return Ok::<_, anyhow::Error>(frame);
                    }
                }).await.context("stdio MCP request timed out")??
            }
            Transport::Hosted(hosted) => parse_http(&hosted.send(&message).await?, id)?,
        };
        ensure!(response["jsonrpc"] == "2.0" && response["id"] == id, "JSON-RPC response ID or version mismatch");
        if let Some(err) = response.get("error") {
            if let Some(throttled) = throttle_value(err) { return Err(throttled.into()); }
            bail!("MCP method {method} returned an RPC error");
        }
        response.get("result").cloned().context("MCP response has no result")
    }
}

fn parse_http(body: &[u8], id: u64) -> Result<Value> {
    if let Ok(value) = serde_json::from_slice(body) { return Ok(value); }
    let text = std::str::from_utf8(body).ok().context("invalid HTTP MCP response encoding")?;
    for event in text.replace("\r\n", "\n").split("\n\n") {
        let data = event.lines().filter_map(|line| line.strip_prefix("data:")).collect::<Vec<_>>().join("\n");
        if let Ok(value) = serde_json::from_str::<Value>(&data)
            && value["id"] == id
        {
            return Ok(value);
        }
    }
    bail!("hosted MCP sent no matching JSON-RPC response")
}

fn throttle_text(text: &str) -> Option<Throttled> {
    if text.contains("HTTP 429") || text.contains("Discord API 429") {
        return Some(Throttled { retry_after: None });
    }
    let seconds = text.split_once("Discord asks to wait ")?.1.split_once("s before retrying")?.0;
    Some(Throttled { retry_after: seconds.parse().ok().and_then(http::seconds) })
}

fn throttle_value(value: &Value) -> Option<Throttled> {
    if value["upstream"] == "throttled" || value["status"] == 429 || value["status_code"] == 429 {
        return Some(Throttled {
            retry_after: value["retry_after_ms"].as_u64().map(Duration::from_millis)
                .or_else(|| value["retry_after"].as_f64().and_then(http::seconds)),
        });
    }
    value["error"].as_str().or_else(|| value["message"].as_str()).and_then(throttle_text)
        .or_else(|| value["data"].as_object().and_then(|_| throttle_value(&value["data"])))
        .or_else(|| value["content"].as_array()?.iter().find_map(|item| item["text"].as_str().and_then(throttle_text)))
}

pub enum Tool<'a> {
    Inbox,
    Unread,
    History { channel: Snowflake, limit: u8, cursor: Option<&'a str> },
    Read { channel: Snowflake, limit: Option<u8>, before: Option<Snowflake> },
    Search { channel: Snowflake, content: &'a str },
    Send { channel: Snowflake, content: &'a str, request_id: Option<&'a str> },
}

impl Tool<'_> {
    fn request(&self, pins: &Config, hosted: bool) -> Result<(&'static str, Value)> {
        let (name, channel, mut args) = match *self {
            Self::Inbox => return Ok(("discord_inbox", json!({"limit":100}))),
            Self::Unread => return Ok(("discord_unread", json!({"limit":100}))),
            Self::History { channel, limit, cursor } => {
                let mut args = json!({"limit":limit});
                if let Some(cursor) = cursor { args["cursor"] = json!(cursor); }
                ("discord_inbox_history", channel, args)
            }
            Self::Read { channel, limit, before } => {
                let mut args = json!({});
                if let Some(limit) = limit { args["limit"] = json!(limit); }
                if let Some(before) = before { args["before"] = json!(before.to_string()); }
                ("discord_read_messages", channel, args)
            }
            Self::Search { channel, content } => {
                let mut args = json!({"content":content});
                if channel != pins.channel(Channel::Dm) { args["guild_id"] = json!(pins.guild().to_string()); }
                ("discord_inbox_search", channel, args)
            }
            Self::Send { channel, content, request_id } => {
                pins.check_user_write(channel, hosted)?;
                let mut args = json!({"content":content});
                if let Some(request_id) = request_id { args["request_id"] = json!(request_id); }
                ("discord_send_message", channel, args)
            }
        };
        pins.check_channel(channel)?;
        args["channel_id"] = json!(channel.to_string());
        Ok((name, args))
    }
}
