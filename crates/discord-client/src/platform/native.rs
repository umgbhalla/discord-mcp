//! Native implementations of the platform ports: the wreq transport for REST
//! and the Gateway, the system clock, an in-process wake slot, and the
//! keychain/environment credential.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rsa::rand_core::{OsRng, RngCore};
use wreq::ws::{
    WebSocket,
    message::{CloseCode, CloseFrame, Message},
};

use super::{
    Clock, Credential, CredentialSource, Frame, GatewayConnector, GatewaySocket, Http, Method, Raw,
    Request, Scheduler, token_digest,
};
use crate::{Discord, Query, credentials::Credentials, transport::Transport};

impl Http for Discord {
    async fn send(&self, request: Request) -> Result<Raw> {
        let method = match request.method {
            Method::Get => wreq::Method::GET,
            Method::Post => wreq::Method::POST,
            Method::Put => wreq::Method::PUT,
            Method::Patch => wreq::Method::PATCH,
            Method::Delete => wreq::Method::DELETE,
        };
        let query = request
            .query
            .into_iter()
            .fold(Query::new(), |q, (key, value)| q.set(key, value));
        self.call_once(method, &request.path, &query, request.body.as_ref())
            .await
    }
}

/// Opens Gateway sockets through the shared native transport.
pub struct NativeGateway {
    transport: Arc<Transport>,
}

impl Discord {
    /// A Gateway connector over this client's transport.
    pub fn gateway_connector(&self) -> NativeGateway {
        NativeGateway {
            transport: Arc::clone(&self.transport),
        }
    }
}

impl GatewayConnector for NativeGateway {
    type Socket = NativeSocket;

    async fn connect(&self, url: &str) -> Result<NativeSocket> {
        Ok(NativeSocket(self.transport.websocket(url).await?))
    }
}

/// A native Gateway WebSocket.
pub struct NativeSocket(WebSocket);

impl GatewaySocket for NativeSocket {
    async fn send(&mut self, frame: Frame) -> Result<()> {
        Ok(self.0.send(to_message(frame)).await?)
    }

    async fn recv(&mut self) -> Option<Result<Frame>> {
        loop {
            match self.0.recv().await? {
                // Ping and pong frames are skipped; the transport answers pings itself.
                Ok(message) => {
                    if let Some(frame) = from_message(message) {
                        return Some(Ok(frame));
                    }
                }
                Err(error) => return Some(Err(error.into())),
            }
        }
    }
}

fn to_message(frame: Frame) -> Message {
    match frame {
        Frame::Text(text) => Message::text(text),
        Frame::Binary(bytes) => Message::binary(bytes),
        Frame::Close(close) => Message::Close(close.map(|(code, reason)| CloseFrame {
            code: CloseCode::from(code),
            reason: reason.into(),
        })),
    }
}

fn from_message(message: Message) -> Option<Frame> {
    match message {
        Message::Text(text) => Some(Frame::Text(text.as_str().to_owned())),
        Message::Binary(bytes) => Some(Frame::Binary(bytes.to_vec())),
        Message::Close(close) => {
            Some(Frame::Close(close.map(|frame| {
                (u16::from(frame.code), frame.reason.as_str().to_owned())
            })))
        }
        _ => None,
    }
}

/// System time, tokio timers and OS randomness.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        i64::try_from(ms).unwrap_or(i64::MAX)
    }

    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    fn random(&self) -> f64 {
        // 53 random bits make a uniform double in [0, 1).
        #[expect(
            clippy::cast_precision_loss,
            reason = "a 53-bit integer is exact in f64"
        )]
        let unit = (OsRng.next_u64() >> 11) as f64 / (1_u64 << 53) as f64;
        unit
    }
}

/// One in-process wake slot. The native runtime loop sleeps until the armed
/// deadline; the earliest deadline wins.
#[derive(Debug, Default)]
pub struct WakeSlot {
    deadline: Mutex<Option<i64>>,
}

impl Scheduler for WakeSlot {
    fn arm(&self, deadline_ms: i64) -> Result<()> {
        let mut slot = self.deadline.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(slot.map_or(deadline_ms, |current| current.min(deadline_ms)));
        Ok(())
    }

    fn armed(&self) -> Result<Option<i64>> {
        Ok(*self.deadline.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl WakeSlot {
    /// Takes the pending deadline once it is due, leaving the slot empty.
    pub fn take_due(&self, now_ms: i64) -> Option<i64> {
        let mut slot = self.deadline.lock().unwrap_or_else(PoisonError::into_inner);
        let due = slot.filter(|deadline| *deadline <= now_ms);
        if due.is_some() {
            *slot = None;
        }
        due
    }
}

impl CredentialSource for Credentials {
    fn current(&self) -> Result<Option<Credential>> {
        Ok(Self::current(self).map(|token| Credential {
            digest: token_digest(&token),
            token,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_through_native_messages() {
        for frame in [
            Frame::Text("{\"op\":1}".into()),
            Frame::Binary(vec![1, 2, 3]),
            Frame::Close(Some((4000, "reconnect".into()))),
            Frame::Close(None),
        ] {
            assert_eq!(from_message(to_message(frame.clone())), Some(frame));
        }
    }

    #[test]
    fn wake_slot_keeps_the_earliest_deadline_and_fires_once() {
        let slot = WakeSlot::default();
        slot.arm(5_000).unwrap();
        slot.arm(2_000).unwrap();
        slot.arm(9_000).unwrap();
        assert_eq!(slot.armed().unwrap(), Some(2_000));
        assert_eq!(slot.take_due(1_999), None);
        assert_eq!(slot.take_due(2_000), Some(2_000));
        assert_eq!(
            slot.take_due(10_000),
            None,
            "a fired wake is not delivered twice"
        );
    }

    #[test]
    fn system_clock_random_is_a_unit_interval() {
        let clock = SystemClock;
        for _ in 0..1_000 {
            let r = clock.random();
            assert!((0.0..1.0).contains(&r));
        }
        assert!(clock.now_ms() > 1_700_000_000_000);
    }
}
