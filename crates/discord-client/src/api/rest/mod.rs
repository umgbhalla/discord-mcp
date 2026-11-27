//! Discord REST operations.

pub mod applications;
pub mod channels;
pub mod guilds;
pub mod messages;
pub mod resources;
pub mod search;
pub mod threads;
pub mod users;

#[cfg(feature = "native")]
use crate::Discord;
#[cfg(feature = "native")]
use crate::transport::{AuthError, rejected_credential};
use crate::{
    inbox::read::Raw,
    platform::{self, Http, Request},
};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
#[cfg(feature = "native")]
use wreq::Method;

/// Query string parameters; `None` values are left out.
#[derive(Default)]
pub struct Query(Vec<(&'static str, String)>);

impl Query {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "lets callers pass literals and owned strings alike"
    )]
    pub fn set(mut self, key: &'static str, value: impl ToString) -> Self {
        self.0.push((key, value.to_string()));
        self
    }

    #[must_use]
    pub fn set_opt(self, key: &'static str, value: Option<impl ToString>) -> Self {
        match value {
            Some(value) => self.set(key, value),
            None => self,
        }
    }

    #[must_use]
    pub fn set_each(
        self,
        key: &'static str,
        values: impl IntoIterator<Item = impl ToString>,
    ) -> Self {
        values
            .into_iter()
            .fold(self, |query, value| query.set(key, value))
    }

    pub(crate) fn pairs(&self) -> &[(&'static str, String)] {
        &self.0
    }

    fn values(&self, key: &'static str) -> impl Iterator<Item = &str> + Clone {
        self.0
            .iter()
            .filter(move |(k, _)| *k == key)
            .map(|(_, value)| value.as_str())
    }

    fn value(&self, key: &'static str) -> Option<&str> {
        self.values(key).next()
    }
}

/// A structured Discord response alongside its original JSON. Older shared
/// models expose a display projection. The JSON keeps additional and unknown
/// fields, including explicit nulls.
pub struct ReadObject<T> {
    pub model: T,
    pub raw: Value,
}

impl<T> ReadObject<T> {
    fn new(raw: Value) -> Self
    where
        T: for<'a> From<&'a Value>,
    {
        let model = T::from(&raw);
        Self { model, raw }
    }
}

/// Discord refused the request. Delays are measured in seconds.
#[derive(Debug, thiserror::Error)]
pub enum RestError {
    #[error("Discord rate limited {path} (HTTP 429, retry_after {retry_after:?} seconds)")]
    RateLimited {
        path: String,
        retry_after: Option<f64>,
        global: Option<bool>,
    },
    #[error("Discord is still indexing {path} (HTTP 202, retry_after {retry_after:?} seconds)")]
    Indexing {
        path: String,
        retry_after: Option<f64>,
        code: Option<u64>,
        documents_indexed: Option<u64>,
        message: Option<String>,
    },
    #[error("{message}")]
    Http {
        status: u16,
        code: Option<u64>,
        message: String,
    },
}

fn read_response(path: &str, raw: Raw) -> Result<Value> {
    let retry_after = raw
        .retry_after
        .or_else(|| raw.body["retry_after"].as_f64())
        .filter(|delay| delay.is_finite() && *delay >= 0.0);
    match raw.status {
        202 => Err(RestError::Indexing {
            path: path.to_owned(),
            retry_after,
            code: raw.body["code"].as_u64(),
            documents_indexed: raw.body["documents_indexed"].as_u64(),
            message: raw.body["message"].as_str().map(str::to_owned),
        }
        .into()),
        429 => Err(RestError::RateLimited {
            path: path.to_owned(),
            retry_after,
            global: raw.body["global"].as_bool(),
        }
        .into()),
        200..=299 => Ok(raw.body),
        status => Err(RestError::Http {
            status,
            code: raw.body["code"].as_u64(),
            message: raw
                .message
                .unwrap_or_else(|| format!("Discord API {status} on {path}")),
        }
        .into()),
    }
}

fn decode<T: DeserializeOwned>(body: Value) -> Result<T> {
    serde_json::from_value(body).context("unexpected Discord response shape")
}

fn objects<T: for<'a> From<&'a Value>>(body: Value) -> Result<Vec<ReadObject<T>>> {
    let values = decode::<Vec<Value>>(body)?;
    Ok(values.into_iter().map(ReadObject::new).collect())
}

fn limit<T: Copy + Ord + std::fmt::Display>(value: Option<T>, min: T, max: T) -> Result<Option<T>> {
    if let Some(value) = value {
        ensure!((min..=max).contains(&value), "limit must be {min}–{max}");
    }
    Ok(value)
}

fn bounded(field: &str, length: usize, max: usize) -> Result<()> {
    ensure!(length <= max, "{field} accepts at most {max}");
    Ok(())
}

fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|id| id > 0),
        "expected a Discord ID"
    );
    Ok(())
}

fn ids(ids: &[u64]) -> Vec<String> {
    ids.iter().map(u64::to_string).collect()
}

/// Read-only interface to Discord's REST API over any host's [`Http`] port.
pub struct Rest<'a, H> {
    http: &'a H,
}

impl<'a, H: Http> Rest<'a, H> {
    pub fn new(http: &'a H) -> Self {
        Self { http }
    }
}

