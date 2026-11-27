//! Sans-IO Gateway connection driver: the protocol policy every host shares.
//!
//! A host owns the socket, the timer and how dispatches are applied. It feeds
//! the driver each received text frame and each due timer, and performs the
//! [`Action`]s it returns. The driver decides HELLO handling, IDENTIFY versus
//! RESUME, heartbeat timing and expiry, server heartbeat requests, RECONNECT,
//! `INVALID_SESSION` backoff, dispatch validation and the handshake timeout.
//! Being free of I/O it runs on any runtime and is tested without sockets.
//!
//! Times are Unix milliseconds from the host's clock.

use std::time::Duration;

use serde_json::{Value, json};

use crate::gateway_protocol::{
    ConnectionEnd, GatewaySession, GatewaySupervisor, Heartbeats, identify_payload,
};

const HELLO: u64 = 10;
const HEARTBEAT: u64 = 1;
const HEARTBEAT_ACK: u64 = 11;
const IDENTIFY: u64 = 2;
const RESUME: u64 = 6;
const RECONNECT: u64 = 7;
const INVALID_SESSION: u64 = 9;
const DISPATCH: u64 = 0;

/// What the host must do next.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Send this packet (`{"op": .., "d": ..}`) as a text frame.
    Send(Value),
    /// Close the socket with this code.
    Close(u16),
    /// Apply this dispatch. The host commits it (or not) through
    /// [`GatewaySession::dispatch`] and calls [`Driver::dispatched`].
    Dispatch {
        event: String,
        seq: u64,
        data: Value,
    },
    /// Discord invalidated the session (`INVALID_SESSION`): live state is no
    /// longer current until the next READY or RESUMED.
    Disconnected,
    /// Discord withdrew the session: the stored resume checkpoint is void.
    InvalidateCheckpoint,
    /// The connection is over; report this to the supervisor.
    End(ConnectionEnd),
}

/// How this connection identifies.
#[derive(Clone, Debug)]
pub struct Identity {
    pub token: String,
    pub properties: Value,
    pub client_state: Value,
    pub compress: bool,
    pub large_threshold: Option<u8>,
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    AwaitHello,
    /// IDENTIFY or RESUME sent, no dispatch yet.
    Handshaking,
    Live,
    Ended,
}

/// One connection's protocol state.
pub struct Driver {
    identity: Identity,
    timeout_ms: i64,
    /// Connected to the resume host from the checkpoint.
    resume_host: bool,
    phase: Phase,
    start_ms: i64,
    beats: Option<Heartbeats>,
    /// Re-identify at this time after `INVALID_SESSION`.
    identify_at: Option<i64>,
    handshake_deadline: i64,
}

