//! Routing and resilience inside the runtime core (Phase 12, ADR-0038).
//!
//! * **Off by default.** Without a route policy nothing here acts: adapter
//!   selection, events and timing are those of the earlier phases.
//! * With a policy, a start of a recognition or translation is decided by
//!   `ce-route` and then made through the *same* start functions: the
//!   router only hands them the adapters ([`Lineup`]). Admission, worker
//!   generations and supervision stay where they are.
//! * The core reads failures and successes from the workers' own events and
//!   feeds them to the adapters' circuits. Circuits are engine-wide: a
//!   failure is a property of the adapter, not of the session.
//! * An [`Execution`] is one requested start and its fallbacks. A worker
//!   that fails before it published anything may be replaced by the next
//!   route, within the host's retry policy and budget. Whatever ends the
//!   work (a stop, a closed session or stream, a cleared policy, a new
//!   start) cancels the execution first, so a failure that arrives later
//!   finds nothing to continue.
//! * All state is owned by the core task and bounded: one execution per
//!   domain and stream, one circuit per adapter, [`DECISIONS_KEPT`]
//!   decisions per session. A session's state ends with the session.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

use ce_core::CeResult;
use ce_core::audio::{AudioDirection, AudioStreamState};
use ce_core::command::{Command, CommandOutcome};
use ce_core::error::{CeError, ErrorCategory};
use ce_core::event::EventPayload;
use ce_core::ids::{AudioStreamId, EventId, SessionId};
use ce_core::observability::{Level, Observation};
use ce_core::orchestration::StageKind;
use ce_core::privacy::{ConsentPurpose, ConsentState};
use ce_core::route::{
    CapabilityDescriptor, CircuitPolicy, CircuitState, CircuitStatus, CircuitTransition,
    ExecutionOutcome, ExecutionRequest, ExecutionResult, FailureClass, PartialReason,
    RouteCounters, RouteDecision, RouteDomain, RouteEvent, RouteId, RoutePolicy, RouteStatus,
    SaturationLimit, codes,
};
use ce_core::session::SessionState;
use ce_core::speech::{
    AsrCapabilities, LanguageHint, RecognitionConfig, RecognitionEndReason, RecognitionStatus,
    RevisionStatus, SpeechEvent,
};
use ce_core::time::MonotonicTime;
use ce_core::translation::{
    PartialPolicy, SourceLanguagePolicy, TranslationCapabilities, TranslationConfig,
    TranslationEndReason, TranslationEvent, TranslationStatus, UnavailableReason, WithdrawReason,
};
use ce_route::circuit::{Change, Circuit, Gate, Probe};
use ce_route::governor::{
    DomainReading, QueueState, Readings, Telemetry, WorkerReading, assess, snapshot,
};
use ce_route::policy::resolve;
use ce_route::retry::{NextAttempt, Operation, is_retryable, may_begin, next_attempt};
use ce_route::router::{Candidate, Conditions, Route, route};
use ce_speech::{AsrAdapter, AsrFactory};
use ce_translate::{AdapterOutcome, TranslationAdapter, TranslationFactory, TranslationRequest};

use super::Core;

/// Decisions kept per session for `route_status`; older ones are dropped
/// and counted.
const DECISIONS_KEPT: usize = 32;

type Recognizer = (Arc<dyn AsrFactory>, AsrCapabilities);
type Translators = Vec<(Arc<dyn TranslationFactory>, TranslationCapabilities)>;
type Key = (RouteDomain, AudioStreamId);

// -------------------------------------------------------------------- state

/// Routing state owned by the core.
#[derive(Default)]
pub(crate) struct RouteState {
    host: Option<RoutePolicy>,
    sessions: BTreeMap<SessionId, SessionRoutes>,
    circuits: BTreeMap<RouteDomain, BTreeMap<String, Circuit>>,
    snapshot: Option<ce_core::route::ResourceSnapshot>,
    executions: BTreeMap<Key, Execution>,
    next_id: u64,
    /// Stream of the pipeline command being handled: its pre-flight check
    /// looks adapters up without naming the stream.
    scope: Option<AudioStreamId>,
    /// The adapters of the attempt being started right now.
    attempt: Option<Lineup>,
}

impl std::fmt::Debug for RouteState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteState")
            .field("sessions", &self.sessions.len())
            .field("executions", &self.executions.len())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct SessionRoutes {
    policy: Option<RoutePolicy>,
    recent: VecDeque<RouteDecision>,
    counters: RouteCounters,
}

impl RouteState {
    pub(crate) fn begin_command(&mut self, command: &Command) {
        self.scope = match command {
            Command::StartPipeline { stream_id, .. }
            | Command::RestartPipeline { stream_id, .. } => Some(*stream_id),
            _ => None,
        };
    }

    pub(crate) fn end_command(&mut self) {
        self.scope = None;
    }

    fn policy(&self, session: SessionId) -> Option<RoutePolicy> {
        let own = self.sessions.get(&session).and_then(|s| s.policy.as_ref());
        resolve(self.host.as_ref(), own)
    }

    fn redacts(&self, session: SessionId) -> bool {
        self.policy(session).is_some_and(|p| p.redact_providers)
    }

    fn has_policy(&self) -> bool {
        self.host.is_some() || self.sessions.values().any(|s| s.policy.is_some())
    }

    fn counters(&mut self, session: SessionId) -> &mut RouteCounters {
        &mut self.sessions.entry(session).or_default().counters
    }

    fn gate(&self, domain: RouteDomain, adapter: &str, now: MonotonicTime) -> Gate {
        self.circuits
            .get(&domain)
            .and_then(|c| c.get(adapter))
            .map_or(Gate::Closed, |c| c.gate(now))
    }
}

/// What a worker runs.
#[derive(Clone)]
enum Work {
    Recognition(Box<RecognitionConfig>),
    Translation(Box<TranslationConfig>),
}

impl Work {
    fn domain(&self) -> RouteDomain {
        match self {
            Work::Recognition(_) => RouteDomain::Recognition,
            Work::Translation(_) => RouteDomain::Translation,
        }
    }

    fn is_valid(&self) -> bool {
        match self {
            Work::Recognition(c) => c.validate().is_ok(),
            Work::Translation(c) => c.validate().is_ok(),
        }
    }

    fn request(&self, session: SessionId, stream: AudioStreamId) -> ExecutionRequest {
        let mut request = ExecutionRequest {
            session,
            stream,
            domain: self.domain(),
            explicit: Vec::new(),
            explicit_fallback: Vec::new(),
            sources: Vec::new(),
            target: None,
            partial_input: false,
            // A recognizer declares no locality, so nothing asks this of it.
            remote_allowed: true,
        };
        match self {
            Work::Recognition(c) => {
                request.explicit.extend(c.adapter.clone());
                request.sources = match &c.language {
                    LanguageHint::Auto => Vec::new(),
                    LanguageHint::Expected(tags) => tags.clone(),
                    LanguageHint::Fixed(tag) => vec![tag.clone()],
                };
            }
            Work::Translation(c) => {
                match &c.adapter {
                    Some(id) => {
                        request.explicit.push(id.clone());
                        request.explicit.extend(c.fallback.iter().cloned());
                    }
                    None => request.explicit_fallback.clone_from(&c.fallback),
                }
                if let SourceLanguagePolicy::Explicit { language } = &c.source {
                    request.sources.push(language.clone());
                }
                request.target.clone_from(&c.target);
                request.partial_input = c.partials != PartialPolicy::Off;
                request.remote_allowed = c.privacy.allow_remote;
            }
        }
        request
    }
}

