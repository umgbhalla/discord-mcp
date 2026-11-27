use std::{
    collections::{BTreeMap, BTreeSet},
    env, fmt, fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Table};

pub const BOT_TOKEN: &str = "DISCORD_MCP_E2E_BOT_TOKEN";
pub const USER_TOKEN: &str = "DISCORD_MCP_E2E_TOKEN";
pub const USER_ID: &str = "DISCORD_MCP_E2E_USER_ID";
pub const HOSTED_TOKEN: &str = "MCP_ACCESS_TOKEN";

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Snowflake(u64);

impl Snowflake {
    pub fn parse(raw: &str) -> Result<Self> {
        let id = raw.parse::<u64>().ok().filter(|id| id.to_string() == raw);
        id.filter(|id| *id > 0)
            .map(Self)
            .context("expected a canonical Discord snowflake")
    }

    pub fn read(value: &serde_json::Value) -> Result<Self> {
        Self::parse(value.as_str().context("Discord response lacks a snowflake")?)
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Channel {
    Text,
    Media,
    Forum,
    Threads,
    News,
    Restricted,
    Muted,
    Sandbox,
    Dm,
}

impl Channel {
    pub const GUILD: [Self; 8] = [
        Self::Text, Self::Media, Self::Forum, Self::Threads, Self::News,
        Self::Restricted, Self::Muted, Self::Sandbox,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Text => "e2e-text",
            Self::Media => "e2e-media",
            Self::Forum => "e2e-forum",
            Self::Threads => "e2e-threads",
            Self::News => "e2e-news",
            Self::Restricted => "e2e-restricted",
            Self::Muted => "e2e-muted",
            Self::Sandbox => "e2e-sandbox",
            Self::Dm => "counterpart-dm",
        }
    }

    pub const fn kind(self) -> u8 {
        match self {
            Self::Dm => 1,
            Self::News => 5,
            Self::Forum => 15,
            _ => 0,
        }
    }
}

pub struct Config {
    guild: Snowflake,
    user: Snowflake,
    bot: Snowflake,
    dm: Snowflake,
    access: Snowflake,
    channels: BTreeMap<Channel, Snowflake>,
}

impl Config {
    pub fn new(
        guild: Snowflake,
        user: Snowflake,
        bot: Snowflake,
        dm: Snowflake,
        access: Snowflake,
        channels: BTreeMap<Channel, Snowflake>,
    ) -> Result<Self> {
        ensure!(
            channels.len() == Channel::GUILD.len()
                && Channel::GUILD.iter().all(|c| channels.contains_key(c)),
            "the Pantheon layout is incomplete"
        );
        let known = [guild, user, bot, dm, access].into_iter().chain(channels.values().copied());
        ensure!(known.collect::<BTreeSet<_>>().len() == 13, "Pantheon pins contain duplicate snowflakes");
        Ok(Self { guild, user, bot, dm, access, channels })
    }

