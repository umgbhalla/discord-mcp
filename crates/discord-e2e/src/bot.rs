use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use wreq::{Client, Method};

use crate::{
    config::{Channel, Config, Snowflake},
    http,
};

const ROOT: &str = "https://discord.com/api/v10";
const TAGS: [&str; 2] = ["e2e-primary", "e2e-secondary"];
const VIEW: u64 = 1 << 10;
const BOT_ACCESS: u64 = VIEW | (1 << 11) | (1 << 16);

pub struct Bot {
    client: Client,
    authorization: String,
    requests: usize,
}

impl Bot {
    pub fn new(token: &str) -> Result<Self> {
        Ok(Self { client: http::client()?, authorization: format!("Bot {token}"), requests: 0 })
    }

    pub fn requests(&self) -> usize { self.requests }

    async fn request(
        &mut self, method: Method, path: &str, query: &[(&str, String)], body: Option<Value>,
    ) -> Result<Value> {
        let mut req = self.client.request(method, format!("{ROOT}{path}"))
            .header("Authorization", self.authorization.as_str())
            .header("User-Agent", "DiscordBot (https://github.com/hatemosphere/discord-mcp, 0.1.0)")
            .query(query);
        if let Some(body) = body {
            req = req.json(&body);
        }
        self.requests += 1;
        let reply = http::send(req).await?;
        if reply.status == 204 {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&reply.body).ok().context("bot response is not JSON")
    }

    async fn get(&mut self, path: &str) -> Result<Value> {
        self.request(Method::GET, path, &[], None).await
    }

    async fn bot_id(&mut self) -> Result<Snowflake> {
        let profile = self.get("/users/@me").await?;
        ensure!(profile["bot"] == true, "counterpart credential is not a bot");
        Snowflake::read(&profile["id"])
    }

    async fn pantheon(&mut self) -> Result<Snowflake> {
        let mut after = None;
        let mut target = None;
        loop {
            let mut query = vec![("limit", "200".to_owned())];
            if let Some(cursor) = after {
                query.push(("after", cursor));
            }
            let page = self.request(Method::GET, "/users/@me/guilds", &query, None).await?;
            let guilds = array(&page)?;
            for guild in guilds {
                if guild["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case("pantheon")) {
                    ensure!(target.is_none(), "counterpart belongs to multiple guilds named Pantheon");
                    target = Some(Snowflake::read(&guild["id"])?);
                }
            }
            if guilds.len() < 200 {
                return target.context("counterpart could not find Pantheon");
            }
            let next = Snowflake::read(&guilds[199]["id"])?;
            ensure!(query.get(1).is_none_or(|(_, cursor)| Snowflake::parse(cursor).is_ok_and(|old| old < next)),
                "counterpart guild cursor did not advance");
            after = Some(next.to_string());
        }
    }

    async fn layout(&mut self, guild: Snowflake, user: Snowflake) -> Result<(Value, Value)> {
        let member = self.get(&format!("/guilds/{guild}/members/{user}")).await?;
        ensure!(Snowflake::read(&member["user"]["id"])? == user && member["user"]["bot"] != true,
            "test account is not a Pantheon user member");
        let channels = self.get(&format!("/guilds/{guild}/channels")).await?;
        let roles = self.get(&format!("/guilds/{guild}/roles")).await?;
        Ok((channels, roles))
    }

    async fn counterpart_dm(&mut self, user: Snowflake) -> Result<Snowflake> {
        let dm = self.request(Method::POST, "/users/@me/channels", &[],
            Some(json!({"recipient_id": user.to_string()}))).await?;
        let recipients = array(&dm["recipients"])?;
        ensure!(dm["type"] == 1 && dm["guild_id"].is_null() && recipients.len() == 1
            && Snowflake::read(&recipients[0]["id"])? == user,
            "Discord did not confirm the one-to-one counterpart DM");
        Snowflake::read(&dm["id"])
    }