/// One requested start and its fallbacks.
struct Execution {
    id: RouteId,
    session: SessionId,
    work: Work,
    revision: u32,
    started_at: MonotonicTime,
    /// Adapters started, in order.
    history: Vec<String>,
    /// Adapters that failed in this execution; never tried again in it.
    failed: Vec<String>,
    last_failure: Option<(String, FailureClass)>,
    worker: Option<RoutedWorker>,
    /// A fallback may begin at this time.
    next: Option<MonotonicTime>,
    /// The work was ended by someone; nothing may be started for it.
    cancelled: bool,
    /// The deadline forbade another attempt.
    too_late: bool,
    /// Something about an input was published: no second start may follow.
    published: bool,
    first_output_ms: Option<u64>,
    /// A final input got no result, with the failure behind it, if one was.
    missing: Option<Option<FailureClass>>,
    /// Stopped before a final was handled.
    unfinished: bool,
    /// The downstream workers have not been told that the transcripts ended.
    source_open: bool,
    /// Providers were redacted when it was decided.
    redacted: bool,
}

struct RoutedWorker {
    generation: u64,
    /// The selected adapter, then its chain.
    adapters: Vec<String>,
    circuit: Option<CircuitPolicy>,
    probe: Option<Probe>,
    trace: Arc<Trace>,
    ready: bool,
    failed: bool,
    /// Whether a fallback may follow was already decided.
    planned: bool,
}

impl Execution {
    fn attempts(&self) -> u32 {
        u32::try_from(self.history.len()).unwrap_or(u32::MAX)
    }

    fn fail(&mut self, adapter: String, class: FailureClass) {
        if !self.failed.contains(&adapter) {
            self.failed.push(adapter.clone());
        }
        self.last_failure = Some((adapter, class));
    }

    /// The result when nothing (more) may be started after a failure.
    fn failure(&self) -> ExecutionResult {
        let class = self
            .last_failure
            .as_ref()
            .map_or(FailureClass::AdapterError, |(_, c)| *c);
        if self.first_output_ms.is_some() {
            ExecutionResult::Partial {
                reason: PartialReason::FailedAfterOutput,
                class: Some(class),
            }
        } else if self.cancelled {
            ExecutionResult::Cancelled
        } else if self.too_late {
            ExecutionResult::DeadlineExceeded { class }
        } else {
            ExecutionResult::Failure { class }
        }
    }

    fn result(&self, end: WorkerEnd, ready: bool) -> ExecutionResult {
        let output = self.first_output_ms.is_some();
        let partial = |reason, class| ExecutionResult::Partial { reason, class };
        match end {
            WorkerEnd::Failed => self.failure(),
            WorkerEnd::Interrupted if output => partial(PartialReason::SourceInterrupted, None),
            WorkerEnd::Interrupted => ExecutionResult::Cancelled,
            WorkerEnd::Stopped if !output => ExecutionResult::Cancelled,
            WorkerEnd::Drained if !ready => ExecutionResult::Cancelled,
            WorkerEnd::Stopped | WorkerEnd::Drained => match self.missing {
                _ if self.unfinished => partial(PartialReason::StoppedEarly, None),
                Some(Some(class)) if !output => ExecutionResult::Failure { class },
                Some(class) => partial(PartialReason::ResultsUnavailable, class),
                None => ExecutionResult::Success,
            },
        }
    }
}

/// How a worker ended, over both domains.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkerEnd {
    /// By request.
    Stopped,
    /// Its source ended and it handled what was queued.
    Drained,
    /// Its source ended abnormally.
    Interrupted,
    /// It failed.
    Failed,
}

impl From<Option<RecognitionEndReason>> for WorkerEnd {
    fn from(r: Option<RecognitionEndReason>) -> Self {
        match r {
            Some(RecognitionEndReason::Stopped) => WorkerEnd::Stopped,
            Some(RecognitionEndReason::StreamClosed | RecognitionEndReason::Shutdown) => {
                WorkerEnd::Drained
            }
            Some(
                RecognitionEndReason::Revoked
                | RecognitionEndReason::StreamInvalidated
                | RecognitionEndReason::StreamFailed,
            ) => WorkerEnd::Interrupted,
            Some(RecognitionEndReason::LoadFailed | RecognitionEndReason::Failed) | None => {
                WorkerEnd::Failed
            }
        }
    }
}

impl From<Option<TranslationEndReason>> for WorkerEnd {
    fn from(r: Option<TranslationEndReason>) -> Self {
        match r {
            Some(TranslationEndReason::Stopped) => WorkerEnd::Stopped,
            Some(TranslationEndReason::SourceEnded | TranslationEndReason::Shutdown) => {
                WorkerEnd::Drained
            }
            Some(TranslationEndReason::Failed) | None => WorkerEnd::Failed,
        }
    }
}

/// What routing takes from a worker's event (no content).
pub(super) enum Observed {
    /// Nothing.
    Nothing,
    /// The worker loaded.
    Ready,
    /// Something about an input was published.
    Published,
    /// A transcript, or a translation by the named adapter.
    Output(Option<String>),
    /// An input got no translation.
    Unavailable {
        adapter: Option<String>,
        class: Option<FailureClass>,
        lost: bool,
    },
    /// Results were withdrawn because the worker stopped early.
    Unfinished,
    /// The worker failed with this code.
    Failed(String),
    /// The worker reported its end.
    Stopped,
}

impl Observed {
    pub(super) fn speech(e: &SpeechEvent) -> Self {
        match e {
            SpeechEvent::ModelReady { .. } => Observed::Ready,
            SpeechEvent::UtteranceStarted { .. } | SpeechEvent::LanguageObserved { .. } => {
                Observed::Published
            }
            SpeechEvent::Transcript(_) => Observed::Output(None),
            SpeechEvent::Failed { error, .. } => Observed::Failed(error.code.clone()),
            SpeechEvent::Stopped { .. } => Observed::Stopped,
            _ => Observed::Nothing,
        }
    }

    pub(super) fn translation(e: &TranslationEvent) -> Self {
        match e {
            TranslationEvent::Started { .. } => Observed::Ready,
            TranslationEvent::Result(r) => Observed::Output(Some(r.provenance.adapter.clone())),
            TranslationEvent::Unavailable {
                reason,
                adapters,
                revision_status,
                ..
            } => Observed::Unavailable {
                // The worker stops at the adapter that failed.
                adapter: adapters.last().cloned(),
                class: failure_class(*reason),
                lost: *revision_status == RevisionStatus::Final
                    && !matches!(
                        reason,
                        UnavailableReason::EmptySource | UnavailableReason::SameLanguage
                    ),
            },
            TranslationEvent::Withdrawn {
                reason: WithdrawReason::Stopped,
                ..
            } => Observed::Unfinished,
            TranslationEvent::Withdrawn { .. } | TranslationEvent::InputRejected { .. } => {
                Observed::Published
            }
            TranslationEvent::Failed { error, .. } => Observed::Failed(error.code.clone()),
            _ => Observed::Nothing,
        }
    }
}

/// The failures among the reasons a translation is unavailable; the others
/// say that the adapter cannot do this, not that it failed.
fn failure_class(reason: UnavailableReason) -> Option<FailureClass> {
    match reason {
        UnavailableReason::Timeout => Some(FailureClass::Timeout),
        UnavailableReason::AdapterError => Some(FailureClass::AdapterError),
        UnavailableReason::MalformedOutput => Some(FailureClass::MalformedOutput),
        UnavailableReason::UnsupportedPair
        | UnavailableReason::UncertainSource
        | UnavailableReason::SameLanguage
        | UnavailableReason::NoCoverage
        | UnavailableReason::InputTooLong
        | UnavailableReason::OutputTooLong
        | UnavailableReason::EmptySource => None,
    }
}

