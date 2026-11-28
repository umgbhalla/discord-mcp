//! `AccountInbox`: the remote inbox of one configured Discord account. It
//! runs the same reducer, store and read operations as native stdio over
//! this object's SQLite storage, with a gateway session that stays open
//! while requests keep arriving and closes after an idle window.
//!
//! The object only reads: its host exposes no send, edit or acknowledgement,
//! and the gateway connection never acknowledges a channel.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use crate::discord::DiscordNetwork;
use discord_client::{
    gateway_driver::{Action, Driver, Identity},
    gateway_protocol::{GatewaySession, GatewaySupervisor, Sequence},
    inbox::wake::{Inputs, Policy, Reason},
    inbox::{
        State as Reducer,
        model::{HistoryQuery, InboxQuery, SearchQuery},
        read::{self, Host, Raw},
        sql::{Arg, Backend, Db, Row},
        store::{Halt, HaltKind, Store},
        tracker::{Tracker, View},
    },
    platform::{Credential, CredentialChange, CredentialWatch, Scheduler, token_digest},
    snowflake_at,
};
use discord_mcp_server::contract;
use futures::future::{Either, select};
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue, closure::ScopedClosure};
use worker::{
    Delay, DurableObject, Env, Request, Response, Result, SqlStorage, SqlStorageValue, State,
    durable_object, wasm_bindgen_futures::spawn_local,
};
/// The account object is on demand: active after a request, idle after.
const POLICY: Policy = Policy::ON_DEMAND;
/// At most this many Gateway sessions per window, whatever the cause.
const SESSION_CAP: usize = 3;
const SESSION_WINDOW_MS: i64 = 600_000;
/// Spacing after a session that ended before becoming healthy.
const REFUSED_SPACING_MS: i64 = 30_000;

/// The production policy, except that fixture journeys may shorten the
/// recovery interval (`INBOX_TEST_RECOVERY_MS`) and the active window
/// (`INBOX_TEST_ACTIVE_WINDOW_MS`) to observe alarms and idling. The public and
/// binding routes ignore both.
fn fixture_policy(env: &Env) -> Policy {
    let fixture = env
        .var("DISCORD_NETWORK_ROUTE")
        .is_ok_and(|v| v.to_string() == "fixture");
    let recovery = env
        .var("INBOX_TEST_RECOVERY_MS")
        .ok()
        .and_then(|v| v.to_string().parse::<i64>().ok())
        .filter(|ms| fixture && *ms > 0);
    let window = env
        .var("INBOX_TEST_ACTIVE_WINDOW_MS")
        .ok()
        .and_then(|v| v.to_string().parse::<i64>().ok())
        .filter(|ms| fixture && *ms > 0);
    Policy {
        recovery_ms: recovery.unwrap_or(POLICY.recovery_ms),
        active_window_ms: window.or(POLICY.active_window_ms),
        ..POLICY
    }
}
/// Durable record of the last request, so a woken object knows whether
/// the active window is still open after eviction.
const LAST_REQUEST: &str = "inbox:last_request";

#[derive(Deserialize)]
struct ReadRequest {
    name: String,
    args: Value,
}

/// Durable Object SQLite as an inbox backend. Each unit of work runs in
/// `storage.transactionSync`, which rolls back every statement when the
/// callback throws.
pub struct DoDb {
    sql: SqlStorage,
    storage: JsValue,
    /// Test-only fault injection for local emulation: storing this message
    /// key fails, after earlier statements of the same dispatch ran.
    reject: Option<Arg>,
}

impl Backend for DoDb {
    fn transaction(
        &self,
        work: &mut dyn FnMut(&mut dyn Db) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut failure = None;
        let thrown = {
            let mut callback = || -> std::result::Result<JsValue, JsValue> {
                let mut db = DoTx {
                    sql: &self.sql,
                    reject: self.reject.as_ref(),
                };
                work(&mut db).map(|()| JsValue::UNDEFINED).map_err(|e| {
                    failure = Some(e);
                    JsValue::from_str("inbox transaction rolled back")
                })
            };
            let closure =
                ScopedClosure::<dyn FnMut() -> std::result::Result<JsValue, JsValue>>::borrow_mut(
                    &mut callback,
                );
            let run = js_sys::Reflect::get(&self.storage, &"transactionSync".into())
                .ok()
                .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
                .ok_or_else(|| anyhow::anyhow!("storage.transactionSync is unavailable"))?;
            run.call1(&self.storage, closure.as_ref()).err()
        };
        match (thrown, failure) {
            (None, _) => Ok(()),
            (Some(_), Some(failure)) => Err(failure),
            (Some(js), None) => Err(anyhow::anyhow!("inbox transaction failed: {js:?}")),
        }
    }
}

struct DoTx<'a> {
    sql: &'a SqlStorage,
    reject: Option<&'a Arg>,
}

