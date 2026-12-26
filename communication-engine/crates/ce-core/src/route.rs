//! Routing and resilience contracts (Phase 12, ADR-0038).
//!
//! A [`RoutePolicy`] says which already registered adapters may run a
//! recognition or a translation; the engine then chooses one
//! deterministically and says why ([`RouteDecision`]).
//!
//! * **Policy first.** Privacy (locality, sensitivity, consent) outranks an
//!   explicit adapter id, which outranks capability, circuit state,
//!   preference and registration order.
//! * **Unset values are not guessed.** [`Budget`] fields are optional and an
//!   absent one is not applied. [`CircuitPolicy`] and [`RetryPolicy`] have no
//!   default: without them there is no circuit and no fallback start.
//! * **Failures are not capability misses.** Only a [`FailureClass`] counts
//!   toward a circuit; "this pair is not supported" does not.
//! * **No second mechanism.** Admission, worker supervision and per-request
//!   translation retries stay where Phases 4 to 7 put them.
//!
//! Privacy: every route event is operational. It carries adapter ids (or
//! `adapter-<index>` under [`RoutePolicy::redact_providers`]), reasons and
//! times, never text, audio or labels. Nothing here is persisted.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{AudioStreamId, SessionId};
use crate::privacy::DataClass;
use crate::semantic::{Locality, SemanticCapabilities};
use crate::speech::{AsrCapabilities, LanguageSupport, LanguageTag};
use crate::time::MonotonicTime;
use crate::translation::{LanguagePair, TranslationCapabilities};

/// Version of the route contracts.
pub const ROUTE_SCHEMA_VERSION: u16 = 1;

/// Most adapter ids in one policy list (a structural bound).
pub const MAX_POLICY_ADAPTERS: usize = 64;

/// Stable error codes.
pub mod codes {
    /// The policy is invalid.
    pub const INVALID_POLICY: &str = "route.invalid_policy";
    /// No registered adapter may run this under the policy.
    pub const NO_ELIGIBLE_ROUTE: &str = "route.no_eligible_route";
    /// The session is not open.
    pub const SESSION_NOT_OPEN: &str = "route.session_not_open";
}

// ------------------------------------------------------------------ domains

/// What a route runs. Recognition and translation are routed; semantics and
/// synthesis are listed only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteDomain {
    /// Speech recognition (Phase 4).
    Recognition,
    /// Translation (Phase 6).
    Translation,
    /// Semantic interpretation (Phase 5): listed, not routed.
    Semantic,
    /// Speech synthesis (Phase 9): listed, not routed.
    Synthesis,
}

impl RouteDomain {
    /// Stable name, safe to log.
    pub fn as_str(self) -> &'static str {
        match self {
            RouteDomain::Recognition => "recognition",
            RouteDomain::Translation => "translation",
            RouteDomain::Semantic => "semantic",
            RouteDomain::Synthesis => "synthesis",
        }
    }
}

impl fmt::Display for RouteDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// -------------------------------------------------------------- descriptors

/// The languages an adapter declares.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "values")]
pub enum LanguageScope {
    /// The adapter does not say (unknown, never "all").
    Undeclared,
    /// Any language.
    Any,
    /// Exactly these.
    Languages(Vec<LanguageTag>),
    /// Exactly these directed pairs.
    Pairs(Vec<LanguagePair>),
}

/// Limits an adapter declares. `None`: not declared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclaredLimits {
    /// Longest input, characters.
    pub max_input_chars: Option<u32>,
    /// Streams one loaded model serves at a time.
    pub max_concurrent_streams: Option<u32>,
    /// Longest utterance, ms.
    pub max_utterance_ms: Option<u32>,
}

/// One registered adapter as the router sees it, built from the adapter's
/// own capability declaration. There is no second registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityDescriptor {
    /// Domain.
    pub domain: RouteDomain,
    /// Adapter id.
    pub adapter: String,
    /// Adapter version.
    pub version: String,
    /// Where it runs. `None`: not declared (recognizers declare none).
    pub locality: Option<Locality>,
    /// Languages.
    pub languages: LanguageScope,
    /// Results arrive while input is still arriving.
    pub streaming: bool,
    /// Accepts unfinished input meaningfully.
    pub partial_input: bool,
    /// Same input and configuration always give the same output. `None`:
    /// not declared.
    pub deterministic: Option<bool>,
    /// Declared limits.
    pub limits: DeclaredLimits,
    /// Position in registration order within the domain (0 first).
    pub registration_index: u32,
}

impl CapabilityDescriptor {
    /// From a recognizer's capabilities.
    pub fn from_recognizer(c: &AsrCapabilities, registration_index: u32) -> Self {
        Self {
            domain: RouteDomain::Recognition,
            adapter: c.adapter.clone(),
            version: c.version.clone(),
            locality: None,
            languages: match &c.languages {
                LanguageSupport::Fixed(v) => LanguageScope::Languages(v.clone()),
                LanguageSupport::Unknown => LanguageScope::Undeclared,
            },
            streaming: c.streaming,
            partial_input: c.streaming,
            deterministic: Some(c.deterministic),
            limits: DeclaredLimits {
                max_input_chars: None,
                max_concurrent_streams: c.max_concurrent_streams,
                max_utterance_ms: c.max_utterance_ms,
            },
            registration_index,
        }
    }

