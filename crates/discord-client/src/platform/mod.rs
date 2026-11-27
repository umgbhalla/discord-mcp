//! Host ports: the only ways the engine reaches the network, time, wakes and
//! credentials. Native and hosted runtimes each implement these once; the
//! Discord logic above them is shared. See `docs/target/RUNTIME.md`
//! ("Platform adapters supply network, clock, SQLite, and scheduling") and
//! `docs/target/PROGRESS.md` (Phase A).
//!
//! SQLite is the existing [`crate::inbox::sql`] port (`Db`, `Backend`).
//!
//! Futures are not required to be `Send`: the Worker runs on a single-threaded
//! Wasm isolate and the native host drives them on its own runtime.

use std::future::Future;

use anyhow::Result;
use serde_json::Value;

pub use crate::inbox::model::Raw;

#[cfg(feature = "native")]
pub mod native;

/// Lowercase hex SHA-256 of a token: the digest every host uses to fence work
/// across credential rotations (`Store::claim_writer`).
pub fn token_digest(token: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

/// HTTP method for a Discord REST call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

/// One Discord REST request, relative to the API base (`/api/v9`).
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: Method,
    /// Path below the API base, starting with `/`.
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    /// JSON body; `None` sends no body.
    pub body: Option<Value>,
}

impl Request {
    pub fn get(path: impl Into<String>, query: Vec<(&'static str, String)>) -> Self {
        Self {
            method: Method::Get,
            path: path.into(),
            query,
            body: None,
        }
    }
}

/// Sends one Discord REST request with the host's credential and transport
/// policy (egress, timeouts, size caps) and returns the response as [`Raw`].
/// A rate-limited or failed call is returned as a status, not retried here.
pub trait Http {
    fn send(&self, request: Request) -> impl Future<Output = Result<Raw>>;
}

/// One Gateway WebSocket frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
    /// Close with an optional code and reason.
    Close(Option<(u16, String)>),
}

/// An open Gateway connection.
pub trait GatewaySocket {
    fn send(&mut self, frame: Frame) -> impl Future<Output = Result<()>>;
    /// The next frame, `None` once the connection has ended.
    fn recv(&mut self) -> impl Future<Output = Option<Result<Frame>>>;
}

/// Opens Gateway connections. The URL includes version, encoding and
/// compression query parameters chosen by the caller.
/// A connector's typed failure for a rate-limited Gateway upgrade (HTTP 429),
/// so a host can persist the cooldown instead of matching error text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimited {
    pub retry_after_ms: Option<u64>,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.retry_after_ms {
            Some(ms) => write!(
                f,
                "Discord rate limit exceeded (HTTP 429). Retry after {ms} ms."
            ),
            None => f.write_str("Discord rate limit exceeded (HTTP 429)"),
        }
    }
}

impl std::error::Error for RateLimited {}

pub trait GatewayConnector {
    type Socket: GatewaySocket;
    fn connect(&self, url: &str) -> impl Future<Output = Result<Self::Socket>>;
}

/// Wall time, timers and randomness.
pub trait Clock {
    /// Unix milliseconds.
    fn now_ms(&self) -> i64;
    /// Completes after at least `ms` milliseconds.
    fn sleep(&self, ms: u64) -> impl Future<Output = ()>;
    /// Uniform in `[0, 1)`, for heartbeat jitter and backoff.
    fn random(&self) -> f64;
    /// Fill `bytes` from a cryptographically secure source (cursor handles).
    fn fill_random(&self, bytes: &mut [u8]);
}

/// Durable wake-ups. A host keeps at most one pending wake: arming an earlier
/// deadline replaces a later one, arming a later deadline keeps the earlier
/// one, and a duplicate or early wake must be harmless to the engine.
pub trait Scheduler {
    /// Ensure a wake at or before `deadline_ms` (Unix milliseconds).
    fn arm(&self, deadline_ms: i64) -> impl Future<Output = Result<()>>;
    /// The pending wake, if any.
    fn armed(&self) -> impl Future<Output = Result<Option<i64>>>;
}

/// The account credential as the host currently holds it.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    pub token: String,
    /// Stable digest of the token, used to fence work across rotations
    /// (`Store::claim_writer`). Never the token itself.
    pub digest: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("token", &"<redacted>")
            .field("digest", &self.digest)
            .finish()
    }
}

/// Where the credential comes from (keychain, environment, Worker secret).
/// Hosts re-read it on each request or wake so a rotation is seen; the engine
/// compares digests and fences pending work when it changes.
pub trait CredentialSource {
    fn current(&self) -> Result<Option<Credential>>;
}

/// What changed since the last observation of the credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialChange {
    /// The first credential seen.
    First,
    Unchanged,
    /// A different token: the host must fence pending work
    /// (`Store::claim_writer` with the new digest) and drop live sessions.
    Rotated,
    /// No credential is available.
    Missing,
}

/// Remembers the credential digest a host is running with, so a rotation is
/// noticed on the next request or wake instead of after a restart.
#[derive(Debug, Default)]
pub struct CredentialWatch {
    digest: Option<String>,
}

impl CredentialWatch {
    pub fn observe(&mut self, current: Option<&Credential>) -> CredentialChange {
        let Some(current) = current else {
            self.digest = None;
            return CredentialChange::Missing;
        };
        let change = match &self.digest {
            None => CredentialChange::First,
            Some(digest) if *digest == current.digest => return CredentialChange::Unchanged,
            Some(_) => CredentialChange::Rotated,
        };
        self.digest = Some(current.digest.clone());
        change
    }
}