// ----------------------------------------------------------------- adapters

/// The adapters of one attempt, as the start functions take them.
enum Lineup {
    Recognizer(Box<Recognizer>),
    Translators(Translators),
}

/// Which adapter of a line-up did what; written on the worker's thread.
#[derive(Debug, Default)]
struct Trace {
    /// The adapter called last.
    at: AtomicUsize,
    /// The selected adapter could not be created.
    create_failed: AtomicBool,
    /// Fallback adapters that could not be created or loaded.
    out: Mutex<Vec<usize>>,
}

impl Trace {
    fn drop_out(&self, index: usize) {
        self.out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(index);
    }

    fn take_out(&self) -> Vec<usize> {
        std::mem::take(&mut *self.out.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct TracedRecognizer(Arc<dyn AsrFactory>, Arc<Trace>);

impl AsrFactory for TracedRecognizer {
    fn capabilities(&self) -> AsrCapabilities {
        self.0.capabilities()
    }

    fn create(&self) -> Result<Box<dyn AsrAdapter>, CeError> {
        self.0
            .create()
            .inspect_err(|_| self.1.create_failed.store(true, Relaxed))
    }
}

struct TracedTranslator {
    inner: Arc<dyn TranslationFactory>,
    trace: Arc<Trace>,
    index: usize,
}

/// A fallback adapter that cannot be created or loaded is left out (`None`)
/// and never takes the selected one down with it.
struct TracedAdapter {
    inner: Option<Box<dyn TranslationAdapter>>,
    trace: Arc<Trace>,
    index: usize,
}

impl TranslationFactory for TracedTranslator {
    fn capabilities(&self) -> TranslationCapabilities {
        self.inner.capabilities()
    }

    fn create(&self, config: &TranslationConfig) -> Result<Box<dyn TranslationAdapter>, CeError> {
        let inner = match self.inner.create(config) {
            Ok(adapter) => Some(adapter),
            Err(_) if self.index > 0 => {
                self.trace.drop_out(self.index);
                None
            }
            Err(e) => {
                self.trace.create_failed.store(true, Relaxed);
                return Err(e);
            }
        };
        Ok(Box::new(TracedAdapter {
            inner,
            trace: self.trace.clone(),
            index: self.index,
        }))
    }
}

impl TranslationAdapter for TracedAdapter {
    fn load(&mut self) -> Result<(), CeError> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(());
        };
        self.trace.at.store(self.index, Relaxed);
        match inner.load() {
            Err(_) if self.index > 0 => {
                self.trace.drop_out(self.index);
                self.inner = None;
                Ok(())
            }
            loaded => loaded,
        }
    }

    fn translate(&mut self, request: &TranslationRequest<'_>) -> Result<AdapterOutcome, CeError> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(AdapterOutcome::NoCoverage);
        };
        self.trace.at.store(self.index, Relaxed);
        inner.translate(request)
    }

    fn reset(&mut self) {
        if let Some(inner) = self.inner.as_mut() {
            inner.reset();
        }
    }
}

// ------------------------------------------------------------------- errors

fn no_session(id: SessionId) -> CeError {
    CeError::invalid_input("session.not_found", "no open session with this id")
        .with_context("session", id.to_string())
}

fn refused(domain: RouteDomain, route: &Route) -> CeError {
    let reasons: Vec<&str> = route.rejections().iter().map(|r| r.as_str()).collect();
    CeError::new(
        ErrorCategory::CapabilityResolution,
        codes::NO_ELIGIBLE_ROUTE,
        "no registered adapter may run this under the route policy",
    )
    .with_context("domain", domain.as_str())
    .with_context("reasons", reasons.join(","))
}

/// A decision and what it was made with.
struct Judged {
    route: Route,
    decision: RouteDecision,
    telemetry: Telemetry,
    session_workers: u32,
}

/// What an attempt reports to a circuit.
struct Report {
    adapter: String,
    probe: Option<Probe>,
    /// `None`: a success.
    class: Option<FailureClass>,
}

impl Core {
    // ----------------------------------------------------------- facade side

    /// Set or clear the default policy or a session's.
    pub(super) fn set_route_policy(
        &mut self,
        session: Option<SessionId>,
        policy: Option<RoutePolicy>,
    ) -> CeResult<CommandOutcome> {
        if let Some(id) = session {
            let info = self.sessions.get(&id).ok_or_else(|| no_session(id))?;
            if info.state != SessionState::Active {
                return Err(CeError::lifecycle(
                    codes::SESSION_NOT_OPEN,
                    "a route policy needs an open session",
                ));
            }
        }
        let affected: Vec<SessionId> = match session {
            Some(id) => vec![id],
            None => self.sessions.keys().copied().collect(),
        };
        let shown: Vec<SessionId> = affected
            .iter()
            .copied()
            .filter(|id| !self.routes.redacts(*id))
            .collect();
        self.log(
            Observation::log(Level::Info, "route.policy_changed")
                .field("scope", session.map_or("host".into(), |s| s.to_string()))
                .field("set", policy.is_some()),
        );
        match session {
            Some(id) => self.routes.sessions.entry(id).or_default().policy = policy,
            None => self.routes.host = policy,
        }
        // Decisions that name providers are not kept once they are redacted.
        for id in shown {
            if self.routes.redacts(id) {
                if let Some(s) = self.routes.sessions.get_mut(&id) {
                    s.counters.decisions_dropped += s.recent.len() as u64;
                    s.recent.clear();
                }
            }
        }
        for (key, exec) in self.waiting() {
            if affected.contains(&exec) && self.routes.policy(exec).is_none() {
                self.cancel_execution(key);
            }
        }
        self.sample_resources();
        let in_force = match session {
            Some(id) => self.routes.policy(id),
            None => self.routes.host.clone(),
        };
        Ok(CommandOutcome::RoutePolicy {
            policy: in_force.map(|p| Box::new(self.shown_policy(p))),
        })
    }

    /// A session's routing.
    pub(super) fn query_routes(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        if !self.sessions.contains_key(&session) {
            return Err(no_session(session));
        }
        let policy = self.routes.policy(session);
        let redact = self.routes.redacts(session);
        let own = self.routes.sessions.get(&session);
        let status = RouteStatus {
            session,
            policy_fingerprint: policy.as_ref().map(RoutePolicy::fingerprint),
            descriptors: self
                .all_descriptors()
                .into_iter()
                .map(|mut d| {
                    if redact {
                        d.adapter = d.redacted_name();
                        d.version = "redacted".into();
                    }
                    d
                })
                .collect(),
            circuits: self
                .routes
                .circuits
                .iter()
                .flat_map(|(domain, c)| c.iter().map(move |(id, c)| (*domain, id, c.state())))
                .map(|(domain, id, circuit)| CircuitStatus {
                    domain,
                    adapter: self.shown_name(domain, id, redact),
                    circuit,
                })
                .collect(),
            recent_decisions: own
                .map(|s| s.recent.iter().cloned().collect())
                .unwrap_or_default(),
            governor: self.routes.snapshot.clone(),
            counters: own.map(|s| s.counters).unwrap_or_default(),
            policy: policy.map(|p| self.shown_policy(p)),
        };
        Ok(CommandOutcome::Routes {
            status: Box::new(status),
        })
    }

    /// Descriptors of every registered adapter (no model is loaded).
    pub(super) fn list_route_capabilities(&self) -> CommandOutcome {
        CommandOutcome::RouteCapabilities {
            descriptors: self.all_descriptors(),
        }
    }

