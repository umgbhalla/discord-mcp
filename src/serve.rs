//! `discord-mcp serve`: the local headless instance (docs/target/HOSTS.md,
//! Q2–Q5). One long-lived process owns the account's writer lease and serves
//! MCP over streamable HTTP on loopback to every local client.

use std::{
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use discord_client::{Discord, data_dir, platform::Clock};
use discord_mcp_server::{DiscordServer, InboxTools};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::{Request, Response, StatusCode, body::Incoming, header};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio_util::sync::CancellationToken;

const DEFAULT_PORT: u16 = 8765;
/// How long in-flight requests may finish after a shutdown signal.
const DRAIN: Duration = Duration::from_secs(5);

pub async fn run(discord: Arc<Discord>, inbox: InboxTools) -> Result<()> {
    let port = match std::env::var("DISCORD_MCP_SERVE_PORT") {
        Ok(value) => value.parse().context("invalid DISCORD_MCP_SERVE_PORT")?,
        Err(_) => DEFAULT_PORT,
    };
    let token = Arc::new(load_token(&data_dir()?)?);
    // Loopback only: there is no option to bind anything else (HOSTS.md Q5).
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("could not listen on {addr}"))?;
    let shutdown = CancellationToken::new();
    let config =
        StreamableHttpServerConfig::default().with_cancellation_token(shutdown.child_token());
    let factory = {
        let discord = discord.clone();
        move || {
            Ok(DiscordServer::new(
                discord.clone(),
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
                inbox,
            ))
        }
    };
    let service =
        StreamableHttpService::new(factory, LocalSessionManager::default().into(), config);
    eprintln!("discord-mcp serving MCP on http://{addr}/mcp (bearer token in serve.token)");

    let mut connections = tokio::task::JoinSet::new();
    let signal = shutdown_signal();
    tokio::pin!(signal);
    loop {
        tokio::select! {
            () = &mut signal => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let service = service.clone();
                let token = token.clone();
                let stopping = shutdown.clone();
                connections.spawn(async move {
                    let handler = hyper::service::service_fn(move |req: Request<Incoming>| {
                        let mut service = service.clone();
                        let token = token.clone();
                        async move { Ok::<_, Infallible>(handle(&mut service, &token, port, req).await) }
                    });
                    let builder = auto::Builder::new(TokioExecutor::new());
                    let connection = builder.serve_connection(TokioIo::new(stream), handler);
                    tokio::select! {
                        _ = connection => {}
                        () = stopping.cancelled() => {}
                    }
                });
            }
        }
    }
    // Drain (HOSTS.md Q3): stop accepting, give requests a bounded time, then
    // end the Gateway session resumably. Checkpoints are already committed.
    drop(listener);
    shutdown.cancel();
    let _ = tokio::time::timeout(DRAIN, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    discord.shutdown();
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(())
}

type Body = BoxBody<Bytes, Infallible>;

async fn handle<S>(
    service: &mut S,
    token: &str,
    port: u16,
    req: Request<Incoming>,
) -> Response<Body>
where
    S: tower_service::Service<Request<Incoming>, Response = Response<Body>, Error = Infallible>,
{
    if req.uri().path() != "/mcp" {
        return plain(StatusCode::NOT_FOUND, "Not found");
    }
    if !authorized(&req, token) {
        return plain(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    if let Some(origin) = req.headers().get(header::ORIGIN)
        && !local_origin(origin.as_bytes(), port)
    {
        return plain(StatusCode::FORBIDDEN, "Forbidden origin");
    }
    match service.call(req).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

fn authorized(req: &Request<Incoming>, token: &str) -> bool {
    use sha2::{Digest, Sha256};
    use subtle::ConstantTimeEq;
    let supplied = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    supplied.is_some_and(|supplied| {
        bool::from(Sha256::digest(supplied.as_bytes()).ct_eq(&Sha256::digest(token.as_bytes())))
    })
}

/// Only this listener's own loopback origins; this blocks DNS rebinding.
fn local_origin(origin: &[u8], port: u16) -> bool {
    [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
    ]
    .iter()
    .any(|allowed| allowed.as_bytes() == origin)
}

fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from_static(text.as_bytes())).boxed());
    *response.status_mut() = status;
    response
}

/// The bearer token in `serve.token` (mode 0600), created on first start.
fn load_token(dir: &Path) -> Result<String> {
    let path = dir.join("serve.token");
    match std::fs::read_to_string(&path) {
        Ok(token) if token.trim().len() >= 32 => return Ok(token.trim().to_owned()),
        Ok(_) => bail!("{} is too short; delete it to regenerate", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
    }
    std::fs::create_dir_all(dir)?;
    let mut bytes = [0u8; 32];
    discord_client::platform::native::SystemClock.fill_random(&mut bytes);
    let token = bytes.iter().fold(String::with_capacity(64), |mut hex, b| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
        hex
    });
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(
        &mut options
            .open(&path)
            .with_context(|| format!("could not create {}", path.display()))?,
        token.as_bytes(),
    )?;
    Ok(token)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
