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
    gateway_protocol::{GatewaySession, Sequence},
    inbox::{
        State as Reducer,
        model::{HistoryQuery, InboxQuery, SearchQuery},
        read::{self, Host, Raw},
        sql::{Arg, Backend, Db, Row},
        store::Store,
        tracker::{Tracker, View},
    },
    snowflake_at,
};
use discord_mcp_server::contract;
use futures::{
    StreamExt,
    future::{Either, select},
};
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue, closure::ScopedClosure};
use worker::{
    Date, Delay, DurableObject, Env, Request, Response, Result, SqlStorage, SqlStorageValue, State,
    Storage, WebsocketEvent, durable_object, wasm_bindgen_futures::spawn_local,
};

const ACTIVE_WINDOW_MS: i64 = 600_000;
const PRELOAD_PAUSE: Duration = Duration::from_millis(300);
const RECOVERY_MS: i64 = 60_000;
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
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wake {
    Request,
    Alarm,
    Progress,
}

struct Account {
    network: DiscordNetwork,
    scheduler: Storage,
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
    fixture: bool,
    gateway_error: RefCell<Option<String>>,
    ready_waiters: RefCell<Vec<futures::channel::oneshot::Sender<()>>>,
}

#[durable_object(alarm)]
pub struct AccountInbox {
    env: Env,
    state: State,
    account: RefCell<Option<Rc<Account>>>,
}