    pub fn read(path: &Path) -> Result<Option<Self>> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).context("cannot read e2e.toml"),
        };
        let doc = raw.parse::<DocumentMut>().ok().context("invalid e2e.toml syntax")?;
        let root = doc.as_table();
        let channels = table(root, "channels")?;
        let roles = table(root, "roles")?;
        ensure!(root.len() == 6 && channels.len() == 8 && roles.len() == 1, "unknown entries in e2e.toml");
        let pins = Channel::GUILD.into_iter()
            .map(|channel| Ok((channel, pin(channels, channel.name())?)))
            .collect::<Result<_>>()?;
        Self::new(
            pin(root, "guild_id")?, pin(root, "user_id")?, pin(root, "bot_id")?,
            pin(root, "dm_channel_id")?, pin(roles, "e2e-access")?, pins,
        ).map(Some)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let mut output = format!(
            "guild_id = \"{guild}\"\nuser_id = \"{user}\"\nbot_id = \"{bot}\"\ndm_channel_id = \"{dm}\"\n\n[roles]\ne2e-access = \"{access}\"\n\n[channels]\n",
            guild = self.guild, user = self.user, bot = self.bot, dm = self.dm, access = self.access,
        );
        for (channel, id) in &self.channels {
            use std::fmt::Write as _;
            writeln!(output, "{} = \"{id}\"", channel.name())?;
        }
        atomic_write(path, output.as_bytes())
    }

    pub const fn guild(&self) -> Snowflake { self.guild }
    pub const fn user(&self) -> Snowflake { self.user }
    pub const fn bot(&self) -> Snowflake { self.bot }
    pub const fn access(&self) -> Snowflake { self.access }

    pub fn channel(&self, channel: Channel) -> Snowflake {
        if channel == Channel::Dm { self.dm } else { self.channels[&channel] }
    }

    pub fn check_guild(&self, id: Snowflake) -> Result<()> {
        ensure!(id == self.guild, "guild is outside the pinned Pantheon scope");
        Ok(())
    }

    pub fn check_channel(&self, id: Snowflake) -> Result<()> {
        ensure!(
            id == self.dm || self.channels.values().any(|&pin| pin == id),
            "channel is outside the pinned Pantheon and counterpart DM scope"
        );
        Ok(())
    }

    pub fn check_user_write(&self, id: Snowflake, hosted: bool) -> Result<()> {
        ensure!(!hosted, "hosted MCP is read-only");
        ensure!(id == self.channel(Channel::Sandbox), "client writes require the pinned e2e-sandbox");
        Ok(())
    }
}

fn table<'a>(table: &'a Table, name: &str) -> Result<&'a Table> {
    table.get(name).and_then(toml_edit::Item::as_table).with_context(|| format!("missing e2e.toml table {name}"))
}

fn pin(table: &Table, key: &str) -> Result<Snowflake> {
    table.get(key).and_then(toml_edit::Item::as_str)
        .and_then(|raw| Snowflake::parse(raw).ok())
        .with_context(|| format!("missing or invalid e2e.toml pin {key}"))
}

pub fn directory() -> Result<PathBuf> {
    let home = env::var_os("HOME").filter(|home| !home.is_empty()).context("HOME is required")?;
    Ok(PathBuf::from(home).join(".config/discord-mcp"))
}

pub fn secret(key: &'static str) -> Result<Option<String>> {
    match env::var(key) {
        Ok(value) => {
            ensure!(!value.is_empty() && value.bytes().all(|b| (33..127).contains(&b)), "invalid {key}");
            Ok(Some(value))
        }
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => bail!("invalid {key}"),
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("output has no parent directory")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sf(n: u64) -> Snowflake { Snowflake(n) }

    fn config() -> Config {
        Config::new(
            sf(1), sf(2), sf(3), sf(4), sf(5),
            Channel::GUILD.into_iter().zip((6..=13).map(sf)).collect(),
        ).unwrap()
    }

    #[test]
    fn allowlist_limits_guild_channels_dm_and_writes() {
        let pins = config();
        assert!(pins.check_guild(sf(1)).is_ok());
        assert!(pins.check_guild(sf(2)).is_err());
        assert!(pins.check_channel(sf(4)).is_ok());
        assert!(pins.check_channel(sf(6)).is_ok());
        for outside in [1, 2, 3, 5, 14] {
            assert!(pins.check_channel(sf(outside)).is_err());
        }
        assert!(pins.check_user_write(sf(13), false).is_ok());
        for other in [4, 6, 14] {
            assert!(pins.check_user_write(sf(other), false).is_err());
        }
        assert!(pins.check_user_write(sf(13), true).is_err());
    }

    #[test]
    fn round_trip_and_fail_closed_on_alias_or_noncanonical_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e2e.toml");
        config().write(&path).unwrap();
        assert_eq!(Config::read(&path).unwrap().unwrap().channel(Channel::Sandbox), sf(13));
        let valid = fs::read_to_string(&path).unwrap();
        for invalid in [valid.replace("\"13\"", "\"4\""), valid.replace("\"13\"", "\"0013\"")] {
            fs::write(&path, invalid).unwrap();
            assert!(Config::read(&path).is_err());
        }
        for bad in ["0", "+1", "1/ack", "1?other=2", " 1", "18446744073709551616"] {
            assert!(Snowflake::parse(bad).is_err());
        }
    }
}