/// Everything one host supplies to the engine.
pub trait Platform {
    type Http: Http;
    type Gateway: GatewayConnector;
    type Clock: Clock;
    type Scheduler: Scheduler;
    type Credentials: CredentialSource;

    fn http(&self) -> &Self::Http;
    fn gateway(&self) -> &Self::Gateway;
    fn clock(&self) -> &Self::Clock;
    fn scheduler(&self) -> &Self::Scheduler;
    fn credentials(&self) -> &Self::Credentials;
}

#[cfg(test)]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "in-memory fakes are always ready; the ports are async for real hosts"
)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use serde_json::json;

    use super::*;

    /// Drives a future that never waits on I/O (all fakes are ready).
    fn ready<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("fake port should be ready"),
        }
    }

    #[derive(Default)]
    struct Fake {
        sent: RefCell<Vec<Request>>,
        frames: RefCell<VecDeque<Frame>>,
        wake: Cell<Option<i64>>,
        token: RefCell<String>,
    }

    impl Http for Fake {
        async fn send(&self, request: Request) -> Result<Raw> {
            self.sent.borrow_mut().push(request);
            Ok(Raw {
                status: 200,
                body: json!({"ok": true}),
                retry_after: None,
                message: None,
            })
        }
    }

    struct Socket<'a>(&'a Fake);

    impl GatewaySocket for Socket<'_> {
        async fn send(&mut self, frame: Frame) -> Result<()> {
            self.0.frames.borrow_mut().push_back(frame);
            Ok(())
        }
        async fn recv(&mut self) -> Option<Result<Frame>> {
            self.0.frames.borrow_mut().pop_front().map(Ok)
        }
    }

    struct Connector<'a>(&'a Fake);

    impl<'a> GatewayConnector for Connector<'a> {
        type Socket = Socket<'a>;
        async fn connect(&self, _url: &str) -> Result<Socket<'a>> {
            Ok(Socket(self.0))
        }
    }

    impl Clock for Fake {
        fn now_ms(&self) -> i64 {
            1_000
        }
        async fn sleep(&self, _ms: u64) {}
        fn random(&self) -> f64 {
            0.5
        }
        fn fill_random(&self, bytes: &mut [u8]) {
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = u8::try_from(i % 256).unwrap_or(0) ^ 0x5a;
            }
        }
    }

    impl Scheduler for Fake {
        async fn arm(&self, deadline_ms: i64) -> Result<()> {
            let earliest = self.wake.get().map_or(deadline_ms, |w| w.min(deadline_ms));
            self.wake.set(Some(earliest));
            Ok(())
        }
        async fn armed(&self) -> Result<Option<i64>> {
            Ok(self.wake.get())
        }
    }

    impl CredentialSource for Fake {
        fn current(&self) -> Result<Option<Credential>> {
            let token = self.token.borrow().clone();
            Ok((!token.is_empty()).then(|| Credential {
                digest: format!("d{}", token.len()),
                token,
            }))
        }
    }

    #[test]
    fn ports_compose_without_native_dependencies() {
        let fake = Fake::default();
        let raw =
            ready(fake.send(Request::get("/users/@me", vec![("limit", "1".into())]))).unwrap();
        assert_eq!(raw.status, 200);
        assert_eq!(fake.sent.borrow()[0].path, "/users/@me");

        let mut socket = ready(Connector(&fake).connect("wss://gateway.example/?v=9")).unwrap();
        ready(socket.send(Frame::Text("{}".into()))).unwrap();
        assert_eq!(
            ready(socket.recv()).unwrap().unwrap(),
            Frame::Text("{}".into())
        );
        assert!(ready(socket.recv()).is_none());

        ready(fake.arm(5_000)).unwrap();
        ready(fake.arm(9_000)).unwrap();
        ready(fake.arm(3_000)).unwrap();
        assert_eq!(
            ready(fake.armed()).unwrap(),
            Some(3_000),
            "earliest deadline wins"
        );

        assert!(fake.current().unwrap().is_none());
        *fake.token.borrow_mut() = "secret".into();
        let credential = fake.current().unwrap().unwrap();
        assert!(
            !format!("{credential:?}").contains("secret"),
            "debug output redacts the token"
        );
        assert_eq!(fake.now_ms(), 1_000);
    }

    #[test]
    fn credential_watch_reports_first_unchanged_rotated_and_missing() {
        let credential = |token: &str| Credential {
            token: token.into(),
            digest: token_digest(token),
        };
        let mut watch = CredentialWatch::default();
        assert_eq!(
            watch.observe(Some(&credential("a"))),
            CredentialChange::First
        );
        assert_eq!(
            watch.observe(Some(&credential("a"))),
            CredentialChange::Unchanged
        );
        assert_eq!(
            watch.observe(Some(&credential("b"))),
            CredentialChange::Rotated
        );
        assert_eq!(
            watch.observe(Some(&credential("b"))),
            CredentialChange::Unchanged
        );
        assert_eq!(watch.observe(None), CredentialChange::Missing);
        assert_eq!(
            watch.observe(Some(&credential("b"))),
            CredentialChange::First
        );
    }
}