impl Db for DoTx<'_> {
    fn query(&mut self, sql: &str, args: &[Arg]) -> anyhow::Result<Vec<Row>> {
        if let Some(reject) = self.reject
            && sql.trim_start().starts_with("INSERT INTO message")
            && args.get(1) == Some(reject)
        {
            anyhow::bail!("injected test fault");
        }
        let bindings = args
            .iter()
            .map(|a| match a {
                Arg::Int(i) => SqlStorageValue::Integer(*i),
                Arg::Text(t) => SqlStorageValue::String(t.clone()),
                Arg::Null => SqlStorageValue::Null,
            })
            .collect::<Vec<_>>();
        let cursor = self
            .sql
            .exec(sql, bindings)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        cursor
            .raw()
            .map(|row| {
                let row = row.map_err(|e| anyhow::anyhow!("{e}"))?;
                Ok(row
                    .into_iter()
                    .map(|value| match value {
                        SqlStorageValue::Integer(i) => Arg::Int(i),
                        SqlStorageValue::Boolean(b) => Arg::Int(i64::from(b)),
                        #[allow(clippy::cast_possible_truncation)]
                        SqlStorageValue::Float(f) if f.fract() == 0.0 => Arg::Int(f as i64),
                        SqlStorageValue::Float(f) => Arg::Text(f.to_string()),
                        SqlStorageValue::String(s) => Arg::Text(s),
                        SqlStorageValue::Null | SqlStorageValue::Blob(_) => Arg::Null,
                    })
                    .collect())
            })
            .collect()
    }
}

/// Everything the object shares between requests and its gateway task.
struct Account {
    network: DiscordNetwork,
    scheduler: crate::platform::DoAlarm,
    scheduling: futures::lock::Mutex<()>,
    armed: Cell<Option<i64>>,
    recorded: Cell<i64>,
    storage: JsValue,
    sql: SqlStorage,
    token: String,
    /// The only account this installation may open.
    expected: u64,
    reject: Option<Arg>,
    tracker: Tracker<DoDb>,
    reducer: RefCell<Reducer>,
    connected: Cell<bool>,
    preloading: Cell<bool>,
    last_request: Cell<i64>,
    job_window_until: Cell<i64>,
    gateway_session: RefCell<GatewaySession>,
    generations: Cell<(u64, u64)>,
    terminal: Cell<bool>,
    /// A persisted Gateway cooldown (HOSTS.md Q8): no reconnect before it.
    cooldown_until: Cell<i64>,
    fixture: bool,
    /// `Policy::ON_DEMAND`; only the fixture route may shorten its recovery.
    policy: Policy,
    /// Reconnects since the last healthy session, for backoff.
    reconnects: Cell<u32>,
    /// Start times of recent Gateway sessions, for the hard session cap.
    sessions: RefCell<std::collections::VecDeque<i64>>,
    /// When a session last ended before becoming healthy.
    refused_at: Cell<i64>,
    /// The configured activity destination, if delivery is enabled (C3).
    subscription: Option<crate::webhook::Subscription>,
    gateway_error: RefCell<Option<String>>,
    ready_waiters: RefCell<Vec<futures::channel::oneshot::Sender<()>>>,
}

#[durable_object(alarm)]
pub struct AccountInbox {
    env: Env,
    state: State,
    account: RefCell<Option<Rc<Account>>>,
    /// The credential digest the cached account runs with.
    credential: RefCell<CredentialWatch>,
}

impl DurableObject for AccountInbox {
    fn new(state: State, env: Env) -> Self {
        Self {
            env,
            state,
            account: RefCell::new(None),
            credential: RefCell::default(),
        }
    }

    async fn fetch(&self, mut request: Request) -> Result<Response> {
        let input: ReadRequest = match request.json().await {
            Ok(input) => input,
            Err(_) => return Response::from_json(&json!({"error": "invalid request"})),
        };
        let account = match self.account() {
            Ok(account) => account,
            Err(error) => return Response::from_json(&json!({"error": error})),
        };
        account.last_request.set(account.now_ms());
        account.ensure_wake(Reason::Request).await?;
        if !account.connected.get() && !account.halted() {
            account.start_gateway();
        }
        let result = match account.read(&input.name, input.args).await {
            Ok(page) => json!({"data": page}),
            Err(error) => json!({"error": format!("{error:#}")}),
        };
        Response::from_json(&result)
    }

