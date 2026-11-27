//! The hosted account's outbound delivery queue. MCP callers cannot add destinations.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use discord_client::inbox::sql::{Backend, Db, key};
use futures::{
    future::{self, Either},
    pin_mut,
};
use sha2::{Digest, Sha256};
use worker::{
    AbortController, Date, Delay, Env, Fetch, Headers, Method, Request, RequestInit,
    RequestRedirect, Url,
};

use discord_client::inbox::activity::{self, Event, GuardedEvent};

const FETCH_DEADLINE: Duration = Duration::from_secs(5);
const LEASE_MS: i64 = 30_000;
const VERIFY_DELAY_MS: i64 = 30_000;
const MAX_ATTEMPTS: i64 = 8;
const MAX_PER_WAKE: usize = 8;

/// A configured destination. The URL and authorization secret stay in env,
/// while only a stable destination identifier is persisted in the outbox.
pub struct Subscription {
    url: Url,
    authorization: String,
    id: String,
}

impl Subscription {
    pub fn from_env(env: &Env) -> Result<Option<Self>> {
        if !env
            .var("ACTIVITY_WEBHOOK_ENABLED")
            .is_ok_and(|value| value.to_string() == "true")
        {
            return Ok(None);
        }
        let secret = env.secret("ACTIVITY_WEBHOOK_URL").map_err(|_| {
            anyhow!("ACTIVITY_WEBHOOK_URL is required when activity delivery is enabled")
        })?;
        let url =
            Url::parse(&secret.to_string()).map_err(|_| anyhow!("Invalid activity webhook URL"))?;
        // Fixture journeys deliver to a loopback receiver; every other route
        // requires HTTPS.
        let fixture = env
            .var("DISCORD_NETWORK_ROUTE")
            .is_ok_and(|v| v.to_string() == "fixture");
        let loopback = fixture
            && url.scheme() == "http"
            && matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        ensure!(
            (url.scheme() == "https" || loopback)
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
            "Activity webhook URL must be HTTPS without user info or fragments"
        );
        let authorization = env
            .secret("ACTIVITY_WEBHOOK_TOKEN")
            .map_err(|_| {
                anyhow!("ACTIVITY_WEBHOOK_TOKEN is required when activity delivery is enabled")
            })?
            .to_string();
        ensure!(!authorization.is_empty(), "Activity webhook token is empty");
        let id = format!("{:x}", Sha256::digest(url.as_str().as_bytes()));
        Ok(Some(Self {
            url,
            authorization,
            id,
        }))
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Live access decision for a claimed event, including its credential and
/// channel generations. The account's reducer and store own this decision.
pub enum Access {
    Allowed,
    Unverified,
    Revoked,
}

struct Claim {
    event: GuardedEvent,
    attempt: i64,
}

enum Outcome {
    Delivered,
    Retry(String),
    Failed(String),
    Cancelled,
    VerifyLater,
}

/// Integrate this deadline with the account's earliest durable alarm.
pub fn next_due(
    db: &mut dyn Db,
    subscription: &Subscription,
    generation: u64,
) -> Result<Option<i64>> {
    let rows = db.query(
        "SELECT MIN(d.next_attempt) FROM activity_delivery d
         JOIN activity_event e ON e.id = d.event_id
         WHERE d.destination = ?1 AND e.credential = ?2 AND d.state IN (0, 1)",
        &[subscription.id().into(), key(generation)],
    )?;
    Ok(rows.first().and_then(|r| r[0].opt_int()))
}

/// Claim at most a bounded number of deliveries per wake. A lost response
/// leaves a durable lease. A later wake reuses the original event ID.
/// Withhold scoped events while access is unverified.
pub async fn deliver_due(
    backend: &impl Backend,
    subscription: &Subscription,
    generation: u64,
    access: impl Fn(&GuardedEvent) -> Access,
) -> Result<()> {
    for _ in 0..MAX_PER_WAKE {
        let Some(claim) = claim(backend, subscription, generation, now_ms())? else {
            break;
        };
        // No await between rechecking current access and starting the HTTPS request.
        let outcome = match access(&claim.event) {
            Access::Revoked => Outcome::Cancelled,
            _ if claim.attempt > MAX_ATTEMPTS => {
                Outcome::Failed("Delivery outcome was unknown after the last attempt".into())
            }
            Access::Unverified => Outcome::VerifyLater,
            Access::Allowed => subscription.send(&claim.event.event).await,
        };
        finish(backend, subscription, &claim, outcome, now_ms())?;
    }
    Ok(())
}

fn claim(
    backend: &impl Backend,
    subscription: &Subscription,
    generation: u64,
    now: i64,
) -> Result<Option<Claim>> {
    let mut claim = None;
    backend.transaction(&mut |db| {
        let rows = db.query(
            "SELECT e.event, e.credential, e.access, d.attempts
             FROM activity_delivery d JOIN activity_event e ON e.id = d.event_id
             WHERE d.destination = ?1 AND e.credential = ?2 AND d.state IN (0, 1)
                 AND d.next_attempt <= ?3
             ORDER BY d.next_attempt, d.event_id LIMIT 1",
            &[subscription.id().into(), key(generation), now.into()],
        )?;
        if let Some(row) = rows.first() {
            let event = activity::decode(row)?;
            let attempt = row[3].int().saturating_add(1);
            db.query(
                "UPDATE activity_delivery SET state = 1, attempts = ?3, next_attempt = ?4
                 WHERE event_id = ?1 AND destination = ?2",
                &[
                    event.event.event_id.as_str().into(),
                    subscription.id().into(),
                    attempt.into(),
                    now.saturating_add(LEASE_MS).into(),
                ],
            )?;
            claim = Some(Claim { event, attempt });
        }
        Ok(())
    })?;
    Ok(claim)
}

fn finish(
    backend: &impl Backend,
    subscription: &Subscription,
    claim: &Claim,
    outcome: Outcome,
    now: i64,
) -> Result<()> {
    let (state, deadline, failure) = match &outcome {
        Outcome::Delivered => (2_i64, now, None),
        Outcome::Retry(text) if claim.attempt < MAX_ATTEMPTS => {
            let delay = 5_000 * 2_i64.pow(u32::try_from(claim.attempt - 1)?);
            (0, now.saturating_add(delay), Some(text.as_str()))
        }
        Outcome::Retry(text) | Outcome::Failed(text) => (3, now, Some(text.as_str())),
        Outcome::Cancelled => (4, now, None),
        Outcome::VerifyLater => (0, now.saturating_add(VERIFY_DELAY_MS), None),
    };
    let attempts = if matches!(outcome, Outcome::VerifyLater) {
        claim.attempt - 1
    } else {
        claim.attempt.min(MAX_ATTEMPTS)
    };
    backend.transaction(&mut |db| {
        db.query(
            "UPDATE activity_delivery SET state = ?4, next_attempt = ?5, failure = ?6, attempts = ?7
             WHERE event_id = ?1 AND destination = ?2 AND attempts = ?3 AND state = 1",
            &[claim.event.event.event_id.as_str().into(), subscription.id().into(), claim.attempt.into(),
              state.into(), deadline.into(), failure.into(), attempts.into()],
        )?;
        Ok(())
    })
}

fn now_ms() -> i64 {
    i64::try_from(Date::now().as_millis()).expect("system time fits a SQLite integer")
}

impl Subscription {
    async fn send(&self, event: &Event) -> Outcome {
        let request = match self.request(event) {
            Ok(request) => request,
            Err(_) => return Outcome::Failed("Invalid activity webhook request".into()),
        };
        let controller = AbortController::default();
        let signal = controller.signal();
        let request = Fetch::Request(request);
        let fetch = request.send_with_signal(&signal);
        let timeout = Delay::from(FETCH_DEADLINE);
        pin_mut!(fetch, timeout);
        let outcome = match future::select(fetch, timeout).await {
            Either::Left((Ok(response), _)) => match response.status_code() {
                200..=299 => Outcome::Delivered,
                status @ (408 | 425 | 500..=599) => {
                    Outcome::Retry(format!("Webhook returned HTTP {status}"))
                }
                429 => {
                    let after = response
                        .headers()
                        .get("Retry-After")
                        .ok()
                        .flatten()
                        .filter(|value| value.len() <= 64);
                    Outcome::Failed(after.map_or_else(
                        || "Webhook returned HTTP 429".into(),
                        |value| format!("Webhook returned HTTP 429; retry_after {value}"),
                    ))
                }
                status => Outcome::Failed(format!("Webhook returned HTTP {status}")),
            },
            Either::Left((Err(_), _)) => Outcome::Retry("Webhook connection failed".into()),
            Either::Right(((), _)) => Outcome::Retry("Webhook request timed out".into()),
        };
        controller.abort();
        outcome
    }

    fn request(&self, event: &Event) -> Result<Request> {
        let headers = Headers::new();
        headers
            .set("Authorization", &format!("Bearer {}", self.authorization))
            .map_err(|_| anyhow!("Invalid webhook authorization"))?;
        headers
            .set("Content-Type", "application/json")
            .map_err(|_| anyhow!("Invalid webhook headers"))?;
        headers
            .set("Idempotency-Key", &event.event_id)
            .map_err(|_| anyhow!("Invalid event ID"))?;
        let body = serde_json::to_string(event).context("invalid event payload")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual)
            .with_body(Some(body.into()));
        Request::new_with_init(self.url.as_str(), &init)
            .map_err(|_| anyhow!("Invalid activity webhook request"))
    }
}
