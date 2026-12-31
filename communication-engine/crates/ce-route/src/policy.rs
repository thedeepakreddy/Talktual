//! The policy in force (CE-P12-R002).
//!
//! A host sets a default for every session and may set one per session. A
//! session's policy can tighten the host's privacy rules and bounds but
//! never loosen them; its preference order, circuit and retry values replace
//! the host's when it has them.

use ce_core::CeResult;
use ce_core::route::{Budget, RoutePolicy};

/// Validate both and combine them. `None`: neither is set, routing is off.
pub fn effective(
    host: Option<&RoutePolicy>,
    session: Option<&RoutePolicy>,
) -> CeResult<Option<RoutePolicy>> {
    for p in [host, session].into_iter().flatten() {
        p.validate()?;
    }
    Ok(resolve(host, session))
}

/// Combine policies that are already valid.
pub fn resolve(host: Option<&RoutePolicy>, session: Option<&RoutePolicy>) -> Option<RoutePolicy> {
    match (host, session) {
        (None, None) => None,
        (Some(p), None) | (None, Some(p)) => Some(p.clone()),
        (Some(h), Some(s)) => Some(combine(h, s)),
    }
}

fn combine(h: &RoutePolicy, s: &RoutePolicy) -> RoutePolicy {
    let permitted = match (&h.permitted, &s.permitted) {
        (Some(a), Some(b)) => Some(a.iter().filter(|x| b.contains(x)).cloned().collect()),
        (Some(a), None) | (None, Some(a)) => Some(a.clone()),
        (None, None) => None,
    };
    let mut denied = h.denied.clone();
    for id in &s.denied {
        if !denied.contains(id) {
            denied.push(id.clone());
        }
    }
    RoutePolicy {
        permitted,
        denied,
        prefer: if s.prefer.is_empty() {
            h.prefer.clone()
        } else {
            s.prefer.clone()
        },
        locality: h.locality.max(s.locality),
        sensitivity: h.sensitivity.max(s.sensitivity),
        redact_providers: h.redact_providers || s.redact_providers,
        circuit: s.circuit.or(h.circuit),
        retry: s.retry.or(h.retry),
        budget: Budget {
            deadline_ms: tighter(h.budget.deadline_ms, s.budget.deadline_ms),
            max_attempts: tighter(h.budget.max_attempts, s.budget.max_attempts),
            max_concurrent: tighter(h.budget.max_concurrent, s.budget.max_concurrent),
            queue: tighter(h.budget.queue, s.budget.queue),
            snapshot_max_age_ms: tighter(
                h.budget.snapshot_max_age_ms,
                s.budget.snapshot_max_age_ms,
            ),
        },
    }
}

/// The smaller bound; an absent one does not bind.
fn tighter<T: Ord>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}