    /// The recovery wake: within the active window, reconnect a dropped
    /// gateway or rerun a preload that didn't finish, then wake again.
    async fn alarm(&self) -> Result<Response> {
        let Ok(account) = self.account() else {
            return Response::ok("not configured");
        };
        account.armed.set(None);
        if account.last_request.get() == 0 {
            let last = account
                .scheduler
                .get::<i64>(LAST_REQUEST)
                .await?
                .unwrap_or_default();
            account.last_request.set(last);
            account.recorded.set(last);
        }
        if account.halted() {
            account.ensure_wake(Reason::Alarm).await?;
            return Response::ok("halted");
        }
        if account.idle() {
            let now = account.now_ms();
            if account.job_deadline()?.is_none_or(|at| at > now) {
                account.ensure_wake(Reason::Alarm).await?;
                return Response::ok("idle");
            }
            // Verify the account before using a persisted job after idle.
            account
                .job_window_until
                .set(now + account.policy.recovery_ms);
        }
        if let Err(error) = account.deliver_activity().await {
            worker::console_warn!("activity delivery failed: {error:#}");
        }
        account.ensure_wake(Reason::Alarm).await?;
        if !account.connected.get() {
            account.start_gateway();
        } else {
            account.preload_if_due();
        }
        Response::ok("syncing")
    }
}

impl AccountInbox {
    fn account(&self) -> std::result::Result<Rc<Account>, String> {
        // Re-read the secret on every call: a rotated credential must not keep
        // serving from the account built for the old one.
        let token = self
            .env
            .secret("DISCORD_TOKEN")
            .map(|secret| secret.to_string())
            .ok();
        let credential = token.as_ref().map(|token| Credential {
            digest: token_digest(token),
            token: token.clone(),
        });
        match self.credential.borrow_mut().observe(credential.as_ref()) {
            CredentialChange::Unchanged => {
                if let Some(account) = self.account.borrow().as_ref() {
                    return Ok(account.clone());
                }
            }
            CredentialChange::Missing => {
                self.account.replace(None);
                return Err("Discord credential unavailable".into());
            }
            // A new account claims the writer with the new digest, which
            // fences every late write from the old one (Store::claim_writer).
            CredentialChange::First | CredentialChange::Rotated => {
                self.account.replace(None);
            }
        }
        let token = token.ok_or("Discord credential unavailable")?;
        let expected = self
            .env
            .var("DISCORD_ACCOUNT_ID")
            .ok()
            .and_then(|v| v.to_string().parse().ok())
            .ok_or("DISCORD_ACCOUNT_ID is not configured")?;
        let storage = self.state.storage();
        let account = Rc::new(Account {
            network: DiscordNetwork::from_env(&self.env)?,
            scheduler: crate::platform::DoAlarm(self.state.storage()),
            scheduling: futures::lock::Mutex::new(()),
            armed: Cell::new(None),
            recorded: Cell::new(0),
            storage: AsRef::<JsValue>::as_ref(storage.as_raw()).clone(),
            sql: storage.sql(),
            token,
            expected,
            reject: self
                .env
                .var("INBOX_TEST_REJECT_MESSAGE_ID")
                .ok()
                .and_then(|v| v.to_string().parse().ok())
                .map(discord_client::inbox::sql::key),
            tracker: Tracker::new(),
            reducer: RefCell::default(),
            connected: Cell::new(false),
            preloading: Cell::new(false),
            last_request: Cell::new(0),
            job_window_until: Cell::new(0),
            gateway_session: RefCell::default(),
            generations: Cell::new((0, 0)),
            terminal: Cell::new(false),
            cooldown_until: Cell::new(0),
            fixture: self
                .env
                .var("DISCORD_NETWORK_ROUTE")
                .is_ok_and(|v| v.to_string() == "fixture"),
            policy: fixture_policy(&self.env),
            reconnects: Cell::new(0),
            sessions: RefCell::default(),
            refused_at: Cell::new(0),
            subscription: crate::webhook::Subscription::from_env(&self.env)
                .map_err(|e| format!("{e:#}"))?,
            gateway_error: RefCell::default(),
            ready_waiters: RefCell::default(),
        });
        let mut store = account.open(expected).map_err(|e| e.to_string())?;
        let digest = token_digest(&account.token);
        let generations = store.claim_writer(&digest).map_err(|e| e.to_string())?;
        account.generations.set(generations);
        // A halt persisted by an earlier activation still holds (HOSTS.md Q8).
        if let Some(halt) = store
            .active_halt(account.now_ms())
            .map_err(|e| e.to_string())?
        {
            account.apply_halt(&halt);
        }
        if let Some((gateway, reducer)) = account
            .tracker
            .attach(store, expected, generations.0, generations.1)
            .map_err(|e| e.to_string())?
        {
            account.gateway_session.replace(gateway);
            account.reducer.replace(reducer);
        }
        *self.account.borrow_mut() = Some(account.clone());
        Ok(account)
    }
}

impl Account {
    /// Stopped for good, or cooling down after a Gateway rate limit.
    fn halted(&self) -> bool {
        self.terminal.get() || self.now_ms() < self.cooldown_until.get()
    }

