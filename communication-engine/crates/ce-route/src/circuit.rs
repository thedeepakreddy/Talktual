//! Circuit state machine (CE-P12-R006).
//!
//! * **Closed:** counted failures add up while they are consecutive; any
//!   success clears them. At `failure_threshold` the circuit opens.
//! * **Open:** the adapter is out of new decisions until the cooldown has
//!   passed on the injected clock. Late results of workers that already run
//!   change nothing.
//! * **Half-open:** at most `half_open_probes` probes run at a time. The
//!   first probe that succeeds closes the circuit; the first that fails
//!   opens it again for a full cooldown. A probe that ends without a verdict
//!   gives its place back.
//!
//! Only probes of the current half-open episode have a say in it, so a
//! worker from before the circuit opened (or a probe from an earlier
//! episode) can neither close nor reopen it.

use ce_core::route::{CircuitPolicy, CircuitState, FailureClass};
use ce_core::time::MonotonicTime;

/// Whether an adapter may take new work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Yes.
    Closed,
    /// Yes, as a probe.
    Probe,
    /// No.
    Blocked,
}

/// Names the half-open episode a probe belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe(u64);

/// A state change to report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    /// Before.
    pub from: CircuitState,
    /// After.
    pub to: CircuitState,
    /// The failure that caused it, if one did.
    pub class: Option<FailureClass>,
}

/// One adapter's circuit.
#[derive(Clone, Debug)]
pub struct Circuit {
    state: CircuitState,
    episode: u64,
}

impl Default for Circuit {
    fn default() -> Self {
        Self::new()
    }
}

impl Circuit {
    /// Closed, without failures.
    pub fn new() -> Self {
        Self {
            state: CircuitState::Closed { failures: 0 },
            episode: 0,
        }
    }

    /// Current state.
    pub fn state(&self) -> CircuitState {
        self.state
    }

    /// Whether new work may start now. Changes nothing.
    pub fn gate(&self, now: MonotonicTime) -> Gate {
        match self.state {
            CircuitState::Closed { .. } => Gate::Closed,
            CircuitState::Open { until, .. } if now >= until => Gate::Probe,
            CircuitState::HalfOpen { probes_left } if probes_left > 0 => Gate::Probe,
            CircuitState::Open { .. } | CircuitState::HalfOpen { .. } => Gate::Blocked,
        }
    }

    /// New work starts. While the circuit is not closed it is a probe; the
    /// caller hands the returned [`Probe`] back with its verdict. A blocked
    /// circuit gives no probe and does not change.
    pub fn begin(
        &mut self,
        policy: &CircuitPolicy,
        now: MonotonicTime,
    ) -> (Option<Probe>, Option<Change>) {
        if self.gate(now) != Gate::Probe {
            return (None, None);
        }
        if let CircuitState::HalfOpen { probes_left } = &mut self.state {
            *probes_left -= 1;
            return (Some(Probe(self.episode)), None);
        }
        self.episode += 1;
        let change = self.change(
            CircuitState::HalfOpen {
                probes_left: policy.half_open_probes.saturating_sub(1),
            },
            None,
        );
        (Some(Probe(self.episode)), Some(change))
    }

    /// A counted failure.
    pub fn failure(
        &mut self,
        policy: &CircuitPolicy,
        class: FailureClass,
        probe: Option<Probe>,
        now: MonotonicTime,
    ) -> Option<Change> {
        match self.state {
            CircuitState::Closed { failures } => {
                let failures = failures.saturating_add(1);
                if failures < policy.failure_threshold {
                    self.state = CircuitState::Closed { failures };
                    return None;
                }
            }
            CircuitState::HalfOpen { .. } if self.is_current(probe) => {}
            CircuitState::HalfOpen { .. } | CircuitState::Open { .. } => return None,
        }
        let until = now
            .as_nanos()
            .saturating_add(policy.cooldown_ms.saturating_mul(1_000_000));
        Some(self.change(
            CircuitState::Open {
                since: now,
                until: MonotonicTime::from_nanos(until),
                class,
            },
            Some(class),
        ))
    }

    /// A success.
    pub fn success(&mut self, probe: Option<Probe>) -> Option<Change> {
        match self.state {
            CircuitState::Closed { .. } => {
                self.state = CircuitState::Closed { failures: 0 };
                None
            }
            CircuitState::HalfOpen { .. } if self.is_current(probe) => {
                Some(self.change(CircuitState::Closed { failures: 0 }, None))
            }
            CircuitState::HalfOpen { .. } | CircuitState::Open { .. } => None,
        }
    }

    /// A probe ended without a verdict: its place is free again.
    pub fn release(&mut self, probe: Probe) {
        let current = self.is_current(Some(probe));
        if let CircuitState::HalfOpen { probes_left } = &mut self.state {
            if current {
                *probes_left = probes_left.saturating_add(1);
            }
        }
    }

    fn is_current(&self, probe: Option<Probe>) -> bool {
        probe == Some(Probe(self.episode))
    }

    fn change(&mut self, to: CircuitState, class: Option<FailureClass>) -> Change {
        let from = std::mem::replace(&mut self.state, to);
        Change { from, to, class }
    }
}
