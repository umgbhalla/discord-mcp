use std::{fmt, time::Duration};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use wreq::{Client, RequestBuilder, header::RETRY_AFTER};

#[derive(Debug)]
pub struct Throttled {
    pub retry_after: Option<Duration>,
}

impl fmt::Display for Throttled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HTTP 429: stopped after one attempt")
    }
}

impl std::error::Error for Throttled {}

pub fn client() -> Result<Client> {
    Client::builder()
        .redirect(wreq::redirect::Policy::none())
        .retry(wreq::retry::never())
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| anyhow::anyhow!("cannot initialize the HTTP transport"))
}

pub struct Reply {
    pub status: u16,
    pub session: Option<String>,
    pub body: Vec<u8>,
}

pub async fn send(request: RequestBuilder) -> Result<Reply> {
    let response = request.send().await.ok().context("HTTP transport failed")?;
    let status = response.status().as_u16();
    let header_delay = response.headers().get(RETRY_AFTER)
        .and_then(|header| header.to_str().ok())
        .and_then(|raw| raw.parse().ok())
        .and_then(seconds);
    let session = response.headers().get("Mcp-Session-Id")
        .and_then(|header| header.to_str().ok())
        .map(str::to_owned);
    let body = response.bytes().await;
    if status == 429 {
        let retry_after = body.as_ref().ok()
            .and_then(|body| serde_json::from_slice::<Value>(body).ok())
            .and_then(|value| value["retry_after"].as_f64())
            .and_then(seconds)
            .or(header_delay);
        return Err(Throttled { retry_after }.into());
    }
    ensure!((200..300).contains(&status), "HTTP request failed ({status})");
    Ok(Reply { status, session, body: body.ok().context("could not read HTTP response")?.to_vec() })
}

pub fn seconds(value: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(value).ok()
}