    fn apply_halt(&self, halt: &Halt) {
        if halt.kind == HaltKind::Cooldown {
            self.cooldown_until.set(halt.retry_at);
        } else {
            self.terminal.set(true);
        }
        // A stable code leads the message every tool response carries
        // (HOSTS.md Q7), so callers and alerts need not parse the reason.
        let code = match halt.kind {
            HaltKind::Credential => "credential_rejected",
            HaltKind::Cooldown => "gateway_cooldown",
            HaltKind::Account => "account_mismatch",
        };
        self.gateway_error
            .replace(Some(format!("{code}: {}", halt.reason)));
    }

    /// Stop syncing and record why, so no restart, eviction or alarm retries it.
    fn halt(&self, kind: HaltKind, retry_at: i64, reason: &str) {
        let halt = Halt {
            kind,
            retry_at,
            reason: reason.to_owned(),
        };
        self.apply_halt(&halt);
        // One structured line per halt, for Workers Logs alerts. Never the token.
        worker::console_error!(
            "{}",
            json!({"event": "inbox_halt", "kind": format!("{kind:?}"), "retry_at": retry_at, "reason": reason})
        );
        if let Some(store) = self.tracker.view().store
            && let Err(error) = store.persist_halt(&halt)
        {
            worker::console_error!("could not persist the inbox halt: {error:#}");
        }
    }

    async fn read(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        if self.halted() {
            anyhow::bail!(
                "{}",
                self.gateway_error
                    .borrow()
                    .as_deref()
                    .unwrap_or("Gateway verification failed")
            );
        }
        let view = self.tracker.view();
        if !view.healthy && matches!(name, contract::HISTORY | contract::SEARCH) {
            use discord_client::inbox::model::{Coverage, Freshness, Page};
            let freshness = if view.session == 0 {
                Freshness::Syncing
            } else {
                Freshness::Stale
            };
            return Ok(serde_json::to_value(Page::<Value>::empty(
                freshness,
                Coverage::unknown(name),
                discord_client::rfc3339(self.now_ms()),
            ))?);
        }
        if name == "discord_unread" {
            if !view.healthy && !self.halted() {
                let (tx, rx) = futures::channel::oneshot::channel();
                {
                    let mut waiters = self.ready_waiters.borrow_mut();
                    waiters.retain(|waiter| !waiter.is_canceled());
                    waiters.push(tx);
                }
                let timeout = Delay::from(Duration::from_secs(20));
                futures::pin_mut!(rx, timeout);
                let _ = select(rx, timeout).await;
            }
            anyhow::ensure!(
                self.tracker.view().healthy,
                "{}",
                self.gateway_error
                    .borrow()
                    .as_deref()
                    .unwrap_or("Gateway is not ready")
            );
            let view = self.tracker.view();
            let reducer = self.reducer.borrow();
            let muted = args["include_muted"].as_bool().unwrap_or(false);
            let now = snowflake_at(self.now_ms());
            let mut rows = reducer.unread(muted, now);
            let mut coverage = reducer.unread_coverage(muted, now);
            let store = view
                .live_store()
                .ok_or_else(|| anyhow::anyhow!("Gateway store is unavailable"))?;
            store.filter_unread(
                view.session,
                &mut rows,
                &mut coverage.missing_read_marker_channel_ids,
            )?;
            return Ok(crate::unread::render(rows, coverage, &args));
        }
        let page = match name {
            contract::INBOX => serde_json::to_value(read::inbox(
                self,
                &serde_json::from_value::<InboxQuery>(args)?,
            )?)?,
            contract::HISTORY => serde_json::to_value(
                read::history(self, &serde_json::from_value::<HistoryQuery>(args)?).await?,
            )?,
            contract::SEARCH => serde_json::to_value(
                read::search(self, &serde_json::from_value::<SearchQuery>(args)?).await?,
            )?,
            _ => anyhow::bail!("Unknown inbox read tool"),
        };
        let mut page = page;
        // While the inbox is not current, say why the Gateway is not ready, so a
        // caller (and an operator) can tell "still syncing" from "failing".
        if page["freshness"] != "current"
            && page["error"].is_null()
            && let Some(reason) = self.gateway_error.borrow().clone()
        {
            use discord_client::inbox::model::{DomainError, ErrorCode};
            page["error"] = serde_json::to_value(DomainError::new(
                ErrorCode::AccessUnverified,
                format!("Gateway: {reason}"),
            ))?;
        }
        Ok(page)
    }

    /// Opens this object's store for the account READY names, refusing any
    /// other account than the configured one.
    fn open(&self, account_id: u64) -> anyhow::Result<Store<DoDb>> {
        if account_id != self.expected {
            anyhow::bail!(
                "the Discord credential belongs to another account than DISCORD_ACCOUNT_ID"
            );
        }
        let backend = DoDb {
            sql: self.sql.clone(),
            storage: self.storage.clone(),
            reject: self.reject.clone(),
        };
        Store::new(backend, account_id)
    }