    /// From a translation adapter's capabilities.
    pub fn from_translation(c: &TranslationCapabilities, registration_index: u32) -> Self {
        Self {
            domain: RouteDomain::Translation,
            adapter: c.adapter.clone(),
            version: c.version.clone(),
            locality: Some(c.locality),
            languages: LanguageScope::Pairs(c.pairs.clone()),
            streaming: c.incremental_output,
            partial_input: c.partial_input,
            deterministic: Some(c.deterministic),
            limits: DeclaredLimits {
                max_input_chars: Some(c.max_input_chars),
                ..DeclaredLimits::default()
            },
            registration_index,
        }
    }

    /// From a semantic adapter's capabilities (listed, not routed). Declared
    /// languages that are not valid tags are left out.
    pub fn from_semantic(c: &SemanticCapabilities, registration_index: u32) -> Self {
        let tags: Vec<LanguageTag> = c
            .languages
            .iter()
            .filter_map(|l| LanguageTag::parse(l).ok())
            .collect();
        Self {
            domain: RouteDomain::Semantic,
            adapter: c.adapter.clone(),
            version: c.version.clone(),
            locality: Some(c.locality),
            languages: if tags.is_empty() {
                LanguageScope::Undeclared
            } else {
                LanguageScope::Languages(tags)
            },
            streaming: false,
            partial_input: false,
            deterministic: Some(c.deterministic),
            limits: DeclaredLimits::default(),
            registration_index,
        }
    }

    /// From a synthesizer's capabilities (listed, not routed).
    pub fn from_synthesizer(
        c: &crate::delivery::SynthesisCapabilities,
        registration_index: u32,
    ) -> Self {
        Self {
            domain: RouteDomain::Synthesis,
            adapter: c.adapter.clone(),
            version: c.version.clone(),
            locality: Some(c.locality),
            languages: if c.languages.is_empty() {
                LanguageScope::Any
            } else {
                LanguageScope::Languages(c.languages.clone())
            },
            streaming: false,
            partial_input: false,
            deterministic: None,
            limits: DeclaredLimits {
                max_input_chars: Some(c.max_text_chars),
                ..DeclaredLimits::default()
            },
            registration_index,
        }
    }

    /// The name used in place of the adapter id when providers are redacted.
    pub fn redacted_name(&self) -> String {
        format!("adapter-{}", self.registration_index)
    }
}

// ------------------------------------------------------------------- policy

/// Where a route may run.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum LocalityPolicy {
    /// Anywhere (remote still needs consent).
    #[default]
    Any,
    /// Not remote. An undeclared locality is not eligible.
    NoRemote,
    /// In this process only. An undeclared locality is not eligible.
    InProcessOnly,
}

/// How sensitive the input is.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DataSensitivity {
    /// No extra rule.
    #[default]
    Ordinary,
    /// Recorded; no routing rule of its own is defined yet.
    Personal,
    /// Never remote, whatever else is set. An undeclared locality is not
    /// eligible.
    Sensitive,
}

/// Bounds the host sets. `None` is not applied and never filled in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    /// No start attempt begins this long after the start was requested, ms.
    pub deadline_ms: Option<u64>,
    /// Start attempts per execution, the first included.
    pub max_attempts: Option<u32>,
    /// Workers of one domain running in the session.
    pub max_concurrent: Option<u32>,
    /// Inputs waiting in the domain's workers at which no new route starts.
    /// Applied where the domain reports a live queue depth (translation).
    pub queue: Option<u32>,
    /// A resource snapshot older than this is stale, ms.
    pub snapshot_max_age_ms: Option<u64>,
}

/// When an adapter is taken out of new decisions, and how it returns. No
/// default exists: the host supplies every value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitPolicy {
    /// Consecutive counted failures that open the circuit.
    pub failure_threshold: u32,
    /// How long it stays open, ms.
    pub cooldown_ms: u64,
    /// Probes allowed at a time while half-open.
    pub half_open_probes: u32,
}

/// Waiting time before each further attempt. There is no jitter: the same
/// failures always give the same schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backoff {
    /// Before the second attempt, ms (0: at once).
    pub initial_ms: u64,
    /// Longest wait, ms.
    pub max_ms: u64,
    /// Growth per attempt.
    pub multiplier: u32,
}

/// Bounds of starting another route after a failed start. No default
/// exists: without it there is no fallback start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryPolicy {
    /// Start attempts, the first included.
    pub max_attempts: u32,
    /// No attempt begins later than this after the first, ms.
    pub max_elapsed_ms: u64,
    /// Waiting time between attempts.
    pub backoff: Backoff,
}

/// Which adapters may run, in which order, and what protects the runtime.
/// Adapter ids cover every domain: a `permitted` list must name recognizers
/// and translation adapters alike.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoutePolicy {
    /// Adapters that may run (`None`: any registered one).
    pub permitted: Option<Vec<String>>,
    /// Adapters that may not, also when permitted.
    pub denied: Vec<String>,
    /// Preference order; the rest follow in registration order.
    pub prefer: Vec<String>,
    /// Where a route may run.
    pub locality: LocalityPolicy,
    /// How sensitive the input is.
    pub sensitivity: DataSensitivity,
    /// Report adapters as `adapter-<index>` in route events, status and
    /// errors.
    pub redact_providers: bool,
    /// Circuit values (`None`: no circuit).
    pub circuit: Option<CircuitPolicy>,
    /// Fallback start values (`None`: no fallback start).
    pub retry: Option<RetryPolicy>,
    /// Bounds.
    pub budget: Budget,
}

