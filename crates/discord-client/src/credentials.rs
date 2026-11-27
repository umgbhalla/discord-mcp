//! The Discord token lives in the OS credential store (macOS Keychain, Windows
//! Credential Manager, Secret Service on Linux). `DISCORD_TOKEN` overrides it,
//! for CI or hosts without a keyring.

use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, bail};
use keyring::{Entry, Error};
use tokio::sync::watch;

/// Overrides the stored token when set.
const ENV_VAR: &str = "DISCORD_TOKEN";
const SERVICE: &str = "discord-mcp";
const ACCOUNT: &str = "token";

fn entry() -> Result<Entry> {
    let account = match std::env::var("DISCORD_MCP_PROFILE") {
        Ok(name) if !name.is_empty() && name != "default" => {
            if name.len() > 64
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            {
                bail!(
                    "DISCORD_MCP_PROFILE must be up to 64 ASCII letters, digits, dots, underscores or hyphens"
                );
            }
            format!("{ACCOUNT}:{name}")
        }
        Err(std::env::VarError::NotUnicode(_)) => bail!("invalid DISCORD_MCP_PROFILE"),
        _ => ACCOUNT.to_owned(),
    };
    Entry::new(SERVICE, &account).context("could not open the OS credential store")
}

fn env_token() -> Result<Option<String>> {
    match std::env::var(ENV_VAR) {
        Ok(value) if !value.trim().is_empty() => {
            clean(&value).map(Some).context("invalid DISCORD_TOKEN")
        }
        Err(std::env::VarError::NotUnicode(_)) => bail!("DISCORD_TOKEN is not valid Unicode"),
        _ => Ok(None),
    }
}

fn load_saved_token() -> Result<Option<String>> {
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
    if token.starts_with("Bot ") {
        bail!(
            "this account client requires a user token; bot credentials cannot access personal read state or user login sessions"
        );
    }
    if token.is_empty() || token.contains(char::is_whitespace) {
        bail!("that doesn't look like a Discord token");
    }
    Ok(token.to_owned())
}

pub(crate) struct Credentials {
    token: watch::Sender<Option<String>>,
    from_env: bool,
    generation: Mutex<u64>,
    invalidate_gateway: Box<dyn Fn() + Send + Sync>,
}

impl Credentials {
    pub fn load(invalidate_gateway: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let (from_env, token) = match env_token() {
            Ok(Some(token)) => (true, Some(token)),
            Ok(None) => (false, load_saved_token()?),
            Err(error) => {
                tracing::warn!(target: "discord_mcp::login", "{error:#}; replace or unset DISCORD_TOKEN");
                (true, None)
            }
        };
        Ok(Self {
            token: watch::Sender::new(token),
            from_env,
            generation: Mutex::new(0),
            invalidate_gateway: Box::new(invalidate_gateway),
        })
    }

    #[cfg(test)]
    pub fn fixture(token: &str) -> Self {
        Self {
            token: watch::Sender::new(Some(token.to_owned())),
            from_env: true,
            generation: Mutex::new(0),
            invalidate_gateway: Box::new(|| {}),
        }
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

    fn generation(&self) -> MutexGuard<'_, u64> {
        self.generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> (u64, Option<String>) {
        let generation = self.generation();
        (*generation, self.current())
    }

    /// Serialize a dispatch with credential replacement and rejection.
    pub fn with_generation<T>(&self, expected: u64, apply: impl FnOnce() -> T) -> Option<T> {
        let generation = self.generation();
        (*generation == expected).then(apply)
    }

    pub fn begin_login(&self) -> Result<u64> {
        if self.from_env {
            bail!("DISCORD_TOKEN supplies this login. Replace or unset it before logging in.");
        }
        Ok(*self.generation())
    }

    pub fn save_login(&self, expected: u64, token: String) -> Result<()> {
        self.begin_login()?;
        let mut generation = self.generation();
        if *generation != expected {
            bail!("login changed while waiting for Discord; start a new login");
        }
        store(&token)?;
        *generation += 1;
        (self.invalidate_gateway)();
        self.token.send_replace(Some(token));
        Ok(())
    }

    /// Only the socket using the current credential can rotate its token.
    pub fn refresh(&self, expected: u64, previous: &str, token: &str) -> bool {
        let generation = self.generation();
        if *generation != expected || self.token.borrow().as_deref() != Some(previous) {
            return false;
        }
        if clean(token).as_deref().ok() != Some(token) {
            return false;
        }
        if !self.from_env
            && let Err(e) = refresh_saved(previous, token)
        {
            tracing::warn!(target: "discord_mcp::gateway", "refreshed login is in memory only: {e:#}");
        }
        self.token.send_replace(Some(token.to_owned()));
        true
    }

    /// Drops a rejected token only if it has not already been replaced.
    pub fn reject(&self, rejected: &str) {
        if let Err(e) = self.revoke(rejected) {
            tracing::warn!(target: "discord_mcp::discord", "{e:#}");
        }
    }

    pub fn revoke(&self, token: &str) -> Result<()> {
        let mut generation = self.generation();
        if self.token.borrow().as_deref() == Some(token) {
            self.forget(&mut generation, token)?;
        }
        Ok(())
    }

    pub fn reject_generation(&self, rejected: u64) {
        let mut generation = self.generation();
        if *generation == rejected
            && let Some(token) = self.current()
            && let Err(e) = self.forget(&mut generation, &token)
        {
            tracing::warn!(target: "discord_mcp::discord", "{e:#}");
        }
    }

    fn forget(&self, generation: &mut u64, token: &str) -> Result<()> {
        *generation += 1;
        (self.invalidate_gateway)();
        self.token.send_replace(None);
        if !self.from_env {
            remove_if_saved(token)?;
        }
        Ok(())
    }
}

fn refresh_saved(previous: &str, token: &str) -> Result<()> {
    if load_saved_token()?.as_deref() == Some(previous) {
        store(token)?;
    }
    Ok(())
}

fn remove_if_saved(token: &str) -> Result<()> {
    if load_saved_token()?.as_deref() == Some(token) {
        clear_saved_login()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_login_cannot_replace_the_current_profile() {
        let mut creds = Credentials::fixture("old");
        creds.from_env = false;
        let login = creds.begin_login().unwrap();
        *creds.generation() += 1;
        assert!(creds.save_login(login, "late".into()).is_err());
        assert_eq!(creds.current().as_deref(), Some("old"));
    }

    #[test]
    fn rejected_env_token_fences_the_old_socket_and_leaves_keychain_alone() {
        let creds = Credentials::fixture("old");
        assert!(!creds.refresh(0, "old", " "));
        assert!(creds.refresh(0, "old", "rotated"));
        creds.reject("old");
        assert_eq!(creds.current().as_deref(), Some("rotated"));
        creds.reject_generation(0);
        assert_eq!(creds.snapshot(), (1, None));
        assert!(!creds.refresh(0, "rotated", "stale"));
        assert!(creds.with_generation(0, || ()).is_none());
    }
}
