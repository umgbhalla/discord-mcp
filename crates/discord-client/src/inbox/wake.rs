//! When a host must wake next: the one policy for on-demand hosts (the
//! Worker's account object, idle after an active window) and always-on hosts
//! (a native process). Pure decisions; the host arms its own timer or alarm.
//! See `docs/target/RUNTIME.md` ("Service ownership and lifecycle").

/// How long a request keeps an on-demand host active.
pub const ACTIVE_WINDOW_MS: i64 = 600_000;
/// Retry interval for recovery while unhealthy, and for due work after idle.
pub const RECOVERY_MS: i64 = 60_000;

/// Host lifecycle policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// `Some(ms)`: on demand, active for `ms` after the last request.
    /// `None`: always on.
    pub active_window_ms: Option<i64>,
    pub recovery_ms: i64,
    /// Wake to recover while the session is unhealthy (the on-demand host
    /// reconnects from its alarm; an always-on host has its own supervisor).
    pub recover_unhealthy: bool,
}

impl Policy {
    /// The hosted account object.
    pub const ON_DEMAND: Self = Self {
        active_window_ms: Some(ACTIVE_WINDOW_MS),
        recovery_ms: RECOVERY_MS,
        recover_unhealthy: true,
    };
    /// A long-lived native process.
    pub const ALWAYS_ON: Self = Self {
        active_window_ms: None,
        recovery_ms: RECOVERY_MS,
        recover_unhealthy: false,
    };
}

/// Why the host is deciding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A client request arrived.
    Request,
    /// The armed wake fired.
    Alarm,
    /// Background progress (a session ended, a job finished).
    Progress,
}

/// What the host knows at decision time. Times are Unix milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    pub now: i64,
    pub last_request: i64,
    /// Extends activity past the window, e.g. to verify before running a
    /// persisted job after idle.
    pub job_window_until: i64,
    /// The earliest due background job.
    pub job_deadline: Option<i64>,
    pub healthy: bool,
    pub preloading: bool,
    /// The host stopped for good (rejected credential, throttled, halted).
    pub terminal: bool,
}

impl Policy {
    /// Whether the host's active period is over.
    pub fn idle(&self, now: i64, last_request: i64, job_window_until: i64) -> bool {
        self.active_window_ms.is_some_and(|window| {
            now >= last_request.saturating_add(window) && now >= job_window_until
        })
    }

    /// The next wake deadline, or `None` when nothing needs one.
    pub fn next_wake(&self, input: &Inputs, reason: Reason) -> Option<i64> {
        if input.terminal {
            return None;
        }
        let now = input.now;
        let recover = now.saturating_add(self.recovery_ms);
        let Some(window) = self.active_window_ms else {
            // Always on: only due work needs a timer.
            return input.job_deadline.map(|at| at.max(now));
        };
        let active_until = input
            .last_request
            .saturating_add(window)
            .max(input.job_window_until);
        if now >= active_until {
            // Idle: wake only for due work, after a recovery delay if it is
            // already due, so the account is verified before it runs.
            let due = input.job_deadline?;
            return Some(if due <= now { recover } else { due });
        }
        let due = if self.recover_unhealthy && (!input.healthy || input.preloading) {
            recover
        } else {
            input.job_deadline.map_or(active_until, |at| {
                if at <= now && reason == Reason::Alarm {
                    recover
                } else {
                    at.max(now + 1)
                }
            })
        };
        Some(active_until.min(due))
    }

    /// Whether an already-armed wake can stand in for `deadline`: it is still
    /// in the future and no later than needed. A duplicate decision reuses it.
    pub fn reuse_armed(armed: Option<i64>, now: i64, deadline: i64) -> bool {
        armed.is_some_and(|at| at > now && at <= deadline)
    }

