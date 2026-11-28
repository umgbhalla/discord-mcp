//! The Worker's platform ports: a `Date`/`Delay` clock with `crypto`
//! randomness, the account object's Gateway WebSocket, and the Durable Object
//! alarm. REST and the credential are the account object's own (`inbox.rs`),
//! because they carry its network route and secret.

use std::time::Duration;

use discord_client::platform::{Clock, Frame, GatewayConnector, GatewaySocket, Scheduler};
use futures::StreamExt;
use wasm_bindgen::JsCast;
use worker::{Date, Delay, Storage, WebSocket, WebsocketEvent, web_sys};

use crate::discord::DiscordNetwork;

/// `Date.now()`, `setTimeout` via [`Delay`], `Math.random()` and
/// `crypto.getRandomValues`.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkerClock;

impl Clock for WorkerClock {
    fn now_ms(&self) -> i64 {
        i64::try_from(Date::now().as_millis()).unwrap_or(i64::MAX)
    }

    async fn sleep(&self, ms: u64) {
        Delay::from(Duration::from_millis(ms)).await;
    }

    fn random(&self) -> f64 {
        js_sys::Math::random()
    }

    fn fill_random(&self, bytes: &mut [u8]) {
        let buffer = js_sys::Uint8Array::new_with_length(u32::try_from(bytes.len()).unwrap_or(0));
        let crypto = js_sys::Reflect::get(&js_sys::global(), &"crypto".into()).ok();
        let filled = crypto.and_then(|crypto| {
            let fill = js_sys::Reflect::get(&crypto, &"getRandomValues".into()).ok()?;
            fill.dyn_into::<js_sys::Function>()
                .ok()?
                .call1(&crypto, &buffer)
                .ok()
        });
        assert!(filled.is_some(), "crypto.getRandomValues is unavailable");
        buffer.copy_to(bytes);
    }
}

/// The account object's durable alarm: the one pending wake.
pub struct DoAlarm(pub Storage);

impl std::ops::Deref for DoAlarm {
    type Target = Storage;
    fn deref(&self) -> &Storage {
        &self.0
    }
}

impl Scheduler for DoAlarm {
    async fn arm(&self, deadline_ms: i64) -> anyhow::Result<()> {
        let now = WorkerClock.now_ms();
        if let Some(armed) = self.armed().await?
            && armed > now
            && armed <= deadline_ms
        {
            return Ok(()); // the earlier pending wake already covers it
        }
        self.0
            .set_alarm(deadline_ms.saturating_sub(now).max(0))
            .await
            .map_err(|e| anyhow::anyhow!("could not arm the alarm: {e}"))
    }

    async fn armed(&self) -> anyhow::Result<Option<i64>> {
        self.0
            .get_alarm()
            .await
            .map_err(|e| anyhow::anyhow!("could not read the alarm: {e}"))
    }
}

/// An accepted Gateway WebSocket. A local task pumps its events into a
/// channel, so the socket owns its receiver instead of borrowing the stream.
pub struct WorkerSocket {
    ws: WebSocket,
    events: futures::channel::mpsc::UnboundedReceiver<worker::Result<WebsocketEvent>>,
}

impl GatewaySocket for WorkerSocket {
    async fn send(&mut self, frame: Frame) -> anyhow::Result<()> {
        match frame {
            Frame::Text(text) => self.ws.send_with_str(text),
            Frame::Binary(bytes) => self.ws.send_with_bytes(bytes),
            Frame::Close(close) => {
                let (code, reason) = close.map_or((None, None), |(c, r)| (Some(c), Some(r)));
                self.ws.close(code, reason)
            }
        }
        .map_err(|e| anyhow::anyhow!("gateway send failed: {e}"))
    }

    async fn recv(&mut self) -> Option<anyhow::Result<Frame>> {
        let event = self.events.next().await?;
        Some(match event {
            Ok(WebsocketEvent::Message(message)) => match (message.text(), message.bytes()) {
                (Some(text), _) => Ok(Frame::Text(text)),
                (None, Some(bytes)) => Ok(Frame::Binary(bytes)),
                (None, None) => Err(anyhow::anyhow!("empty gateway message")),
            },
            Ok(WebsocketEvent::Close(close)) => {
                Ok(Frame::Close(Some((close.code(), close.reason()))))
            }
            Err(e) => Err(anyhow::anyhow!("gateway receive failed: {e}")),
        })
    }
}

/// Opens Gateway sockets through the account's network route. An empty URL
/// uses the configured Gateway; otherwise it is a checkpoint's resume origin,
/// which the route validates before connecting.
impl GatewayConnector for DiscordNetwork {
    type Socket = WorkerSocket;

    async fn connect(&self, url: &str) -> anyhow::Result<WorkerSocket> {
        let resume = (!url.is_empty()).then_some(url);
        let ws = self.connect_gateway(resume).await.map_err(|e| match e {
            crate::discord::UpgradeError::RateLimited(seconds) => {
                anyhow::Error::new(discord_client::platform::RateLimited {
                    // Whole milliseconds; `retry_seconds` already rejected
                    // negative and non-finite values.
                    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    retry_after_ms: seconds.map(|s| (s * 1000.0).ceil() as u64),
                })
            }
            crate::discord::UpgradeError::Failed(message) => anyhow::Error::msg(message),
        })?;
        // workerd delivers binary messages as Blobs unless asked otherwise,
        // and a Blob reads as zero bytes; ask for ArrayBuffers (register G15).
        let raw: &web_sys::WebSocket = ws.as_ref();
        js_sys::Reflect::set(raw, &"binaryType".into(), &"arraybuffer".into())
            .map_err(|_| anyhow::anyhow!("could not select binary Gateway frames"))?;
        let (sender, events) = futures::channel::mpsc::unbounded();
        let pump = ws.clone();
        worker::wasm_bindgen_futures::spawn_local(async move {
            // Register the listener before accept() so no event is missed.
            let mut stream = match pump.events() {
                Ok(stream) => stream,
                Err(e) => {
                    let _ = sender.unbounded_send(Err(e));
                    return;
                }
            };
            if let Err(e) = pump.accept() {
                let _ = sender.unbounded_send(Err(e));
                return;
            }
            while let Some(event) = stream.next().await {
                if sender.unbounded_send(event).is_err() {
                    break; // the socket was dropped
                }
            }
        });
        Ok(WorkerSocket { ws, events })
    }
}
