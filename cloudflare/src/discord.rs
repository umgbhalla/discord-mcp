use std::{future::Future, time::Duration};

use futures::{
    StreamExt,
    future::{Either, select},
    pin_mut,
};
use serde_json::Value;
use wasm_bindgen::prelude::wasm_bindgen;
use worker::{
    AbortController, AbortSignal, Delay, Env, Fetch, Fetcher, Headers, Method, Request,
    RequestInit, RequestRedirect, Response, Url, WebSocket, web_sys,
};

pub(crate) use discord_client as model;
use model::inbox::read::Raw;

type Result<T> = std::result::Result<T, String>;

const API: &str = "https://discord.com/api/v9";
const GATEWAY: &str = "wss://gateway.discord.gg/";
const REST_BUDGET: Duration = Duration::from_secs(5);
const UPGRADE_BUDGET: Duration = Duration::from_secs(5);
const STATUS_BODY_BUDGET: Duration = Duration::from_millis(500);
const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_STATUS_BYTES: usize = 64 * 1024;

#[wasm_bindgen(raw_module = "cloudflare:workers")]
extern "C" {
    #[wasm_bindgen(thread_local_v2, js_name = env)]
    static WORKER_ENV: Env;
}

pub(crate) struct DiscordNetwork {
    api: Url,
    gateway: Url,
    binding: Option<Fetcher>,
    fixture: bool,
}

impl DiscordNetwork {
    pub(crate) fn from_env(env: &Env) -> Result<Self> {
        let value = js_sys::Reflect::get(env.as_ref(), &"DISCORD_NETWORK_ROUTE".into())
            .map_err(|_| "Could not read DISCORD_NETWORK_ROUTE")?;
        let mode = if value.is_undefined() {
            "public".to_owned()
        } else {
            value
                .as_string()
                .ok_or("DISCORD_NETWORK_ROUTE must be a string")?
        };
        let (api, gateway, binding, fixture) = match mode.as_str() {
            "public" => {
                if env.var("DISCORD_API_ORIGIN").is_ok() || env.var("DISCORD_GATEWAY_URL").is_ok() {
                    return Err(
                        "Discord endpoint overrides require DISCORD_NETWORK_ROUTE=fixture".into(),
                    );
                }
                (API.to_owned(), GATEWAY.to_owned(), None, false)
            }
            "binding" => {
                let binding = env.service("DISCORD_EGRESS").map_err(
                    |_| "Discord network route 'binding' requires a DISCORD_EGRESS service binding",
                )?;
                (API.to_owned(), GATEWAY.to_owned(), Some(binding), false)
            }
            "fixture" => (
                fixture_var(env, "DISCORD_API_ORIGIN")?,
                fixture_var(env, "DISCORD_GATEWAY_URL")?,
                None,
                true,
            ),
            _ => return Err("DISCORD_NETWORK_ROUTE must be public, binding, or fixture".into()),
        };
        let api = Url::parse(&api).map_err(|_| "Invalid DISCORD_API_ORIGIN URL")?;
        let gateway = Url::parse(&gateway).map_err(|_| "Invalid DISCORD_GATEWAY_URL")?;
        if fixture && (!loopback_url(&api, "http") || !loopback_url(&gateway, "ws")) {
            return Err(
                "Discord fixture URLs must use HTTP and WS on loopback IP addresses".into(),
            );
        }
        Ok(Self {
            api,
            gateway,
            binding,
            fixture,
        })
    }

