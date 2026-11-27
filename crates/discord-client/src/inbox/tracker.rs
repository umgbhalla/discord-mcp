//! Which store and session the inbox trusts: commits gateway operations,
//! ignores replayed sequences, and stops vouching for cached access on a
//! sequence gap or a dropped connection until READY or a resume.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Result;

use super::{
    reduce::Op,
    sql::Backend,
    store::{ScopeRow, Store},
};

/// What the inbox trusted at one instant.
pub struct View<B> {
    pub store: Option<Arc<Store<B>>>,
    /// Store session of the current gateway session; 0 before READY.
    pub session: i64,
    /// Connected, READY or resumed, and no sequence gap since.
    pub healthy: bool,
    /// Recent mentions were fetched in this session.
    pub preloaded: bool,
    /// Why the store couldn't be opened.
    pub unavailable: Option<String>,
}

impl<B> Clone for View<B> {
    fn clone(&self) -> Self {
        Self {
            store: self.store.clone(),
            session: self.session,
            healthy: self.healthy,
            preloaded: self.preloaded,
            unavailable: self.unavailable.clone(),
        }
    }
}

impl<B> View<B> {
    /// Whether the scope's access was stated by the live, healthy session.
    pub fn verified(&self, scope: &ScopeRow) -> bool {
        self.healthy && self.session != 0 && scope.session == self.session
    }

    /// Whether an in-flight read still belongs to the same verified account.
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.session == other.session
            && self.healthy == other.healthy
            && match (&self.store, &other.store) {
                (Some(first), Some(next)) => Arc::ptr_eq(first, next),
                (None, None) => true,
                _ => false,
            }
    }

    /// The store, once a session has been established in it.
    pub fn live_store(&self) -> Option<&Arc<Store<B>>> {
        self.store.as_ref().filter(|_| self.session != 0)
    }
}

/// What a dispatch changed for the host.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Dispatched {
    /// READY established a new session: time to preload.
    pub new_session: bool,
    /// A message delta queued repair work in this session.
    pub pending_backfill: bool,
    /// The dispatch could not be committed; the session is no longer trusted.
    pub failure: Option<String>,
}

struct Current<B> {
    store: Option<Arc<Store<B>>>,
    account_id: Option<u64>,
    session: i64,
    healthy: bool,
    last_seq: Option<u64>,
    preloaded: bool,
    unavailable: Option<String>,
}

pub struct Tracker<B> {
    current: Mutex<Current<B>>,
}

impl<B: Backend> Default for Tracker<B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: Backend> Tracker<B> {
    pub fn new() -> Self {
        Self {
            current: Mutex::new(Current {
                store: None,
                account_id: None,
                session: 0,
                healthy: false,
                last_seq: None,
                preloaded: false,
                unavailable: None,
            }),
        }
    }

    fn current(&self) -> MutexGuard<'_, Current<B>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Attach the claimed store while its persisted access is unverified.
    /// A successful RESUMED dispatch re-enables reads after replay finishes.
    pub fn attach(
        &self,
        store: Store<B>,
        account: u64,
        credential: u64,
        writer: u64,
    ) -> Result<Option<(crate::gateway_protocol::GatewaySession, crate::inbox::State)>> {
        let mut current = self.current();
        current.account_id = Some(account);
        current.store = Some(Arc::new(store));
        Self::restore_committed(&mut current, credential, writer)
    }

    /// Reload the checkpoint and the matching projection after a failed dispatch.
    /// Reads remain unverified until Discord accepts Resume and replay completes.
    pub fn recover(
        &self,
        credential: u64,
        writer: u64,
    ) -> Result<Option<(crate::gateway_protocol::GatewaySession, crate::inbox::State)>> {
        Self::restore_committed(&mut self.current(), credential, writer)
    }

