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

use discord_client::{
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
    Date, Delay, DurableObject, Env, Fetch, Headers, Method, Request, RequestInit,
    RequestRedirect, Response, Result, SqlStorage, SqlStorageValue, State, Url, WebSocket,
    WebsocketEvent, durable_object, wasm_bindgen_futures::spawn_local,
};

const API: &str = "https://discord.com/api/v9";
const GATEWAY: &str = "wss://gateway.discord.gg/?encoding=json&v=9";
/// How long the gateway stays open after the last request.
const ACTIVE_WINDOW_MS: f64 = 10.0 * 60.0 * 1_000.0;
const PRELOAD_PAUSE: Duration = Duration::from_millis(300);
/// How often the alarm checks that sync is still running while active.
const RECOVERY: Duration = Duration::from_secs(60);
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
    /// Discord's REST base and gateway; overridable only to point local
    /// emulation at a fixture server.
    api: String,
    gateway: String,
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
    last_request: Cell<f64>,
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
        let now = Date::now().as_millis() as f64;
        account.last_request.set(now);
        let storage = self.state.storage();
        storage.put(LAST_REQUEST, now).await?;
        // Arm the recovery wake before starting work, so a dropped session
        // or an evicted object resumes syncing while the window is open.
        storage.set_alarm(RECOVERY).await?;
        account.keep_syncing();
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
        let storage = self.state.storage();
        let persisted: Option<f64> = storage.get(LAST_REQUEST).await.unwrap_or_default();
        if let Some(last) = persisted
            && last > account.last_request.get()
        {
            account.last_request.set(last);
        }
        if account.idle() {
            return Response::ok("idle");
        }
        account.keep_syncing();
        storage.set_alarm(RECOVERY).await?;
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
        let var = |name: &str, default: &str| {
            self.env
                .var(name)
                .map_or_else(|_| default.to_owned(), |v| v.to_string())
        };
        let storage = self.state.storage();
        let account = Rc::new(Account {
            api: var("DISCORD_API_ORIGIN", API),
            gateway: var("DISCORD_GATEWAY_URL", GATEWAY),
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
            last_request: Cell::new(0.0),
        });
        *self.account.borrow_mut() = Some(account.clone());
        Ok(account)
    }
}

impl Account {
    async fn read(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        let page = match name {
            contract::INBOX => {
                serde_json::to_value(read::inbox(self, &serde_json::from_value::<InboxQuery>(args)?)?)?
            }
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
            anyhow::bail!("the Discord credential belongs to another account than DISCORD_ACCOUNT_ID");
        }
        let backend = DoDb {
            sql: self.sql.clone(),
            storage: self.storage.clone(),
            reject: self.reject.clone(),
        };
        Store::new(backend, account_id)
    }

    /// Starts the gateway if it isn't running, or reruns the preload of a
    /// healthy session that has none yet.
    fn keep_syncing(self: &Rc<Self>) {
        if !self.connected.replace(true) {
            spawn_local(run_gateway(self.clone()));
            return;
        }
        let view = self.tracker.view();
        if view.healthy && view.session != 0 && !view.preloaded && !self.preloading.replace(true) {
            self.spawn_preload();
        }
    }

    fn spawn_preload(self: &Rc<Self>) {
        self.preloading.set(true);
        let account = self.clone();
        spawn_local(async move {
            if let Err(e) = read::preload(&*account).await {
                worker::console_warn!("inbox preload stopped: {e:#}");
            }
            account.preloading.set(false);
        });
    }

    fn idle(&self) -> bool {
        Date::now().as_millis() as f64 - self.last_request.get() > ACTIVE_WINDOW_MS
    }