    pub async fn setup(&mut self, user: Snowflake, previous: Option<&Config>) -> Result<Config> {
        let guild = self.pantheon().await?;
        if let Some(pinned) = previous { pinned.check_guild(guild)?; }
        let bot = self.bot_id().await?;
        ensure!(previous.is_none_or(|pin| pin.bot() == bot && pin.user() == user),
            "test actors differ from the existing Pantheon pins");
        let (channels, roles) = self.layout(guild, user).await?;
        let channels = array(&channels)?;
        let existing_role = named(array(&roles)?, "e2e-access")?;
        if let Some(role) = existing_role {
            ensure!(role["managed"] == false && Snowflake::read(&role["id"])? != guild,
                "e2e-access is not a standalone guild role");
            if let Some(pin) = previous {
                ensure!(Snowflake::read(&role["id"])? == pin.access(), "e2e-access differs from its pin");
            }
        }
        for channel in Channel::GUILD {
            if let Some(value) = named(channels, channel.name())? {
                verify_channel(value, guild, channel)?;
                if let Some(pin) = previous {
                    ensure!(Snowflake::read(&value["id"])? == pin.channel(channel),
                        "existing e2e channel differs from its pin");
                }
            }
        }
        let dm = self.counterpart_dm(user).await?;
        if let Some(pin) = previous {
            ensure!(dm == pin.channel(Channel::Dm), "counterpart DM differs from its pin");
        }
        let role = if let Some(role) = existing_role {
            role.clone()
        } else {
            self.request(Method::POST, &format!("/guilds/{guild}/roles"), &[],
                Some(json!({"name":"e2e-access", "permissions":"0"}))).await?
        };
        ensure!(role["name"] == "e2e-access" && role["managed"] == false,
            "Discord did not confirm the access role");
        let access = Snowflake::read(&role["id"])?;
        let mut pins = BTreeMap::new();
        for channel in Channel::GUILD {
            let value = if let Some(value) = named(channels, channel.name())? {
                let id = Snowflake::read(&value["id"])?;
                if channel == Channel::Forum {
                    self.ensure_tags(id, value).await?;
                }
                if channel == Channel::Restricted {
                    self.ensure_overwrites(id, guild, access, bot, value).await?;
                }
                value.clone()
            } else {
                let mut params = json!({"name": channel.name(), "type": channel.kind()});
                if channel == Channel::Forum {
                    params["available_tags"] = json!(TAGS.map(|name| json!({"name":name,"moderated":false})));
                }
                if channel == Channel::Restricted {
                    params["permission_overwrites"] = json!(overwrites(guild, access, bot));
                }
                self.request(Method::POST, &format!("/guilds/{guild}/channels"), &[], Some(params)).await?
            };
            verify_channel(&value, guild, channel)?;
            pins.insert(channel, Snowflake::read(&value["id"])?);
        }
        Config::new(guild, user, bot, dm, access, pins)
    }

    async fn ensure_tags(&mut self, channel: Snowflake, value: &Value) -> Result<()> {
        let mut tags = array(&value["available_tags"])?.to_vec();
        let before = tags.len();
        for name in TAGS {
            if named(&tags, name)?.is_none() {
                tags.push(json!({"name":name,"moderated":false}));
            }
        }
        if tags.len() > before {
            ensure!(tags.len() <= 20, "e2e-forum has no space for its fixture tags");
            self.request(Method::PATCH, &format!("/channels/{channel}"), &[],
                Some(json!({"available_tags": tags}))).await?;
        }
        Ok(())
    }

    async fn ensure_overwrites(
        &mut self, channel: Snowflake, guild: Snowflake, access: Snowflake, bot: Snowflake,
        value: &Value,
    ) -> Result<()> {
        let current = array(&value["permission_overwrites"])?;
        for (id, kind, allow, deny) in [(guild, 0, 0, VIEW), (access, 0, VIEW, 0), (bot, 1, BOT_ACCESS, 0)] {
            let old = current.iter().find(|rule| Snowflake::read(&rule["id"]).ok() == Some(id));
            let (old_allow, old_deny) = if let Some(rule) = old {
                ensure!(rule["type"] == kind, "e2e-restricted overwrite has an unexpected type");
                (permissions(&rule["allow"])?, permissions(&rule["deny"])?)
            } else {
                (0, 0)
            };
            let new_allow = (old_allow | allow) & !deny;
            let new_deny = (old_deny | deny) & !allow;
            if (new_allow, new_deny) != (old_allow, old_deny) {
                self.request(Method::PUT, &format!("/channels/{channel}/permissions/{id}"), &[],
                    Some(json!({"type": kind, "allow":new_allow.to_string(), "deny":new_deny.to_string()}))).await?;
            }
        }
        Ok(())
    }