fn invalid(field: &'static str, problem: &'static str) -> CeError {
    CeError::invalid_input(codes::INVALID_POLICY, "the route policy is invalid")
        .with_context("field", field)
        .with_context("problem", problem)
}

fn check_ids(field: &'static str, ids: &[String]) -> Result<(), CeError> {
    if ids.len() > MAX_POLICY_ADAPTERS {
        return Err(invalid(field, "at most 64 adapters"));
    }
    for (i, id) in ids.iter().enumerate() {
        let ok = (1..=64).contains(&id.len())
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !ok {
            return Err(invalid(
                field,
                "adapter ids are 1..=64 letters, digits, '.', '_', '-'",
            ));
        }
        if ids[..i].contains(id) {
            return Err(invalid(field, "an adapter is listed twice"));
        }
    }
    Ok(())
}

impl RoutePolicy {
    /// Validate. Every error has the code `route.invalid_policy` and names
    /// the field.
    pub fn validate(&self) -> Result<(), CeError> {
        if let Some(p) = &self.permitted {
            check_ids("permitted", p)?;
        }
        check_ids("denied", &self.denied)?;
        check_ids("prefer", &self.prefer)?;
        if let Some(c) = &self.circuit {
            if c.failure_threshold == 0 {
                return Err(invalid("circuit.failure_threshold", "must be at least 1"));
            }
            if c.cooldown_ms == 0 {
                return Err(invalid("circuit.cooldown_ms", "must be at least 1"));
            }
            if c.half_open_probes == 0 {
                return Err(invalid("circuit.half_open_probes", "must be at least 1"));
            }
        }
        if let Some(r) = &self.retry {
            if r.max_attempts == 0 {
                return Err(invalid("retry.max_attempts", "must be at least 1"));
            }
            if r.max_elapsed_ms == 0 {
                return Err(invalid("retry.max_elapsed_ms", "must be at least 1"));
            }
            if r.backoff.multiplier == 0 {
                return Err(invalid("retry.backoff.multiplier", "must be at least 1"));
            }
            if r.backoff.max_ms < r.backoff.initial_ms {
                return Err(invalid(
                    "retry.backoff.max_ms",
                    "must not be below initial_ms",
                ));
            }
        }
        let b = &self.budget;
        for (field, zero) in [
            ("budget.deadline_ms", b.deadline_ms == Some(0)),
            ("budget.max_attempts", b.max_attempts == Some(0)),
            ("budget.max_concurrent", b.max_concurrent == Some(0)),
            ("budget.queue", b.queue == Some(0)),
            (
                "budget.snapshot_max_age_ms",
                b.snapshot_max_age_ms == Some(0),
            ),
        ] {
            if zero {
                return Err(invalid(field, "must be at least 1 when set"));
            }
        }
        Ok(())
    }

    /// Fingerprint of the policy (`fnv1a64`: a non-cryptographic checksum,
    /// for telling policies apart, not for security).
    pub fn fingerprint(&self) -> String {
        crate::voice::common::fingerprint(&format!("route.v1|{self:?}"))
    }
}

// ----------------------------------------------------------------- failures

/// What went wrong with an adapter. Only these count toward a circuit.
/// "Not supported", "no coverage" or "too long" are capability misses, not
/// failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    /// A request was answered too late.
    Timeout,
    /// The adapter returned an error or panicked.
    AdapterError,
    /// The adapter's output broke the contract.
    MalformedOutput,
    /// The worker stopped making progress.
    Stalled,
    /// The model did not load in time.
    LoadTimeout,
    /// The adapter could not be created or loaded.
    Unavailable,
}

/// State of an adapter's circuit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum CircuitState {
    /// In use.
    Closed {
        /// Consecutive counted failures.
        failures: u32,
    },
    /// Out of new decisions.
    Open {
        /// Since when.
        since: MonotonicTime,
        /// When probes become possible.
        until: MonotonicTime,
        /// The failure that opened it.
        class: FailureClass,
    },
    /// Some probes may run.
    HalfOpen {
        /// Probes that may still start.
        probes_left: u32,
    },
}

/// A circuit changed state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircuitTransition {
    /// Domain of the adapter.
    pub domain: RouteDomain,
    /// Adapter (or its redacted name).
    pub adapter: String,
    /// Before.
    pub from: CircuitState,
    /// After.
    pub to: CircuitState,
    /// The failure that caused it, if one did.
    pub class: Option<FailureClass>,
    /// When.
    pub at: MonotonicTime,
}

// ---------------------------------------------------------------- decisions