impl DurableObject for AccountInbox {
    fn new(state: State, env: Env) -> Self {
        Self {
            env,
            state,
            account: RefCell::new(None),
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
        account.ensure_wake(Wake::Request).await?;
        if !account.connected.get() && !account.terminal.get() {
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
        if account.terminal.get() {
            return Response::ok("idle");
        }
        if account.idle() {
            let now = account.now_ms();
            if account.job_deadline()?.is_none_or(|at| at > now) {
                account.ensure_wake(Wake::Alarm).await?;
                return Response::ok("idle");
            }
            // Verify the account before using a persisted job after idle.
            account.job_window_until.set(now + RECOVERY_MS);
        }
        account.ensure_wake(Wake::Alarm).await?;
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
        if let Some(account) = self.account.borrow().as_ref() {
            return Ok(account.clone());
        }
        let token = self
            .env
            .secret("DISCORD_TOKEN")
            .map_err(|_| "Discord credential unavailable")?
            .to_string();
        let expected = self
            .env
            .var("DISCORD_ACCOUNT_ID")
            .ok()
            .and_then(|v| v.to_string().parse().ok())
            .ok_or("DISCORD_ACCOUNT_ID is not configured")?;
        let storage = self.state.storage();
        let account = Rc::new(Account {
            network: DiscordNetwork::from_env(&self.env)?,
            scheduler: self.state.storage(),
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
            fixture: self
                .env
                .var("DISCORD_NETWORK_ROUTE")
                .is_ok_and(|v| v.to_string() == "fixture"),
            gateway_error: RefCell::default(),
            ready_waiters: RefCell::default(),
        });
        let mut store = account.open(expected).map_err(|e| e.to_string())?;
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(account.token.as_bytes()));
        let generations = store.claim_writer(&digest).map_err(|e| e.to_string())?;
        account.generations.set(generations);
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
    async fn read(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        if self.terminal.get() {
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
            if !view.healthy && !self.terminal.get() {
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

    async fn ensure_wake(&self, reason: Wake) -> Result<()> {
        let request = reason == Wake::Request;
        let _guard = self.scheduling.lock().await;
        let now = self.now_ms();
        let last = self.last_request.get();
        // Persistence is coalesced over a minute; reads in memory retain the
        // exact idle deadline. The alarm checkpoints it before going to sleep.
        if last > self.recorded.get() && (!request || last - self.recorded.get() >= RECOVERY_MS) {
            self.scheduler.put(LAST_REQUEST, last).await?;
            self.recorded.set(last);
        }
        if self.terminal.get() {
            return Ok(());
        }
        if request && self.armed.get().is_some_and(|at| at > now) {
            return Ok(());
        }
        let active_until = last
            .saturating_add(ACTIVE_WINDOW_MS)
            .max(self.job_window_until.get());
        let deadline = if now >= active_until {
            let Some(due) = self.job_deadline()? else {
                return Ok(());
            };
            if due <= now { now + RECOVERY_MS } else { due }
        } else {
            let view = self.tracker.view();
            let due = if !view.healthy || self.preloading.get() {
                now + RECOVERY_MS
            } else {
                self.job_deadline()?.map_or(active_until, |at| {
                    if at <= now && reason == Wake::Alarm {
                        now + RECOVERY_MS
                    } else {
                        at.max(now + 1)
                    }
                })
            };
            active_until.min(due)
        };
        let armed = match self.armed.get() {
            Some(at) => Some(at),
            None => self.scheduler.get_alarm().await?,
        };
        if let Some(at) = armed.filter(|at| *at > now && *at <= deadline) {
            self.armed.set(Some(at));
        } else {
            self.scheduler.set_alarm(deadline - now).await?;
            self.armed.set(Some(deadline));
        }
        Ok(())
    }

    fn job_deadline(&self) -> Result<Option<i64>> {
        self.tracker
            .view()
            .store
            .as_deref()
            .map(Store::pending_job_deadline)
            .transpose()
            .map(Option::flatten)
            .map_err(|e| worker::Error::RustError(e.to_string()))
    }

    fn start_gateway(self: &Rc<Self>) {
        if !self.connected.replace(true) {
            spawn_local(run_gateway(self.clone()));
        }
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
            let _ = account.ensure_wake(Wake::Progress).await;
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

    fn idle(&self) -> bool {
        let now = self.now_ms();
        now >= self.last_request.get().saturating_add(ACTIVE_WINDOW_MS)
            && now >= self.job_window_until.get()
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
            self.terminal.set(true);
            return Err("Discord account does not match DISCORD_ACCOUNT_ID".into());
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

impl Host for Account {
    type Backend = DoDb;

    fn view(&self) -> View<DoDb> {
        self.tracker.view()
    }

    fn now_ms(&self) -> i64 {
        Date::now().as_millis() as i64
    }

    fn random_id(&self) -> String {
        let bytes = js_sys::Uint8Array::new_with_length(16);
        let crypto = js_sys::Reflect::get(&js_sys::global(), &"crypto".into()).ok();
        let filled = crypto.and_then(|crypto| {
            let fill = js_sys::Reflect::get(&crypto, &"getRandomValues".into()).ok()?;
            fill.dyn_into::<js_sys::Function>()
                .ok()?
                .call1(&crypto, &bytes)
                .ok()
        });
        assert!(filled.is_some(), "crypto.getRandomValues is unavailable");
        bytes.to_vec().iter().map(|b| format!("{b:02x}")).collect()
    }

    async fn fetch(&self, path: &str, query: Vec<(&'static str, String)>) -> anyhow::Result<Raw> {
        self.network
            .get(&self.token, path, &query)
            .await
            .map_err(anyhow::Error::msg)
    }

    async fn guild_of(&self, channel_id: u64) -> anyhow::Result<Option<u64>> {
        let raw = Host::fetch(self, &format!("/channels/{channel_id}"), Vec::new()).await?;
        Ok(raw.body["guild_id"].as_str().and_then(|g| g.parse().ok()))
    }

    async fn pause(&self) {
        Delay::from(PRELOAD_PAUSE).await;
    }

    fn set_preloaded(&self, session: i64) {
        self.tracker.set_preloaded(session);
    }
}

async fn run_gateway(account: Rc<Account>) {
    if let Err(error) = gateway(&account).await {
        if error.contains("HTTP 429") {
            account.terminal.set(true);
        }
        worker::console_warn!("inbox gateway closed: {error}");
        account.gateway_error.replace(Some(error));
    }
    account.tracker.disconnected();
    account.connected.set(false);
    account.notify_ready();
    if !account.terminal.get() {
        let _ = account.ensure_wake(Wake::Progress).await;
    }
}

/// One gateway session: identify, heartbeat, apply every dispatch, and
/// close once no request has arrived for the active window.
async fn gateway(account: &Rc<Account>) -> std::result::Result<(), String> {
    let resume = account
        .gateway_session
        .borrow()
        .resume_origin()
        .map(str::to_owned);
    let ws = account
        .network
        .connect_gateway(resume.as_deref().filter(|_| !account.fixture))
        .await?;
    let mut events = ws.events().map_err(|e| e.to_string())?;
    ws.accept().map_err(|e| e.to_string())?;
    use discord_client::gateway_protocol::Heartbeats;
    let mut started = account.now_ms();
    let elapsed = |start: i64| {
        Duration::from_millis(u64::try_from(account.now_ms().saturating_sub(start)).unwrap_or(0))
    };
    let mut heartbeats: Option<Heartbeats> = None;
    loop {
        if account.idle() {
            let _ = ws.close(Some(1000), Some("idle"));
            return Ok(());
        }
        let next = events.next();
        let deadline = heartbeats
            .as_ref()
            .map_or(Duration::from_secs(20), Heartbeats::deadline);
        let beat = Delay::from(deadline.saturating_sub(elapsed(started)));
        futures::pin_mut!(next, beat);
        match select(next, beat).await {
            Either::Right(_) => {
                let Some(beats) = heartbeats.as_mut() else {
                    return Err("Gateway HELLO timed out".into());
                };
                let now = elapsed(started);
                if beats.expired(now) {
                    let _ = ws.close(Some(4000), Some("heartbeat not acknowledged"));
                    return Err("heartbeat not acknowledged".into());
                }
                ws.send(&json!({"op":1,"d":account.gateway_session.borrow().sequence()}))
                    .map_err(|e| e.to_string())?;
                beats.sent(now, true);
            }
            Either::Left((Some(Ok(WebsocketEvent::Close(close))), _)) => {
                use discord_client::gateway_protocol::{CloseAction, close_action};
                match close_action(close.code()) {
                    CloseAction::RejectCredential | CloseAction::Stop | CloseAction::Throttle => {
                        account.terminal.set(true)
                    }
                    CloseAction::Identify => {
                        account.invalidate()?;
                    }
                    CloseAction::Resume => {}
                }
                return Err(format!("Discord closed the gateway ({})", close.code()));
            }
            Either::Left((None, _)) => {
                return Err("Discord closed the gateway".into());
            }
            Either::Left((Some(Err(e)), _)) => return Err(e.to_string()),
            Either::Left((Some(Ok(WebsocketEvent::Message(message))), _)) => {
                let Some(text) = message.text() else {
                    continue;
                };
                let packet: Value =
                    serde_json::from_str(&text).map_err(|_| "invalid gateway JSON")?;
                match packet["op"].as_u64() {
                    Some(10) => {
                        let interval = packet["d"]["heartbeat_interval"]
                            .as_u64()
                            .filter(|v| *v > 0)
                            .ok_or("invalid heartbeat interval")?;
                        started = account.now_ms();
                        heartbeats = Heartbeats::new(
                            Duration::from_millis(interval),
                            js_sys::Math::random(),
                        );
                        if let Some(payload) = account
                            .gateway_session
                            .borrow()
                            .resume_payload(&account.token)
                        {
                            ws.send(&json!({"op":6,"d":payload}))
                                .map_err(|e| e.to_string())?;
                            continue;
                        }
                        // Identify honestly as this client; do not impersonate a browser.
                        ws.send(&json!({"op": 2, "d": {"token": account.token, "capabilities": 1_734_653,
                            "properties": {"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"},
                            "presence": {"status": "unknown", "since": 0, "activities": [], "afk": false},
                            "compress": false, "client_state": account.reducer.borrow().client_state()}}))
                            .map_err(|e| e.to_string())?;
                    }
                    Some(11) => {
                        if let Some(beats) = heartbeats.as_mut() {
                            beats.acknowledge(elapsed(started));
                        }
                    }
                    Some(1) => {
                        ws.send(&json!({"op":1,"d":account.gateway_session.borrow().sequence()}))
                            .map_err(|e| e.to_string())?;
                        if let Some(beats) = heartbeats.as_mut() {
                            beats.sent(elapsed(started), false);
                        }
                    }
                    Some(0) => {
                        let event = packet["t"].as_str().unwrap_or_default();
                        if let Err(reason) = account.dispatch(
                            packet["s"].as_u64().ok_or("missing dispatch sequence")?,
                            event,
                            &packet["d"],
                        ) {
                            let _ = ws.close(Some(1000), Some("dispatch rejected"));
                            return Err(reason);
                        }
                    }
                    Some(9) => {
                        if packet["d"] != true {
                            account.invalidate()?;
                        }
                        return Err("Gateway session invalidated".into());
                    }
                    Some(7) => return Err("Discord asked to reconnect".into()),
                    _ => {}
                }
            }
        }
    }
}