    pub async fn verify(&mut self, pins: &Config) -> Result<()> {
        let guild = self.pantheon().await?;
        pins.check_guild(guild)?;
        ensure!(self.bot_id().await? == pins.bot(), "bot identity differs from its pin");
        let (channels, roles) = self.layout(guild, pins.user()).await?;
        for channel in Channel::GUILD {
            let remote = named(array(&channels)?, channel.name())?.context("pinned e2e channel is missing")?;
            verify_channel(remote, guild, channel)?;
            ensure!(Snowflake::read(&remote["id"])? == pins.channel(channel), "e2e channel identity differs from its pin");
        }
        let role = named(array(&roles)?, "e2e-access")?.context("pinned e2e-access is missing")?;
        ensure!(Snowflake::read(&role["id"])? == pins.access(), "access role differs from its pin");
        ensure!(self.counterpart_dm(pins.user()).await? == pins.channel(Channel::Dm), "DM differs from its pin");
        Ok(())
    }

    pub async fn post(&mut self, pins: &Config, channel: Snowflake, content: &str, flags: u32) -> Result<Value> {
        pins.check_channel(channel)?;
        self.request(Method::POST, &format!("/channels/{channel}/messages"), &[],
            Some(json!({"content":content,"flags":flags,"allowed_mentions":{"parse":[]}}))).await
    }

    pub async fn edit(&mut self, pins: &Config, channel: Snowflake, id: Snowflake, content: &str) -> Result<Value> {
        pins.check_channel(channel)?;
        self.request(Method::PATCH, &format!("/channels/{channel}/messages/{id}"), &[],
            Some(json!({"content":content,"allowed_mentions":{"parse":[]}}))).await
    }

    pub async fn message(&mut self, pins: &Config, channel: Snowflake, id: Snowflake) -> Result<Value> {
        pins.check_channel(channel)?;
        self.get(&format!("/channels/{channel}/messages/{id}")).await
    }

    pub async fn history(&mut self, pins: &Config, channel: Snowflake, limit: u8, before: Option<Snowflake>) -> Result<Value> {
        pins.check_channel(channel)?;
        let mut query = vec![("limit", limit.to_string())];
        if let Some(id) = before { query.push(("before", id.to_string())); }
        self.request(Method::GET, &format!("/channels/{channel}/messages"), &query, None).await
    }

    pub async fn delete(&mut self, pins: &Config, channel: Snowflake, id: Snowflake) -> Result<()> {
        pins.check_channel(channel)?;
        self.request(Method::DELETE, &format!("/channels/{channel}/messages/{id}"), &[], None).await?;
        Ok(())
    }
}

pub fn array(value: &Value) -> Result<&[Value]> {
    value.as_array().map(Vec::as_slice).context("response lacks the expected array")
}

fn named<'a>(items: &'a [Value], name: &str) -> Result<Option<&'a Value>> {
    let mut matches = items.iter().filter(|item| item["name"] == name);
    let item = matches.next();
    if matches.next().is_some() { bail!("ambiguous setup resource name {name}"); }
    Ok(item)
}

fn verify_channel(value: &Value, guild: Snowflake, channel: Channel) -> Result<()> {
    ensure!(Snowflake::read(&value["guild_id"])? == guild && value["type"] == channel.kind()
        && value["name"] == channel.name(), "Discord did not confirm the expected Pantheon channel");
    Ok(())
}

fn permissions(value: &Value) -> Result<u64> {
    value.as_str().and_then(|raw| raw.parse().ok()).context("invalid permission overwrite")
}

fn overwrites(guild: Snowflake, role: Snowflake, bot: Snowflake) -> [Value; 3] {
    [(guild, 0, 0, VIEW), (role, 0, VIEW, 0), (bot, 1, BOT_ACCESS, 0)]
        .map(|(id, kind, allow, deny)| json!({
            "id": id.to_string(), "type": kind, "allow": allow.to_string(), "deny": deny.to_string()
        }))
}
