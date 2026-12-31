//! Router (CE-P12-R003): constraint filter, then a fixed order.
//!
//! A candidate must pass **every** rule; all the rules it breaks are
//! reported. What is left is ordered by the configuration's own list, else
//! by the policy's preference and then registration order. Load never
//! changes the order. The same inputs always give the same decision, also
//! when the candidates arrive in another order.

use ce_core::route::{
    CandidateVerdict, CapabilityDescriptor, DataSensitivity, ExecutionRequest, LanguageScope,
    LocalityPolicy, ReasonCode, RouteDecision, RouteId, RoutePolicy,
};
use ce_core::semantic::Locality;
use ce_core::speech::LanguageTag;
use ce_core::time::MonotonicTime;

use crate::circuit::Gate;
use crate::governor::{QueueState, Telemetry};

/// An adapter that could take the request.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// What it declares.
    pub descriptor: CapabilityDescriptor,
    /// Its circuit.
    pub gate: Gate,
    /// Other streams it serves now.
    pub streams: u32,
}

/// The state a decision depends on besides the request.
#[derive(Clone, Copy, Debug)]
pub struct Conditions<'a> {
    /// The policy in force.
    pub policy: &'a RoutePolicy,
    /// The session consents to remote processing now.
    pub remote_consent: bool,
    /// Other workers of the domain running in the session.
    pub session_workers: u32,
    /// The resource snapshot, judged.
    pub telemetry: Telemetry,
    /// Now.
    pub now: MonotonicTime,
}

/// A judged candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Adapter id.
    pub adapter: String,
    /// Its name when providers are redacted.
    pub redacted: String,
    /// May run.
    pub eligible: bool,
    /// Rejections, or the basis of its place.
    pub reasons: Vec<ReasonCode>,
}

/// The router's answer, with real adapter ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Selected adapter id (`None`: refused).
    pub selected: Option<String>,
    /// Adapter ids to fall back to, in order.
    pub chain: Vec<String>,
    /// Candidates in registration order.
    pub verdicts: Vec<Verdict>,
}

