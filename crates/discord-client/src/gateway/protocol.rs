//! Gateway lifecycle shared by native sockets and durable account hosts.
//! Persist a checkpoint with the projection changes for the same dispatch.
//! Restore it only after loading those projections and verifying their owner.

use std::{collections::VecDeque, num::NonZeroU32, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The fields needed to resume from the last committed dispatch. Contains no token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCheckpoint {
    account_id: u64,
    credential_generation: u64,
    writer_generation: u64,
    session_id: String,
    resume_gateway_url: String,
    sequence: u64,
}

impl SessionCheckpoint {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn account_id(&self) -> u64 {
        self.account_id
    }
    pub fn credential_generation(&self) -> u64 {
        self.credential_generation
    }
    pub fn writer_generation(&self) -> u64 {
        self.writer_generation
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
}

/// Accept only a Gateway origin. A restored checkpoint must never redirect a
/// token to a different service, use plaintext, or supply its own query.
pub fn gateway_origin(url: &str) -> Option<&str> {
    let origin = url.strip_suffix('/').unwrap_or(url);
    let authority = origin.strip_prefix("wss://")?;
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    let label = host.strip_suffix(".discord.gg")?;
    let valid = label == "gateway"
        || label.strip_prefix("gateway-").is_some_and(|region| {
            !region.is_empty()
                && region
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    valid.then_some(origin)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Sequence {
    Apply,
    Duplicate,
    Gap,
    Fenced,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DispatchOwner {
    account_id: u64,
    credential: u64,
    writer: u64,
}

/// Capability flags sent on IDENTIFY (as the web client, yapfast and
/// mautrix-discord use them). Inventoried in `docs/target/00-identity-layer.md` (F11).
pub const CAPABILITIES: u64 = 1_734_653;

/// The IDENTIFY (op 2) `d` payload. Every host sends the same fields in the same
/// order; each host supplies its own client `properties`. Presence "unknown"
/// lets Discord apply the user's saved status.
#[must_use]
pub fn identify_payload(
    token: &str,
    properties: &Value,
    client_state: &Value,
    compress: bool,
    large_threshold: Option<u8>,
) -> Value {
    let mut identify = json!({
        "token": token,
        "capabilities": CAPABILITIES,
        "properties": properties,
        "presence": { "status": "unknown", "since": 0, "activities": [], "afk": false },
        "compress": compress,
        "client_state": client_state,
    });
    if let Some(threshold) = large_threshold {
        identify["large_threshold"] = json!(threshold);
    }
    identify
}

/// Tracks the last accepted sequence even when READY omitted the resume URL.
#[derive(Default)]
pub struct GatewaySession {
    checkpoint: Option<SessionCheckpoint>,
    sequence: Option<u64>,
    fence: Option<DispatchOwner>,
}

impl GatewaySession {
    /// The host must claim the writer generation and rehydrate its matching
    /// projections before replay. The credential generation belongs to the
    /// verified account and survives process restarts.
    pub fn restore(
        mut saved: SessionCheckpoint,
        account_id: u64,
        credential_generation: u64,
        writer_generation: u64,
    ) -> Option<Self> {
        if account_id == 0
            || saved.account_id != account_id
            || saved.credential_generation != credential_generation
            || writer_generation <= saved.writer_generation
            || saved.session_id.is_empty()
            || gateway_origin(&saved.resume_gateway_url).is_none()
        {
            return None;
        }
        saved.writer_generation = writer_generation;
        Some(Self {
            sequence: Some(saved.sequence),
            checkpoint: Some(saved),
            fence: Some(DispatchOwner {
                account_id,
                credential: credential_generation,
                writer: writer_generation,
            }),
        })
    }

    fn baseline(data: &Value, sequence: u64, owner: DispatchOwner) -> Option<SessionCheckpoint> {
        Some(SessionCheckpoint {
            account_id: owner.account_id,
            credential_generation: owner.credential,
            writer_generation: owner.writer,
            session_id: data["session_id"]
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned(),
            resume_gateway_url: gateway_origin(data["resume_gateway_url"].as_str()?)?.to_owned(),
            sequence,
        })
    }

    pub fn checkpoint(&self) -> Option<&SessionCheckpoint> {
        self.checkpoint.as_ref()
    }

    /// Rollback may rehydrate a reducer only from this exact committed
    /// sequence, account, session and writer generation.
    pub fn matches_committed(&self, stored: &SessionCheckpoint) -> bool {
        self.checkpoint.as_ref() == Some(stored)
    }

    pub fn resume_origin(&self) -> Option<&str> {
        gateway_origin(&self.checkpoint.as_ref()?.resume_gateway_url)
    }

    pub fn resume_payload(&self, token: &str) -> Option<Value> {
        let checkpoint = self.checkpoint.as_ref()?;
        Some(json!({"token":token, "session_id":checkpoint.session_id, "seq":checkpoint.sequence}))
    }

    pub fn sequence(&self) -> Option<u64> {
        self.sequence
    }

    pub fn classify(&self, next: u64) -> Sequence {
        match self.sequence {
            Some(last) if next <= last => Sequence::Duplicate,
            Some(last) if last.checked_add(1) == Some(next) => Sequence::Apply,
            _ => Sequence::Gap,
        }
    }

    pub fn replayed_ready(&self, data: &Value, next: u64) -> bool {
        // A missing resume URL only disables RESUME. It must not disable
        // sequence checks on the active socket. Fresh IDENTIFY clears the cursor.
        self.sequence.is_some_and(|last| next <= last)
            && self
                .checkpoint
                .as_ref()
                .is_none_or(|c| data["session_id"].as_str() == Some(c.session_id.as_str()))
    }

    /// The host commits its projection changes and this candidate checkpoint
    /// in one transaction. A failed or skipped dispatch leaves the cursor intact.
    pub fn dispatch<E>(
        &mut self,
        event: &str,
        data: &Value,
        next: u64,
        credential_generation: u64,
        writer_generation: u64,
        persist: impl FnOnce(Option<&SessionCheckpoint>) -> Result<(), E>,
    ) -> Result<Sequence, E> {
        if event.is_empty() {
            // A host that received no dispatch name cannot apply the event
            // or vouch for access after its sequence.
            return Ok(Sequence::Gap);
        }
        let account_id = if event == "READY" {
            let Some(id) = data["user"]["id"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|id| *id != 0)
            else {
                return Ok(Sequence::Fenced);
            };
            id
        } else if let Some(owner) = self.fence {
            owner.account_id
        } else {
            return Ok(Sequence::Gap);
        };
        let fence = DispatchOwner {
            account_id,
            credential: credential_generation,
            writer: writer_generation,
        };
        if self.fence.is_some_and(|active| active != fence) {
            return Ok(Sequence::Fenced);
        }
        let candidate = if event == "READY" {
            if self.replayed_ready(data, next) {
                return Ok(Sequence::Duplicate);
            }
            // Only a new IDENTIFY can establish a new baseline. A second
            // READY cannot skip or rewind a live session's dispatch cursor.
            if self.sequence.is_some() {
                return Ok(Sequence::Gap);
            }
            Self::baseline(data, next, fence)
        } else {
            let disposition = self.classify(next);
            if disposition != Sequence::Apply {
                return Ok(disposition);
            }
            self.checkpoint.clone().map(|mut c| {
                c.sequence = next;
                c
            })
        };
        persist(candidate.as_ref())?;
        self.sequence = Some(next);
        self.checkpoint = candidate;
        self.fence = Some(fence);
        Ok(Sequence::Apply)
    }

    pub fn invalid_session(&mut self, resumable: bool) {
        if !resumable {
            *self = Self::default();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    Resume,
    Identify,
    RejectCredential,
    Throttle,
    Stop,
}

pub fn close_action(code: u16) -> CloseAction {
    match code {
        1000 | 1001 | 4003 | 4007 | 4009 => CloseAction::Identify,
        4004 => CloseAction::RejectCredential,
        4008 | 4015 => CloseAction::Throttle,
        4010..=4014 | 4016 => CloseAction::Stop,
        _ => CloseAction::Resume,
    }
}

/// The host reports the reason a socket ended, including errors before HELLO.
#[derive(Debug, PartialEq, Eq)]
pub enum ConnectionEnd {
    Reconnect,
    ReconnectNow,
    InvalidSession(bool),
    Malformed,
    Stopped,
    Closed(u16),
    Halt(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recovery {
    RetryAfter(Duration),
    RejectCredential,
    Stopped,
    Halt(String),
}

/// Chooses the next handshake, reconnect delay, or terminal outcome. A host
/// supplies its committed session cursor when a socket disconnects.
pub struct GatewaySupervisor {
    failures: u32,
    last_protocol_error: Option<u16>,
    max_backoff: NonZeroU32,
}

impl Default for GatewaySupervisor {
    fn default() -> Self {
        Self::new(NonZeroU32::new(60).unwrap())
    }
}

impl GatewaySupervisor {
    pub fn new(max_backoff: NonZeroU32) -> Self {
        Self {
            failures: 0,
            last_protocol_error: None,
            max_backoff,
        }
    }

    /// An open socket can retry its handshake after `INVALID_SESSION`. Count
    /// those attempts against the same backoff as replacement sockets.
    pub fn invalid_session_delay(
        &mut self,
        session: &mut GatewaySession,
        resumable: bool,
        jitter: f64,
    ) -> Duration {
        session.invalid_session(resumable);
        let maximum = Duration::from_secs(u64::from(self.max_backoff.get()));
        let backoff = capped_delay(self.failures, jitter, maximum);
        self.failures = self.failures.saturating_add(1);
        let protocol_wait = Duration::from_secs_f64(1.0 + 4.0 * jitter.clamp(0.0, 1.0));
        backoff.max(protocol_wait)
    }

    pub fn disconnected(
        &mut self,
        session: &mut GatewaySession,
        end: ConnectionEnd,
        uptime: Duration,
        jitter: f64,
    ) -> Recovery {
        let maximum = Duration::from_secs(u64::from(self.max_backoff.get()));
        if uptime >= maximum {
            self.failures = 0;
            self.last_protocol_error = None;
        }
        // These codes permit reconnect, but a repeat on the next socket
        // means our payload is still invalid. Surface that error to tools.
        let protocol_error = match end {
            ConnectionEnd::Closed(code @ (4001 | 4002 | 4005)) => Some(code),
            _ => None,
        };
        if let Some(code) = protocol_error
            && self.last_protocol_error == Some(code)
        {
            *session = GatewaySession::default();
            return Recovery::Halt(format!(
                "Discord repeatedly rejected the Gateway payload (close {code})"
            ));
        }
        self.last_protocol_error = protocol_error;
        let backoff = capped_delay(self.failures, jitter, maximum);
        let delay = match end {
            ConnectionEnd::Closed(code) => match close_action(code) {
                CloseAction::Resume => backoff,
                CloseAction::Identify => {
                    *session = GatewaySession::default();
                    backoff
                }
                CloseAction::Throttle => maximum.max(Duration::from_secs(60)),
                CloseAction::RejectCredential => {
                    *session = GatewaySession::default();
                    return Recovery::RejectCredential;
                }
                CloseAction::Stop => {
                    *session = GatewaySession::default();
                    return Recovery::Halt(format!("Discord closed the Gateway with code {code}"));
                }
            },
            ConnectionEnd::Malformed => {
                *session = GatewaySession::default();
                backoff
            }
            ConnectionEnd::InvalidSession(resumable) => {
                return Recovery::RetryAfter(
                    self.invalid_session_delay(session, resumable, jitter),
                );
            }
            ConnectionEnd::ReconnectNow if self.failures == 0 => Duration::ZERO,
            ConnectionEnd::ReconnectNow | ConnectionEnd::Reconnect => backoff,
            ConnectionEnd::Stopped => {
                *session = GatewaySession::default();
                return Recovery::Stopped;
            }
            ConnectionEnd::Halt(reason) => return Recovery::Halt(reason),
        };
        self.failures = self.failures.saturating_add(1);
        Recovery::RetryAfter(delay)
    }
}

/// Monotonic time since socket open. Incoming dispatches do not move either
/// deadline. An immediate heartbeat request cannot postpone an outstanding ACK.
pub struct Heartbeats {
    interval: Duration,
    next: Duration,
    outstanding: VecDeque<Duration>,
}

impl Heartbeats {
    pub fn new(interval: Duration, jitter: f64) -> Option<Self> {
        if interval.is_zero() || !(0.0..1.0).contains(&jitter) {
            return None;
        }
        Some(Self {
            interval,
            next: interval.mul_f64(jitter),
            outstanding: VecDeque::new(),
        })
    }

    pub fn deadline(&self) -> Duration {
        self.outstanding.front().map_or(self.next, |sent| {
            self.next.min(sent.saturating_add(self.interval))
        })
    }

    pub fn expired(&self, now: Duration) -> bool {
        self.outstanding
            .front()
            .is_some_and(|sent| now.saturating_sub(*sent) >= self.interval)
    }

    pub fn sent(&mut self, now: Duration, scheduled: bool) {
        self.outstanding.push_back(now);
        if scheduled {
            self.next = now.saturating_add(self.interval);
        }
    }

    pub fn acknowledge(&mut self, now: Duration) -> Option<Duration> {
        self.outstanding
            .pop_front()
            .map(|sent| now.saturating_sub(sent))
    }
}

pub fn reconnect_delay(failures: u32, jitter: f64) -> Duration {
    capped_delay(failures, jitter, Duration::from_secs(60))
}

fn capped_delay(failures: u32, jitter: f64, maximum: Duration) -> Duration {
    let base = Duration::from_secs(1 << failures.min(33));
    base.mul_f64(0.5 + jitter.clamp(0.0, 1.0)).min(maximum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_after_restart_checks_owner_and_sequence() {
        let mut session = GatewaySession::default();
        session.dispatch("READY", &json!({"user":{"id":"42"},"session_id":"s","resume_gateway_url":"wss://gateway-us-east1-b.discord.gg/"}), 5, 3, 1, |_| Ok::<_, ()>(())).unwrap();
        let wrong_owner = session.dispatch(
            "READY",
            &json!({"user":{"id":"43"},"session_id":"s"}),
            5,
            3,
            1,
            |_| -> Result<(), ()> { panic!("foreign READY reached the projection") },
        );
        assert_eq!(wrong_owner, Ok(Sequence::Fenced));
        let failure = session.dispatch("SOMETHING_NEW", &Value::Null, 6, 3, 1, |_| Err("rollback"));
        assert_eq!(failure, Err("rollback"));
        assert_eq!(session.sequence(), Some(5));
        session
            .dispatch("SOMETHING_NEW", &Value::Null, 6, 3, 1, |candidate| {
                assert_eq!(candidate.unwrap().sequence(), 6);
                Ok::<_, ()>(())
            })
            .unwrap();
        let saved = serde_json::to_vec(session.checkpoint().unwrap()).unwrap();
        let load = || serde_json::from_slice(&saved).unwrap();
        assert!(GatewaySession::restore(load(), 43, 3, 2).is_none());
        assert!(GatewaySession::restore(load(), 42, 4, 2).is_none());
        assert!(GatewaySession::restore(load(), 42, 3, 1).is_none());
        let mut restored = GatewaySession::restore(load(), 42, 3, 2).unwrap();
        for (credential, writer) in [(2, 2), (3, 1)] {
            let outcome = restored.dispatch(
                "MESSAGE_UPDATE",
                &Value::Null,
                7,
                credential,
                writer,
                |_| -> Result<(), ()> { panic!("stale writer reached the store") },
            );
            assert_eq!(outcome, Ok(Sequence::Fenced));
        }
        assert_eq!(restored.classify(6), Sequence::Duplicate);
        assert_eq!(restored.classify(7), Sequence::Apply);
        assert_eq!(restored.classify(8), Sequence::Gap);
        restored.invalid_session(true);
        assert_eq!(restored.resume_payload("fixture").unwrap()["seq"], 6);
        restored.invalid_session(false);
        assert!(restored.resume_payload("fixture").is_none());
        for url in [
            "ws://gateway.discord.gg",
            "wss://gateway.discord.gg@evil.test",
            "wss://gateway-a.evil.test",
            "wss://gateway.discord.gg:444",
            "wss://gateway.discord.gg/?v=1",
        ] {
            assert!(gateway_origin(url).is_none());
        }
    }

    #[test]
    fn a_replayed_ready_cannot_rewind_a_session_without_a_resume_url() {
        let mut session = GatewaySession::default();
        let ready = json!({"user":{"id":"42"},"session_id":"s"});
        session
            .dispatch("READY", &ready, 7, 1, 1, |_| Ok::<_, ()>(()))
            .unwrap();
        session
            .dispatch("MESSAGE_CREATE", &Value::Null, 8, 1, 1, |_| Ok::<_, ()>(()))
            .unwrap();
        assert!(session.resume_origin().is_none());
        let replay = session.dispatch("READY", &ready, 7, 1, 1, |_| -> Result<(), ()> {
            panic!("a replay reached the reducer")
        });
        assert_eq!(replay, Ok(Sequence::Duplicate));
        assert_eq!(session.sequence(), Some(8));
        session.invalid_session(false);
        assert!(!session.replayed_ready(&ready, 7));
    }

    #[test]
    fn missing_dispatch_name_cannot_advance_the_cursor() {
        let mut session = GatewaySession::default();
        session
            .dispatch("READY", &json!({"user":{"id":"42"}}), 7, 1, 1, |_| {
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(
            session.dispatch("", &Value::Null, 8, 1, 1, |_| -> Result<(), ()> {
                panic!("nameless dispatch applied")
            }),
            Ok(Sequence::Gap)
        );
        assert_eq!(session.sequence(), Some(7));
    }

    #[test]
    fn repeated_protocol_errors_stop_replaying_the_same_bad_payload() {
        for code in [4001, 4002, 4005] {
            let mut host = GatewaySupervisor::default();
            let mut session = GatewaySession::default();
            let mut close = || {
                host.disconnected(
                    &mut session,
                    ConnectionEnd::Closed(code),
                    Duration::from_secs(1),
                    0.5,
                )
            };
            assert!(matches!(close(), Recovery::RetryAfter(_)));
            assert!(
                matches!(close(), Recovery::Halt(reason) if reason.contains(&code.to_string()))
            );
        }
    }

    #[test]
    fn close_codes_choose_the_next_handshake() {
        for code in [1005, 1006, 4000, 4001, 4002, 4005] {
            assert_eq!(close_action(code), CloseAction::Resume);
        }
        for code in [1000, 1001, 4003, 4007, 4009] {
            assert_eq!(close_action(code), CloseAction::Identify);
        }
        for code in [4008, 4015] {
            assert_eq!(close_action(code), CloseAction::Throttle);
        }
        for code in [4010, 4011, 4012, 4013, 4014, 4016] {
            assert_eq!(close_action(code), CloseAction::Stop);
        }
        assert_eq!(close_action(4004), CloseAction::RejectCredential);
    }

    #[test]
    fn disconnect_policy_preserves_only_eligible_replay_cursors() {
        let mut host = GatewaySupervisor::default();
        let mut session = GatewaySession::default();
        session.dispatch("READY", &json!({"user":{"id":"3"},"session_id":"fixture","resume_gateway_url":"wss://gateway.discord.gg"}), 9, 1, 1, |_| Ok::<_,()>(())).unwrap();
        assert_eq!(
            host.disconnected(
                &mut session,
                ConnectionEnd::ReconnectNow,
                Duration::ZERO,
                0.5
            ),
            Recovery::RetryAfter(Duration::ZERO)
        );
        assert_eq!(
            host.disconnected(
                &mut session,
                ConnectionEnd::InvalidSession(true),
                Duration::ZERO,
                0.5
            ),
            Recovery::RetryAfter(Duration::from_secs(3))
        );
        assert_eq!(session.sequence(), Some(9));
        assert_eq!(
            host.disconnected(
                &mut session,
                ConnectionEnd::Closed(4008),
                Duration::ZERO,
                0.5
            ),
            Recovery::RetryAfter(Duration::from_secs(60))
        );
        assert_eq!(
            host.disconnected(
                &mut session,
                ConnectionEnd::Closed(4004),
                Duration::ZERO,
                0.5
            ),
            Recovery::RejectCredential
        );
        assert!(session.checkpoint().is_none());
    }

    #[test]
    fn invalid_handshakes_share_backoff_across_sockets() {
        let mut host = GatewaySupervisor::new(NonZeroU32::new(8).unwrap());
        let mut session = GatewaySession::default();
        for expected in [3, 3, 4, 8, 8] {
            assert_eq!(
                host.invalid_session_delay(&mut session, false, 0.5),
                Duration::from_secs(expected)
            );
        }
        assert_eq!(
            host.disconnected(
                &mut session,
                ConnectionEnd::ReconnectNow,
                Duration::ZERO,
                0.5
            ),
            Recovery::RetryAfter(Duration::from_secs(8))
        );
    }

    #[test]
    fn server_request_does_not_mask_a_missing_ack() {
        let sec = Duration::from_secs;
        let mut beats = Heartbeats::new(sec(10), 0.5).unwrap();
        assert_eq!(beats.deadline(), sec(5));
        beats.sent(sec(2), false);
        beats.sent(sec(5), true);
        assert_eq!(beats.deadline(), sec(12));
        assert!(beats.expired(sec(12)));
        assert_eq!(beats.acknowledge(sec(12)), Some(sec(10)));
        assert_eq!(beats.deadline(), sec(15));
        // The first ACK cannot acknowledge the second outstanding heartbeat.
        assert!(beats.expired(sec(15)));
        assert_eq!(beats.acknowledge(sec(15)), Some(sec(10)));
        assert!(!beats.expired(sec(15)));
        assert!(Heartbeats::new(Duration::ZERO, 0.0).is_none());
        assert_eq!(reconnect_delay(30, 0.999), sec(60));
    }

    #[test]
    fn identify_payload_keeps_field_order_and_host_properties() {
        let hosted = identify_payload(
            "t",
            &json!({"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"}),
            &json!({"guild_versions": {}}),
            false,
            None,
        );
        assert_eq!(
            hosted.to_string(),
            r#"{"token":"t","capabilities":1734653,"properties":{"os":"Cloudflare Workers","browser":"discord-mcp","device":"discord-mcp"},"presence":{"status":"unknown","since":0,"activities":[],"afk":false},"compress":false,"client_state":{"guild_versions":{}}}"#
        );
        let native = identify_payload(
            "t",
            &json!({}),
            &json!({"guild_versions": {}}),
            true,
            Some(100),
        );
        assert_eq!(native["compress"], true);
        assert_eq!(native["large_threshold"], 100);
        assert_eq!(
            native.as_object().unwrap().keys().next_back().unwrap(),
            "large_threshold"
        );
    }
}