    fn descriptors(&self, domain: RouteDomain) -> Vec<CapabilityDescriptor> {
        fn numbered<T>(
            items: &[T],
            f: impl Fn(&T, u32) -> CapabilityDescriptor,
        ) -> Vec<CapabilityDescriptor> {
            (0..).zip(items).map(|(i, x)| f(x, i)).collect()
        }
        match domain {
            RouteDomain::Recognition => numbered(&self.providers.adapters, |f, i| {
                CapabilityDescriptor::from_recognizer(&f.capabilities(), i)
            }),
            RouteDomain::Translation => numbered(&self.translation_providers.adapters, |f, i| {
                CapabilityDescriptor::from_translation(&f.capabilities(), i)
            }),
            RouteDomain::Semantic => numbered(&self.semantic_providers.adapters, |f, i| {
                CapabilityDescriptor::from_semantic(&f.capabilities(), i)
            }),
            RouteDomain::Synthesis => numbered(&self.delivery_providers.synthesizers, |f, i| {
                CapabilityDescriptor::from_synthesizer(&f.capabilities(), i)
            }),
        }
    }

    fn all_descriptors(&self) -> Vec<CapabilityDescriptor> {
        [
            RouteDomain::Recognition,
            RouteDomain::Translation,
            RouteDomain::Semantic,
            RouteDomain::Synthesis,
        ]
        .into_iter()
        .flat_map(|d| self.descriptors(d))
        .collect()
    }

    fn shown_name(&self, domain: RouteDomain, adapter: &str, redact: bool) -> String {
        if !redact {
            return adapter.to_owned();
        }
        self.descriptors(domain)
            .iter()
            .find(|d| d.adapter == adapter)
            .map_or_else(|| "adapter-unregistered".into(), |d| d.redacted_name())
    }

    fn shown_policy(&self, mut p: RoutePolicy) -> RoutePolicy {
        if p.redact_providers {
            let all = self.all_descriptors();
            let lists = [
                Some(&mut p.denied),
                Some(&mut p.prefer),
                p.permitted.as_mut(),
            ];
            for id in lists.into_iter().flatten().flatten() {
                *id = all
                    .iter()
                    .find(|d| d.adapter == *id)
                    .map_or_else(|| "adapter-unregistered".into(), |d| d.redacted_name());
            }
        }
        p
    }

    // -------------------------------------------------------------- lookups

    fn stream_owner(&self, stream: AudioStreamId) -> Option<SessionId> {
        let (info, _, _) = self.audio.as_ref()?.stream(stream)?;
        Some(info.session_id)
    }

    /// The start functions accept the stream; when they do not, their own
    /// error is the answer.
    fn stream_startable(&self, stream: AudioStreamId) -> bool {
        let found = self.audio.as_ref().and_then(|a| a.stream(stream));
        found.is_some_and(|(info, state, ended)| {
            info.direction == AudioDirection::Capture
                && !ended
                && !matches!(
                    state,
                    AudioStreamState::Closed
                        | AudioStreamState::Failed
                        | AudioStreamState::Invalidated
                )
        })
    }

    /// A fallback may still start on the stream: neither it nor its session
    /// was stopped or closed.
    fn still_wanted(&self, session: SessionId, stream: AudioStreamId) -> bool {
        let stopped = self
            .audio
            .as_ref()
            .and_then(|a| a.stream(stream))
            .is_none_or(|(_, state, _)| state == AudioStreamState::Stopped);
        !stopped
            && self.stream_startable(stream)
            && self
                .sessions
                .get(&session)
                .is_some_and(|s| s.state == SessionState::Active)
    }

    fn worker_generation(&self, (domain, stream): Key) -> Option<u64> {
        match domain {
            RouteDomain::Recognition => self.recognition_generation(stream),
            RouteDomain::Translation => self.translation_generation(stream),
            RouteDomain::Semantic | RouteDomain::Synthesis => None,
        }
    }

    /// A running pipeline owns the worker: what follows its end is decided
    /// by the pipeline (Phase 7).
    fn in_pipeline(&self, (domain, stream): Key, generation: u64) -> bool {
        let kind = match domain {
            RouteDomain::Recognition => StageKind::Recognition,
            _ => StageKind::Translation,
        };
        matches!(
            self.query_pipeline(stream),
            Ok(CommandOutcome::Pipeline { status }) if status.ended.is_none()
                && status
                    .stages
                    .iter()
                    .any(|s| s.kind == kind && s.generation == Some(generation))
        )
    }

    /// Statuses of the running recognitions (a finished one of the same
    /// stream is listed later and skipped).
    fn live_recognitions(&self) -> Vec<RecognitionStatus> {
        let mut seen = Vec::new();
        let mut all = self.recognition_statuses();
        all.retain(|s| {
            let live = self.recognition_generation(s.stream).is_some() && !seen.contains(&s.stream);
            seen.push(s.stream);
            live
        });
        all
    }

    fn live_translations(&self) -> Vec<TranslationStatus> {
        let mut seen = Vec::new();
        let mut all = self.translation_statuses();
        all.retain(|s| {
            let live = self.translation_generation(s.stream).is_some() && !seen.contains(&s.stream);
            seen.push(s.stream);
            live
        });
        all
    }

    // ------------------------------------------------------------- governor

    /// Take a resource snapshot from telemetry that exists anyway. Without
    /// a policy there is no snapshot.
    fn sample_resources(&mut self) {
        if !self.routes.has_policy() {
            self.routes.snapshot = None;
            return;
        }
        let p95 = |p: &ce_core::speech::Percentiles| (p.count > 0).then_some(p.p95);
        let readings = Readings {
            domains: vec![
                DomainReading {
                    domain: RouteDomain::Recognition,
                    worker_limit: self.config.speech.max_concurrent_recognitions,
                    // Recognizers report their highest backlog, not the
                    // current one.
                    reports_queue: false,
                    workers: self
                        .live_recognitions()
                        .iter()
                        .map(|s| WorkerReading {
                            queued: 0,
                            processing_p95_ms: p95(&s.counters.processing_ms),
                        })
                        .collect(),
                },
                DomainReading {
                    domain: RouteDomain::Translation,
                    worker_limit: self.config.translation.max_concurrent,
                    reports_queue: true,
                    workers: self
                        .live_translations()
                        .iter()
                        .map(|s| WorkerReading {
                            queued: s.backlog.into(),
                            processing_p95_ms: p95(&s.counters.adapter_ms),
                        })
                        .collect(),
                },
            ],
            abandoned_workers: u32::try_from(self.abandoned_live()).unwrap_or(u32::MAX),
            abandoned_limit: self.config.orchestration.max_abandoned_workers,
            starts_refused: self.metrics.starts_refused_abandoned.load(Relaxed),
        };
        self.routes.snapshot = Some(snapshot(&readings, self.clock.monotonic()));
    }

    /// Housekeeping: sample telemetry, close executions whose worker was
    /// given up elsewhere (a stop that timed out), start fallbacks that are
    /// due.
    pub(super) fn route_housekeeping(&mut self) {
        if !self.routes.has_policy() && self.routes.executions.is_empty() {
            return;
        }
        self.sample_resources();
        self.close_lost_executions();
        for (key, _) in self.waiting() {
            self.fall_back_if_due(key);
        }
    }

    // -------------------------------------------------------------- deciding