/// Why a candidate was rejected, or why an eligible one stands where it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    /// Not in the permitted list.
    NotPermitted,
    /// In the denied list.
    Denied,
    /// Its locality is not allowed, or is not declared where it must be.
    Locality,
    /// Remote without the session's remote-processing consent.
    NoConsent,
    /// The input is too sensitive for its locality.
    Sensitivity,
    /// It declares that it cannot do this.
    CapabilityMismatch,
    /// Its circuit is open, or its probes are in use.
    CircuitOpen,
    /// A configured bound or its own declared limit is reached.
    BudgetExhausted,
    /// A configured bound cannot be checked: telemetry is missing or stale.
    TelemetryUnknown,
    /// Eligible: named by the configuration.
    Explicit,
    /// Eligible: in the preference order.
    Preferred,
    /// Eligible: in registration order.
    RegistrationOrder,
}

impl ReasonCode {
    /// Stable name, safe to log.
    pub fn as_str(self) -> &'static str {
        match self {
            ReasonCode::NotPermitted => "not_permitted",
            ReasonCode::Denied => "denied",
            ReasonCode::Locality => "locality",
            ReasonCode::NoConsent => "no_consent",
            ReasonCode::Sensitivity => "sensitivity",
            ReasonCode::CapabilityMismatch => "capability_mismatch",
            ReasonCode::CircuitOpen => "circuit_open",
            ReasonCode::BudgetExhausted => "budget_exhausted",
            ReasonCode::TelemetryUnknown => "telemetry_unknown",
            ReasonCode::Explicit => "explicit",
            ReasonCode::Preferred => "preferred",
            ReasonCode::RegistrationOrder => "registration_order",
        }
    }
}

/// What is to be routed: everything about a request the router may look at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRequest {
    /// Session.
    pub session: SessionId,
    /// Stream.
    pub stream: AudioStreamId,
    /// Domain.
    pub domain: RouteDomain,
    /// Adapters the configuration names, in order (empty: none). They are
    /// the only candidates then.
    pub explicit: Vec<String>,
    /// The configuration names further adapters for when the selected one
    /// has no answer, in order (empty: the router's own order).
    pub explicit_fallback: Vec<String>,
    /// Source languages, when they are fixed or expected; an adapter that
    /// covers one is enough (empty: open).
    pub sources: Vec<LanguageTag>,
    /// Target language (translation).
    pub target: Option<LanguageTag>,
    /// Unfinished input will be sent.
    pub partial_input: bool,
    /// The request's own configuration allows a remote adapter.
    pub remote_allowed: bool,
}

/// One candidate of a decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateVerdict {
    /// Adapter (or its redacted name).
    pub adapter: String,
    /// May run.
    pub eligible: bool,
    /// Rejections, or the basis of its place in the order.
    pub reasons: Vec<ReasonCode>,
}

/// Identifies an execution: one requested start and its fallbacks. Unique
/// within the engine's lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RouteId(pub u64);

/// What was chosen, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDecision {
    /// Execution.
    pub id: RouteId,
    /// 0 for the first decision; each fallback decides again.
    pub revision: u32,
    /// Session.
    pub session: SessionId,
    /// Stream.
    pub stream: AudioStreamId,
    /// Domain.
    pub domain: RouteDomain,
    /// Selected adapter (or its redacted name); `None`: refused.
    pub selected: Option<String>,
    /// Every candidate still open to this execution, in registration order.
    /// Adapters an earlier revision tried are not repeated.
    pub candidates: Vec<CandidateVerdict>,
    /// Eligible adapters after the selected one, in order.
    pub fallback_chain: Vec<String>,
    /// Age of the resource snapshot used, ms (`None`: there was none).
    pub snapshot_age_ms: Option<u64>,
    /// Telemetry was missing, stale or does not cover a configured bound.
    pub telemetry_unknown: bool,
    /// When.
    pub decided_at: MonotonicTime,
    /// Fingerprint of the policy applied (`fnv1a64`, not cryptographic).
    pub policy_fingerprint: String,
}

// ----------------------------------------------------------------- outcomes

/// Why an execution counts as partial.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartialReason {
    /// The worker failed after publishing results.
    FailedAfterOutput,
    /// Some inputs got no result.
    ResultsUnavailable,
    /// The source ended abnormally (revoked, invalidated or failed).
    SourceInterrupted,
    /// Stopped with work unfinished.
    StoppedEarly,
}

/// How an execution ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum ExecutionResult {
    /// Ran to its end.
    Success,
    /// Published something, but not everything.
    Partial {
        /// Why.
        reason: PartialReason,
        /// The failure behind it, if one was.
        class: Option<FailureClass>,
    },
    /// Published nothing.
    Failure {
        /// The last failure.
        class: FailureClass,
    },
    /// Stopped before it published anything.
    Cancelled,
    /// Published nothing, and the deadline forbade another attempt.
    DeadlineExceeded {
        /// The last failure.
        class: FailureClass,
    },
}

/// The end of one execution. No content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionOutcome {
    /// Execution.
    pub id: RouteId,
    /// Session.
    pub session: SessionId,
    /// Stream.
    pub stream: AudioStreamId,
    /// Domain.
    pub domain: RouteDomain,
    /// Result.
    pub outcome: ExecutionResult,
    /// Start attempts made.
    pub attempts: u32,
    /// Adapters started, in order (or their redacted names).
    pub route_history: Vec<String>,
    /// When the start was requested.
    pub started_at: MonotonicTime,
    /// From the request to the first output, ms (`None`: no output).
    pub first_output_ms: Option<u64>,
    /// When it ended.
    pub ended_at: MonotonicTime,
}