impl Driver {
    pub fn new(identity: Identity, timeout: Duration, resume_host: bool, now_ms: i64) -> Self {
        let timeout_ms = i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX);
        Self {
            identity,
            timeout_ms,
            resume_host,
            phase: Phase::AwaitHello,
            start_ms: now_ms,
            beats: None,
            identify_at: None,
            handshake_deadline: now_ms.saturating_add(timeout_ms),
        }
    }

    /// A driver for a connection whose HELLO the host already handled and
    /// whose IDENTIFY or RESUME it sent just now (see [`handshake`]).
    /// Heartbeats count from HELLO; the handshake timeout counts from now.
    pub fn after_hello(
        identity: Identity,
        timeout: Duration,
        resume_host: bool,
        (hello_at_ms, interval): (i64, Duration),
        jitter: f64,
        now_ms: i64,
    ) -> Option<Self> {
        let mut driver = Self::new(identity, timeout, resume_host, hello_at_ms);
        driver.beats = Some(Heartbeats::new(interval, jitter)?);
        driver.phase = Phase::Handshaking;
        driver.handshake_deadline = now_ms.saturating_add(driver.timeout_ms);
        Some(driver)
    }

    /// Whether a dispatch has arrived on this connection.
    pub fn is_live(&self) -> bool {
        self.phase == Phase::Live
    }

    /// The earliest time [`Self::on_timer`] has work to do.
    pub fn next_deadline(&self) -> Option<i64> {
        if self.phase == Phase::Ended {
            return None;
        }
        let beat = self.beats.as_ref().map(|b| self.at(b.deadline()));
        let handshake = (self.phase != Phase::Live && self.identify_at.is_none())
            .then_some(self.handshake_deadline);
        [beat, self.identify_at, handshake]
            .into_iter()
            .flatten()
            .min()
    }

    /// Handle one received text frame. `jitter` is uniform in `[0, 1)`.
    pub fn on_text(
        &mut self,
        text: &str,
        now_ms: i64,
        session: &mut GatewaySession,
        supervisor: &mut GatewaySupervisor,
        jitter: f64,
    ) -> Vec<Action> {
        let Ok(packet) = serde_json::from_str::<Value>(text) else {
            if self.phase == Phase::Ended {
                return Vec::new();
            }
            return self.end(4000, ConnectionEnd::Malformed);
        };
        self.on_packet(packet, now_ms, session, supervisor, jitter)
    }

    /// Handle one decoded packet (JSON or ETF decoded by the host).
    pub fn on_packet(
        &mut self,
        packet: Value,
        now_ms: i64,
        session: &mut GatewaySession,
        supervisor: &mut GatewaySupervisor,
        jitter: f64,
    ) -> Vec<Action> {
        if self.phase == Phase::Ended {
            return Vec::new();
        }
        let Some(op) = packet["op"].as_u64() else {
            return self.end(4000, ConnectionEnd::Malformed);
        };
        if self.phase == Phase::AwaitHello {
            return match op {
                HELLO => self.hello(&packet["d"], now_ms, session, jitter),
                RECONNECT => self.end(4000, ConnectionEnd::ReconnectNow),
                _ => self.end(4000, ConnectionEnd::Malformed),
            };
        }
        match op {
            HEARTBEAT_ACK => {
                let elapsed = self.since_start(now_ms);
                if let Some(beats) = self.beats.as_mut() {
                    beats.acknowledge(elapsed);
                }
                Vec::new()
            }
            HEARTBEAT => vec![self.heartbeat(now_ms, session, false)],
            RECONNECT => self.end(4000, ConnectionEnd::ReconnectNow),
            INVALID_SESSION => {
                let Some(resumable) = packet["d"].as_bool() else {
                    return self.end(4000, ConnectionEnd::Malformed);
                };
                self.invalid_session(resumable, now_ms, session, supervisor, jitter)
            }
            DISPATCH => self.dispatch(packet, now_ms),
            _ => Vec::new(), // unknown opcodes are ignored
        }
    }

    /// The host committed (or skipped) a dispatch: the session is live and
    /// a long replay may continue while dispatches keep arriving.
    pub fn dispatched(&mut self, now_ms: i64) {
        if self.phase == Phase::Handshaking {
            self.phase = Phase::Live;
        }
        self.handshake_deadline = now_ms.saturating_add(self.timeout_ms);
    }

    /// Handle every timer due at `now_ms`.
    pub fn on_timer(&mut self, now_ms: i64, session: &mut GatewaySession) -> Vec<Action> {
        if self.phase == Phase::Ended {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if self.phase == Phase::AwaitHello && now_ms >= self.handshake_deadline {
            return self.end(4000, ConnectionEnd::Reconnect);
        }
        if let Some(beats) = self.beats.as_ref()
            && now_ms >= self.at(beats.deadline())
        {
            if beats.expired(self.since_start(now_ms)) {
                return self.end(4000, ConnectionEnd::Reconnect);
            }
            actions.push(self.heartbeat(now_ms, session, true));
        }
        if let Some(at) = self.identify_at
            && now_ms >= at
        {
            self.identify_at = None;
            actions.push(self.identify_or_resume(session));
            self.phase = Phase::Handshaking;
            self.handshake_deadline = now_ms.saturating_add(self.timeout_ms);
        } else if self.phase == Phase::Handshaking
            && self.identify_at.is_none()
            && now_ms >= self.handshake_deadline
        {
            actions.extend(self.end(4000, ConnectionEnd::Reconnect));
        }
        actions
    }

    fn hello(
        &mut self,
        data: &Value,
        now_ms: i64,
        session: &mut GatewaySession,
        jitter: f64,
    ) -> Vec<Action> {
        let Some(interval) = data["heartbeat_interval"].as_u64().filter(|ms| *ms > 0) else {
            return self.end(4000, ConnectionEnd::Malformed);
        };
        let Some(beats) = Heartbeats::new(Duration::from_millis(interval), jitter) else {
            return self.end(4000, ConnectionEnd::Malformed);
        };
        self.start_ms = now_ms;
        self.beats = Some(beats);
        self.phase = Phase::Handshaking;
        self.handshake_deadline = now_ms.saturating_add(self.timeout_ms);
        vec![self.identify_or_resume(session)]
    }

    fn identify_or_resume(&self, session: &mut GatewaySession) -> Action {
        Action::Send(handshake(&self.identity, session))
    }

    fn heartbeat(&mut self, now_ms: i64, session: &GatewaySession, scheduled: bool) -> Action {
        let elapsed = self.since_start(now_ms);
        if let Some(beats) = self.beats.as_mut() {
            beats.sent(elapsed, scheduled);
        }
        Action::Send(json!({ "op": HEARTBEAT, "d": session.sequence() }))
    }

    fn invalid_session(
        &mut self,
        resumable: bool,
        now_ms: i64,
        session: &mut GatewaySession,
        supervisor: &mut GatewaySupervisor,
        jitter: f64,
    ) -> Vec<Action> {
        let mut actions = vec![Action::Disconnected];
        if self.resume_host || (resumable && session.resume_origin().is_some()) {
            actions.extend(self.end(4000, ConnectionEnd::InvalidSession(resumable)));
            return actions;
        }
        if !resumable && session.resume_origin().is_some() {
            actions.push(Action::InvalidateCheckpoint);
        }
        if self.identify_at.is_none() {
            let wait = supervisor.invalid_session_delay(session, resumable, jitter);
            let wait_ms = i64::try_from(wait.as_millis()).unwrap_or(i64::MAX);
            self.identify_at = Some(now_ms.saturating_add(wait_ms));
        }
        actions
    }

    fn dispatch(&mut self, mut packet: Value, now_ms: i64) -> Vec<Action> {
        if self.identify_at.is_some() {
            // Discord must not dispatch between INVALID_SESSION and re-identify.
            return self.end(4000, ConnectionEnd::Malformed);
        }
        let event = packet["t"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let (Some(event), Some(seq)) = (event, packet["s"].as_u64()) else {
            return self.end(4000, ConnectionEnd::Malformed);
        };
        self.handshake_deadline = now_ms.saturating_add(self.timeout_ms);
        vec![Action::Dispatch {
            event,
            seq,
            data: packet["d"].take(),
        }]
    }

    fn end(&mut self, code: u16, end: ConnectionEnd) -> Vec<Action> {
        self.phase = Phase::Ended;
        vec![Action::Close(code), Action::End(end)]
    }

    fn since_start(&self, now_ms: i64) -> Duration {
        Duration::from_millis(u64::try_from(now_ms - self.start_ms).unwrap_or(0))
    }

    fn at(&self, offset: Duration) -> i64 {
        self.start_ms
            .saturating_add(i64::try_from(offset.as_millis()).unwrap_or(i64::MAX))
    }
}

/// The handshake packet: RESUME when the session holds a resumable
/// checkpoint, otherwise IDENTIFY with a fresh session.
pub fn handshake(identity: &Identity, session: &mut GatewaySession) -> Value {
    if let Some(data) = session.resume_payload(&identity.token) {
        return json!({ "op": RESUME, "d": data });
    }
    *session = GatewaySession::default();
    json!({
        "op": IDENTIFY,
        "d": identify_payload(
            &identity.token,
            &identity.properties,
            &identity.client_state,
            identity.compress,
            identity.large_threshold,
        ),
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;
    use crate::gateway_protocol::SessionCheckpoint;

    fn identity() -> Identity {
        Identity {
            token: "tok".into(),
            properties: json!({"os": "test"}),
            client_state: json!({"guild_versions": {}}),
            compress: false,
            large_threshold: None,
        }
    }

    fn resumable(seq: u64) -> GatewaySession {
        let saved: SessionCheckpoint = serde_json::from_value(json!({
            "account_id": 1, "credential_generation": 1, "writer_generation": 1,
            "session_id": "sess", "resume_gateway_url": "wss://gateway-us-east1-b.discord.gg",
            "sequence": seq,
        }))
        .unwrap();
        GatewaySession::restore(saved, 1, 1, 2).unwrap()
    }

    fn driver(now: i64) -> Driver {
        Driver::new(identity(), Duration::from_secs(30), false, now)
    }

    fn supervisor() -> GatewaySupervisor {
        GatewaySupervisor::new(NonZeroU32::new(60).unwrap())
    }

    fn op(actions: &[Action]) -> Vec<u64> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Send(p) => p["op"].as_u64(),
                _ => None,
            })
            .collect()
    }

    fn hello(d: &mut Driver, s: &mut GatewaySession, now: i64) -> Vec<Action> {
        d.on_text(
            r#"{"op":10,"d":{"heartbeat_interval":1000}}"#,
            now,
            s,
            &mut supervisor(),
            0.5,
        )
    }

    #[test]
    fn hello_identifies_a_fresh_session() {
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        let actions = hello(&mut d, &mut s, 0);
        assert_eq!(op(&actions), vec![IDENTIFY]);
        let Action::Send(packet) = &actions[0] else {
            panic!()
        };
        assert_eq!(packet["d"]["token"], "tok");
        assert_eq!(packet["d"]["properties"]["os"], "test");
        assert!(!d.is_live());
    }

    #[test]
    fn hello_resumes_a_checkpointed_session() {
        let mut s = resumable(42);
        let mut d = driver(0);
        let actions = hello(&mut d, &mut s, 0);
        assert_eq!(op(&actions), vec![RESUME]);
        let Action::Send(packet) = &actions[0] else {
            panic!()
        };
        assert_eq!(packet["d"]["session_id"], "sess");
        assert_eq!(packet["d"]["seq"], 42);
    }

    #[test]
    fn first_packet_must_be_hello_or_reconnect() {
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        let actions = d.on_text(
            r#"{"op":0,"t":"X","s":1,"d":{}}"#,
            0,
            &mut s,
            &mut supervisor(),
            0.5,
        );
        assert_eq!(
            actions,
            vec![Action::Close(4000), Action::End(ConnectionEnd::Malformed)]
        );
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        let actions = d.on_text(r#"{"op":7,"d":null}"#, 0, &mut s, &mut supervisor(), 0.5);
        assert_eq!(
            actions,
            vec![
                Action::Close(4000),
                Action::End(ConnectionEnd::ReconnectNow)
            ]
        );
        assert!(
            d.on_text(r#"{"op":10}"#, 1, &mut s, &mut supervisor(), 0.5)
                .is_empty(),
            "ended stays ended"
        );
    }

    #[test]
    fn heartbeats_follow_the_interval_and_expire_without_ack() {
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        hello(&mut d, &mut s, 0);
        let first = d.next_deadline().unwrap();
        assert!(
            first > 0 && first <= 1_000,
            "first beat is jittered within the interval"
        );
        assert_eq!(op(&d.on_timer(first, &mut s)), vec![HEARTBEAT]);
        d.on_text(r#"{"op":11}"#, first + 10, &mut s, &mut supervisor(), 0.5);
        let second = d.next_deadline().unwrap();
        assert!(second > first);
        assert_eq!(op(&d.on_timer(second, &mut s)), vec![HEARTBEAT]);
        // No ACK for the second beat: the next deadline ends the connection.
        let third = d.next_deadline().unwrap();
        assert_eq!(
            d.on_timer(third, &mut s),
            vec![Action::Close(4000), Action::End(ConnectionEnd::Reconnect)]
        );
    }

    #[test]
    fn server_heartbeat_request_is_answered_with_the_sequence() {
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        hello(&mut d, &mut s, 0);
        let actions = d.on_text(r#"{"op":1,"d":null}"#, 5, &mut s, &mut supervisor(), 0.5);
        assert_eq!(actions, vec![Action::Send(json!({"op": 1, "d": null}))]);
    }

    #[test]
    fn dispatches_are_validated_and_go_live() {
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        hello(&mut d, &mut s, 0);
        let actions = d.on_text(
            r#"{"op":0,"t":"READY","s":1,"d":{"x":1}}"#,
            10,
            &mut s,
            &mut supervisor(),
            0.5,
        );
        assert_eq!(
            actions,
            vec![Action::Dispatch {
                event: "READY".into(),
                seq: 1,
                data: json!({"x": 1})
            }]
        );
        d.dispatched(10);
        assert!(d.is_live());
        let bad = d.on_text(
            r#"{"op":0,"t":"","s":2,"d":{}}"#,
            11,
            &mut s,
            &mut supervisor(),
            0.5,
        );
        assert_eq!(
            bad,
            vec![Action::Close(4000), Action::End(ConnectionEnd::Malformed)]
        );
    }

    #[test]
    fn handshake_times_out_without_a_dispatch() {
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        hello(&mut d, &mut s, 0);
        let actions = d.on_timer(30_000, &mut s);
        assert!(actions.contains(&Action::End(ConnectionEnd::Reconnect)));
    }

    #[test]
    fn invalid_session_reidentifies_after_backoff() {
        // A long heartbeat interval keeps beats out of the way of the re-identify timer.
        let slow_hello = r#"{"op":10,"d":{"heartbeat_interval":600000}}"#;
        let (mut d, mut s) = (driver(0), GatewaySession::default());
        let mut sup = supervisor();
        d.on_text(slow_hello, 0, &mut s, &mut sup, 0.5);
        let actions = d.on_text(r#"{"op":9,"d":false}"#, 100, &mut s, &mut sup, 0.5);
        assert_eq!(
            actions,
            vec![Action::Disconnected],
            "no checkpoint to invalidate, no close"
        );
        let at = d.next_deadline().unwrap();
        assert!(at >= 100 + 1_000, "Discord asks for a 1–5 s wait, got {at}");
        assert!(!op(&d.on_timer(at - 1, &mut s)).contains(&IDENTIFY));
        assert_eq!(op(&d.on_timer(at, &mut s)), vec![IDENTIFY]);

        // A dispatch before re-identifying is a protocol error.
        let (mut early, mut es) = (driver(0), GatewaySession::default());
        early.on_text(slow_hello, 0, &mut es, &mut supervisor(), 0.5);
        early.on_text(
            r#"{"op":9,"d":false}"#,
            100,
            &mut es,
            &mut supervisor(),
            0.5,
        );
        let bad = early.on_text(
            r#"{"op":0,"t":"X","s":1,"d":{}}"#,
            200,
            &mut es,
            &mut supervisor(),
            0.5,
        );
        assert!(bad.contains(&Action::End(ConnectionEnd::Malformed)));
    }

    #[test]
    fn invalid_session_on_a_resumable_checkpoint_ends_for_the_supervisor() {
        let mut s = resumable(7);
        let mut d = driver(0);
        hello(&mut d, &mut s, 0);
        let actions = d.on_text(r#"{"op":9,"d":true}"#, 5, &mut s, &mut supervisor(), 0.5);
        assert_eq!(
            actions,
            vec![
                Action::Disconnected,
                Action::Close(4000),
                Action::End(ConnectionEnd::InvalidSession(true))
            ]
        );
        let mut s = resumable(7);
        let mut d = driver(0);
        hello(&mut d, &mut s, 0);
        let actions = d.on_text(r#"{"op":9,"d":false}"#, 5, &mut s, &mut supervisor(), 0.5);
        assert!(actions.contains(&Action::InvalidateCheckpoint));
    }
}
