//! The Discord token lives in the OS credential store (macOS Keychain, Windows
//! Credential Manager, Secret Service on Linux). `DISCORD_TOKEN` overrides it,
//! for CI or hosts without a keyring.

use std::{
    fs::{DirBuilder, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, Result, bail};
use keyring::{Entry, Error};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

/// Overrides the stored token when set.
const ENV_VAR: &str = "DISCORD_TOKEN";
const SERVICE: &str = "discord-mcp";
const ACCOUNT: &str = "token";

fn profile_account(profile: Option<&str>) -> Result<String> {
    let env;
    let name = if let Some(name) = profile {
        name
    } else {
        env = match std::env::var("DISCORD_MCP_PROFILE") {
            Ok(name) => name,
            Err(std::env::VarError::NotPresent) => String::new(),
            Err(e) => return Err(e).context("invalid DISCORD_MCP_PROFILE"),
        };
        &env
    };
    if name.is_empty() || name == "default" {
        return Ok(ACCOUNT.to_owned());
    }
    if name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        bail!("profile names must be up to 64 ASCII letters, digits, dots, underscores or hyphens");
    }
    Ok(format!("{ACCOUNT}:{name}"))
}

fn entry(account: &str) -> Result<Entry> {
    Entry::new(SERVICE, account).context("could not open the OS credential store")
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

fn load_saved_token(account: &str) -> Result<Option<String>> {
    match entry(account)?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(e).context("could not read the token from the OS credential store"),
    }
}

fn store(account: &str, token: &str) -> Result<()> {
    entry(account)?
        .set_password(token)
        .context("could not save the token to the OS credential store")
}

pub fn clear_saved_login() -> Result<()> {
    clear_profile_login(None)
}

pub fn clear_profile_login(profile: Option<&str>) -> Result<()> {
    clear(&profile_account(profile)?)
}

fn clear(account: &str) -> Result<()> {
    match entry(account)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(e).context("could not remove the token from the OS credential store"),
    }
}

/// Accepts a token as copied from browser devtools, with or without quotes.
pub(crate) fn clean(token: &str) -> Result<String> {
    let token = token.trim().trim_matches(['"', '\'']).trim();
    if token
        .split_once(' ')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("bot"))
    {
        bail!(
            "this account client requires a user token; bot credentials cannot access personal read state or user login sessions"
        );
    }
    if token.is_empty() || !token.bytes().all(|c| c.is_ascii_graphic()) {
        bail!("that doesn't look like a Discord token");
    }
    Ok(token.to_owned())
}

// The environment belongs to the launching process. Remember a confirmed
// rejection by digest so a restart with the same override stays logged out.
enum Source {
    Keychain(String),
    Environment(Option<PathBuf>),
}

fn rejection_marker(dir: &Path, token: &str) -> PathBuf {
    dir.join(format!("{:x}", Sha256::digest(token.as_bytes())))
}

fn provisioned_token(dir: Option<&Path>, token: String) -> Result<Option<String>> {
    if let Some(dir) = dir
        && rejection_marker(dir, &token)
            .try_exists()
            .context("could not read the DISCORD_TOKEN rejection record")?
    {
        tracing::warn!(target: "discord_mcp::login", "Discord rejected this DISCORD_TOKEN. Replace or unset it.");
        return Ok(None);
    }
    Ok(Some(token))
}

fn record_rejection(dir: &Path, token: &str) -> Result<()> {
    let mut create = DirBuilder::new();
    create.recursive(true);
    let mut file = OpenOptions::new();
    file.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        create.mode(0o700);
        file.mode(0o600);
    }
    create
        .create(dir)
        .context("could not create the credential rejection directory")?;
    match file.open(rejection_marker(dir, token)) {
        Ok(marker) => {
            marker.sync_all()?;
            #[cfg(unix)]
            std::fs::File::open(dir)?.sync_all()?;
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e).context("could not persist the rejected DISCORD_TOKEN"),
    }
}

pub(crate) struct Credentials {
    token: watch::Sender<Option<String>>,
    source: Source,
    generation: Mutex<u64>,
    invalidate_gateway: Box<dyn Fn() + Send + Sync>,
}

impl Credentials {
    pub fn load(
        profile: Option<&str>,
        invalidate_gateway: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let (source, token) = match env_token() {
            Ok(Some(token)) => {
                let dir = crate::data_dir()
                    .ok()
                    .map(|p| p.join("rejected-credentials"));
                let active = provisioned_token(dir.as_deref(), token)?;
                (Source::Environment(dir), active)
            }
            Ok(None) => {
                let account = profile_account(profile)?;
                let token = load_saved_token(&account)?;
                (Source::Keychain(account), token)
            }
            Err(error) => {
                tracing::warn!(target: "discord_mcp::login", "{error:#}; replace or unset DISCORD_TOKEN");
                (Source::Environment(None), None)
            }
        };
        Ok(Self {
            token: watch::Sender::new(token),
            source,
            generation: Mutex::new(0),
            invalidate_gateway: Box::new(invalidate_gateway),
        })
    }