    fn judge(
        &self,
        exec: &Execution,
        stream: AudioStreamId,
        policy: &RoutePolicy,
        now: MonotonicTime,
    ) -> Judged {
        let request = exec.work.request(exec.session, stream);
        let recognitions = match request.domain {
            RouteDomain::Recognition => self.live_recognitions(),
            _ => Vec::new(),
        };
        let mut candidates: Vec<Candidate> = Vec::new();
        for descriptor in self.descriptors(request.domain) {
            // The first registration of an id is the one that runs.
            if exec.failed.contains(&descriptor.adapter)
                || candidates
                    .iter()
                    .any(|c| c.descriptor.adapter == descriptor.adapter)
            {
                continue;
            }
            candidates.push(Candidate {
                gate: match policy.circuit {
                    Some(_) => self.routes.gate(request.domain, &descriptor.adapter, now),
                    None => Gate::Closed,
                },
                streams: recognitions
                    .iter()
                    .filter(|s| s.stream != stream && s.recognizer.adapter == descriptor.adapter)
                    .count()
                    .try_into()
                    .unwrap_or(u32::MAX),
                descriptor,
            });
        }
        let streams: Vec<AudioStreamId> = match request.domain {
            RouteDomain::Recognition => recognitions.iter().map(|s| s.stream).collect(),
            _ => self.live_translations().iter().map(|s| s.stream).collect(),
        };
        let session_workers = streams
            .iter()
            .filter(|s| **s != stream && self.stream_owner(**s).is_none_or(|o| o == exec.session))
            .count()
            .try_into()
            .unwrap_or(u32::MAX);
        let conditions = Conditions {
            policy,
            remote_consent: self
                .sessions
                .get(&exec.session)
                .and_then(|s| s.config.consents.get(&ConsentPurpose::RemoteProcessing))
                .is_some_and(ConsentState::is_granted),
            session_workers,
            telemetry: assess(
                self.routes.snapshot.as_ref(),
                &policy.budget,
                request.domain,
                now,
            ),
            now,
        };
        let route = route(&request, &candidates, &conditions);
        Judged {
            decision: route.decision(exec.id, exec.revision, &request, &conditions),
            telemetry: conditions.telemetry,
            session_workers,
            route,
        }
    }

    fn new_execution(&self, session: SessionId, work: Work, policy: &RoutePolicy) -> Execution {
        Execution {
            id: RouteId(self.routes.next_id),
            session,
            work,
            revision: 0,
            started_at: self.clock.monotonic(),
            history: Vec::new(),
            failed: Vec::new(),
            last_failure: None,
            worker: None,
            next: None,
            cancelled: false,
            too_late: false,
            published: false,
            first_output_ms: None,
            missing: None,
            unfinished: false,
            source_open: false,
            redacted: policy.redact_providers,
        }
    }

    /// The configuration names an adapter that is not registered (or none
    /// is): the start functions report that as before.
    fn names_unregistered(&self, work: &Work) -> bool {
        let known = self.descriptors(work.domain());
        let named: Vec<&String> = match work {
            Work::Recognition(c) => c.adapter.iter().collect(),
            Work::Translation(c) => c.adapter.iter().chain(&c.fallback).collect(),
        };
        known.is_empty()
            || named
                .iter()
                .any(|n| !known.iter().any(|d| d.adapter == **n))
    }

    fn lineup(&self, domain: RouteDomain, adapters: &[String], trace: &Arc<Trace>) -> Lineup {
        if domain == RouteDomain::Recognition {
            let found = self.providers.adapters.iter().find_map(|f| {
                let caps = f.capabilities();
                (adapters.first() == Some(&caps.adapter)).then(|| (f.clone(), caps))
            });
            if let Some((factory, caps)) = found {
                let traced = Arc::new(TracedRecognizer(factory, trace.clone()));
                return Lineup::Recognizer(Box::new((traced, caps)));
            }
        }
        let find = |id: &String| {
            self.translation_providers.adapters.iter().find_map(|f| {
                let caps = f.capabilities();
                (&caps.adapter == id).then(|| (f.clone(), caps))
            })
        };
        Lineup::Translators(
            adapters
                .iter()
                .filter_map(find)
                .enumerate()
                .map(|(index, (inner, caps))| {
                    let traced: Arc<dyn TranslationFactory> = Arc::new(TracedTranslator {
                        inner,
                        trace: trace.clone(),
                        index,
                    });
                    (traced, caps)
                })
                .collect(),
        )
    }

    /// Adapters for a pipeline's pre-flight check: decided without starting
    /// or publishing anything. The start decides again.
    fn preflight_route(&self, work: Work) -> Option<CeResult<Lineup>> {
        let stream = self.routes.scope?;
        let session = self.stream_owner(stream)?;
        let policy = self.routes.policy(session)?;
        if self.names_unregistered(&work) {
            return None;
        }
        let exec = self.new_execution(session, work, &policy);
        let domain = exec.work.domain();
        let route = self
            .judge(&exec, stream, &policy, self.clock.monotonic())
            .route;
        Some(match &route.selected {
            Some(id) => Ok(self.lineup(domain, std::slice::from_ref(id), &Arc::default())),
            None => Err(refused(domain, &route)),
        })
    }

    /// The recognizer the router chose, for `resolve_adapter`.
    pub(super) fn routed_recognizer(
        &self,
        cfg: &RecognitionConfig,
    ) -> Option<CeResult<Recognizer>> {
        if let Some(Lineup::Recognizer(r)) = &self.routes.attempt {
            return Some(Ok(r.as_ref().clone()));
        }
        match self.preflight_route(Work::Recognition(Box::new(cfg.clone())))? {
            Ok(Lineup::Recognizer(r)) => Some(Ok(*r)),
            Ok(Lineup::Translators(_)) => None,
            Err(e) => Some(Err(e)),
        }
    }

    /// The translators the router chose, for `select_adapters`.
    pub(super) fn routed_translators(
        &self,
        cfg: &TranslationConfig,
    ) -> Option<CeResult<Translators>> {
        if let Some(Lineup::Translators(t)) = &self.routes.attempt {
            return Some(Ok(t.clone()));
        }
        match self.preflight_route(Work::Translation(Box::new(cfg.clone())))? {
            Ok(Lineup::Translators(t)) => Some(Ok(t)),
            Ok(Lineup::Recognizer(_)) => None,
            Err(e) => Some(Err(e)),
        }
    }

    // -------------------------------------------------------------- starting

    /// First step of `start_recognition`. `None`: go on as without routing.
    pub(super) fn route_recognition(
        &mut self,
        stream: AudioStreamId,
        config: Option<&RecognitionConfig>,
    ) -> Option<CeResult<CommandOutcome>> {
        let config = config.unwrap_or(&self.config.speech.recognition).clone();
        self.route_start(stream, Work::Recognition(Box::new(config)))
    }

    /// First step of `start_translation`. `None`: go on as without routing.
    pub(super) fn route_translation(
        &mut self,
        stream: AudioStreamId,
        config: Option<&TranslationConfig>,
    ) -> Option<CeResult<CommandOutcome>> {
        let config = config
            .unwrap_or(&self.config.translation.translation)
            .clone();
        self.route_start(stream, Work::Translation(Box::new(config)))
    }

    fn route_start(
        &mut self,
        stream: AudioStreamId,
        work: Work,
    ) -> Option<CeResult<CommandOutcome>> {
        if self.routes.attempt.is_some() {
            return None;
        }
        let key = (work.domain(), stream);
        // A new start takes the place of a fallback that still waits.
        self.close_lost_executions();
        if self
            .routes
            .executions
            .get(&key)
            .is_some_and(|e| e.worker.is_none())
        {
            self.cancel_execution(key);
        }
        let session = self.stream_owner(stream)?;
        let policy = self.routes.policy(session)?;
        // Requests that the start functions refuse keep their own errors.
        // Each of these conditions makes them refuse, so none of them is a
        // way around the policy.
        if self.worker_generation(key).is_some()
            || !self.stream_startable(stream)
            || !work.is_valid()
            || self.names_unregistered(&work)
        {
            return None;
        }
        let exec = self.new_execution(session, work, &policy);
        self.routes.next_id += 1;
        Some(self.attempt_routes(stream, exec, &policy))
    }

