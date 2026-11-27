//! The native inbox hub: feeds gateway operations into the account's
//! SQLite store through the portable [`Tracker`] and wakes background
//! preloading when a new session starts.

use std::{
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

use tokio::sync::Notify;

use super::{
    native_db::NativeDb,
    reduce::Op,
    store::Store,
    tracker::{Tracker, View},
};

pub(crate) struct Inbox {
    dir: Mutex<Option<PathBuf>>,
    tracker: Tracker<NativeDb>,
    preload: Notify,
}

impl Inbox {
    pub fn new() -> Self {
        Self {
            dir: Mutex::default(),
            tracker: Tracker::new(),
            preload: Notify::new(),
        }
    }

    /// Starts recording gateway state into databases under `dir`.
    pub fn enable(&self, dir: PathBuf) {
        *self.dir.lock().unwrap_or_else(PoisonError::into_inner) = Some(dir);
    }

    pub fn enabled(&self) -> bool {
        self.dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    pub fn view(&self) -> View<NativeDb> {
        self.tracker.view()
    }

    /// Commits one gateway dispatch; see [`Tracker::dispatch`].
    pub fn dispatch(&self, seq: Option<u64>, ops: &[Op]) {
        if let Err(error) = self.dispatch_checkpoint(seq, ops, None) {
            tracing::warn!(target: "discord_mcp::inbox", "{error}");
        }
    }

    pub fn dispatch_checkpoint(
        &self,
        seq: Option<u64>,
        ops: &[Op],
        checkpoint: Option<&crate::gateway_protocol::SessionCheckpoint>,
    ) -> anyhow::Result<()> {
        let Some(dir) = self
            .dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return Ok(());
        };
        let outcome = self
            .tracker
            .dispatch_checkpoint(seq, ops, checkpoint, |account_id| {
                Store::new(NativeDb::open(&dir, account_id)?, account_id)
            });
        if let Some(failure) = outcome.failure {
            anyhow::bail!("{failure}");
        }
        if outcome.new_session || outcome.pending_backfill {
            self.preload.notify_one();
        }
        Ok(())
    }

    pub fn resumed(&self) {
        self.tracker.resumed();
        self.preload.notify_one();
    }

    pub fn disconnected(&self) {
        self.tracker.disconnected();
    }

    pub fn set_preloaded(&self, session: i64) {
        self.tracker.set_preloaded(session);
    }

    /// Wake for a new session, a persisted cooldown, or an expired job lease.
    pub async fn preload_requested(&self) {
        let view = self.view();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let job_deadline = view
            .live_store()
            .filter(|_| view.healthy)
            .and_then(|store| store.next_job_due(view.session).ok().flatten());
        let input = super::wake::Inputs {
            now,
            job_deadline,
            healthy: view.healthy,
            ..super::wake::Inputs::default()
        };
        if let Some(deadline) =
            super::wake::Policy::ALWAYS_ON.next_wake(&input, super::wake::Reason::Progress)
        {
            let wait = u64::try_from(deadline.saturating_sub(now)).unwrap_or(0);
            if wait > 0 {
                tokio::select! {
                    ()=self.preload.notified()=>{},
                    ()=tokio::time::sleep(std::time::Duration::from_millis(wait))=>{},
                }
            }
        } else {
            self.preload.notified().await;
        }
    }
}
