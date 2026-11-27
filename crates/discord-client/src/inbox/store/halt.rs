//! Persisted halts (`docs/target/HOSTS.md`, Q8). A host stops syncing for
//! these and must not retry them after a restart, an eviction or an alarm.
//! A new credential digest clears them (`Store::claim_writer`); a cooldown
//! also lapses at its `retry_at`.

use anyhow::{Result, bail};

use super::Store;
use crate::inbox::sql::Backend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HaltKind {
    /// Discord rejected the credential (REST 401, Gateway close 4004).
    Credential,
    /// Gateway or upgrade rate limit; lapses at `retry_at`.
    Cooldown,
    /// The credential belongs to another account than the configured one.
    Account,
}

impl HaltKind {
    fn name(self) -> &'static str {
        match self {
            Self::Credential => "credential",
            Self::Cooldown => "cooldown",
            Self::Account => "account",
        }
    }

    fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "credential" => Self::Credential,
            "cooldown" => Self::Cooldown,
            "account" => Self::Account,
            other => bail!("unknown halt kind {other:?}"),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Halt {
    pub kind: HaltKind,
    /// Unix ms when a cooldown lapses; 0 for halts that never lapse.
    pub retry_at: i64,
    pub reason: String,
}

impl<B: Backend> Store<B> {
    /// Record a halt, unless this writer was replaced.
    pub fn persist_halt(&self, halt: &Halt) -> Result<()> {
        self.tx(|db| {
            anyhow::ensure!(self.owns_writer(db)?, "inbox writer was replaced");
            db.query(
                "INSERT OR REPLACE INTO halt VALUES(1,?1,?2,?3)",
                &[
                    halt.kind.name().into(),
                    halt.retry_at.into(),
                    halt.reason.as_str().into(),
                ],
            )?;
            Ok(())
        })
    }

    /// The halt in force at `now_ms`. A lapsed cooldown is removed.
    pub fn active_halt(&self, now_ms: i64) -> Result<Option<Halt>> {
        self.tx(|db| {
            let rows = db.query(
                "SELECT kind,retry_at,reason FROM halt WHERE singleton=1",
                &[],
            )?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            let halt = Halt {
                kind: HaltKind::parse(row[0].text().unwrap_or_default())?,
                retry_at: row[1].int(),
                reason: row[2].string().unwrap_or_default(),
            };
            if halt.kind == HaltKind::Cooldown && halt.retry_at <= now_ms {
                db.query("DELETE FROM halt", &[])?;
                return Ok(None);
            }
            Ok(Some(halt))
        })
    }
}