    /// Whether to persist the last-request time now. Requests coalesce writes
    /// over one recovery interval; alarms and progress always checkpoint it.
    pub fn persist_last_request(&self, last: i64, recorded: i64, reason: Reason) -> bool {
        last > recorded && (reason != Reason::Request || last - recorded >= self.recovery_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Policy = Policy::ON_DEMAND;

    fn active(now: i64) -> Inputs {
        Inputs {
            now,
            last_request: now,
            healthy: true,
            ..Inputs::default()
        }
    }

    #[test]
    fn active_host_wakes_at_window_end_or_earlier_job() {
        let input = active(1_000);
        assert_eq!(
            P.next_wake(&input, Reason::Request),
            Some(1_000 + ACTIVE_WINDOW_MS)
        );
        let job = Inputs {
            job_deadline: Some(5_000),
            ..input
        };
        assert_eq!(P.next_wake(&job, Reason::Request), Some(5_000));
    }

    #[test]
    fn unhealthy_or_preloading_host_recovers_on_the_recovery_interval() {
        let input = Inputs {
            healthy: false,
            ..active(1_000)
        };
        assert_eq!(
            P.next_wake(&input, Reason::Progress),
            Some(1_000 + RECOVERY_MS)
        );
        let preloading = Inputs {
            preloading: true,
            ..active(1_000)
        };
        assert_eq!(
            P.next_wake(&preloading, Reason::Progress),
            Some(1_000 + RECOVERY_MS)
        );
    }

    #[test]
    fn idle_host_stops_unless_work_is_due() {
        let now = 10 * ACTIVE_WINDOW_MS;
        let idle = Inputs {
            now,
            last_request: 0,
            healthy: true,
            ..Inputs::default()
        };
        assert!(P.idle(now, 0, 0));
        assert_eq!(
            P.next_wake(&idle, Reason::Alarm),
            None,
            "idle with no job sleeps"
        );
        let later = Inputs {
            job_deadline: Some(now + 5_000),
            ..idle
        };
        assert_eq!(P.next_wake(&later, Reason::Alarm), Some(now + 5_000));
        let overdue = Inputs {
            job_deadline: Some(now - 1),
            ..idle
        };
        assert_eq!(
            P.next_wake(&overdue, Reason::Alarm),
            Some(now + RECOVERY_MS)
        );
    }

    #[test]
    fn duplicate_wake_is_idempotent_and_reuses_the_armed_alarm() {
        let input = Inputs {
            job_deadline: Some(5_000),
            ..active(1_000)
        };
        let first = P.next_wake(&input, Reason::Alarm).unwrap();
        let again = P.next_wake(&input, Reason::Alarm).unwrap();
        assert_eq!(first, again, "same inputs, same deadline");
        assert!(
            Policy::reuse_armed(Some(first), 1_000, first),
            "a duplicate keeps the armed wake"
        );
        assert!(
            !Policy::reuse_armed(Some(first + 1), 1_000, first),
            "a later wake is replaced"
        );
        assert!(
            !Policy::reuse_armed(Some(900), 1_000, first),
            "a past wake is replaced"
        );
    }

    #[test]
    fn missing_alarm_after_eviction_is_rearmed() {
        // After eviction the host has no armed wake: it must arm one.
        let input = active(1_000);
        let deadline = P.next_wake(&input, Reason::Alarm).unwrap();
        assert!(!Policy::reuse_armed(None, 1_000, deadline));
    }

    #[test]
    fn overdue_job_inside_the_window_runs_now_on_request_and_waits_on_alarm() {
        let input = Inputs {
            job_deadline: Some(500),
            ..active(1_000)
        };
        assert_eq!(P.next_wake(&input, Reason::Request), Some(1_001));
        assert_eq!(
            P.next_wake(&input, Reason::Alarm),
            Some(1_000 + RECOVERY_MS)
        );
    }

    #[test]
    fn terminal_hosts_never_wake_and_always_on_hosts_wake_only_for_jobs() {
        let terminal = Inputs {
            terminal: true,
            ..active(1_000)
        };
        assert_eq!(P.next_wake(&terminal, Reason::Alarm), None);
        let native = Policy::ALWAYS_ON;
        assert!(!native.idle(10 * ACTIVE_WINDOW_MS, 0, 0));
        assert_eq!(native.next_wake(&active(1_000), Reason::Progress), None);
        let job = Inputs {
            job_deadline: Some(4_000),
            ..active(1_000)
        };
        assert_eq!(native.next_wake(&job, Reason::Progress), Some(4_000));
        let overdue = Inputs {
            job_deadline: Some(10),
            ..active(1_000)
        };
        assert_eq!(native.next_wake(&overdue, Reason::Progress), Some(1_000));
    }

    #[test]
    fn last_request_writes_coalesce_for_requests_only() {
        assert!(!P.persist_last_request(1_000, 1_000, Reason::Request));
        assert!(!P.persist_last_request(1_000 + RECOVERY_MS - 1, 1_000, Reason::Request));
        assert!(P.persist_last_request(1_000 + RECOVERY_MS, 1_000, Reason::Request));
        assert!(P.persist_last_request(1_001, 1_000, Reason::Alarm));
    }
}