    async fn ensure_wake(&self, reason: Reason) -> Result<()> {
        let _guard = self.scheduling.lock().await;
        let now = self.now_ms();
        let last = self.last_request.get();
        // Persistence is coalesced over a minute; reads in memory retain the
        // exact idle deadline. The alarm checkpoints it before going to sleep.
        if self
            .policy
            .persist_last_request(last, self.recorded.get(), reason)
        {
            self.scheduler.put(LAST_REQUEST, last).await?;
            self.recorded.set(last);
        }
        if self.terminal.get() {
            return Ok(());
        }
        if now < self.cooldown_until.get() {
            // Wake when the cooldown lapses, not before.
            let at = self.cooldown_until.get();
            if !Policy::reuse_armed(self.armed.get(), now, at) {
                self.scheduler
                    .arm(at)
                    .await
                    .map_err(|e| worker::Error::RustError(format!("{e:#}")))?;
                self.armed.set(Some(at));
            }
            return Ok(());
        }
        if reason == Reason::Request && self.armed.get().is_some_and(|at| at > now) {
            return Ok(());
        }
        let view = self.tracker.view();
        let input = Inputs {
            now,
            last_request: last,
            job_window_until: self.job_window_until.get(),
            job_deadline: self.job_deadline()?,
            healthy: view.healthy,
            preloading: self.preloading.get(),
            terminal: false,
        };
        let Some(deadline) = self.policy.next_wake(&input, reason) else {
            return Ok(());
        };
        let armed = match self.armed.get() {
            Some(at) => Some(at),
            None => self.scheduler.get_alarm().await?,
        };
        if Policy::reuse_armed(armed, now, deadline) {
            self.armed.set(armed);
        } else {
            self.scheduler.set_alarm(deadline - now).await?;
            self.armed.set(Some(deadline));
        }
        Ok(())
    }