/// The limit that refused a start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaturationLimit {
    /// The engine's concurrent workers of the domain (existing admission).
    EngineWorkers,
    /// Abandoned workers still alive (existing admission, ADR-0033).
    AbandonedWorkers,
    /// `budget.max_concurrent`.
    SessionWorkers,
    /// `budget.queue`.
    Queue,
}

/// Route events (`EventPayload::Route`). All operational.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "route_event")]
#[non_exhaustive]
pub enum RouteEvent {
    /// A route was decided (or refused: `selected` is `None`).
    Decided(Box<RouteDecision>),
    /// Another route took over before anything was published.
    FallbackUsed {
        /// Domain.
        domain: RouteDomain,
        /// Stream.
        stream: AudioStreamId,
        /// Adapter that failed.
        from: String,
        /// Adapter that took over.
        to: String,
        /// Why.
        reason: FailureClass,
    },
    /// A circuit changed state.
    CircuitChanged(CircuitTransition),
    /// A limit refused a start.
    Saturated {
        /// Domain.
        domain: RouteDomain,
        /// Limit.
        limit: SaturationLimit,
        /// Its value.
        max: u64,
    },
    /// An adapter answered again: its circuit closed.
    Recovered {
        /// Domain.
        domain: RouteDomain,
        /// Adapter.
        adapter: String,
    },
    /// No route was eligible.
    Rejected {
        /// Domain.
        domain: RouteDomain,
        /// Stream.
        stream: AudioStreamId,
        /// Distinct reasons over all candidates.
        reasons: Vec<ReasonCode>,
    },
    /// An execution ended.
    Outcome(Box<ExecutionOutcome>),
}

impl RouteEvent {
    /// Stable type name, safe to log.
    pub fn kind(&self) -> &'static str {
        match self {
            RouteEvent::Decided(_) => "decided",
            RouteEvent::FallbackUsed { .. } => "fallback_used",
            RouteEvent::CircuitChanged(_) => "circuit_changed",
            RouteEvent::Saturated { .. } => "saturated",
            RouteEvent::Recovered { .. } => "recovered",
            RouteEvent::Rejected { .. } => "rejected",
            RouteEvent::Outcome(_) => "outcome",
        }
    }

    /// Privacy class: ids, reasons and times only.
    pub fn data_class(&self) -> DataClass {
        DataClass::Operational
    }
}

// ------------------------------------------------------------------- status

/// Load of one domain, from the workers' own status.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DomainLoad {
    /// Domain.
    pub domain: RouteDomain,
    /// Running workers.
    pub workers: u32,
    /// The engine's limit on them.
    pub worker_limit: u32,
    /// Inputs waiting, over all workers. `None`: the domain reports no live
    /// queue depth (recognition).
    pub queued: Option<u64>,
    /// Highest 95th percentile of adapter processing time over the running
    /// workers, ms. `None`: nothing measured yet.
    pub processing_p95_ms: Option<f32>,
}

/// Resource state, from telemetry the engine already had. CPU, GPU, memory
/// and thermal state are not measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResourceSnapshot {
    /// When it was taken.
    pub sampled_at: MonotonicTime,
    /// Per routed domain.
    pub domains: Vec<DomainLoad>,
    /// Abandoned workers still alive.
    pub abandoned_workers: u32,
    /// The engine's limit on them.
    pub abandoned_limit: u32,
    /// Starts refused because of them, since the engine started.
    pub starts_refused: u64,
}

/// A circuit in a status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircuitStatus {
    /// Domain.
    pub domain: RouteDomain,
    /// Adapter (or its redacted name).
    pub adapter: String,
    /// State.
    pub circuit: CircuitState,
}

/// Counters of one session's routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteCounters {
    /// Decisions that selected a route.
    pub decided: u64,
    /// Decisions that refused.
    pub rejected: u64,
    /// Starts refused by a limit.
    pub saturated: u64,
    /// Fallback routes started.
    pub fallbacks: u64,
    /// Circuits opened by this session's failures.
    pub circuits_opened: u64,
    /// Circuits closed by this session's successes.
    pub recovered: u64,
    /// Executions that succeeded.
    pub succeeded: u64,
    /// Partial executions.
    pub partial: u64,
    /// Failed executions.
    pub failed: u64,
    /// Cancelled executions.
    pub cancelled: u64,
    /// Executions ended by the deadline.
    pub deadline_exceeded: u64,
    /// Decisions no longer kept in `recent_decisions`.
    pub decisions_dropped: u64,
}