    fn restore_committed(
        current: &mut Current<B>,
        credential: u64,
        writer: u64,
    ) -> Result<Option<(crate::gateway_protocol::GatewaySession, crate::inbox::State)>> {
        current.session = 0;
        current.healthy = false;
        current.preloaded = false;
        current.last_seq = None;
        current.unavailable = None;
        let (Some(account), Some(store)) = (current.account_id, &current.store) else {
            return Ok(None);
        };
        if let Some((session, checkpoint, reducer)) = store.resume_state()?
            && let Some(gateway) = crate::gateway_protocol::GatewaySession::restore(
                checkpoint, account, credential, writer,
            )
        {
            current.session = session;
            current.last_seq = gateway.sequence();
            return Ok(Some((gateway, reducer)));
        }
        Ok(None)
    }

    pub fn view(&self) -> View<B> {
        let current = self.current();
        View {
            store: current.store.clone(),
            session: current.session,
            healthy: current.healthy,
            preloaded: current.preloaded,
            unavailable: current.unavailable.clone(),
        }
    }

    /// Commits one gateway dispatch. Duplicates of an applied sequence are
    /// ignored; a skipped sequence marks the session unhealthy until the
    /// next READY. READY for another account switches stores, opened with
    /// `open`, which may refuse an account the host isn't configured for.
    pub fn dispatch(
        &self,
        seq: Option<u64>,
        ops: &[Op],
        open: impl FnOnce(u64) -> Result<Store<B>>,
    ) -> Dispatched {
        self.dispatch_checkpoint(seq, ops, None, open)
    }

    pub fn dispatch_checkpoint(
        &self,
        seq: Option<u64>,
        ops: &[Op],
        checkpoint: Option<&crate::gateway_protocol::SessionCheckpoint>,
        open: impl FnOnce(u64) -> Result<Store<B>>,
    ) -> Dispatched {
        let mut current = self.current();
        let baseline = match ops.first() {
            Some(Op::Baseline { account_id }) => Some(account_id.parse::<u64>().unwrap_or(0)),
            _ => None,
        };
        let mut outcome = Dispatched::default();
        if baseline == Some(0) {
            current.healthy = false;
            outcome.failure = Some("READY contained an invalid account ID".into());
            return outcome;
        }
        if baseline.is_none()
            && let Some(seq) = seq
        {
            match current.last_seq {
                Some(last) if seq <= last => return outcome,
                Some(last) if last.checked_add(1) != Some(seq) => {
                    current.healthy = false;
                    outcome.failure = Some(format!("gateway sequence gap {last} -> {seq}"));
                    return outcome;
                }
                _ => {}
            }
        }
        if let Some(account_id) = baseline
            && (current.account_id != Some(account_id) || current.store.is_none())
        {
            current.store = None;
            current.session = 0;
            current.account_id = Some(account_id);
            match open(account_id) {
                Ok(store) => {
                    current.store = Some(Arc::new(store));
                    current.unavailable = None;
                }
                Err(e) => {
                    current.healthy = false;
                    current.unavailable = Some(format!("{e:#}"));
                    outcome.failure.clone_from(&current.unavailable);
                }
            }
        }
        let Some(store) = current.store.clone() else {
            return outcome;
        };
        match store.commit(current.session, ops, seq, checkpoint) {
            Ok(session) if baseline.is_some() => {
                current.last_seq = seq;
                current.session = session;
                current.healthy = true;
                current.preloaded = false;
                outcome.new_session = true;
            }
            Ok(_) => {
                current.last_seq = seq.or(current.last_seq);
                if ops.iter().any(|op| {
                    matches!(
                        op,
                        Op::Reaction { .. } | Op::PollVote { .. } | Op::MessagePatch { .. }
                    )
                }) {
                    outcome.pending_backfill =
                        store.next_job_due(current.session).ok().flatten().is_some();
                }
            }
            Err(e) => {
                current.healthy = false;
                outcome.failure = Some(format!("inbox commit failed: {e:#}"));
            }
        }
        outcome
    }

    /// The session resumed without loss.
    pub fn resumed(&self) {
        let mut current = self.current();
        if current.session != 0 {
            current.healthy = true;
        }
    }

    /// The connection dropped: cached access can't be trusted until READY
    /// or a resume.
    pub fn disconnected(&self) {
        self.current().healthy = false;
    }

    pub fn set_preloaded(&self, session: i64) {
        let mut current = self.current();
        if current.session == session {
            current.preloaded = true;
        }
    }
}
