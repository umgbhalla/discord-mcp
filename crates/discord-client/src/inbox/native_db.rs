//! The native SQLite backend: one file per account, readable only by the
//! user, written by one process at a time.

use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::{Mutex, PoisonError},
};

use anyhow::{Context, Result};
use rusqlite::{Connection, types::Value as SqlValue};

use super::sql::{Arg, Backend, Db, Row};

pub struct NativeDb {
    db: Mutex<Connection>,
    /// Held for the database's lifetime: one writing process per account.
    _lock: Option<File>,
}

impl NativeDb {
    /// Opens or creates `inbox-<account>.sqlite` under `dir`. Fails if
    /// another process holds it.
    pub fn open(dir: &Path, account_id: u64) -> Result<Self> {
        create_private_dir(dir)?;
        let lock = private_file(&dir.join(format!("inbox-{account_id}.lock")))?;
        lock.try_lock().map_err(|_| {
            anyhow::anyhow!("another discord-mcp process is using the inbox for this account")
        })?;
        let path = dir.join(format!("inbox-{account_id}.sqlite"));
        drop(private_file(&path)?);
        let db = Connection::open(&path)
            .with_context(|| format!("could not open {}", path.display()))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;",
        )?;
        Ok(Self {
            db: Mutex::new(db),
            _lock: Some(lock),
        })
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Self> {
        Ok(Self {
            db: Mutex::new(Connection::open_in_memory()?),
            _lock: None,
        })
    }
}

impl Backend for NativeDb {
    fn transaction(&self, work: &mut dyn FnMut(&mut dyn Db) -> Result<()>) -> Result<()> {
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        let mut tx = Tx(db.transaction()?);
        work(&mut tx)?;
        tx.0.commit()?;
        Ok(())
    }
}

struct Tx<'a>(rusqlite::Transaction<'a>);

impl Db for Tx<'_> {
    fn query(&mut self, sql: &str, args: &[Arg]) -> Result<Vec<Row>> {
        let mut statement = self.0.prepare_cached(sql)?;
        let params = rusqlite::params_from_iter(args.iter().map(|a| match a {
            Arg::Int(i) => SqlValue::Integer(*i),
            Arg::Text(t) => SqlValue::Text(t.clone()),
            Arg::Null => SqlValue::Null,
        }));
        let columns = statement.column_count();
        let mut rows = statement.query(params)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mut values = Vec::with_capacity(columns);
            for i in 0..columns {
                values.push(match row.get::<_, SqlValue>(i)? {
                    SqlValue::Integer(i) => Arg::Int(i),
                    SqlValue::Text(t) => Arg::Text(t),
                    // Not stored by the inbox; reads as text or nothing.
                    SqlValue::Real(f) => Arg::Text(f.to_string()),
                    SqlValue::Blob(_) | SqlValue::Null => Arg::Null,
                });
            }
            out.push(values);
        }
        Ok(out)
    }
}

fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens (creating) a file only the current user can read.
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .with_context(|| format!("could not open {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::store::Store;

    #[test]
    fn one_writer_per_account_and_no_foreign_or_newer_data() {
        let dir = std::env::temp_dir().join(format!("discord-mcp-db-{}", std::process::id()));
        let held = Store::new(NativeDb::open(&dir, 1).unwrap(), 1).unwrap();
        assert!(
            NativeDb::open(&dir, 1).is_err(),
            "a second writer must be refused"
        );
        drop(held);
        let path = dir.join("inbox-1.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute_batch("UPDATE owner SET account_id = '00000000000000000002'")
            .unwrap();
        assert!(Store::new(NativeDb::open(&dir, 1).unwrap(), 1).is_err());
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "UPDATE owner SET account_id = '00000000000000000001';
                 UPDATE meta SET value = 99 WHERE key = 'schema_version'",
            )
            .unwrap();
        assert!(Store::new(NativeDb::open(&dir, 1).unwrap(), 1).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
