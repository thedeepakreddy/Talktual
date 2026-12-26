//! Shared builders. Every adapter and number here is synthetic.
#![allow(dead_code, unreachable_pub)]

use ce_core::ids::{AudioStreamId, SessionId};
use ce_core::route::{
    Backoff, CapabilityDescriptor, CircuitPolicy, DeclaredLimits, ExecutionRequest, LanguageScope,
    RetryPolicy, RouteDomain, RoutePolicy,
};
use ce_core::semantic::Locality;
use ce_core::speech::LanguageTag;
use ce_core::time::MonotonicTime;
use ce_core::translation::LanguagePair;
use ce_route::circuit::Gate;
use ce_route::governor::{QueueState, Telemetry};
use ce_route::router::{Candidate, Conditions};

pub fn ms(n: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(n * 1_000_000)
}

pub fn tag(s: &str) -> LanguageTag {
    LanguageTag::parse(s).unwrap()
}

pub fn pair(a: &str, b: &str) -> LanguagePair {
    LanguagePair {
        source: tag(a),
        target: tag(b),
    }
}

pub fn descriptor(id: &str, index: u32, locality: Option<Locality>) -> CapabilityDescriptor {
    CapabilityDescriptor {
        domain: RouteDomain::Translation,
        adapter: id.into(),
        version: "1".into(),
        locality,
        languages: LanguageScope::Pairs(vec![pair("en", "es")]),
        streaming: false,
        partial_input: true,
        deterministic: Some(true),
        limits: DeclaredLimits::default(),
        registration_index: index,
    }
}

pub fn candidate(id: &str, index: u32, locality: Option<Locality>) -> Candidate {
    Candidate {
        descriptor: descriptor(id, index, locality),
        gate: Gate::Closed,
        streams: 0,
    }
}

pub fn request() -> ExecutionRequest {
    ExecutionRequest {
        session: SessionId::from_uuid(uuid::Uuid::from_u128(1)),
        stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(2)),
        domain: RouteDomain::Translation,
        explicit: vec![],
        explicit_fallback: vec![],
        sources: vec![tag("en-US")],
        target: Some(tag("es")),
        partial_input: false,
        remote_allowed: true,
    }
}

pub fn fresh() -> Telemetry {
    Telemetry {
        age_ms: Some(0),
        unknown: false,
        queue: QueueState::Open,
    }
}

pub fn conditions(policy: &RoutePolicy) -> Conditions<'_> {
    Conditions {
        policy,
        remote_consent: true,
        session_workers: 0,
        telemetry: fresh(),
        now: ms(10),
    }
}

/// Synthetic values, chosen to make tests short.
pub fn circuit_policy() -> CircuitPolicy {
    CircuitPolicy {
        failure_threshold: 3,
        cooldown_ms: 100,
        half_open_probes: 1,
    }
}

/// Synthetic values, chosen to make tests short.
pub fn retry_policy() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 5,
        max_elapsed_ms: 1_000,
        backoff: Backoff {
            initial_ms: 10,
            max_ms: 50,
            multiplier: 3,
        },
    }
}

/// Deterministic pseudo-random numbers (xorshift64*), for property tests.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 33) % n
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}