/// A session's routing. Circuits are engine-wide; the rest is the session's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteStatus {
    /// Session.
    pub session: SessionId,
    /// The policy in force (`None`: routing is off).
    pub policy: Option<RoutePolicy>,
    /// Its fingerprint (`fnv1a64`, not cryptographic).
    pub policy_fingerprint: Option<String>,
    /// Registered adapters.
    pub descriptors: Vec<CapabilityDescriptor>,
    /// Circuits that have seen a failure or a probe, engine-wide.
    pub circuits: Vec<CircuitStatus>,
    /// Latest decisions, oldest first (bounded).
    pub recent_decisions: Vec<RouteDecision>,
    /// Latest resource snapshot.
    pub governor: Option<ResourceSnapshot>,
    /// Counters.
    pub counters: RouteCounters,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T>(v: &T) -> serde_json::Value
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + fmt::Debug,
    {
        let json = serde_json::to_value(v).unwrap();
        let back: T = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(&back, v);
        json
    }

    fn ids() -> (SessionId, AudioStreamId) {
        (
            SessionId::from_uuid(uuid::Uuid::from_u128(1)),
            AudioStreamId::from_uuid(uuid::Uuid::from_u128(2)),
        )
    }

    fn full_policy() -> RoutePolicy {
        RoutePolicy {
            permitted: Some(vec!["a.one".into(), "b-two".into()]),
            denied: vec!["c_three".into()],
            prefer: vec!["b-two".into()],
            locality: LocalityPolicy::NoRemote,
            sensitivity: DataSensitivity::Personal,
            redact_providers: true,
            circuit: Some(CircuitPolicy {
                failure_threshold: 2,
                cooldown_ms: 100,
                half_open_probes: 1,
            }),
            retry: Some(RetryPolicy {
                max_attempts: 2,
                max_elapsed_ms: 500,
                backoff: Backoff {
                    initial_ms: 0,
                    max_ms: 0,
                    multiplier: 1,
                },
            }),
            budget: Budget {
                deadline_ms: Some(1_000),
                max_attempts: Some(2),
                max_concurrent: Some(1),
                queue: Some(8),
                snapshot_max_age_ms: Some(200),
            },
        }
    }

    #[test]
    fn an_empty_policy_sets_no_number() {
        let p: RoutePolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(p, RoutePolicy::default());
        assert_eq!(p.circuit, None);
        assert_eq!(p.retry, None);
        assert_eq!(p.permitted, None);
        let b = p.budget;
        assert_eq!(
            (b.deadline_ms, b.max_attempts, b.max_concurrent, b.queue),
            (None, None, None, None)
        );
        assert_eq!(b.snapshot_max_age_ms, None);
        p.validate().unwrap();
    }

    #[test]
    fn a_policy_round_trips_and_rejects_unknown_or_missing_fields() {
        let json = round_trip(&full_policy());
        assert_eq!(json["locality"], "no_remote");
        for bad in [
            r#"{"unknown":1}"#,
            r#"{"budget":{"cost":1}}"#,
            // Circuit, retry and backoff values are never filled in.
            r#"{"circuit":{"failure_threshold":2,"cooldown_ms":100}}"#,
            r#"{"retry":{"max_attempts":2,"max_elapsed_ms":5}}"#,
            r#"{"retry":{"max_attempts":2,"max_elapsed_ms":5,"backoff":{"initial_ms":1,"max_ms":2}}}"#,
        ] {
            assert!(serde_json::from_str::<RoutePolicy>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn invalid_policies_have_one_code_and_name_the_field() {
        type Change = fn(&mut RoutePolicy);
        let cases: Vec<(&str, Change)> = vec![
            ("permitted", |p| p.permitted = Some(vec![String::new()])),
            ("denied", |p| p.denied = vec!["has space".into()]),
            ("denied", |p| p.denied = vec!["x".repeat(65)]),
            ("prefer", |p| p.prefer = vec!["a".into(), "a".into()]),
            ("prefer", |p| {
                p.prefer = (0..=MAX_POLICY_ADAPTERS).map(|i| format!("a{i}")).collect();
            }),
            ("circuit.failure_threshold", |p| {
                p.circuit.as_mut().unwrap().failure_threshold = 0;
            }),
            ("circuit.cooldown_ms", |p| {
                p.circuit.as_mut().unwrap().cooldown_ms = 0;
            }),
            ("circuit.half_open_probes", |p| {
                p.circuit.as_mut().unwrap().half_open_probes = 0;
            }),
            ("retry.max_attempts", |p| {
                p.retry.as_mut().unwrap().max_attempts = 0;
            }),
            ("retry.max_elapsed_ms", |p| {
                p.retry.as_mut().unwrap().max_elapsed_ms = 0;
            }),
            ("retry.backoff.multiplier", |p| {
                p.retry.as_mut().unwrap().backoff.multiplier = 0;
            }),
            ("retry.backoff.max_ms", |p| {
                p.retry.as_mut().unwrap().backoff.initial_ms = 9;
            }),
            ("budget.deadline_ms", |p| p.budget.deadline_ms = Some(0)),
            ("budget.max_attempts", |p| p.budget.max_attempts = Some(0)),
            ("budget.max_concurrent", |p| {
                p.budget.max_concurrent = Some(0);
            }),
            ("budget.queue", |p| p.budget.queue = Some(0)),
            ("budget.snapshot_max_age_ms", |p| {
                p.budget.snapshot_max_age_ms = Some(0);
            }),
        ];
        full_policy().validate().unwrap();
        for (field, change) in cases {
            let mut p = full_policy();
            change(&mut p);
            let e = p.validate().unwrap_err();
            assert_eq!(e.code(), codes::INVALID_POLICY, "{field}");
            assert!(e.to_string().contains(field) || format!("{e:?}").contains(field));
        }
    }

    #[test]
    fn fingerprints_tell_policies_apart() {
        let a = full_policy();
        let mut b = full_policy();
        assert_eq!(a.fingerprint(), b.fingerprint());
        b.redact_providers = false;
        assert_ne!(a.fingerprint(), b.fingerprint());
        assert_eq!(a.fingerprint().len(), 16);
    }

    #[test]
    fn decisions_events_and_status_round_trip() {
        let (session, stream) = ids();
        let at = MonotonicTime::from_nanos(7);
        let decision = RouteDecision {
            id: RouteId(3),
            revision: 1,
            session,
            stream,
            domain: RouteDomain::Translation,
            selected: Some("a".into()),
            candidates: vec![
                CandidateVerdict {
                    adapter: "a".into(),
                    eligible: true,
                    reasons: vec![ReasonCode::Preferred],
                },
                CandidateVerdict {
                    adapter: "b".into(),
                    eligible: false,
                    reasons: vec![ReasonCode::NoConsent, ReasonCode::CircuitOpen],
                },
            ],
            fallback_chain: vec![],
            snapshot_age_ms: Some(12),
            telemetry_unknown: false,
            decided_at: at,
            policy_fingerprint: full_policy().fingerprint(),
        };
        let json = round_trip(&RouteEvent::Decided(Box::new(decision.clone())));
        assert_eq!(json["route_event"], "decided");
        assert_eq!(json["selected"], "a");
        assert_eq!(json["candidates"][1]["reasons"][0], "no_consent");
        let open = CircuitState::Open {
            since: at,
            until: MonotonicTime::from_nanos(9),
            class: FailureClass::Timeout,
        };
        let json = round_trip(&RouteEvent::CircuitChanged(CircuitTransition {
            domain: RouteDomain::Translation,
            adapter: "a".into(),
            from: CircuitState::Closed { failures: 1 },
            to: open,
            class: Some(FailureClass::Timeout),
            at,
        }));
        assert_eq!(json["route_event"], "circuit_changed");
        assert_eq!(json["to"]["state"], "open");
        let outcome = |outcome| {
            RouteEvent::Outcome(Box::new(ExecutionOutcome {
                id: RouteId(3),
                session,
                stream,
                domain: RouteDomain::Recognition,
                outcome,
                attempts: 2,
                route_history: vec!["a".into(), "b".into()],
                started_at: at,
                first_output_ms: None,
                ended_at: at,
            }))
        };
        for (result, name) in [
            (ExecutionResult::Success, "success"),
            (
                ExecutionResult::Partial {
                    reason: PartialReason::FailedAfterOutput,
                    class: Some(FailureClass::Stalled),
                },
                "partial",
            ),
            (
                ExecutionResult::Failure {
                    class: FailureClass::Unavailable,
                },
                "failure",
            ),
            (ExecutionResult::Cancelled, "cancelled"),
            (
                ExecutionResult::DeadlineExceeded {
                    class: FailureClass::LoadTimeout,
                },
                "deadline_exceeded",
            ),
        ] {
            let json = round_trip(&outcome(result));
            assert_eq!(json["route_event"], "outcome");
            assert_eq!(json["outcome"]["result"], name);
        }
        for e in [
            RouteEvent::FallbackUsed {
                domain: RouteDomain::Recognition,
                stream,
                from: "a".into(),
                to: "b".into(),
                reason: FailureClass::LoadTimeout,
            },
            RouteEvent::Saturated {
                domain: RouteDomain::Recognition,
                limit: SaturationLimit::EngineWorkers,
                max: 2,
            },
            RouteEvent::Recovered {
                domain: RouteDomain::Recognition,
                adapter: "a".into(),
            },
            RouteEvent::Rejected {
                domain: RouteDomain::Recognition,
                stream,
                reasons: vec![ReasonCode::Locality],
            },
        ] {
            let json = round_trip(&e);
            assert_eq!(json["route_event"], e.kind());
            assert_eq!(e.data_class(), DataClass::Operational);
        }
        round_trip(&RouteStatus {
            session,
            policy: Some(full_policy()),
            policy_fingerprint: Some(full_policy().fingerprint()),
            descriptors: vec![],
            circuits: vec![CircuitStatus {
                domain: RouteDomain::Recognition,
                adapter: "a".into(),
                circuit: CircuitState::HalfOpen { probes_left: 1 },
            }],
            recent_decisions: vec![decision],
            governor: Some(ResourceSnapshot {
                sampled_at: at,
                domains: vec![DomainLoad {
                    domain: RouteDomain::Translation,
                    workers: 1,
                    worker_limit: 4,
                    queued: Some(2),
                    processing_p95_ms: Some(1.5),
                }],
                abandoned_workers: 0,
                abandoned_limit: 8,
                starts_refused: 0,
            }),
            counters: RouteCounters::default(),
        });
    }

    #[test]
    fn descriptors_repeat_what_adapters_declare_and_guess_nothing() {
        let en = LanguageTag::parse("en").unwrap();
        let es = LanguageTag::parse("es").unwrap();
        let mut asr = AsrCapabilities {
            adapter: "asr.x".into(),
            version: "1".into(),
            model: None,
            streaming: true,
            partial_results: true,
            revises_partials: false,
            word_timestamps: false,
            punctuation: false,
            casing: false,
            languages: LanguageSupport::Unknown,
            reports_language: false,
            endpointing: false,
            sample_rate: 16_000,
            max_utterance_ms: Some(30_000),
            score_semantics: None,
            deterministic: true,
            max_concurrent_streams: Some(2),
            requires_load: true,
        };
        let d = CapabilityDescriptor::from_recognizer(&asr, 4);
        assert_eq!(d.locality, None, "recognizers declare no locality (U-1)");
        assert_eq!(d.languages, LanguageScope::Undeclared);
        assert_eq!(d.limits.max_concurrent_streams, Some(2));
        assert_eq!(d.limits.max_utterance_ms, Some(30_000));
        assert_eq!(d.limits.max_input_chars, None);
        assert_eq!(d.redacted_name(), "adapter-4");
        round_trip(&d);
        asr.languages = LanguageSupport::Fixed(vec![en.clone()]);
        let d = CapabilityDescriptor::from_recognizer(&asr, 0);
        assert_eq!(d.languages, LanguageScope::Languages(vec![en.clone()]));
        round_trip(&d);

        let mt = TranslationCapabilities {
            adapter: "mt.x".into(),
            version: "2".into(),
            locality: Locality::Remote,
            pairs: vec![LanguagePair {
                source: en.clone(),
                target: es,
            }],
            detects_source: false,
            incremental_output: false,
            partial_input: true,
            context_hints: false,
            terminology: false,
            placeholders: false,
            max_input_chars: 500,
            deterministic: false,
            requires_load: false,
            score_semantics: None,
            model: None,
        };
        let d = CapabilityDescriptor::from_translation(&mt, 1);
        assert_eq!(d.locality, Some(Locality::Remote));
        assert_eq!(d.languages, LanguageScope::Pairs(mt.pairs.clone()));
        assert_eq!(d.limits.max_input_chars, Some(500));
        assert!(d.partial_input && !d.streaming);
        assert_eq!(d.deterministic, Some(false));
        round_trip(&d);

        let mut sem = SemanticCapabilities {
            adapter: "sem.x".into(),
            version: "3".into(),
            locality: Locality::InProcess,
            deterministic: true,
            entities: true,
            relations: false,
            references: false,
            acts: false,
            categories: vec![],
            normalizes: vec![],
            act_taxonomies: vec![],
            languages: vec![],
            score_semantics: None,
            requires_load: false,
        };
        let d = CapabilityDescriptor::from_semantic(&sem, 0);
        assert_eq!(d.languages, LanguageScope::Undeclared, "empty is unknown");
        sem.languages = vec!["en".into(), "not a tag!".into()];
        let d = CapabilityDescriptor::from_semantic(&sem, 0);
        assert_eq!(d.languages, LanguageScope::Languages(vec![en]));

        let mut tts = crate::delivery::SynthesisCapabilities {
            adapter: "tts.x".into(),
            version: "4".into(),
            implementation: crate::voice::ImplementationKind::Scripted,
            locality: Locality::InProcess,
            modes: vec![],
            sample_rates: vec![16_000],
            channels: 1,
            languages: vec![],
            max_text_chars: 100,
        };
        let d = CapabilityDescriptor::from_synthesizer(&tts, 0);
        assert_eq!(d.languages, LanguageScope::Any, "empty is any");
        assert_eq!(d.deterministic, None, "not declared");
        tts.languages = vec![LanguageTag::parse("fr").unwrap()];
        let d = CapabilityDescriptor::from_synthesizer(&tts, 0);
        assert!(matches!(d.languages, LanguageScope::Languages(v) if v.len() == 1));
    }

    #[test]
    fn commands_and_events_carry_route_contracts() {
        use crate::command::{Command, CommandOutcome};
        use crate::event::{EventPayload, EventTopic};
        let (session, stream) = ids();
        let set = Command::SetRoutePolicy {
            session_id: Some(session),
            policy: Some(Box::new(full_policy())),
        };
        assert_eq!(set.name(), "set_route_policy");
        set.validate().unwrap();
        round_trip(&set);
        let mut bad = full_policy();
        bad.budget.queue = Some(0);
        let e = Command::SetRoutePolicy {
            session_id: None,
            policy: Some(Box::new(bad)),
        }
        .validate()
        .unwrap_err();
        assert_eq!(e.code(), codes::INVALID_POLICY);
        round_trip(&Command::QueryRoutes {
            session_id: session,
        });
        round_trip(&Command::ListRouteCapabilities);
        round_trip(&CommandOutcome::RoutePolicy { policy: None });
        let payload = EventPayload::Route(RouteEvent::Rejected {
            domain: RouteDomain::Recognition,
            stream,
            reasons: vec![ReasonCode::Denied],
        });
        assert_eq!(
            (payload.kind(), payload.topic()),
            ("route", EventTopic::Route)
        );
        let json = round_trip(&payload);
        assert_eq!(json["type"], "route");
        assert_eq!(json["data"]["route_event"], "rejected");
    }
}
