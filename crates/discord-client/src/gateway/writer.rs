//! Owns the process-local projection writer for a verified account. SQLite
//! additionally holds its existing per-account file lock across processes.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

use anyhow::{Result, bail};

#[derive(Default)]
struct Writers {
    next_generation: u64,
    current: HashMap<u64, u64>,
}

static WRITERS: LazyLock<Mutex<Writers>> = LazyLock::new(Mutex::default);

fn writers() -> MutexGuard<'static, Writers> {
    WRITERS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct Writer {
    account: u64,
    generation: u64,
}

impl Writer {
    pub(super) fn claim(account: u64) -> Result<Self> {
        let mut writers = writers();
        if writers.current.contains_key(&account) {
            bail!("another live Gateway writer owns account {account}");
        }
        writers.next_generation += 1;
        let generation = writers.next_generation;
        writers.current.insert(account, generation);
        Ok(Self {
            account,
            generation,
        })
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn account(&self) -> u64 {
        self.account
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let mut writers = writers();
        if writers.current.get(&self.account) == Some(&self.generation) {
            writers.current.remove(&self.account);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_has_one_writer_until_its_lease_drops() {
        let lease = Writer::claim(42).unwrap();
        let generation = lease.generation;
        assert!(Writer::claim(42).is_err());
        drop(lease);
        assert!(Writer::claim(42).unwrap().generation > generation);
    }
}