    pub(crate) async fn get(
        &self,
        token: &str,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Raw> {
        let mut url = self.api.clone();
        url.set_path(&format!("{}{path}", self.api.path().trim_end_matches('/')));
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let headers = Headers::new();
        headers
            .set("Authorization", token)
            .map_err(|_| "Invalid Discord authorization header")?;
        headers
            .set("Accept", "application/json")
            .map_err(|_| "Could not set Discord request headers")?;
        let controller = AbortController::default();
        let signal = controller.signal();
        let mut deadline = Delay::from(REST_BUDGET);
        let timeout = "Discord REST request timed out";
        let operation = async {
            let mut response =
                within_budget(self.request(&url, headers, &signal), &mut deadline, timeout).await?;
            let status = response.status_code();
            let (retry_after, body) = match status {
                200 => (
                    None,
                    within_budget(
                        read_json(&mut response, MAX_JSON_BYTES),
                        &mut deadline,
                        timeout,
                    )
                    .await?,
                ),
                202 | 429 => status_body(&mut response, &mut deadline).await,
                _ => (None, Value::Null),
            };
            Ok(Raw {
                status,
                retry_after,
                message: (status >= 400).then(|| status_message(status)),
                body,
            })
        };
        // The fetch and consumption of its body share one wall-time budget.
        // Abort also closes unused error bodies after the response status is known.
        let result = operation.await;
        controller.abort();
        result
    }

    async fn request(&self, url: &Url, headers: Headers, signal: &AbortSignal) -> Result<Response> {
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        let web_init: web_sys::RequestInit = (&init).into();
        web_init.set_signal(Some(signal));
        let request: Request = web_sys::Request::new_with_str_and_init(url.as_str(), &web_init)
            .map_err(|_| "Could not create Discord request")?
            .into();
        if let Some(binding) = &self.binding {
            return binding
                .fetch_request(request)
                .await
                .map_err(|_| "Could not reach Discord via DISCORD_EGRESS".into());
        }
        Fetch::Request(request)
            .send_with_signal(signal)
            .await
            .map_err(|_| "Could not reach Discord".into())
    }

    // The account/session owner registers its event listener before calling accept().
    #[allow(
        dead_code,
        reason = "AccountInbox connector exercised by the network emulation target"
    )]
    pub(crate) async fn connect_gateway(
        &self,
        resume_url: Option<&str>,
    ) -> std::result::Result<WebSocket, UpgradeError> {
        let mut url = if let Some(resume_url) = resume_url {
            let url = Url::parse(resume_url).map_err(|_| "Invalid Discord Gateway resume URL")?;
            if !self.valid_resume_url(&url) {
                return Err("Invalid Discord Gateway resume URL".into());
            }
            url
        } else {
            self.gateway.clone()
        };
        let scheme = if url.scheme() == "wss" {
            "https"
        } else {
            "http"
        };
        url.set_scheme(scheme)
            .map_err(|()| "Invalid Discord Gateway scheme")?;
        url.query_pairs_mut()
            .clear()
            .append_pair("encoding", "json")
            .append_pair("v", "9")
            // zlib-stream, as the native client uses: one context per
            // connection, inflated by `gateway_zlib` (register G14, G17).
            .append_pair("compress", "zlib-stream");

        let headers = Headers::new();
        headers
            .set("Upgrade", "websocket")
            .map_err(|_| "Could not set Gateway upgrade header")?;
        let controller = AbortController::default();
        let signal = controller.signal();
        let mut deadline = Delay::from(UPGRADE_BUDGET);
        let operation = async {
            let mut response = within_budget(
                self.request(&url, headers, &signal),
                &mut deadline,
                "Discord Gateway upgrade timed out",
            )
            .await?;
            let status = response.status_code();
            if status == 101 {
                return response
                    .websocket()
                    .ok_or_else(|| "Discord Gateway upgrade returned no WebSocket".into());
            }
            if status == 429 {
                let (retry_after, _) = status_body(&mut response, &mut deadline).await;
                return Err(UpgradeError::RateLimited(retry_after));
            }
            Err(status_message(status).into())
        };
        let result = operation.await;
        if result.is_err() {
            controller.abort();
        }
        result
    }

    fn valid_resume_url(&self, url: &Url) -> bool {
        if !clean_url(url) || url.path() != self.gateway.path() {
            return false;
        }
        if self.fixture {
            return url.scheme() == "ws" && url.origin() == self.gateway.origin();
        }
        url.scheme() == "wss"
            && url.port().is_none()
            && url.host_str().is_some_and(|host| {
                host == "gateway.discord.gg"
                    || host
                        .strip_prefix("gateway-")
                        .and_then(|host| host.strip_suffix(".discord.gg"))
                        .is_some_and(|region| !region.is_empty() && !region.contains('.'))
            })
    }
}