#[cfg(feature = "native")]
impl Discord {
    pub fn rest(&self) -> Rest<'_, Discord> {
        Rest::new(self)
    }

    /// An authenticated API call. Marks the session as in use, which keeps
    /// the gateway connected.
    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Value> {
        let token = self.credentials.current().ok_or(AuthError::NotLoggedIn)?;
        self.gateway.set_online(true);
        let result = self
            .transport
            .call(method, path, query.pairs(), body, &token)
            .await;
        if matches!(
            result.as_ref().map_err(|e| e.downcast_ref()),
            Err(Some(AuthError::Rejected))
        ) {
            self.credentials.reject(&token);
        }
        result
    }

    /// One unretried call. A rejected credential is forgotten as in [`Self::call`].
    pub(crate) async fn call_once(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Raw> {
        let token = self.credentials.current().ok_or(AuthError::NotLoggedIn)?;
        self.gateway.set_online(true);
        let raw = self
            .transport
            .call_once(method, path, query.pairs(), body, &token)
            .await?;
        if rejected_credential(raw.status, &raw.body) {
            self.credentials.reject(&token);
            return Err(AuthError::Rejected.into());
        }
        Ok(raw)
    }

    pub(crate) async fn get(&self, path: &str, query: &Query) -> Result<Value> {
        self.rest().get(path, query).await
    }
}

/// The native host's REST port: one unretried call with the saved credential.
#[cfg(feature = "native")]
impl Http for Discord {
    async fn send(&self, request: Request) -> Result<Raw> {
        let method = match request.method {
            platform::Method::Get => Method::GET,
            platform::Method::Post => Method::POST,
            platform::Method::Put => Method::PUT,
            platform::Method::Patch => Method::PATCH,
            platform::Method::Delete => Method::DELETE,
        };
        let query = request
            .query
            .into_iter()
            .fold(Query::new(), |q, (key, value)| q.set(key, value));
        self.call_once(method, &request.path, &query, request.body.as_ref())
            .await
    }
}

impl<H: Http> Rest<'_, H> {
    async fn request(
        &self,
        method: platform::Method,
        path: &str,
        query: &Query,
        body: Option<Value>,
    ) -> Result<Raw> {
        self.http
            .send(Request {
                method,
                path: path.to_owned(),
                query: query.pairs().to_vec(),
                body,
            })
            .await
    }

    async fn get(&self, path: &str, query: &Query) -> Result<Value> {
        let raw = self
            .request(platform::Method::Get, path, query, None)
            .await?;
        read_response(path, raw)
    }

    /// Read-only endpoints that accept their parameters as JSON.
    async fn post_read(&self, path: &str, body: impl Serialize) -> Result<Value> {
        let body = serde_json::to_value(body)?;
        let raw = self
            .request(platform::Method::Post, path, &Query::new(), Some(body))
            .await?;
        read_response(path, raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host with no native transport: proves the typed read endpoints run
    /// over any `Http` port (the hosted Worker's path).
    struct FakeHttp {
        status: u16,
        body: Value,
        seen: std::cell::RefCell<Vec<Request>>,
    }

    impl Http for FakeHttp {
        fn send(&self, request: Request) -> impl std::future::Future<Output = Result<Raw>> {
            self.seen.borrow_mut().push(request);
            std::future::ready(Ok(Raw {
                status: self.status,
                body: self.body.clone(),
                retry_after: None,
                message: None,
            }))
        }
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut future = std::pin::pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("fake Http is always ready"),
        }
    }

    #[test]
    fn typed_reads_run_over_any_http_port() {
        let http = FakeHttp {
            status: 200,
            body: serde_json::json!({"id": "11", "channel_id": "10", "content": "hi",
                "author": {"id": "5", "username": "a"}, "timestamp": "2026-01-01T00:00:00Z"}),
            seen: std::cell::RefCell::default(),
        };
        let read = block_on(Rest::new(&http).message(10, 11)).unwrap();
        assert_eq!(read.raw["id"], "11");
        let sent = &http.seen.borrow()[0];
        assert_eq!(sent.method, platform::Method::Get);
        assert_eq!(sent.path, "/channels/10/messages/11");

        let limited = FakeHttp {
            status: 429,
            body: serde_json::json!({"retry_after": 1.5, "global": false}),
            seen: std::cell::RefCell::default(),
        };
        let error = block_on(Rest::new(&limited).message(10, 11)).err().unwrap();
        assert!(matches!(
            error.downcast_ref::<RestError>(),
            Some(RestError::RateLimited { retry_after: Some(r), .. }) if (*r - 1.5).abs() < f64::EPSILON
        ));

        let indexing = FakeHttp {
            status: 202,
            body: serde_json::json!({"retry_after": 2, "documents_indexed": 0}),
            seen: std::cell::RefCell::default(),
        };
        let error = block_on(Rest::new(&indexing).message(10, 11))
            .err()
            .unwrap();
        assert!(matches!(
            error.downcast_ref::<RestError>(),
            Some(RestError::Indexing { .. })
        ));
    }

    #[test]
    fn retryable_responses_surface_the_delay_and_keep_zero_for_indexing() {
        let response = |status, fixture: &str| {
            let body: Value = serde_json::from_str(fixture).unwrap();
            read_response(
                "/fixture",
                Raw {
                    status,
                    body,
                    retry_after: None,
                    message: None,
                },
            )
            .unwrap_err()
            .downcast::<RestError>()
            .unwrap()
        };
        assert!(matches!(
            response(
                202,
                include_str!("../../../tests/fixtures/discord/rest/search-indexing-202-zero.json")
            ),
            RestError::Indexing {
                retry_after: Some(0.0),
                code: Some(110_000),
                ..
            }
        ));
        assert!(matches!(
            response(429, include_str!("../../../tests/fixtures/discord/rest/rate-limit-global-429.json")),
            RestError::RateLimited { retry_after: Some(delay), global: Some(true), .. } if delay > 0.0
        ));
    }
}