    #[cfg(test)]
    pub fn fixture(token: &str) -> Self {
        Self {
            token: watch::Sender::new(Some(token.to_owned())),
            source: Source::Environment(None),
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
        let token = self.current();
        (*generation, token)
    }

    /// Serialize a dispatch with credential replacement and rejection.
    pub fn with_generation<T>(&self, expected: u64, apply: impl FnOnce() -> T) -> Option<T> {
        let generation = self.generation();
        let result = (*generation == expected).then(apply);
        drop(generation);
        result
    }

    /// A pending read may wake on READY for a replacement account. Only
    /// return its data to the caller that started it under the same login.
    pub async fn read_for_login<T>(&self, read: impl Future<Output = Result<T>>) -> Result<T> {
        let expected = *self.generation();
        let value = read.await?;
        self.with_generation(expected, || value)
            .context("Discord login changed during the request")
    }

    pub fn begin_login(&self) -> Result<u64> {
        self.login_account()?;
        Ok(*self.generation())
    }

    fn login_account(&self) -> Result<&str> {
        match &self.source {
            Source::Keychain(account) => Ok(account),
            Source::Environment(_) => {
                bail!("DISCORD_TOKEN supplies this login. Replace or unset it before logging in.")
            }
        }
    }

    pub async fn finish_login(
        &self,
        transport: &crate::transport::Transport,
        generation: u64,
        token: String,
    ) -> Result<String> {
        let username = transport
            .validate_token(&token)
            .await
            .context("could not verify the new token")?;
        self.save_login(generation, token)?;
        Ok(username)
    }

    pub fn save_login(&self, expected: u64, token: String) -> Result<()> {
        let account = self.login_account()?;
        let mut generation = self.generation();
        if *generation != expected {
            drop(generation);
            bail!("login changed while waiting for Discord; start a new login");
        }
        store(account, &token)?;
        *generation += 1;
        (self.invalidate_gateway)();
        self.token.send_replace(Some(token));
        drop(generation);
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
        let stored = match &self.source {
            Source::Keychain(account) => refresh_saved(account, previous, token),
            Source::Environment(_) => Ok(()),
        };
        self.token.send_replace(Some(token.to_owned()));
        drop(generation);
        if let Err(e) = stored {
            tracing::warn!(target: "discord_mcp::gateway", "refreshed login is in memory only: {e:#}");
        }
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
        let result = if self.token.borrow().as_deref() == Some(token) {
            self.forget(&mut generation, token)
        } else {
            Ok(())
        };
        drop(generation);
        result
    }

    pub fn reject_generation(&self, rejected: u64) {
        let mut generation = self.generation();
        if *generation != rejected {
            return;
        }
        let result = self
            .current()
            .map(|token| self.forget(&mut generation, &token));
        drop(generation);
        if let Some(Err(e)) = result {
            tracing::warn!(target: "discord_mcp::discord", "{e:#}");
        }
    }

    fn forget(&self, generation: &mut u64, token: &str) -> Result<()> {
        *generation += 1;
        (self.invalidate_gateway)();
        self.token.send_replace(None);
        match &self.source {
            Source::Keychain(account) => remove_if_saved(account, token),
            Source::Environment(Some(dir)) => record_rejection(dir, token),
            Source::Environment(None) => bail!(
                "rejected DISCORD_TOKEN in memory. Unset it or configure a persistent DISCORD_MCP_DATA_DIR"
            ),
        }
    }
}

fn refresh_saved(account: &str, previous: &str, token: &str) -> Result<()> {
    if load_saved_token(account)?.as_deref() == Some(previous) {
        store(account, token)?;
    }
    Ok(())
}

fn remove_if_saved(account: &str, token: &str) -> Result<()> {
    if load_saved_token(account)?.as_deref() == Some(token) {
        clear(account)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provisioned_credentials_must_fit_a_user_authorization_header() {
        assert_eq!(clean("  'fixture' ").unwrap(), "fixture");
        for bad in ["", "a b", "a\0b", "a\u{7f}", "é", "bot fixture"] {
            assert!(clean(bad).is_err());
        }
    }

    #[test]
    fn explicit_profiles_keep_default_compatibility() {
        assert_eq!(profile_account(Some("default")).unwrap(), "token");
        assert_eq!(profile_account(Some("office")).unwrap(), "token:office");
        assert!(profile_account(Some("a/b")).is_err());
    }

    #[test]
    fn an_old_login_cannot_replace_the_current_profile() {
        let mut creds = Credentials::fixture("old");
        creds.source = Source::Keychain("fixture".to_owned());
        let login = creds.begin_login().unwrap();
        *creds.generation() += 1;
        assert!(creds.save_login(login, "late".into()).is_err());
        assert_eq!(creds.current().as_deref(), Some("old"));
    }

    #[tokio::test]
    async fn a_waiting_read_cannot_return_data_for_a_replacement_login() {
        let creds = Credentials::fixture("first");
        let result = creds
            .read_for_login(async {
                creds.reject("first");
                creds.token.send_replace(Some("second".to_owned()));
                Ok("second account data")
            })
            .await;
        assert!(result.unwrap_err().to_string().contains("login changed"));
        assert_eq!(creds.read_for_login(async { Ok(42) }).await.unwrap(), 42);
    }

    #[test]
    fn restart_suppresses_only_the_rejected_environment_credential() {
        let dir = std::env::temp_dir().join(format!("discord-rejection-{}", std::process::id()));
        let mut creds = Credentials::fixture("fixture");
        creds.source = Source::Environment(Some(dir.clone()));
        creds.reject("obsolete");
        assert!(!dir.exists());
        creds.revoke("fixture").unwrap();
        drop(creds);
        assert_eq!(
            provisioned_token(Some(&dir), "fixture".into()).unwrap(),
            None
        );
        assert_eq!(
            provisioned_token(Some(&dir), "replacement".into())
                .unwrap()
                .as_deref(),
            Some("replacement")
        );
        let marker = rejection_marker(&dir, "fixture");
        assert!(
            !marker
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("fixture")
        );
        assert_eq!(std::fs::metadata(marker).unwrap().len(), 0);
        std::fs::remove_dir_all(dir).unwrap();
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
