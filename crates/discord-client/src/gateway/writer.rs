//! The OS lock excludes competing processes. Its separate generation record
//! is atomically replaced while locked and contains no authentication token.

use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rsa::rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
struct Generations {
    writer: u64,
    credential: u64,
    fingerprint: [u8; 32],
}

impl Generations {
    fn save(&self, dir: &Path, account: u64) -> Result<()> {
        let path = dir.join(format!("{account}.json"));
        let tmp = dir.join(format!("{account}.{:016x}.tmp", OsRng.next_u64()));
        let mut create = OpenOptions::new();
        create.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            create.mode(0o600);
        }
        let mut file = create.open(&tmp)?;
        let result = (|| -> Result<()> {
            file.write_all(&serde_json::to_vec(self)?)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)?;
            #[cfg(unix)]
            File::open(dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
}

pub(super) struct Writer {
    _lease: File,
    account: u64,
    generations: Generations,
    dir: PathBuf,
}

impl Writer {
    pub(super) fn claim(account: u64, token: &str) -> Result<Self> {
        Self::claim_in(&data_dir()?, account, token)
    }

    pub(super) fn claim_in(dir: &Path, account: u64, token: &str) -> Result<Self> {
        // Set modes only on directories/files we create. A user may also
        // keep unrelated data in the configured data directory.
        let dir = dir.join("gateway-writers");
        let mut create = DirBuilder::new();
        create.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            create.mode(0o700);
        }
        create
            .create(&dir)
            .context("could not create Gateway writer directory")?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(dir.join(format!("{account}.lock")))
            .context("could not open account writer lease")?;
        match file.try_lock() {
            Ok(()) => (),
            Err(std::fs::TryLockError::WouldBlock) => {
                bail!("another live Gateway writer owns account {account}")
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e).context("could not lock account writer");
            }
        }
        let previous = match std::fs::read(dir.join(format!("{account}.json"))) {
            Ok(bytes) => Some(
                serde_json::from_slice::<Generations>(&bytes)
                    .context("invalid account writer generations")?,
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e).context("could not read account writer generations"),
        };
        let writer = previous
            .as_ref()
            .map_or(0, |g| g.writer)
            .checked_add(1)
            .context("account writer generation exhausted")?;
        let fingerprint = Sha256::digest(token.as_bytes()).into();
        let credential = match previous {
            Some(old) if old.credential == 0 || old.credential > old.writer => {
                bail!("inconsistent account writer generations")
            }
            Some(old) if old.fingerprint == fingerprint => old.credential,
            _ => writer,
        };
        let generations = Generations {
            writer,
            credential,
            fingerprint,
        };
        generations.save(&dir, account)?;
        Ok(Self {
            _lease: file,
            account,
            generations,
            dir,
        })
    }

    /// READY renewed the same verified login. Retain its credential generation.
    pub(super) fn refresh(&mut self, token: &str) -> Result<()> {
        self.generations.fingerprint = Sha256::digest(token.as_bytes()).into();
        self.generations.save(&self.dir, self.account)
    }

    pub(super) fn generation(&self) -> u64 {
        self.generations.writer
    }

    pub(super) fn credential_generation(&self) -> u64 {
        self.generations.credential
    }

    pub(super) fn account(&self) -> u64 {
        self.account
    }
}

/// `DISCORD_MCP_DATA_DIR`, or the platform's per-user data directory.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("DISCORD_MCP_DATA_DIR").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".local/share")))
    };
    match base {
        Some(base) => Ok(base.join("discord-mcp")),
        None => bail!("no data directory; set DISCORD_MCP_DATA_DIR"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_has_one_writer_until_its_lease_drops() {
        let dir = std::env::temp_dir().join(format!("discord-mcp-writer-{}", std::process::id()));
        let mut lease = Writer::claim_in(&dir, 42, "fixture").unwrap();
        let generation = lease.generation();
        let credential = lease.credential_generation();
        assert!(Writer::claim_in(&dir, 42, "fixture").is_err());
        assert!(Writer::claim_in(&dir, 43, "other").is_ok());
        lease.refresh("renewed").unwrap();
        drop(lease);
        let next = Writer::claim_in(&dir, 42, "renewed").unwrap();
        assert_eq!(next.generation(), generation + 1);
        assert_eq!(next.credential_generation(), credential);
        drop(next);
        assert_ne!(
            Writer::claim_in(&dir, 42, "replaced")
                .unwrap()
                .credential_generation(),
            credential
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