    /// Decide and start, going on to the next route while the selected
    /// adapter cannot even be created and no wait is due.
    fn attempt_routes(
        &mut self,
        stream: AudioStreamId,
        mut exec: Execution,
        policy: &RoutePolicy,
    ) -> CeResult<CommandOutcome> {
        let key = (exec.work.domain(), stream);
        let session = exec.session;
        exec.redacted |= policy.redact_providers;
        let mut provider_error = None;
        loop {
            let now = self.clock.monotonic();
            let judged = self.judge(&exec, stream, policy, now);
            let Some(selected) = judged.route.selected.clone() else {
                let refusal = refused(key.0, &judged.route);
                // Nothing left to try is not a refusal by the policy.
                if !judged.route.verdicts.is_empty() {
                    self.publish_refusal(stream, session, &judged, policy);
                }
                let result = exec.failure();
                self.conclude(stream, exec, result);
                return Err(provider_error.unwrap_or(refusal));
            };
            let mut adapters = vec![selected.clone()];
            adapters.extend(judged.route.chain.iter().cloned());
            let trace = Arc::new(Trace::default());
            self.routes.attempt = Some(self.lineup(key.0, &adapters, &trace));
            let started = match exec.work.clone() {
                Work::Recognition(c) => self.start_recognition(stream, Some(*c)),
                Work::Translation(c) => self.start_translation(stream, Some(*c)),
            };
            self.routes.attempt = None;
            // Refused before the adapter was asked: no attempt was made.
            if let Err(e) = &started {
                if !trace.create_failed.load(Relaxed) {
                    self.publish_saturation(session, key.0, e);
                    let result = exec.failure();
                    self.conclude(stream, exec, result);
                    return started;
                }
            }
            self.publish_decision(session, judged.decision);
            let probe = self.begin_circuit(&exec, key.0, &selected, policy, now);
            exec.history.push(selected.clone());
            let error = match started {
                Ok(outcome) => {
                    if let Some((from, reason)) = exec.last_failure.clone() {
                        self.publish_fallback(stream, &exec, &from, &selected, reason);
                    }
                    exec.source_open = false;
                    exec.worker = Some(RoutedWorker {
                        generation: self.worker_generation(key).unwrap_or_default(),
                        adapters,
                        circuit: policy.circuit,
                        probe,
                        trace,
                        ready: false,
                        failed: false,
                        planned: false,
                    });
                    self.routes.executions.insert(key, exec);
                    return Ok(outcome);
                }
                Err(e) => e,
            };
            let class = FailureClass::Unavailable;
            exec.fail(selected.clone(), class);
            let report = Report {
                adapter: selected,
                probe,
                class: Some(class),
            };
            self.report_to_circuit(&exec, key.0, policy.circuit, report, None);
            match next_attempt(
                policy.retry.as_ref(),
                &policy.budget,
                exec.attempts(),
                exec.started_at,
                now,
            ) {
                // The caller waits for this start, so only an attempt that
                // needs no wait can still be part of it.
                NextAttempt::At(at) if at <= now => {
                    exec.revision += 1;
                    provider_error = Some(error);
                }
                next => {
                    exec.too_late = next == NextAttempt::DeadlineExceeded;
                    let result = exec.failure();
                    self.conclude(stream, exec, result);
                    return Err(error);
                }
            }
        }
    }

    // -------------------------------------------------------------- fallback

    fn waiting(&self) -> Vec<(Key, SessionId)> {
        self.routes
            .executions
            .iter()
            .filter(|(_, e)| e.worker.is_none())
            .map(|(k, e)| (*k, e.session))
            .collect()
    }

    /// Whether another route may follow the worker's failure, and when.
    fn plan_fallback(&mut self, key: Key, generation: u64) -> bool {
        let now = self.clock.monotonic();
        let Some(exec) = self.routes.executions.get(&key) else {
            return false;
        };
        let untried = {
            let request = exec.work.request(exec.session, key.1);
            self.descriptors(key.0).iter().any(|d| {
                !exec.failed.contains(&d.adapter)
                    && (request.explicit.is_empty() || request.explicit.contains(&d.adapter))
            })
        };
        let policy = self.routes.policy(exec.session);
        if exec.cancelled
            || !untried
            || !is_retryable(Operation::WorkerStart {
                published: exec.published,
            })
            || !self.still_wanted(exec.session, key.1)
            || self.in_pipeline(key, generation)
        {
            return false;
        }
        let Some(policy) = policy else {
            return false;
        };
        let next = next_attempt(
            policy.retry.as_ref(),
            &policy.budget,
            exec.attempts(),
            exec.started_at,
            now,
        );
        if let Some(exec) = self.routes.executions.get_mut(&key) {
            exec.too_late = next == NextAttempt::DeadlineExceeded;
            exec.next = match next {
                NextAttempt::At(at) => Some(at),
                NextAttempt::Exhausted | NextAttempt::DeadlineExceeded => None,
            };
            return exec.next.is_some();
        }
        false
    }

    /// Start the waiting fallback once its time has come. The policy, the
    /// stream and the session are looked at again: whatever changed since
    /// the failure counts.
    fn fall_back_if_due(&mut self, key: Key) {
        let now = self.clock.monotonic();
        let Some(exec) = self.routes.executions.get(&key) else {
            return;
        };
        let Some(due) = exec.next else {
            return;
        };
        let policy = self.routes.policy(exec.session);
        let Some(policy) =
            policy.filter(|_| !exec.cancelled && self.still_wanted(exec.session, key.1))
        else {
            self.cancel_execution(key);
            return;
        };
        if now < due {
            return;
        }
        let begin = policy.retry.as_ref().map_or(NextAttempt::Exhausted, |r| {
            may_begin(r, &policy.budget, exec.attempts(), exec.started_at, now)
        });
        let Some(mut exec) = self.routes.executions.remove(&key) else {
            return;
        };
        exec.next = None;
        if let NextAttempt::At(_) = begin {
            exec.revision += 1;
            // An error was published and concludes the execution.
            let _ = self.attempt_routes(key.1, exec, &policy);
        } else {
            exec.too_late = begin == NextAttempt::DeadlineExceeded;
            let result = exec.failure();
            self.conclude(key.1, exec, result);
        }
    }

    /// The recognizer of `stream` stopped. True if another one is going to
    /// take over, so that the workers behind it go on.
    pub(super) fn route_continues(
        &mut self,
        domain: RouteDomain,
        stream: AudioStreamId,
        generation: u64,
    ) -> bool {
        let key = (domain, stream);
        let Some(exec) = self.routes.executions.get_mut(&key) else {
            return false;
        };
        match exec.worker.as_mut() {
            Some(w) if w.generation == generation && w.failed => w.planned = true,
            _ => return false,
        }
        let continues = self.plan_fallback(key, generation);
        if let Some(exec) = self.routes.executions.get_mut(&key) {
            exec.source_open = continues;
        }
        continues
    }

    /// A worker's `Ended` was processed.
    pub(super) fn route_worker_ended(
        &mut self,
        domain: RouteDomain,
        stream: AudioStreamId,
        generation: u64,
        end: WorkerEnd,
    ) {
        let key = (domain, stream);
        let Some(exec) = self.routes.executions.get_mut(&key) else {
            return;
        };
        if exec
            .worker
            .as_ref()
            .is_none_or(|w| w.generation != generation)
        {
            return;
        }
        let Some(worker) = exec.worker.take() else {
            return;
        };
        self.release_probe(domain, &worker);
        if worker.failed && !worker.planned {
            self.plan_fallback(key, generation);
        }
        let waits = |e: &Execution| e.next.is_some();
        if self.routes.executions.get(&key).is_some_and(waits) {
            self.fall_back_if_due(key);
        } else if let Some(exec) = self.routes.executions.remove(&key) {
            let result = exec.result(end, worker.ready);
            self.conclude(stream, exec, result);
        }
    }