    fn job_deadline(&self) -> Result<Option<i64>> {
        let jobs = self
            .tracker
            .view()
            .store
            .as_deref()
            .map(Store::pending_job_deadline)
            .transpose()
            .map(Option::flatten)
            .map_err(|e| worker::Error::RustError(e.to_string()))?;
        let delivery = self
            .delivery_due()
            .map_err(|e| worker::Error::RustError(format!("{e:#}")))?;
        Ok(match (jobs, delivery) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        })
    }

    fn backend(&self) -> DoDb {
        DoDb {
            sql: self.sql.clone(),
            storage: self.storage.clone(),
            reject: self.reject.clone(),
        }
    }

    /// The earliest due activity delivery, on the same single alarm (Q10).
    fn delivery_due(&self) -> anyhow::Result<Option<i64>> {
        let Some(subscription) = &self.subscription else {
            return Ok(None);
        };
        let credential = self.generations.get().0;
        let mut due = None;
        self.backend().transaction(&mut |db| {
            due = crate::webhook::next_due(db, subscription, credential)?;
            Ok(())
        })?;
        Ok(due)
    }

    /// Deliver due activity, rechecking access at send time: unverified while
    /// the session is not healthy, revoked once the channel lost history
    /// access or its access generation moved.
    async fn deliver_activity(&self) -> anyhow::Result<()> {
        use crate::webhook::Access;
        let Some(subscription) = &self.subscription else {
            return Ok(());
        };
        let view = self.tracker.view();
        let backend = self.backend();
        let credential = self.generations.get().0;
        crate::webhook::deliver_due(&backend, subscription, credential, |guarded| {
            if !view.healthy {
                return Access::Unverified;
            }
            let Some(channel) = guarded.event.channel_id.as_deref() else {
                return Access::Allowed;
            };
            let mut current = None;
            let checked = backend.transaction(&mut |db| {
                current = db
                    .query(
                        "SELECT acl_generation FROM scope WHERE channel_id=?1 AND visible AND history AND session=?2",
                        &[
                            discord_client::inbox::sql::key(channel.parse()?),
                            view.session.into(),
                        ],
                    )?
                    .first()
                    .map(|row| row[0].int());
                Ok(())
            });
            match (checked, current) {
                (Err(_), _) => Access::Unverified,
                (Ok(()), Some(generation))
                    if u64::try_from(generation).ok()
                        == Some(guarded.fence.access_generation) =>
                {
                    Access::Allowed
                }
                (Ok(()), _) => Access::Revoked,
            }
        })
        .await
    }

    fn start_gateway(self: &Rc<Self>) {
        if self.connected.get() {
            return;
        }
        // Hard cap: at most SESSION_CAP Gateway sessions per SESSION_WINDOW_MS.
        // A burst of logins from datacenter addresses gets a user account
        // flagged (2026-11-28), so the cap holds whatever the cause.
        let now = self.now_ms();
        // After a session Discord ended before READY/RESUMED, no request
        // or alarm starts another for REFUSED_SPACING_MS.
        if now - self.refused_at.get() < REFUSED_SPACING_MS {
            return;
        }
        {
            let mut sessions = self.sessions.borrow_mut();
            while sessions
                .front()
                .is_some_and(|&at| now - at >= SESSION_WINDOW_MS)
            {
                sessions.pop_front();
            }
            if sessions.len() >= SESSION_CAP {
                let until = sessions.front().copied().unwrap_or(now) + SESSION_WINDOW_MS;
                drop(sessions);
                self.halt(
                    HaltKind::Cooldown,
                    until,
                    "Gateway session cap reached; waiting before reconnecting",
                );
                return;
            }
            sessions.push_back(now);
        }
        self.connected.set(true);
        spawn_local(run_gateway(self.clone()));
    }

    fn preload_if_due(self: &Rc<Self>) {
        let view = self.tracker.view();
        if !view.healthy || self.preloading.get() {
            return;
        }
        if let Some(store) = view.live_store()
            && store
                .next_job_due(view.session)
                .ok()
                .flatten()
                .is_some_and(|at| at <= self.now_ms())
        {
            self.spawn_preload();
        }
    }

    fn spawn_preload(self: &Rc<Self>) {
        if self.preloading.replace(true) {
            return;
        }
        let account = self.clone();
        spawn_local(async move {
            if let Err(e) = read::preload(&*account).await {
                worker::console_warn!("inbox preload stopped: {e:#}");
            }
            account.preloading.set(false);
            account.job_window_until.set(0);
            let _ = account.ensure_wake(Reason::Progress).await;
        });
    }

    fn invalidate(&self) -> std::result::Result<(), String> {
        self.gateway_session.borrow_mut().invalid_session(false);
        if let Some(store) = self.tracker.view().store {
            store.invalidate_gateway().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn notify_ready(&self) {
        for waiter in self.ready_waiters.take() {
            let _ = waiter.send(());
        }
    }

    /// When the active window closes, for an on-demand policy.
    fn idle_at(&self) -> Option<i64> {
        self.policy.active_window_ms.map(|window| {
            self.last_request
                .get()
                .saturating_add(window)
                .max(self.job_window_until.get())
        })
    }

    fn idle(&self) -> bool {
        self.policy.idle(
            self.now_ms(),
            self.last_request.get(),
            self.job_window_until.get(),
        )
    }

    fn dispatch(
        self: &Rc<Self>,
        seq: u64,
        event: &str,
        data: &Value,
    ) -> std::result::Result<(), String> {
        if event == "READY"
            && data["user"]["id"].as_str().and_then(|id| id.parse().ok()) != Some(self.expected)
        {
            let reason = "Discord account does not match DISCORD_ACCOUNT_ID";
            self.halt(HaltKind::Account, 0, reason);
            return Err(reason.into());
        }
        let mut session = self.gateway_session.borrow_mut();
        let (credential, writer) = self.generations.get();
        let outcome = session.dispatch(event, data, seq, credential, writer, |candidate| {
            let mut reducer = self.reducer.borrow_mut();
            let mut ops = reducer.apply(event, data, snowflake_at(self.now_ms()));
            if let Some(delta) = reducer
                .recovery_op(event, data, &ops)
                .map_err(|e| e.to_string())?
            {
                ops.push(delta);
            }
            if let Some(subscription) = &self.subscription {
                let mention = data["mention_everyone"] == true
                    || data["mentions"].as_array().is_some_and(|users| {
                        users.iter().any(|user| {
                            user["id"].as_str().and_then(|id| id.parse().ok())
                                == Some(self.expected)
                        })
                    });
                // Sequence numbers restart with each session, so the stream
                // names the session (updates and gaps are keyed by it).
                let stream = format!("gateway:{}", candidate.map_or("", |c| c.session_id()));
                let events = discord_client::inbox::activity::Event::from_dispatch(
                    &stream,
                    seq,
                    self.now_ms(),
                    event,
                    data,
                    mention,
                );
                if !events.is_empty() {
                    ops.push(discord_client::inbox::Op::Observed {
                        events,
                        destinations: vec![subscription.id().to_owned()],
                    });
                }
            }
            let out = self
                .tracker
                .dispatch_checkpoint(Some(seq), &ops, candidate, |id| self.open(id));
            if let Some(reason) = out.failure.or_else(|| self.tracker.view().unavailable) {
                return Err(reason);
            }
            if out.new_session || event == "RESUMED" {
                self.notify_ready();
            }
            if out.new_session {
                self.spawn_preload();
            }
            if out.pending_backfill {
                self.preload_if_due();
            }
            if event == "RESUMED" {
                self.tracker.resumed();
                self.preload_if_due();
            }
            Ok(())
        });
        match outcome {
            Ok(Sequence::Apply | Sequence::Duplicate) => Ok(()),
            Err(reason) => {
                // The reducer advanced before SQLite rejected this event. Replay
                // from the last committed projection, including for a no-op dispatch.
                *session = GatewaySession::default();
                self.reducer.replace(Reducer::default());
                if let Some((gateway, reducer)) = self
                    .tracker
                    .recover(credential, writer)
                    .map_err(|e| format!("{reason}; checkpoint recovery failed: {e}"))?
                {
                    *session = gateway;
                    self.reducer.replace(reducer);
                }
                Err(reason)
            }
            Ok(Sequence::Gap) => {
                session.invalid_session(false);
                if let Some(store) = self.tracker.view().store {
                    store.invalidate_gateway().map_err(|e| e.to_string())?;
                }
                Err("Gateway sequence gap".into())
            }
            Ok(Sequence::Fenced) => {
                self.terminal.set(true);
                Err("Gateway writer was replaced".into())
            }
        }
    }
}

impl discord_client::platform::Http for Account {
    /// The hosted account is read-only: only GET reaches Discord.
    async fn send(&self, request: discord_client::platform::Request) -> anyhow::Result<Raw> {
        anyhow::ensure!(
            request.method == discord_client::platform::Method::Get,
            "the hosted account only reads from Discord"
        );
        self.network
            .get(&self.token, &request.path, &request.query)
            .await
            .map_err(anyhow::Error::msg)
    }
}

impl discord_client::platform::CredentialSource for Account {
    fn current(&self) -> anyhow::Result<Option<Credential>> {
        Ok(Some(Credential {
            token: self.token.clone(),
            digest: token_digest(&self.token),
        }))
    }
}

impl discord_client::platform::Platform for Account {
    type Http = Account;
    type Gateway = DiscordNetwork;
    type Clock = crate::platform::WorkerClock;
    type Scheduler = crate::platform::DoAlarm;
    type Credentials = Account;

    fn http(&self) -> &Account {
        self
    }
    fn gateway(&self) -> &DiscordNetwork {
        &self.network
    }
    fn clock(&self) -> &crate::platform::WorkerClock {
        &crate::platform::WorkerClock
    }
    fn scheduler(&self) -> &crate::platform::DoAlarm {
        &self.scheduler
    }
    fn credentials(&self) -> &Account {
        self
    }
}

impl discord_client::engine::Runtime for Account {
    type Platform = Account;
    type Backend = DoDb;

    fn platform(&self) -> &Account {
        self
    }
    fn view(&self) -> View<DoDb> {
        self.tracker.view()
    }
    fn set_preloaded(&self, session: i64) {
        self.tracker.set_preloaded(session);
    }
}

async fn run_gateway(account: Rc<Account>) {
    let result = gateway(&account).await;
    // A session that reached READY or RESUMED resets the backoff.
    let was_healthy = account.tracker.view().healthy;
    if was_healthy {
        account.reconnects.set(0);
    } else {
        account.refused_at.set(account.now_ms());
    }
    if let Err(error) = result {
        worker::console_warn!("inbox gateway closed: {error}");
        // A halt already recorded its coded reason; keep it.
        if !account.halted() {
            account.gateway_error.replace(Some(error));
        }
    }
    account.tracker.disconnected();
    account.connected.set(false);
    account.notify_ready();
    // A cooldown arms its own end; a terminal halt arms nothing.
    let _ = account.ensure_wake(Reason::Progress).await;
    // Inside the active window, reconnect now (with backoff) instead of
    // waiting for the next request or alarm: op 7, op 9, a zombie connection
    // or a dropped socket all land here (register G35, G46).
    // Only a session that had become healthy reconnects at once (op 7, a
    // drop mid-session). One that ended before READY/RESUMED waits for the
    // recovery wake: Discord refused it, and retrying fast looks like abuse.
    if was_healthy && !account.halted() && !account.idle() {
        let attempt = account.reconnects.get();
        account.reconnects.set(attempt.saturating_add(1));
        let base = 1_000_u64.saturating_mul(1 << attempt.min(6));
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let jitter = (js_sys::Math::random() * 1_000.0) as u64;
        Delay::from(Duration::from_millis(base.min(60_000) + jitter)).await;
        if !account.halted() && !account.idle() && !account.connected.get() {
            account.start_gateway();
        }
    }
}

/// One gateway session on the shared protocol driver: identify or resume,
/// heartbeat, apply every dispatch, and close once no request has arrived for
/// the active window.
async fn gateway(account: &Rc<Account>) -> std::result::Result<(), String> {
    use discord_client::platform::{Frame, GatewayConnector, GatewaySocket};
    let resume = account
        .gateway_session
        .borrow()
        .resume_origin()
        .map(str::to_owned);
    let resume_host = resume.is_some() && !account.fixture;
    let url = resume.filter(|_| !account.fixture).unwrap_or_default();
    let mut socket = match account.network.connect(&url).await {
        Ok(socket) => {
            worker::console_log!(
                "{}",
                json!({"event": "inbox_gateway", "state": "connected", "resume": !url.is_empty()})
            );
            socket
        }
        Err(e) => {
            if let Some(limit) = e.downcast_ref::<discord_client::platform::RateLimited>() {
                let wait = limit
                    .retry_after_ms
                    .and_then(|ms| i64::try_from(ms).ok())
                    .unwrap_or(account.policy.recovery_ms);
                let reason = limit.to_string();
                account.halt(
                    HaltKind::Cooldown,
                    account.now_ms().saturating_add(wait),
                    &reason,
                );
            }
            return Err(e.to_string());
        }
    };
    let identity = Identity {
        token: account.token.clone(),
        properties: crate::unread::hosted_properties(),
        client_state: account.reducer.borrow().client_state(),
        compress: false,
        large_threshold: None,
    };
    let mut driver = Driver::new(
        identity,
        Duration::from_secs(20),
        resume_host,
        account.now_ms(),
    );
    let mut supervisor = GatewaySupervisor::default();
    let mut zlib = discord_client::gateway_zlib::ZlibStream::default();
    loop {
        if account.idle() {
            // Resumable: a request soon after idle can still Resume (G48).
            let _ = socket.send(Frame::Close(Some((4000, "idle".into())))).await;
            return Ok(());
        }
        // Wake for the driver's next deadline or the end of the active
        // window, whichever is first, so the idle close is not late.
        let now = account.now_ms();
        let wait = driver
            .next_deadline()
            .into_iter()
            .chain(account.idle_at())
            .min()
            .map_or(20_000, |at| at.saturating_sub(now).max(0));
        let actions = {
            let next = socket.recv();
            let timer = Delay::from(Duration::from_millis(u64::try_from(wait).unwrap_or(0)));
            futures::pin_mut!(next, timer);
            match select(next, timer).await {
                Either::Right(_) => {
                    driver.on_timer(account.now_ms(), &mut account.gateway_session.borrow_mut())
                }
                Either::Left((None, _)) => return Err("Discord closed the gateway".into()),
                Either::Left((Some(Err(e)), _)) => return Err(e.to_string()),
                Either::Left((Some(Ok(Frame::Close(close))), _)) => {
                    use discord_client::gateway_protocol::{CloseAction, close_action};
                    let code = close.map_or(1005, |(code, _)| code);
                    let reason = format!("Discord closed the gateway ({code})");
                    match close_action(code) {
                        CloseAction::RejectCredential => {
                            account.halt(HaltKind::Credential, 0, &reason);
                        }
                        CloseAction::Throttle => {
                            let until = account.now_ms().saturating_add(account.policy.recovery_ms);
                            account.halt(HaltKind::Cooldown, until, &reason);
                        }
                        CloseAction::Stop => account.terminal.set(true),
                        CloseAction::Identify => account.invalidate()?,
                        CloseAction::Resume => {}
                    }
                    return Err(reason);
                }
                // zlib-stream: binary frames inflate through the connection's
                // one context; a payload may span frames.
                Either::Left((Some(Ok(Frame::Binary(bytes))), _)) => {
                    let Some(payload) = zlib.push(&bytes).map_err(|e| format!("{e:#}"))? else {
                        continue;
                    };
                    let text = String::from_utf8(payload)
                        .map_err(|_| "Discord sent a Gateway payload that is not UTF-8")?;
                    driver.on_text(
                        &text,
                        account.now_ms(),
                        &mut account.gateway_session.borrow_mut(),
                        &mut supervisor,
                        js_sys::Math::random(),
                    )
                }
                Either::Left((Some(Ok(Frame::Text(text))), _)) => driver.on_text(
                    &text,
                    account.now_ms(),
                    &mut account.gateway_session.borrow_mut(),
                    &mut supervisor,
                    js_sys::Math::random(),
                ),
            }
        };
        for action in actions {
            match action {
                Action::Send(packet) => socket
                    .send(Frame::Text(packet.to_string()))
                    .await
                    .map_err(|e| e.to_string())?,
                Action::Close(code) => {
                    let _ = socket
                        .send(Frame::Close(Some((code, "gateway ended".into()))))
                        .await;
                }
                Action::Disconnected => account.tracker.disconnected(),
                Action::InvalidateCheckpoint => account.invalidate()?,
                Action::End(end) => return Err(format!("Gateway connection ended ({end:?})")),
                Action::Dispatch { event, seq, data } => {
                    driver.dispatched(account.now_ms());
                    if matches!(event.as_str(), "READY" | "RESUMED") {
                        worker::console_log!(
                            "{}",
                            json!({"event": "inbox_gateway", "state": event, "seq": seq})
                        );
                    }
                    if let Err(reason) = account.dispatch(seq, &event, &data) {
                        let _ = socket
                            .send(Frame::Close(Some((1000, "dispatch rejected".into()))))
                            .await;
                        return Err(reason);
                    }
                }
            }
        }
    }
}
