//! The policy in force: a session tightens the host's rules, never loosens.

use ce_core::route::{
    Backoff, Budget, CircuitPolicy, DataSensitivity, LocalityPolicy, RetryPolicy, RoutePolicy,
    codes,
};
use ce_route::policy::effective;

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

fn circuit(n: u32) -> CircuitPolicy {
    CircuitPolicy {
        failure_threshold: n,
        cooldown_ms: 1,
        half_open_probes: 1,
    }
}

fn retry(n: u32) -> RetryPolicy {
    RetryPolicy {
        max_attempts: n,
        max_elapsed_ms: 1,
        backoff: Backoff {
            initial_ms: 0,
            max_ms: 0,
            multiplier: 1,
        },
    }
}

#[test]
fn without_a_policy_routing_is_off() {
    assert_eq!(effective(None, None).unwrap(), None);
}

#[test]
fn one_policy_applies_as_it_is() {
    let p = RoutePolicy {
        prefer: ids(&["a"]),
        ..RoutePolicy::default()
    };
    assert_eq!(effective(Some(&p), None).unwrap(), Some(p.clone()));
    assert_eq!(effective(None, Some(&p)).unwrap(), Some(p));
}

#[test]
fn a_session_cannot_loosen_the_hosts_privacy_or_bounds() {
    let host = RoutePolicy {
        permitted: Some(ids(&["a", "b"])),
        denied: ids(&["x"]),
        locality: LocalityPolicy::NoRemote,
        sensitivity: DataSensitivity::Sensitive,
        redact_providers: true,
        budget: Budget {
            deadline_ms: Some(100),
            max_attempts: Some(2),
            ..Budget::default()
        },
        ..RoutePolicy::default()
    };
    let session = RoutePolicy {
        permitted: Some(ids(&["b", "c", "x"])),
        denied: ids(&["y"]),
        budget: Budget {
            deadline_ms: Some(900),
            max_attempts: Some(1),
            queue: Some(4),
            ..Budget::default()
        },
        ..RoutePolicy::default()
    };
    let e = effective(Some(&host), Some(&session)).unwrap().unwrap();
    assert_eq!(e.permitted, Some(ids(&["b"])));
    assert_eq!(e.denied, ids(&["x", "y"]));
    assert_eq!(e.locality, LocalityPolicy::NoRemote);
    assert_eq!(e.sensitivity, DataSensitivity::Sensitive);
    assert!(e.redact_providers);
    assert_eq!(e.budget.deadline_ms, Some(100));
    assert_eq!(e.budget.max_attempts, Some(1));
    assert_eq!(e.budget.queue, Some(4));
    assert_eq!(e.budget.max_concurrent, None, "unset stays unset");
}

#[test]
fn a_session_can_tighten_and_replaces_tuning() {
    let host = RoutePolicy {
        prefer: ids(&["a"]),
        circuit: Some(circuit(5)),
        retry: Some(retry(5)),
        ..RoutePolicy::default()
    };
    let session = RoutePolicy {
        prefer: ids(&["b"]),
        locality: LocalityPolicy::InProcessOnly,
        circuit: Some(circuit(2)),
        ..RoutePolicy::default()
    };
    let e = effective(Some(&host), Some(&session)).unwrap().unwrap();
    assert_eq!(e.prefer, ids(&["b"]));
    assert_eq!(e.locality, LocalityPolicy::InProcessOnly);
    assert_eq!(e.circuit, Some(circuit(2)));
    assert_eq!(e.retry, Some(retry(5)), "the host's where it has none");
}

#[test]
fn disjoint_permissions_permit_nothing() {
    let p = |v: &[&str]| RoutePolicy {
        permitted: Some(ids(v)),
        ..RoutePolicy::default()
    };
    let e = effective(Some(&p(&["a"])), Some(&p(&["b"]))).unwrap();
    assert_eq!(e.unwrap().permitted, Some(vec![]));
}

#[test]
fn an_invalid_policy_is_refused() {
    let bad = RoutePolicy {
        circuit: Some(circuit(0)),
        ..RoutePolicy::default()
    };
    for (h, s) in [(Some(&bad), None), (None, Some(&bad))] {
        assert_eq!(effective(h, s).unwrap_err().code(), codes::INVALID_POLICY);
    }
}
