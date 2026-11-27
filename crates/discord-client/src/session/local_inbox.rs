//! Local account database management for the CLI. Maintenance uses the
//! native inbox lease and verifies the owner before reading or removing data.

use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use rsa::rand_core::{OsRng, RngCore};
use rusqlite::{Connection, OpenFlags};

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

pub fn accounts(dir: &Path) -> Result<Vec<u64>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix("inbox-")?.strip_suffix(".sqlite"))
            && let Ok(n) = id.parse::<u64>()
            && n != 0
            && id == n.to_string()
        {
            ids.push(n);
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

struct AccountFile {
    path: PathBuf,
    db: Connection,
    /// Held for writes. A read-only open proceeds without it while a running
    /// instance (stdio or `serve`) holds it: WAL lets a reader see a consistent
    /// snapshot beside the one writer (docs/target/HOSTS.md, Q2).
    _lease: Option<File>,
}

impl AccountFile {
    fn open(dir: &Path, account: u64, writable: bool) -> Result<Self> {
        ensure!(account != 0, "expected a positive account ID");
        // Resolve directory aliases such as macOS /var before asking SQLite
        // to reject a symbolic link at the database filename.
        let dir = dir.canonicalize()?;
        let path = dir.join(format!("inbox-{account}.sqlite"));
        ensure!(
            fs::symlink_metadata(&path)?.is_file(),
            "expected an account database file"
        );
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lease = options.open(dir.join(format!("inbox-{account}.lock")))?;
        let lease = match lease.try_lock() {
            Ok(()) => Some(lease),
            Err(std::fs::TryLockError::WouldBlock) if !writable => None,
            Err(std::fs::TryLockError::WouldBlock) => {
                bail!("stop the process using this account inbox before deleting it")
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e).context("could not lock the account inbox");
            }
        };
        let mode = if writable {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let db = Connection::open_with_flags(&path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        let owner: String = db.query_row("SELECT account_id FROM owner", [], |r| r.get(0))?;
        ensure!(
            owner.parse::<u64>()? == account,
            "inbox database belongs to another account"
        );
        Ok(Self {
            path,
            db,
            _lease: lease,
        })
    }
}

pub fn inspect(dir: &Path, account: u64) -> Result<String> {
    let file = AccountFile::open(dir, account, false)?;
    let (version, channels, messages): (i64, i64, i64) = file.db.query_row(
        "SELECT (SELECT value FROM meta WHERE key='schema_version'), (SELECT COUNT(*) FROM scope), (SELECT COUNT(*) FROM message)",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(format!(
        "Account {account}, schema {version}, {channels} scopes, {messages} cached messages"
    ))
}

/// Publish a complete SQLite snapshot under a new name. A failed export
/// leaves an existing destination intact and never publishes partial data.
pub fn export(dir: &Path, account: u64, destination: &Path) -> Result<()> {
    let file = AccountFile::open(dir, account, false)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let temp = parent.join(format!(".discord-mcp-{:016x}.tmp", OsRng.next_u64()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let output = options.open(&temp)?;
    let result = (|| -> Result<()> {
        file.db.execute(
            "VACUUM INTO ?1",
            [temp
                .to_str()
                .context("export directory must be valid UTF-8")?],
        )?;
        output.sync_all()?;
        fs::hard_link(&temp, destination)
            .context("could not publish the export at a new file path")?;
        Ok(())
    })();
    drop(output);
    fs::remove_file(temp)?;
    result
}

pub fn delete(dir: &Path, account: u64) -> Result<()> {
    let AccountFile { path, db, _lease } = AccountFile::open(dir, account, true)?;
    let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    ensure!(busy == 0, "inbox has active SQLite readers");
    db.close().map_err(|(_, e)| e)?;
    for suffix in ["wal", "shm", "journal"] {
        let sidecar = path.with_extension(format!("sqlite-{suffix}"));
        match fs::remove_file(sidecar) {
            Ok(()) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    fs::remove_file(path)?;
    // Keep the lock file itself. Racing processes must lock the same inode.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{native_db::NativeDb, store::Store};

    #[test]
    fn export_and_delete_only_the_selected_idle_account() {
        let dir = std::env::temp_dir().join(format!("discord-inbox-cli-{}", OsRng.next_u64()));
        let writer = Store::new(NativeDb::open(&dir, 42).unwrap(), 42).unwrap();
        drop(Store::new(NativeDb::open(&dir, 43).unwrap(), 43).unwrap());
        assert_eq!(accounts(&dir).unwrap(), [42, 43]);
        // While the writer runs, reads and exports work and deletion is refused.
        assert!(delete(&dir, 42).is_err());
        assert!(inspect(&dir, 42).unwrap().contains("0 cached messages"));
        let live = dir.join("live-export.sqlite");
        export(&dir, 42, &live).unwrap();
        drop(writer);
        assert!(inspect(&dir, 42).unwrap().contains("0 cached messages"));
        let backup = dir.join("export.sqlite");
        export(&dir, 42, &backup).unwrap();
        assert!(export(&dir, 43, &backup).is_err());
        delete(&dir, 42).unwrap();
        assert_eq!(accounts(&dir).unwrap(), [43]);
        let db = Connection::open(&backup).unwrap();
        let owner: String = db
            .query_row("SELECT account_id FROM owner", [], |r| r.get(0))
            .unwrap();
        assert_eq!(owner.parse::<u64>().unwrap(), 42);
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
}