fn fixture_var(env: &Env, name: &str) -> Result<String> {
    env.var(name)
        .map(|value| value.to_string())
        .map_err(|_| format!("Discord fixture route requires {name}"))
}

fn clean_url(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
}

fn loopback_url(url: &Url, scheme: &str) -> bool {
    clean_url(url)
        && url.query().is_none()
        && url.scheme() == scheme
        && url.host_str().is_some_and(|host| {
            host == "[::1]"
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

async fn within_budget<T>(
    operation: impl Future<Output = Result<T>>,
    deadline: &mut Delay,
    timeout: &'static str,
) -> Result<T> {
    pin_mut!(operation);
    match select(deadline, operation).await {
        Either::Left(_) => Err(timeout.into()),
        Either::Right((result, _)) => result,
    }
}

async fn read_json(response: &mut Response, limit: usize) -> Result<Value> {
    let mut body = response
        .stream()
        .map_err(|_| "Discord returned no JSON body")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|_| "Discord response connection interrupted")?;
        if chunk.len() > limit - bytes.len() {
            return Err("Discord response exceeded the size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Discord returned invalid JSON".into())
}

async fn status_body(response: &mut Response, deadline: &mut Delay) -> (Option<f64>, Value) {
    let header = response
        .headers()
        .get("Retry-After")
        .ok()
        .flatten()
        .and_then(|value| retry_seconds(value.parse().ok()));
    if header.is_some() {
        return (header, Value::Null);
    }
    // A body that misses either deadline must not hide the HTTP status.
    let read = async {
        within_budget(
            read_json(response, MAX_STATUS_BYTES),
            &mut Delay::from(STATUS_BODY_BUDGET),
            "Discord status body timed out",
        )
        .await
    };
    let body = within_budget(read, deadline, "Discord status body timed out")
        .await
        .unwrap_or(Value::Null);
    (retry_seconds(body["retry_after"].as_f64()), body)
}

fn retry_seconds(seconds: Option<f64>) -> Option<f64> {
    seconds.filter(|value| value.is_finite() && *value >= 0.0)
}

/// Why a Gateway upgrade failed: a typed rate limit, or a message.
pub(crate) enum UpgradeError {
    RateLimited(Option<f64>),
    Failed(String),
}

impl From<String> for UpgradeError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<&str> for UpgradeError {
    fn from(message: &str) -> Self {
        Self::Failed(message.to_owned())
    }
}

fn status_message(status: u16) -> String {
    match status {
        401 => {
            "Discord rejected the account token (HTTP 401). Re-authenticate the Discord account."
                .into()
        }
        403 => "Discord denied access to this resource (HTTP 403)".into(),
        404 => "Discord could not find this resource (HTTP 404)".into(),
        500..=599 => format!("Discord upstream unavailable (HTTP {status})"),
        _ => format!("Discord request failed (HTTP {status})"),
    }
}

/// The gateway-snapshot read (`discord_unread` without the inbox). Every
/// other hosted read goes through the shared tools in `params::read`.
pub async fn read(name: &str, args: &Value, token: &str) -> Result<Value> {
    if !args.is_object() {
        return Err("Discord tool arguments must be an object".into());
    }
    let network = WORKER_ENV.with(DiscordNetwork::from_env)?;
    match name {
        // Any route: the snapshot uses the route's own Gateway connector.
        "discord_unread" => crate::unread::unread(&network, token, args).await,
        _ => Err("Unknown Discord read tool".into()),
    }
}