    /// The core gave a worker up (its `Failed` and `Stopped` are published).
    pub(super) fn route_worker_given_up(
        &mut self,
        domain: RouteDomain,
        stream: AudioStreamId,
        generation: u64,
        code: &'static str,
    ) {
        self.route_failed(domain, stream, generation, code, None);
        self.route_worker_ended(domain, stream, generation, WorkerEnd::Failed);
    }

    fn close_lost_executions(&mut self) {
        let lost: Vec<Key> = self
            .routes
            .executions
            .iter()
            .filter(|(k, e)| {
                e.worker
                    .as_ref()
                    .is_some_and(|w| self.worker_generation(**k) != Some(w.generation))
            })
            .map(|(k, _)| *k)
            .collect();
        for key in lost {
            self.close_execution(key);
        }
    }

    /// Conclude an execution whose worker is gone without a report.
    fn close_execution(&mut self, key: Key) {
        let Some(mut exec) = self.routes.executions.remove(&key) else {
            return;
        };
        if let Some(worker) = exec.worker.take() {
            self.release_probe(key.0, &worker);
            let adapter = worker.adapters.first().cloned().unwrap_or_default();
            exec.last_failure
                .get_or_insert((adapter, FailureClass::Stalled));
        }
        let result = exec.failure();
        self.conclude(key.1, exec, result);
    }

    // ---------------------------------------------------------- cancellation

    /// The host stops the work: nothing may be started for it any more.
    pub(super) fn route_stopping(&mut self, domain: RouteDomain, stream: AudioStreamId) {
        self.cancel_execution((domain, stream));
    }

    /// The session (or, for `None`, the runtime) closes.
    pub(super) fn routes_stopping(&mut self, session: Option<SessionId>) {
        for key in self.executions_of(session) {
            self.cancel_execution(key);
        }
    }

    /// Every routed worker of the session has ended: forget its routing.
    pub(super) fn routes_ended(&mut self, session: Option<SessionId>) {
        for key in self.executions_of(session) {
            self.close_execution(key);
        }
        match session {
            Some(id) => {
                self.routes.sessions.remove(&id);
            }
            None => self.routes.sessions.clear(),
        }
    }

    fn executions_of(&self, session: Option<SessionId>) -> Vec<Key> {
        self.routes
            .executions
            .iter()
            .filter(|(_, e)| session.is_none_or(|s| s == e.session))
            .map(|(k, _)| *k)
            .collect()
    }

    /// Cancel: a waiting fallback ends now, a running worker's failure will
    /// not be followed by another start.
    fn cancel_execution(&mut self, key: Key) {
        let Some(exec) = self.routes.executions.get_mut(&key) else {
            return;
        };
        exec.cancelled = true;
        if exec.worker.is_none() {
            if let Some(exec) = self.routes.executions.remove(&key) {
                self.conclude(key.1, exec, ExecutionResult::Cancelled);
            }
        }
    }

    fn conclude(&mut self, stream: AudioStreamId, exec: Execution, outcome: ExecutionResult) {
        let domain = exec.work.domain();
        if exec.attempts() > 0 {
            let counters = self.routes.counters(exec.session);
            *match outcome {
                ExecutionResult::Success => &mut counters.succeeded,
                ExecutionResult::Partial { .. } => &mut counters.partial,
                ExecutionResult::Failure { .. } => &mut counters.failed,
                ExecutionResult::Cancelled => &mut counters.cancelled,
                ExecutionResult::DeadlineExceeded { .. } => &mut counters.deadline_exceeded,
            } += 1;
            let redact = self.hides(&exec);
            let report = ExecutionOutcome {
                id: exec.id,
                session: exec.session,
                stream,
                domain,
                outcome,
                attempts: exec.attempts(),
                route_history: exec
                    .history
                    .iter()
                    .map(|a| self.shown_name(domain, a, redact))
                    .collect(),
                started_at: exec.started_at,
                first_output_ms: exec.first_output_ms,
                ended_at: self.clock.monotonic(),
            };
            self.publish_route(exec.session, RouteEvent::Outcome(Box::new(report)), None);
        }
        // No other recognizer takes over after all.
        if exec.source_open {
            self.transcripts_ended(stream);
            self.transcripts_ended_for_translation(stream);
            self.route_source_ended(stream);
        }
    }

    /// The stream's transcripts ended for good: a translator that waits to
    /// be replaced has nothing left to translate.
    fn route_source_ended(&mut self, stream: AudioStreamId) {
        let key = (RouteDomain::Translation, stream);
        if self.waiting().iter().any(|(k, _)| *k == key) {
            self.cancel_execution(key);
        }
    }

    // ------------------------------------------------------------- observing

    /// A routed worker's event was published as `cause`.
    pub(super) fn route_observed(
        &mut self,
        domain: RouteDomain,
        stream: AudioStreamId,
        generation: u64,
        observed: Observed,
        cause: EventId,
    ) {
        let key = (domain, stream);
        if let (Observed::Stopped, RouteDomain::Recognition) = (&observed, domain) {
            let continues = self
                .routes
                .executions
                .get(&key)
                .is_some_and(|e| e.source_open);
            if !continues {
                self.route_source_ended(stream);
            }
            return;
        }
        if let Observed::Failed(code) = observed {
            self.route_failed(domain, stream, generation, &code, Some(cause));
            return;
        }
        let now = self.clock.monotonic();
        let Some(exec) = self.routes.executions.get_mut(&key) else {
            return;
        };
        let Some(worker) = exec.worker.as_mut().filter(|w| w.generation == generation) else {
            return;
        };
        let mut reports = Vec::new();
        let mut verdict = |worker: &mut RoutedWorker, adapter: Option<String>, class| {
            let first = worker.adapters.first().cloned().unwrap_or_default();
            let adapter = adapter.unwrap_or_else(|| first.clone());
            reports.push(Report {
                probe: (adapter == first).then(|| worker.probe.take()).flatten(),
                adapter,
                class,
            });
        };
        match observed {
            Observed::Ready => {
                worker.ready = true;
                for index in worker.trace.take_out() {
                    let adapter = worker.adapters.get(index).cloned();
                    verdict(worker, adapter, Some(FailureClass::Unavailable));
                }
            }
            Observed::Published => exec.published = true,
            Observed::Unfinished => {
                exec.published = true;
                exec.unfinished = true;
            }
            Observed::Output(adapter) => {
                verdict(worker, adapter, None);
                exec.published = true;
                exec.first_output_ms.get_or_insert(
                    u64::try_from(now.saturating_since(exec.started_at).as_millis())
                        .unwrap_or(u64::MAX),
                );
            }
            Observed::Unavailable {
                adapter,
                class,
                lost,
            } => {
                if class.is_some() {
                    verdict(worker, adapter, class);
                }
                exec.published = true;
                if lost {
                    exec.missing = Some(class.or(exec.missing.flatten()));
                }
            }
            Observed::Nothing | Observed::Failed(_) | Observed::Stopped => {}
        }
        self.report_all(key, reports, Some(cause));
    }

