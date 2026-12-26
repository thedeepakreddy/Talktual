//! Circuit state machine on a simulated clock. All values are synthetic.

mod common;

use ce_core::route::{CircuitPolicy, CircuitState, FailureClass};
use ce_route::circuit::{Circuit, Gate};
use common::{circuit_policy, ms};

const F: FailureClass = FailureClass::Timeout;

fn opened(at: u64) -> Circuit {
    let p = circuit_policy();
    let mut c = Circuit::new();
    for _ in 0..p.failure_threshold {
        c.failure(&p, F, None, ms(at));
    }
    assert!(matches!(c.state(), CircuitState::Open { .. }));
    c
}

#[test]
fn it_opens_at_the_threshold_and_reports_the_class() {
    let p = circuit_policy();
    let mut c = Circuit::new();
    assert_eq!(c.failure(&p, F, None, ms(1)), None);
    assert_eq!(c.failure(&p, F, None, ms(2)), None);
    assert_eq!(c.state(), CircuitState::Closed { failures: 2 });
    assert_eq!(c.gate(ms(2)), Gate::Closed);
    let change = c
        .failure(&p, FailureClass::Stalled, None, ms(3))
        .expect("opens");
    assert_eq!(change.from, CircuitState::Closed { failures: 2 });
    assert_eq!(
        change.to,
        CircuitState::Open {
            since: ms(3),
            until: ms(103),
            class: FailureClass::Stalled
        }
    );
    assert_eq!(change.class, Some(FailureClass::Stalled));
    assert_eq!(c.state(), change.to);
}

#[test]
fn only_consecutive_failures_count() {
    let p = circuit_policy();
    let mut c = Circuit::new();
    for i in 0..20 {
        c.failure(&p, F, None, ms(i));
        c.failure(&p, F, None, ms(i));
        assert_eq!(c.success(None), None, "closed stays closed");
    }
    assert_eq!(c.state(), CircuitState::Closed { failures: 0 });
}

#[test]
fn it_blocks_until_the_cooldown_has_passed() {
    let p = circuit_policy();
    let mut c = opened(0);
    assert_eq!(c.gate(ms(0)), Gate::Blocked);
    assert_eq!(c.gate(ms(99)), Gate::Blocked);
    assert_eq!(c.gate(ms(100)), Gate::Probe);
    // Looking changes nothing.
    assert!(matches!(c.state(), CircuitState::Open { .. }));
    let (probe, change) = c.begin(&p, ms(100));
    assert!(probe.is_some());
    assert_eq!(
        change.unwrap().to,
        CircuitState::HalfOpen { probes_left: 0 }
    );
}

#[test]
fn a_closed_circuit_starts_work_without_a_probe() {
    let mut c = Circuit::new();
    assert_eq!(c.begin(&circuit_policy(), ms(1)), (None, None));
}

#[test]
fn probes_are_bounded_and_a_silent_one_returns_its_place() {
    let p = CircuitPolicy {
        half_open_probes: 2,
        ..circuit_policy()
    };
    let mut c = opened(0);
    let (a, first) = c.begin(&p, ms(100));
    let (b, second) = c.begin(&p, ms(100));
    assert!(first.is_some() && second.is_none());
    assert!(a.is_some() && b.is_some());
    assert_eq!(c.state(), CircuitState::HalfOpen { probes_left: 0 });
    assert_eq!(c.gate(ms(100)), Gate::Blocked);
    c.release(a.unwrap());
    assert_eq!(c.gate(ms(100)), Gate::Probe);
    assert_eq!(c.state(), CircuitState::HalfOpen { probes_left: 1 });
}

#[test]
fn a_successful_probe_closes_and_a_failed_one_reopens_for_a_full_cooldown() {
    let p = circuit_policy();
    let mut c = opened(0);
    let (probe, _) = c.begin(&p, ms(100));
    let change = c.success(probe).unwrap();
    assert_eq!(change.to, CircuitState::Closed { failures: 0 });
    assert_eq!(change.class, None);

    let mut c = opened(0);
    let (probe, _) = c.begin(&p, ms(150));
    let change = c
        .failure(&p, FailureClass::AdapterError, probe, ms(170))
        .unwrap();
    assert_eq!(
        change.to,
        CircuitState::Open {
            since: ms(170),
            until: ms(270),
            class: FailureClass::AdapterError
        }
    );
}

#[test]
fn results_of_older_workers_neither_close_nor_reopen() {
    let p = circuit_policy();
    let mut c = opened(0);
    // While open: a worker from before keeps reporting.
    assert_eq!(c.success(None), None);
    assert_eq!(c.failure(&p, F, None, ms(50)), None);
    assert!(matches!(c.state(), CircuitState::Open { until, .. } if until == ms(100)));
    // While half-open: only the probe counts.
    let (old, _) = c.begin(&p, ms(100));
    assert_eq!(c.success(None), None);
    assert_eq!(c.failure(&p, F, None, ms(101)), None);
    assert!(matches!(c.state(), CircuitState::HalfOpen { .. }));
    // A probe of an earlier episode has no say in the next one.
    c.failure(&p, F, old, ms(102)).unwrap();
    let (new, _) = c.begin(&p, ms(202));
    assert_ne!(old, new);
    assert_eq!(c.success(old), None);
    assert_eq!(c.failure(&p, F, old, ms(203)), None);
    c.release(old.unwrap());
    assert_eq!(c.state(), CircuitState::HalfOpen { probes_left: 0 });
    assert!(c.success(new).is_some());
}

#[test]
fn oscillation_is_paced_by_the_cooldown() {
    // An adapter that always fails gets one probe per cooldown, no more.
    let p = circuit_policy();
    let mut c = opened(0);
    let (mut probes, mut changes) = (0, 0);
    for t in 0..10_000 {
        if c.gate(ms(t)) == Gate::Probe {
            let (probe, change) = c.begin(&p, ms(t));
            probes += 1;
            changes += u32::from(change.is_some());
            changes += u32::from(c.failure(&p, F, probe, ms(t)).is_some());
        }
    }
    assert_eq!(probes, 99, "one per 100 ms after the first cooldown");
    assert_eq!(changes, 2 * probes, "half-open and open again, each time");
    // Then it recovers and stays closed.
    let (probe, _) = c.begin(&p, ms(10_000));
    assert!(c.success(probe).is_some());
    assert_eq!(c.gate(ms(10_000)), Gate::Closed);
}
