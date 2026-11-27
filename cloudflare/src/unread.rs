//! A short-lived gateway session supplies the read states that REST does not expose.
use futures::{
    FutureExt, StreamExt,
    future::{Either, select},
};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use worker::{Date, DateInit, Delay, WebSocket, WebsocketEvent};

pub async fn unread(token: &str, args: &Value) -> Result<Value, String> {
    let work = snapshot(token).fuse();
    let timeout = Delay::from(Duration::from_secs(20)).fuse();
    futures::pin_mut!(work, timeout);
    let ready = match select(work, timeout).await {
        Either::Left((result, _)) => result?,
        Either::Right(_) => return Err("Discord gateway did not become ready in time".into()),
    };
    if !(ready["read_state"].is_array() || ready["read_state"]["entries"].is_array()) {
        return Err("Discord READY did not include account read states".into());
    }
    let mut result = reduce(&ready, args["include_muted"].as_bool().unwrap_or(false));
    let limit = args["limit"].as_u64().unwrap_or(30).min(1000) as usize;
    result.truncate(limit);
    Ok(json!({"unread": result}))
}

async fn snapshot(token: &str) -> Result<Value, String> {
    let ws = WebSocket::connect(
        "wss://gateway.discord.gg/?encoding=json&v=9"
            .parse()
            .map_err(|_| "invalid gateway URL")?,
    )
    .await
    .map_err(|e| e.to_string())?;
    struct CloseSocket<'a>(&'a WebSocket);
    impl Drop for CloseSocket<'_> {
        fn drop(&mut self) {
            let _ = self.0.close(Some(1000), Some("snapshot finished"));
        }
    }
    let _close = CloseSocket(&ws);
    let mut events = ws.events().map_err(|e| e.to_string())?;
    ws.accept().map_err(|e| e.to_string())?;
    while let Some(event) = events.next().await {
        let event = event.map_err(|e| e.to_string())?;
        let WebsocketEvent::Message(message) = event else {
            return Err("Discord gateway closed before READY".into());
        };
        let Some(text) = message.text() else {
            return Err("Discord gateway returned an unexpected binary message".into());
        };
        let packet: Value =
            serde_json::from_str(&text).map_err(|_| "Discord gateway returned invalid JSON")?;
        match packet["op"].as_u64() {
            Some(10) => {
                // Identify honestly as this client; do not impersonate a browser.
                ws.send(&json!({"op": 2, "d": {"token": token, "capabilities": 1734653,
                    "properties": {"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"},
                    "presence": {"status": "unknown", "since": 0, "activities": [], "afk": false},
                    "compress": false, "client_state": {"guild_versions": {}}}})).map_err(|e| e.to_string())?;
            }
            Some(1) => ws
                .send(&json!({"op": 1, "d": packet["s"]}))
                .map_err(|e| e.to_string())?,
            Some(0) if packet["t"] == "READY" => {
                return Ok(packet["d"].clone());
            }
            Some(7 | 9) => return Err("Discord gateway rejected or interrupted the session".into()),
            _ => {}
        }
    }
    Err("Discord gateway closed before READY".into())
}

fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn entries(v: &Value) -> &[Value] {
    if v.is_array() {
        items(v)
    } else {
        items(&v["entries"])
    }
}
fn id(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn snow(v: &Value) -> u64 {
    id(v).parse().unwrap_or(0)
}
fn muted(v: &Value) -> bool {
    if v["muted"] != true {
        return false;
    }
    match v["mute_config"]["end_time"].as_str() {
        Some(end) => {
            Date::new(DateInit::String(end.to_owned())).as_millis() > Date::now().as_millis()
        }
        None => true,
    }
}

fn reduce(ready: &Value, include_muted: bool) -> Vec<Value> {
    let mut users = HashMap::new();
    for user in items(&ready["users"])
        .iter()
        .chain(items(&ready["relationships"]).iter().map(|r| &r["user"]))
    {
        users.insert(id(&user["id"]), id(&user["username"]));
    }
    let states: HashMap<&str, &Value> = entries(&ready["read_state"])
        .iter()
        .filter(|r| r["read_state_type"].as_u64().unwrap_or(0) == 0)
        .map(|r| (id(&r["id"]), r))
        .collect();
    let settings: HashMap<&str, &Value> = entries(&ready["user_guild_settings"])
        .iter()
        .map(|s| (id(&s["guild_id"]), s))
        .collect();
    let mut channels: HashMap<&str, (&Value, Option<&Value>)> = HashMap::new();
    for guild in items(&ready["guilds"]) {
        for channel in items(&guild["channels"])
            .iter()
            .chain(items(&guild["threads"]))
        {
            channels.insert(id(&channel["id"]), (channel, Some(guild)));
        }
    }
    for channel in items(&ready["private_channels"]) {
        channels.insert(id(&channel["id"]), (channel, None));
    }
    let mut result = Vec::new();
    for (channel_id, (channel, guild)) in &channels {
        let Some(read) = states.get(channel_id) else {
            continue;
        };
        let last = snow(&channel["last_message_id"]);
        let acked = snow(&read["last_message_id"]);
        let mentions = read["mention_count"].as_u64().unwrap_or(0);
        if last <= acked {
            continue;
        }
        let guild_id = guild.map(|g| id(&g["id"])).unwrap_or("");
        if !include_muted && mentions == 0 {
            if let Some(settings) = settings.get(guild_id) {
                if muted(settings) {
                    continue;
                }
                let mut parent = Some(*channel_id);
                let mut hidden = false;
                // Parent chains are bounded to guard malformed gateway data.
                for _ in 0..32 {
                    let Some(current) = parent else {
                        break;
                    };
                    if items(&settings["channel_overrides"])
                        .iter()
                        .any(|o| id(&o["channel_id"]) == current && muted(o))
                    {
                        hidden = true;
                        break;
                    }
                    parent = channels
                        .get(current)
                        .and_then(|(c, _)| c["parent_id"].as_str());
                }
                if hidden {
                    continue;
                }
            }
        }
        let name = match channel["name"].as_str().filter(|s| !s.is_empty()) {
            Some(n) if guild.is_some() => format!("#{n}"),
            Some(n) => n.to_owned(),
            None => items(&channel["recipient_ids"])
                .iter()
                .map(|v| {
                    let i = id(v);
                    users
                        .get(i)
                        .map(|u| format!("@{u}"))
                        .unwrap_or_else(|| i.to_owned())
                })
                .chain(
                    items(&channel["recipients"])
                        .iter()
                        .map(|u| format!("@{}", id(&u["username"]))),
                )
                .collect::<Vec<_>>()
                .join(", "),
        };
        let mut entry = json!({"channel_id": channel_id, "name": name, "mentions": mentions, "last_read_message_id": acked.to_string()});
        if let Some(guild) = guild {
            entry["guild_id"] = json!(guild_id);
            if let Some(name) = guild["properties"]["name"]
                .as_str()
                .or_else(|| guild["name"].as_str())
            {
                entry["guild"] = json!(name);
            }
        }
        result.push((mentions, last, entry));
    }
    result.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    result.into_iter().map(|(_, _, entry)| entry).collect()
}