    fn dispatch(self: &Rc<Self>, seq: Option<u64>, event: &str, data: &Value) {
        let now = snowflake_at(Date::now().as_millis() as i64);
        let ops = self.reducer.borrow_mut().apply(event, data, now);
        let outcome = self.tracker.dispatch(seq, &ops, |id| self.open(id));
        if let Some(failure) = outcome.failure {
            worker::console_warn!("inbox: {failure}");
        }
        if outcome.new_session {
            self.spawn_preload();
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
        let mut url = Url::parse(&format!("{}{path}", self.api))?;
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(k, v)| (*k, v)));
        }
        let headers = Headers::new();
        headers.set("Authorization", &self.token)?;
        headers.set("Accept", "application/json")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        let request = Request::new_with_init(url.as_str(), &init)?;
        let mut response = Fetch::Request(request)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("could not reach Discord: {e}"))?;
        let status = response.status_code();
        let retry_after = response
            .headers()
            .get("Retry-After")
            .ok()
            .flatten()
            .and_then(|v| v.parse().ok());
        let text = response.text().await.unwrap_or_default();
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let message = (status >= 400).then(|| {
            let detail = body["message"].as_str().unwrap_or("request failed");
            format!("Discord API {status} on {path}: {detail}")
        });
        Ok(Raw {
            status,
            body,
            retry_after,
            message,
        })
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
        worker::console_warn!("inbox gateway closed: {error}");
    }
    account.tracker.disconnected();
    account.connected.set(false);
}

/// One gateway session: identify, heartbeat, apply every dispatch, and
/// close once no request has arrived for the active window.
async fn gateway(account: &Rc<Account>) -> std::result::Result<(), String> {
    let url = account.gateway.parse().map_err(|_| "invalid gateway URL")?;
    let ws = WebSocket::connect(url).await.map_err(|e| e.to_string())?;
    let mut events = ws.events().map_err(|e| e.to_string())?;
    ws.accept().map_err(|e| e.to_string())?;
    let mut seq: Option<u64> = None;
    let mut interval = Duration::from_millis(41_250);
    let mut acked = true;
    loop {
        if account.idle() {
            let _ = ws.close(Some(1000), Some("idle"));
            return Ok(());
        }
        let next = events.next();
        let beat = Delay::from(interval);
        futures::pin_mut!(next, beat);
        match select(next, beat).await {
            Either::Right(_) => {
                if !acked {
                    let _ = ws.close(Some(4000), Some("heartbeat not acknowledged"));
                    return Err("heartbeat not acknowledged".into());
                }
                ws.send(&json!({"op": 1, "d": seq})).map_err(|e| e.to_string())?;
                acked = false;
            }
            Either::Left((None | Some(Ok(WebsocketEvent::Close(_))), _)) => {
                return Err("Discord closed the gateway".into());
            }
            Either::Left((Some(Err(e)), _)) => return Err(e.to_string()),
            Either::Left((Some(Ok(WebsocketEvent::Message(message))), _)) => {
                let Some(text) = message.text() else {
                    continue;
                };
                let packet: Value =
                    serde_json::from_str(&text).map_err(|_| "invalid gateway JSON")?;
                if let Some(s) = packet["s"].as_u64() {
                    seq = Some(s);
                }
                match packet["op"].as_u64() {
                    Some(10) => {
                        interval = Duration::from_millis(
                            packet["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250),
                        );
                        // Identify honestly as this client; do not impersonate a browser.
                        ws.send(&json!({"op": 2, "d": {"token": account.token, "capabilities": 1_734_653,
                            "properties": {"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"},
                            "presence": {"status": "unknown", "since": 0, "activities": [], "afk": false},
                            "compress": false, "client_state": {"guild_versions": {}}}}))
                            .map_err(|e| e.to_string())?;
                    }
                    Some(11) => acked = true,
                    Some(1) => ws.send(&json!({"op": 1, "d": seq})).map_err(|e| e.to_string())?,
                    Some(0) => {
                        let event = packet["t"].as_str().unwrap_or_default();
                        account.dispatch(packet["s"].as_u64(), event, &packet["d"]);
                        if event == "READY" && account.tracker.view().store.is_none() {
                            let _ = ws.close(Some(1000), Some("account mismatch"));
                            return Err(account
                                .tracker
                                .view()
                                .unavailable
                                .unwrap_or_else(|| "inbox store unavailable".into()));
                        }
                    }
                    Some(7 | 9) => return Err("Discord asked to reconnect".into()),
                    _ => {}
                }
            }
        }
    }
}