impl Route {
    /// Distinct reasons of all rejected candidates, in declaration order.
    pub fn rejections(&self) -> Vec<ReasonCode> {
        let mut out: Vec<ReasonCode> = self
            .verdicts
            .iter()
            .filter(|v| !v.eligible)
            .flat_map(|v| v.reasons.iter().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The decision to publish. Under `redact_providers` it names adapters
    /// `adapter-<index>`.
    pub fn decision(
        &self,
        id: RouteId,
        revision: u32,
        request: &ExecutionRequest,
        c: &Conditions<'_>,
    ) -> RouteDecision {
        let name = |adapter: &String| -> String {
            if !c.policy.redact_providers {
                return adapter.clone();
            }
            self.verdicts
                .iter()
                .find(|v| &v.adapter == adapter)
                .map_or_else(|| "adapter".to_owned(), |v| v.redacted.clone())
        };
        RouteDecision {
            id,
            revision,
            session: request.session,
            stream: request.stream,
            domain: request.domain,
            selected: self.selected.as_ref().map(name),
            candidates: self
                .verdicts
                .iter()
                .map(|v| CandidateVerdict {
                    adapter: name(&v.adapter),
                    eligible: v.eligible,
                    reasons: v.reasons.clone(),
                })
                .collect(),
            fallback_chain: self.chain.iter().map(name).collect(),
            snapshot_age_ms: c.telemetry.age_ms,
            telemetry_unknown: c.telemetry.unknown,
            decided_at: c.now,
            policy_fingerprint: c.policy.fingerprint(),
        }
    }
}

/// Decide.
pub fn route(request: &ExecutionRequest, candidates: &[Candidate], c: &Conditions<'_>) -> Route {
    let explicit = !request.explicit.is_empty();
    let mut considered: Vec<&Candidate> = candidates
        .iter()
        .filter(|x| !explicit || request.explicit.contains(&x.descriptor.adapter))
        .collect();
    considered.sort_by_key(|x| x.descriptor.registration_index);

    // Eligible adapters with their place in the order.
    let mut order: Vec<(usize, &Candidate)> = Vec::new();
    let mut verdicts = Vec::with_capacity(considered.len());
    for x in &considered {
        let id = &x.descriptor.adapter;
        let mut reasons = rejections(request, x, c);
        let eligible = reasons.is_empty();
        if eligible {
            let list = if explicit {
                &request.explicit
            } else {
                &c.policy.prefer
            };
            let place = list.iter().position(|p| p == id);
            reasons.push(match place {
                Some(_) if explicit => ReasonCode::Explicit,
                Some(_) => ReasonCode::Preferred,
                None => ReasonCode::RegistrationOrder,
            });
            order.push((place.unwrap_or(usize::MAX), x));
        }
        verdicts.push(Verdict {
            adapter: id.clone(),
            redacted: x.descriptor.redacted_name(),
            eligible,
            reasons,
        });
    }
    // Stable: equal places keep registration order.
    order.sort_by_key(|(place, _)| *place);

    let selected = order.first().map(|(_, x)| x.descriptor.adapter.clone());
    // A probe tests one adapter on its own, so it never stands in a chain.
    let mut rest: Vec<&String> = order
        .iter()
        .skip(1)
        .filter(|(_, x)| x.gate == Gate::Closed)
        .map(|(_, x)| &x.descriptor.adapter)
        .collect();
    if !explicit && !request.explicit_fallback.is_empty() {
        let named = &request.explicit_fallback;
        rest.retain(|id| named.contains(id));
        rest.sort_by_key(|id| named.iter().position(|n| n == *id));
    }
    let chain = rest.into_iter().cloned().collect();
    Route {
        selected,
        chain,
        verdicts,
    }
}

/// Every rule the candidate breaks, in the order the rules rank.
fn rejections(request: &ExecutionRequest, x: &Candidate, c: &Conditions<'_>) -> Vec<ReasonCode> {
    let (d, p) = (&x.descriptor, c.policy);
    let remote = d.locality == Some(Locality::Remote);
    let rules = [
        (
            p.permitted
                .as_ref()
                .is_some_and(|ids| !ids.contains(&d.adapter)),
            ReasonCode::NotPermitted,
        ),
        (p.denied.contains(&d.adapter), ReasonCode::Denied),
        (
            !locality_allowed(p.locality, d.locality) || (remote && !request.remote_allowed),
            ReasonCode::Locality,
        ),
        (remote && !c.remote_consent, ReasonCode::NoConsent),
        (
            p.sensitivity == DataSensitivity::Sensitive
                && !locality_allowed(LocalityPolicy::NoRemote, d.locality),
            ReasonCode::Sensitivity,
        ),
        (
            !covers(request, d) || (request.partial_input && !d.partial_input),
            ReasonCode::CapabilityMismatch,
        ),
        (x.gate == Gate::Blocked, ReasonCode::CircuitOpen),
        (
            p.budget
                .max_concurrent
                .is_some_and(|max| c.session_workers >= max)
                || d.limits
                    .max_concurrent_streams
                    .is_some_and(|max| x.streams >= max)
                || c.telemetry.queue == QueueState::Reached,
            ReasonCode::BudgetExhausted,
        ),
        (
            c.telemetry.queue == QueueState::Unverifiable,
            ReasonCode::TelemetryUnknown,
        ),
    ];
    rules
        .into_iter()
        .filter_map(|(broken, reason)| broken.then_some(reason))
        .collect()
}

/// An undeclared locality only passes where any is allowed.
fn locality_allowed(policy: LocalityPolicy, locality: Option<Locality>) -> bool {
    match policy {
        LocalityPolicy::Any => true,
        LocalityPolicy::NoRemote => {
            matches!(locality, Some(Locality::InProcess | Locality::LocalService))
        }
        LocalityPolicy::InProcessOnly => locality == Some(Locality::InProcess),
    }
}

/// Whether the declared languages can serve the request. Undeclared support
/// is not a mismatch: the adapter answers for itself, as without a policy.
fn covers(request: &ExecutionRequest, d: &CapabilityDescriptor) -> bool {
    let same = |a: &LanguageTag, b: &LanguageTag| a.primary() == b.primary();
    let source_ok = |tag: &LanguageTag| {
        request.sources.is_empty() || request.sources.iter().any(|s| same(s, tag))
    };
    match &d.languages {
        LanguageScope::Undeclared | LanguageScope::Any => true,
        LanguageScope::Languages(tags) => request.sources.is_empty() || tags.iter().any(source_ok),
        LanguageScope::Pairs(pairs) => pairs.iter().any(|p| {
            source_ok(&p.source) && request.target.as_ref().is_none_or(|t| same(t, &p.target))
        }),
    }
}