    /// A routed worker failed with `code`.
    fn route_failed(
        &mut self,
        domain: RouteDomain,
        stream: AudioStreamId,
        generation: u64,
        code: &str,
        cause: Option<EventId>,
    ) {
        let key = (domain, stream);
        let Some(exec) = self.routes.executions.get_mut(&key) else {
            return;
        };
        let Some(worker) = exec.worker.as_mut().filter(|w| w.generation == generation) else {
            return;
        };
        worker.failed = true;
        let class = match code {
            "speech.load_timeout" => FailureClass::LoadTimeout,
            "speech.stalled" | "translation.stalled" => FailureClass::Stalled,
            _ if !worker.ready => FailureClass::Unavailable,
            _ => FailureClass::AdapterError,
        };
        let at = worker.trace.at.load(Relaxed);
        let Some(adapter) = worker.adapters.get(at).cloned() else {
            return;
        };
        let report = Report {
            adapter: adapter.clone(),
            probe: if at == 0 { worker.probe.take() } else { None },
            class: Some(class),
        };
        exec.fail(adapter, class);
        self.report_all(key, vec![report], cause);
    }

    // -------------------------------------------------------------- circuits

    fn report_all(&mut self, key: Key, reports: Vec<Report>, cause: Option<EventId>) {
        // Taken out while its circuit changes are published.
        let Some(exec) = self.routes.executions.remove(&key) else {
            return;
        };
        let circuit = exec.worker.as_ref().and_then(|w| w.circuit);
        for report in reports {
            self.report_to_circuit(&exec, key.0, circuit, report, cause);
        }
        self.routes.executions.insert(key, exec);
    }

    /// Work starts on `adapter`: a probe, unless its circuit is closed.
    fn begin_circuit(
        &mut self,
        exec: &Execution,
        domain: RouteDomain,
        adapter: &str,
        policy: &RoutePolicy,
        now: MonotonicTime,
    ) -> Option<Probe> {
        let circuit = self.routes.circuits.get_mut(&domain)?.get_mut(adapter)?;
        let (probe, change) = circuit.begin(policy.circuit.as_ref()?, now);
        if let Some(change) = change {
            self.publish_circuit(exec, domain, adapter, change, None);
        }
        probe
    }

    fn release_probe(&mut self, domain: RouteDomain, worker: &RoutedWorker) {
        let (Some(probe), Some(adapter)) = (worker.probe, worker.adapters.first()) else {
            return;
        };
        let circuit = self.routes.circuits.get_mut(&domain);
        if let Some(c) = circuit.and_then(|c| c.get_mut(adapter)) {
            c.release(probe);
        }
    }

    fn report_to_circuit(
        &mut self,
        exec: &Execution,
        domain: RouteDomain,
        policy: Option<CircuitPolicy>,
        report: Report,
        cause: Option<EventId>,
    ) {
        let Some(policy) = policy else {
            return;
        };
        let now = self.clock.monotonic();
        let circuits = self.routes.circuits.entry(domain).or_default();
        let change = match report.class {
            Some(class) => circuits.entry(report.adapter.clone()).or_default().failure(
                &policy,
                class,
                report.probe,
                now,
            ),
            None => circuits
                .get_mut(&report.adapter)
                .and_then(|c| c.success(report.probe)),
        };
        if let Some(change) = change {
            self.publish_circuit(exec, domain, &report.adapter, change, cause);
        }
    }

    // ------------------------------------------------------------ publishing

    fn hides(&self, exec: &Execution) -> bool {
        exec.redacted || self.routes.redacts(exec.session)
    }

    fn publish_route(&mut self, session: SessionId, event: RouteEvent, cause: Option<EventId>) {
        let class = event.data_class();
        self.emit_caused(EventPayload::Route(event), class, Some(session), cause);
    }

    fn publish_decision(&mut self, session: SessionId, decision: RouteDecision) {
        let own = self.routes.sessions.entry(session).or_default();
        if decision.selected.is_some() {
            own.counters.decided += 1;
        } else {
            own.counters.rejected += 1;
        }
        own.recent.push_back(decision.clone());
        if own.recent.len() > DECISIONS_KEPT {
            own.recent.pop_front();
            own.counters.decisions_dropped += 1;
        }
        self.publish_route(session, RouteEvent::Decided(Box::new(decision)), None);
    }

    fn publish_refusal(
        &mut self,
        stream: AudioStreamId,
        session: SessionId,
        judged: &Judged,
        policy: &RoutePolicy,
    ) {
        let domain = judged.decision.domain;
        self.publish_decision(session, judged.decision.clone());
        let reasons = judged.route.rejections();
        self.publish_route(
            session,
            RouteEvent::Rejected {
                domain,
                stream,
                reasons,
            },
            None,
        );
        let workers = policy.budget.max_concurrent;
        if let Some(max) = workers.filter(|m| judged.session_workers >= *m) {
            self.publish_limit(session, domain, SaturationLimit::SessionWorkers, max);
        }
        let queue = policy.budget.queue;
        if let Some(max) = queue.filter(|_| judged.telemetry.queue == QueueState::Reached) {
            self.publish_limit(session, domain, SaturationLimit::Queue, max);
        }
    }

    /// The engine's own admission refused the start.
    fn publish_saturation(&mut self, session: SessionId, domain: RouteDomain, error: &CeError) {
        let (limit, max) = match error.code() {
            "speech.capacity_exhausted" => (
                SaturationLimit::EngineWorkers,
                self.config.speech.max_concurrent_recognitions,
            ),
            "translation.capacity_exhausted" => (
                SaturationLimit::EngineWorkers,
                self.config.translation.max_concurrent,
            ),
            "orchestration.abandoned_workers_exhausted" => (
                SaturationLimit::AbandonedWorkers,
                self.config.orchestration.max_abandoned_workers,
            ),
            _ => return,
        };
        self.publish_limit(session, domain, limit, max);
    }

    fn publish_limit(
        &mut self,
        session: SessionId,
        domain: RouteDomain,
        limit: SaturationLimit,
        max: u32,
    ) {
        self.routes.counters(session).saturated += 1;
        let max = max.into();
        self.publish_route(session, RouteEvent::Saturated { domain, limit, max }, None);
    }

    fn publish_fallback(
        &mut self,
        stream: AudioStreamId,
        exec: &Execution,
        from: &str,
        to: &str,
        reason: FailureClass,
    ) {
        let domain = exec.work.domain();
        let redact = self.hides(exec);
        self.routes.counters(exec.session).fallbacks += 1;
        let event = RouteEvent::FallbackUsed {
            domain,
            stream,
            from: self.shown_name(domain, from, redact),
            to: self.shown_name(domain, to, redact),
            reason,
        };
        self.publish_route(exec.session, event, None);
    }

    fn publish_circuit(
        &mut self,
        exec: &Execution,
        domain: RouteDomain,
        adapter: &str,
        change: Change,
        cause: Option<EventId>,
    ) {
        let name = self.shown_name(domain, adapter, self.hides(exec));
        let counters = self.routes.counters(exec.session);
        let recovered = matches!(change.to, CircuitState::Closed { .. });
        counters.circuits_opened += u64::from(matches!(change.to, CircuitState::Open { .. }));
        counters.recovered += u64::from(recovered);
        self.log(
            Observation::log(Level::Info, "route.circuit_changed")
                .field("domain", domain)
                .field("adapter", name.as_str())
                .field("to", format!("{:?}", change.to)),
        );
        let transition = CircuitTransition {
            domain,
            adapter: name.clone(),
            from: change.from,
            to: change.to,
            class: change.class,
            at: self.clock.monotonic(),
        };
        self.publish_route(exec.session, RouteEvent::CircuitChanged(transition), cause);
        if recovered {
            let event = RouteEvent::Recovered {
                domain,
                adapter: name,
            };
            self.publish_route(exec.session, event, cause);
        }
    }
}
