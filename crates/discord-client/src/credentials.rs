//! The Discord token lives in the OS credential store (macOS Keychain, Windows
//! Credential Manager, Secret Service on Linux). `DISCORD_TOKEN` overrides it,
//! for CI or hosts without a keyring.

use anyhow::{Context, Result, bail};
use keyring::{Entry, Error};
use tokio::sync::watch;

/// Overrides the stored token when set.
const ENV_VAR: &str = "DISCORD_TOKEN";
const SERVICE: &str = "discord-mcp";
const ACCOUNT: &str = "token";

fn entry() -> Result<Entry> {
    Entry::new(SERVICE, ACCOUNT).context("could not open the OS credential store")
}

fn load_saved_token() -> Result<Option<String>> {
    if let Ok(token) = std::env::var(ENV_VAR)
        && !token.trim().is_empty()
    {
        return clean(&token).map(Some);
    }
    match entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(e).context("could not read the token from the OS credential store"),
    }
}

fn store(token: &str) -> Result<()> {
    entry()?
        .set_password(token)
        .context("could not save the token to the OS credential store")
}

pub fn clear_saved_login() -> Result<()> {
    match entry()?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(e).context("could not remove the token from the OS credential store"),
    }
}

/// Accepts a token as copied from browser devtools, with or without quotes.
pub(crate) fn clean(token: &str) -> Result<String> {
    let token = token.trim().trim_matches(['"', '\'']).trim();
    if token.is_empty() || token.contains(char::is_whitespace) {
        bail!("that doesn't look like a Discord token");
    }
    Ok(token.to_owned())
}

pub(crate) struct Credentials {
    token: watch::Sender<Option<String>>,
}

impl Credentials {
    pub fn load() -> Result<Self> {
        Ok(Self {
            token: watch::Sender::new(load_saved_token()?),
        })
    }

    pub fn has_token(&self) -> bool {
        self.token.borrow().is_some()
    }

    pub fn current(&self) -> Option<String> {
        self.token.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<String>> {
        self.token.subscribe()
    }

    pub fn save_login(&self, token: String) {
        if let Err(e) = store(&token) {
            tracing::warn!(target: "discord_mcp::login", "{e:#}; the login will only last until the server exits");
        }
        self.token.send_replace(Some(token));
    }

    pub fn refresh(&self, token: &str) {
        if let Err(e) = store(token) {
            tracing::warn!(target: "discord_mcp::gateway", "{e:#}");
        }
        self.token.send_replace(Some(token.to_owned()));
    }

    /// Drops a rejected token only if it has not already been replaced.
    pub fn reject(&self, rejected: &str) {
        let forgot = self.token.send_if_modified(|current| {
            let is_rejected = current.as_deref() == Some(rejected);
            if is_rejected {
                *current = None;
            }
            is_rejected
        });
        // An environment override says nothing about the stored login.
        if forgot
            && std::env::var_os(ENV_VAR).is_none()
            && let Err(e) = clear_saved_login()
        {
            tracing::warn!(target: "discord_mcp::discord", "{e:#}");
        }
    }
}
