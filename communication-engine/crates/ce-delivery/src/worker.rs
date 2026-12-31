//! One speech output's supervised threads.
//!
//! * **Driver** (`ce-delivery-drv`): owns the [`DeliveryController`] and
//!   the output port. It wakes on requests or every [`TICK`], hands chunks
//!   to the controller while it accepts them (backpressure), ticks it
//!   (pacing, completion, deadlines), rechecks voice-use authorization,
//!   detects a hung synthesizer, carries out the controller's actions and
//!   sends events to the runtime (blocking only itself).
//! * **Synthesis** (`ce-delivery-syn`): owns the synthesizer instance and
//!   runs one job at a time; blocking adapter calls happen only here.
//!   Chunks go to the driver through a bounded channel ([`CHUNK_CHANNEL`]);
//!   when it is full the thread waits, checking for cancellation.
//!
//! Supervision follows the Phase 7 workers: bodies run under
//! `catch_unwind`; a heartbeat lets the runtime detect a stalled driver and
//! abandon it (an abandoned driver sends nothing more); a cancelled job's
//! chunks are dropped as stale. Every queue here is bounded.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ce_core::delivery::{
    AudioChunk, DeliveryControl, DeliveryEvent, DeliveryReceipt, DeliveryState, OutputEndReason,
    OutputFormat, OutputRouteChange, PauseSupport, RevocationCause, RouteChangePolicy,
    SpeechOutputCapabilities, SpeechOutputConfig, SpeechOutputStatus, SynthesisCapabilities,
    VoiceUse, VoiceUseAuthorizer, codes,
};
use ce_core::error::{CeError, ErrorCategory};
use ce_core::ids::{AudioStreamId, DeliveryId, SessionId, VoiceProfileId};
use ce_core::time::Clock;
use ce_core::voice::{CreationMode, RequestContext};
use tokio::sync::{mpsc, oneshot};

use crate::controller::{Action, ControllerSetup, DeliveryController, Intake, RevocationScope};
use crate::output::OutputPort;
use crate::synth::{SpeechSynthesizer, SynthesisFactory, SynthesisInput, SynthesisJob};

/// Driver wake-up interval when idle.
pub const TICK: Duration = Duration::from_millis(5);
/// Chunks in flight from synthesis to the driver.
pub const CHUNK_CHANNEL: usize = 4;
/// Requests waiting for the driver.
pub const REQUEST_CAPACITY: usize = 64;
/// Interval between voice-use rechecks of profile deliveries.
pub const POLICY_RECHECK: Duration = Duration::from_millis(250);
/// Chunks handed to the controller per wake-up.
const CHUNKS_PER_WAKE: usize = 64;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Phase 8 authorization of a delivery whose voice references a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoicePolicyBinding {
    /// Context presented with the request.
    pub context: RequestContext,
    /// Profile.
    pub profile: Option<VoiceProfileId>,
    /// Mode.
    pub mode: CreationMode,
}

/// Everything needed to start an output.
pub struct OutputSpec {
    /// Stream (the output's identity).
    pub stream: AudioStreamId,
    /// Session.
    pub session: SessionId,
    /// Validated configuration.
    pub config: SpeechOutputConfig,
    /// Synthesizer factory.
    pub synthesizer: Arc<dyn SynthesisFactory>,
    /// Voice-use authorizer (`None`: profile voices are always denied).
    pub authorizer: Option<Arc<dyn VoiceUseAuthorizer>>,
    /// Clock for deadlines and latency.
    pub clock: Arc<dyn Clock>,
    /// Where audio goes.
    pub port: Box<dyn OutputPort>,
    /// Events to the runtime.
    pub events: mpsc::Sender<DeliveryEvent>,
}

impl std::fmt::Debug for OutputSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputSpec")
            .field("stream", &self.stream)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

enum Request {
    Deliver {
        intake: Box<Intake>,
        policy: Option<VoicePolicyBinding>,
        reply: oneshot::Sender<Result<DeliveryReceipt, CeError>>,
    },
    Control {
        control: DeliveryControl,
        reply: oneshot::Sender<Result<(), CeError>>,
    },
    Status {
        reply: oneshot::Sender<SpeechOutputStatus>,
    },
    Reject(CeError),
}

#[derive(Default)]
struct Inbox {
    requests: VecDeque<Request>,
    /// Revocations (deduplicated, so bounded).
    revocations: Vec<(RevocationScope, RevocationCause)>,
    /// Route changes (deduplicated, so bounded).
    routes: Vec<OutputRouteChange>,
    stop: Option<OutputEndReason>,
}

struct DriverShared {
    inbox: Mutex<Inbox>,
    wake: Condvar,
    heartbeat_ms: AtomicU64,
    base: Instant,
    abandoned: AtomicBool,
    finished: AtomicBool,
}

impl DriverShared {
    fn now_ms(&self) -> u64 {
        self.base.elapsed().as_millis() as u64
    }

    fn beat(&self) {
        self.heartbeat_ms.store(self.now_ms(), Relaxed);
    }
}

enum SynthMsg {
    Chunk {
        delivery: DeliveryId,
        job: u64,
        chunk: AudioChunk,
    },
    End {
        delivery: DeliveryId,
        job: u64,
        result: Result<(), CeError>,
    },
}

struct SynthJobSpec {
    delivery: DeliveryId,
    job: u64,
    attempt: u8,
    input: Arc<SynthesisInput>,
}

#[derive(Default)]
struct SynthState {
    jobs: VecDeque<SynthJobSpec>,
    out: VecDeque<SynthMsg>,
    /// Highest cancelled job per delivery is enough: jobs are monotonic.
    cancelled: BTreeMap<DeliveryId, u64>,
    shutdown: bool,
}

struct SynthShared {
    state: Mutex<SynthState>,
    /// Signals the synthesis thread (jobs, cancellations, space).
    to_synth: Condvar,
    /// Busy job and since when (ms of `base`; 0 = idle).
    busy_job: AtomicU64,
    busy_since_ms: AtomicU64,
    base: Instant,
    finished: AtomicBool,
}

impl SynthShared {
    fn now_ms(&self) -> u64 {
        self.base.elapsed().as_millis() as u64 + 1
    }

    fn is_cancelled(&self, st: &SynthState, delivery: DeliveryId, job: u64) -> bool {
        st.shutdown || st.cancelled.get(&delivery).is_some_and(|j| *j >= job)
    }
}

/// The runtime's handle to one output.
#[derive(Debug)]
pub struct OutputHandle {
    stream: AudioStreamId,
    shared: Arc<DriverShared>,
    driver: Option<JoinHandle<()>>,
    capabilities: SpeechOutputCapabilities,
    format: OutputFormat,
    synthesis: SynthesisCapabilities,
}

impl std::fmt::Debug for DriverShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverShared").finish_non_exhaustive()
    }
}

fn gone() -> CeError {
    CeError::new(
        ErrorCategory::Lifecycle,
        codes::OUTPUT_ENDED,
        "the speech output has ended",
    )
}

/// Negotiate the synthesis format for an output (CE does not resample).
pub fn negotiate(
    caps: &SynthesisCapabilities,
    sample_rate: u32,
    channels: u16,
) -> Result<u16, CeError> {
    if !caps.sample_rates.contains(&sample_rate) {
        return Err(CeError::new(
            ErrorCategory::CapabilityResolution,
            codes::FORMAT_UNSUPPORTED,
            "the synthesizer cannot produce the output's sample rate",
        )
        .with_context("sample_rate", sample_rate.to_string()));
    }
    if caps.channels != 1 && caps.channels != channels {
        return Err(CeError::new(
            ErrorCategory::CapabilityResolution,
            codes::FORMAT_UNSUPPORTED,
            "the synthesizer's channel count does not fit the output",
        )
        .with_context("channels", caps.channels.to_string()));
    }
    Ok(caps.channels)
}

/// The capabilities an output really has.
pub fn output_capabilities(
    config: &SpeechOutputConfig,
    format: &OutputFormat,
) -> SpeechOutputCapabilities {
    let block_ms =
        (u64::from(format.block_frames) * 1_000 / u64::from(format.sample_rate.max(1))) as u32;
    SpeechOutputCapabilities {
        pause: PauseSupport::Soft {
            bound_ms: config.lead_ms + block_ms,
        },
        resume: true,
        skip: true,
        interrupt: true,
        cancel: true,
        replay: false,
        seek: false,
        volume: false,
        ducking: false,
        mixing: false,
        route_change: RouteChangePolicy::ReportAndContinue,
        upmix_mono: format.synthesis_channels == 1 && format.channels > 1,
    }
}

/// Start an output: negotiate, then spawn the driver (which spawns the
/// synthesis thread). The first event is `OutputStarted`.
pub fn spawn_output(spec: OutputSpec) -> Result<OutputHandle, CeError> {
    spec.config.validate()?;
    let caps = spec.synthesizer.capabilities();
    let (rate, channels) = spec.port.format();
    let synthesis_channels = negotiate(&caps, rate, channels)?;
    let block = spec.port.max_write_frames().max(1);
    let format = OutputFormat {
        sample_rate: rate,
        channels,
        synthesis_channels,
        block_frames: u32::try_from(block).unwrap_or(u32::MAX),
    };
    let capabilities = output_capabilities(&spec.config, &format);
    let shared = Arc::new(DriverShared {
        inbox: Mutex::new(Inbox::default()),
        wake: Condvar::new(),
        heartbeat_ms: AtomicU64::new(0),
        base: Instant::now(),
        abandoned: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let controller = DeliveryController::new(ControllerSetup {
        stream: spec.stream,
        config: spec.config.clone(),
        sample_rate: rate,
        output_channels: channels,
        synthesis_channels,
        block_frames: block,
    });
    let meta = Meta {
        stream: spec.stream,
        session: spec.session,
        synthesizer: caps.adapter.clone(),
        scripted: caps.scripted(),
        format,
        capabilities,
    };
    let driver_shared = shared.clone();
    let thread = std::thread::Builder::new()
        .name("ce-delivery-drv".to_owned())
        .spawn(move || {
            let mut driver = Driver {
                shared: driver_shared.clone(),
                controller,
                meta,
                port: spec.port,
                events: spec.events,
                clock: spec.clock,
                authorizer: spec.authorizer,
                policies: BTreeMap::new(),
                synth: None,
                factory: spec.synthesizer,
                sample_rate: rate,
                chunk_timeout: Duration::from_millis(spec.config.chunk_timeout_ms.into()),
                last_recheck: Instant::now(),
            };
            driver.run();
            driver_shared.finished.store(true, Release);
        })
        .map_err(|e| {
            CeError::internal(
                "delivery.spawn_failed",
                "could not start the delivery driver",
            )
            .with_source(e)
        })?;
    Ok(OutputHandle {
        stream: spec.stream,
        shared,
        driver: Some(thread),
        capabilities,
        format,
        synthesis: caps,
    })
}

impl OutputHandle {
    /// Stream.
    pub fn stream(&self) -> AudioStreamId {
        self.stream
    }

    /// Capabilities.
    pub fn capabilities(&self) -> SpeechOutputCapabilities {
        self.capabilities
    }

    /// Resolved format.
    pub fn format(&self) -> OutputFormat {
        self.format
    }

    /// Synthesizer capabilities.
    pub fn synthesis(&self) -> &SynthesisCapabilities {
        &self.synthesis
    }

    fn push(&self, request: Request) -> Result<(), CeError> {
        if self.shared.finished.load(Acquire) || self.shared.abandoned.load(Acquire) {
            return Err(gone());
        }
        let mut inbox = lock(&self.shared.inbox);
        if inbox.stop.is_some() {
            return Err(gone());
        }
        if inbox.requests.len() >= REQUEST_CAPACITY {
            return Err(CeError::new(
                ErrorCategory::QueueSaturated,
                codes::QUEUE_FULL,
                "the speech output's request queue is full",
            ));
        }
        inbox.requests.push_back(request);
        drop(inbox);
        self.shared.wake.notify_one();
        Ok(())
    }

    /// Submit an accepted, authorized request. The reply arrives once the
    /// driver decided (corrections, capacity).
    pub fn deliver(
        &self,
        intake: Intake,
        policy: Option<VoicePolicyBinding>,
    ) -> Result<oneshot::Receiver<Result<DeliveryReceipt, CeError>>, CeError> {
        let (reply, rx) = oneshot::channel();
        self.push(Request::Deliver {
            intake: Box::new(intake),
            policy,
            reply,
        })?;
        Ok(rx)
    }

    /// Apply a control.
    pub fn control(
        &self,
        control: DeliveryControl,
    ) -> Result<oneshot::Receiver<Result<(), CeError>>, CeError> {
        let (reply, rx) = oneshot::channel();
        self.push(Request::Control { control, reply })?;
        Ok(rx)
    }

    /// Current status.
    pub fn status(&self) -> Result<oneshot::Receiver<SpeechOutputStatus>, CeError> {
        let (reply, rx) = oneshot::channel();
        self.push(Request::Status { reply })?;
        Ok(rx)
    }

    /// Record a rejection decided by the runtime (counter and event).
    /// Best effort: dropped when the request queue is full.
    pub fn record_rejection(&self, error: CeError) {
        let _ = self.push(Request::Reject(error));
    }

    /// Revoke deliveries. Never dropped (deduplicated).
    pub fn revoke(&self, scope: RevocationScope, cause: RevocationCause) {
        let mut inbox = lock(&self.shared.inbox);
        if !inbox.revocations.contains(&(scope, cause)) {
            inbox.revocations.push((scope, cause));
        }
        drop(inbox);
        self.shared.wake.notify_one();
    }

    /// Report a route change. Never dropped (deduplicated).
    pub fn route_changed(&self, change: OutputRouteChange) {
        let mut inbox = lock(&self.shared.inbox);
        if !inbox.routes.contains(&change) {
            inbox.routes.push(change);
        }
        drop(inbox);
        self.shared.wake.notify_one();
    }

    /// Stop the output: live deliveries end (cancelled, or failed when the
    /// stream ended), then `OutputEnded`.
    pub fn stop(&self, reason: OutputEndReason) {
        let mut inbox = lock(&self.shared.inbox);
        inbox.stop.get_or_insert(reason);
        drop(inbox);
        self.shared.wake.notify_one();
    }

    /// Whether the driver thread exited.
    pub fn is_finished(&self) -> bool {
        self.shared.finished.load(Acquire)
    }

    /// Join the driver if it exited; `Some(true)` if it exited cleanly.
    pub fn join_if_finished(&mut self) -> Option<bool> {
        if !self.is_finished() {
            return None;
        }
        self.driver.take().map(|t| t.join().is_ok())
    }

    /// Whether the driver missed its heartbeat for longer than `limit`.
    pub fn stalled(&self, limit: Duration) -> bool {
        !self.is_finished()
            && self
                .shared
                .now_ms()
                .saturating_sub(self.shared.heartbeat_ms.load(Relaxed))
                > limit.as_millis() as u64
    }

    /// Give up on a stalled driver: it sends nothing more. The thread is
    /// detached.
    pub fn abandon(&mut self) {
        self.shared.abandoned.store(true, Release);
        self.stop(OutputEndReason::Failed);
        self.driver.take();
    }
}

#[derive(Clone, Debug)]
struct Meta {
    stream: AudioStreamId,
    session: SessionId,
    synthesizer: String,
    scripted: bool,
    format: OutputFormat,
    capabilities: SpeechOutputCapabilities,
}

struct SynthThread {
    shared: Arc<SynthShared>,
    thread: Option<JoinHandle<()>>,
}

struct Driver {
    shared: Arc<DriverShared>,
    controller: DeliveryController,
    meta: Meta,
    port: Box<dyn OutputPort>,
    events: mpsc::Sender<DeliveryEvent>,
    clock: Arc<dyn Clock>,
    authorizer: Option<Arc<dyn VoiceUseAuthorizer>>,
    policies: BTreeMap<DeliveryId, VoicePolicyBinding>,
    synth: Option<SynthThread>,
    factory: Arc<dyn SynthesisFactory>,
    sample_rate: u32,
    chunk_timeout: Duration,
    last_recheck: Instant,
}

impl Driver {
    fn send(&self, event: DeliveryEvent) -> bool {
        if self.shared.abandoned.load(Acquire) {
            return false;
        }
        self.events.blocking_send(event).is_ok()
    }

    fn flush_events(&mut self) -> bool {
        let mut ok = true;
        for e in self.controller.take_events() {
            ok &= self.send(e);
        }
        ok
    }

    fn status(&self) -> SpeechOutputStatus {
        SpeechOutputStatus {
            stream: self.meta.stream,
            session: self.meta.session,
            synthesizer: self.meta.synthesizer.clone(),
            scripted: self.meta.scripted,
            format: self.meta.format,
            capabilities: self.meta.capabilities,
            ended: None,
            current: self.controller.current(),
            queued: self.controller.queued(),
            counters: self.controller.counters(),
            latency: self.controller.latency(),
        }
    }

    fn run(&mut self) {
        self.shared.beat();
        let started = DeliveryEvent::OutputStarted {
            stream: self.meta.stream,
            synthesizer: self.meta.synthesizer.clone(),
            scripted: self.meta.scripted,
            format: self.meta.format,
            capabilities: self.meta.capabilities,
        };
        if !self.send(started) {
            self.shutdown_synth();
            return;
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| self.body()));
        let reason = match outcome {
            Ok(reason) => reason,
            Err(_) => {
                let now = self.clock.monotonic();
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    self.controller.end_output(
                        DeliveryState::Failed,
                        Some(CeError::internal(
                            codes::INTERNAL,
                            "the delivery driver panicked",
                        )),
                        now,
                    );
                }));
                OutputEndReason::Failed
            }
        };
        self.shutdown_synth();
        let _ = self.flush_events();
        let mut status = self.status();
        status.ended = Some(reason);
        self.send(DeliveryEvent::OutputEnded {
            stream: self.meta.stream,
            reason,
            status: Box::new(status),
        });
    }

    /// The loop; returns why the output ended.
    fn body(&mut self) -> OutputEndReason {
        loop {
            self.shared.beat();
            let (requests, revocations, routes, stop) = {
                let mut inbox = lock(&self.shared.inbox);
                if inbox.requests.is_empty()
                    && inbox.revocations.is_empty()
                    && inbox.routes.is_empty()
                    && inbox.stop.is_none()
                    && !self.synth_has_output()
                {
                    inbox = self
                        .shared
                        .wake
                        .wait_timeout(inbox, TICK)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                (
                    std::mem::take(&mut inbox.requests),
                    std::mem::take(&mut inbox.revocations),
                    std::mem::take(&mut inbox.routes),
                    inbox.stop,
                )
            };
            if self.shared.abandoned.load(Acquire) {
                return OutputEndReason::Failed;
            }
            let now = self.clock.monotonic();
            if let Some(reason) = stop {
                let (outcome, error) = match reason {
                    OutputEndReason::StreamEnded => (
                        DeliveryState::Failed,
                        Some(CeError::new(
                            ErrorCategory::Device,
                            codes::DEVICE_UNAVAILABLE,
                            "the output stream ended",
                        )),
                    ),
                    OutputEndReason::Failed => (
                        DeliveryState::Failed,
                        Some(CeError::internal(
                            codes::INTERNAL,
                            "the speech output failed",
                        )),
                    ),
                    _ => (DeliveryState::Cancelled, None),
                };
                self.controller.end_output(outcome, error, now);
                for r in requests {
                    self.refuse(r);
                }
                return reason;
            }
            for change in routes {
                let _ = self.send(DeliveryEvent::OutputDeviceChanged {
                    stream: self.meta.stream,
                    change,
                });
            }
            for r in requests {
                self.handle(r, now);
            }
            // After the requests: a request authorized before a withdrawal
            // can wait here with the revocation that covers it, and must
            // not outlive it (fail closed; audit F9-3).
            for (scope, cause) in revocations {
                self.controller.revoke(scope, cause, now);
            }
            self.pump_synthesis(now);
            if let Err(e) = self.controller.tick(now, self.port.as_mut()) {
                let error = CeError::new(
                    ErrorCategory::Device,
                    codes::DEVICE_UNAVAILABLE,
                    "the output stream is no longer accepting audio",
                )
                .with_context("cause", e.code().to_owned());
                self.controller
                    .end_output(DeliveryState::Failed, Some(error), now);
                return OutputEndReason::StreamEnded;
            }
            self.recheck_policies(now);
            if self.synth_hung() {
                let error = CeError::new(
                    ErrorCategory::Provider,
                    codes::PROVIDER_HUNG,
                    "the synthesizer is hung",
                );
                self.controller
                    .end_output(DeliveryState::Failed, Some(error), now);
                return OutputEndReason::Failed;
            }
            self.carry_out_actions();
            // Drop policy bindings of ended deliveries (bounded).
            if !self.policies.is_empty() {
                let live = self.controller.profile_deliveries();
                self.policies.retain(|id, _| live.contains(id));
            }
            if !self.flush_events() {
                // The runtime is gone.
                self.controller
                    .end_output(DeliveryState::Cancelled, None, now);
                return OutputEndReason::Shutdown;
            }
        }
    }

    fn refuse(&mut self, request: Request) {
        match request {
            Request::Deliver { reply, .. } => {
                let _ = reply.send(Err(gone()));
            }
            Request::Control { reply, .. } => {
                let _ = reply.send(Err(gone()));
            }
            Request::Status { reply } => {
                let mut s = self.status();
                s.ended = Some(OutputEndReason::Stopped);
                let _ = reply.send(s);
            }
            Request::Reject(_) => {}
        }
    }

    fn handle(&mut self, request: Request, now: ce_core::time::MonotonicTime) {
        match request {
            Request::Deliver {
                intake,
                policy,
                reply,
            } => {
                let id = intake.delivery;
                let result = self.controller.accept(*intake, now);
                if result.is_ok() {
                    if let Some(p) = policy {
                        self.policies.insert(id, p);
                    }
                }
                let _ = reply.send(result);
            }
            Request::Control { control, reply } => {
                let result = self.controller.control(&control, now);
                let _ = reply.send(result);
            }
            Request::Status { reply } => {
                let _ = reply.send(self.status());
            }
            Request::Reject(e) => self.controller.reject(&e),
        }
    }

    fn recheck_policies(&mut self, now: ce_core::time::MonotonicTime) {
        if self.policies.is_empty() || self.last_recheck.elapsed() < POLICY_RECHECK {
            return;
        }
        self.last_recheck = Instant::now();
        let denied: Vec<DeliveryId> = self
            .policies
            .iter()
            .filter(|(_, p)| {
                let allowed = self.authorizer.as_ref().is_some_and(|a| {
                    a.recheck_voice_use(&VoiceUse {
                        context: &p.context,
                        profile: p.profile,
                        mode: p.mode,
                    })
                    .allowed()
                });
                !allowed
            })
            .map(|(id, _)| *id)
            .collect();
        for id in denied {
            self.policies.remove(&id);
            self.controller.revoke(
                RevocationScope::One(id),
                RevocationCause::Authorization,
                now,
            );
        }
    }

    // ------------------------------------------------------------ synthesis

    fn synth_has_output(&self) -> bool {
        self.synth
            .as_ref()
            .is_some_and(|s| !lock(&s.shared.state).out.is_empty())
            && self.controller.accepts_chunk()
    }

    fn pump_synthesis(&mut self, now: ce_core::time::MonotonicTime) {
        let Some(s) = &self.synth else {
            return;
        };
        let shared = s.shared.clone();
        for _ in 0..CHUNKS_PER_WAKE {
            let msg = {
                let mut st = lock(&shared.state);
                // Ends are always taken; chunks only while the controller
                // accepts them (backpressure).
                match st.out.front() {
                    None => break,
                    Some(SynthMsg::Chunk { .. }) if !self.controller.accepts_chunk() => break,
                    Some(_) => st.out.pop_front(),
                }
            };
            shared.to_synth.notify_all();
            match msg {
                Some(SynthMsg::Chunk {
                    delivery,
                    job,
                    chunk,
                }) => self.controller.on_chunk(delivery, job, chunk, now),
                Some(SynthMsg::End {
                    delivery,
                    job,
                    result,
                }) => self.controller.on_synthesis_end(delivery, job, result, now),
                None => break,
            }
        }
    }

    fn carry_out_actions(&mut self) {
        for action in self.controller.take_actions() {
            match action {
                Action::StartSynthesis {
                    delivery,
                    job,
                    attempt,
                    input,
                } => {
                    let shared = self.ensure_synth();
                    let mut st = lock(&shared.state);
                    // Bounded: at most one job is active per output.
                    st.jobs.push_back(SynthJobSpec {
                        delivery,
                        job,
                        attempt,
                        input,
                    });
                    drop(st);
                    shared.to_synth.notify_all();
                }
                Action::CancelSynthesis { delivery, job } => {
                    if let Some(s) = &self.synth {
                        let mut st = lock(&s.shared.state);
                        let e = st.cancelled.entry(delivery).or_insert(0);
                        *e = (*e).max(job);
                        st.jobs
                            .retain(|j| !(j.delivery == delivery && j.job <= job));
                        st.out.retain(|m| match m {
                            SynthMsg::Chunk {
                                delivery: d,
                                job: j,
                                ..
                            }
                            | SynthMsg::End {
                                delivery: d,
                                job: j,
                                ..
                            } => !(*d == delivery && *j <= job),
                        });
                        // Bounded bookkeeping: keep the newest entries only.
                        while st.cancelled.len() > 256 {
                            let Some(k) = st.cancelled.keys().next().copied() else {
                                break;
                            };
                            st.cancelled.remove(&k);
                        }
                        drop(st);
                        s.shared.to_synth.notify_all();
                    }
                }
            }
        }
    }

    fn ensure_synth(&mut self) -> Arc<SynthShared> {
        if let Some(s) = &self.synth {
            return s.shared.clone();
        }
        let shared = Arc::new(SynthShared {
            state: Mutex::new(SynthState::default()),
            to_synth: Condvar::new(),
            busy_job: AtomicU64::new(0),
            busy_since_ms: AtomicU64::new(0),
            base: Instant::now(),
            finished: AtomicBool::new(false),
        });
        let thread_shared = shared.clone();
        let factory = self.factory.clone();
        let rate = self.sample_rate;
        let drv = self.shared.clone();
        let thread = std::thread::Builder::new()
            .name("ce-delivery-syn".to_owned())
            .spawn(move || {
                synth_loop(&thread_shared, factory.as_ref(), rate, &drv);
                thread_shared.finished.store(true, Release);
                drv.wake.notify_one();
            })
            .ok();
        if thread.is_none() {
            // Could not start: every job fails (reported through the
            // controller as a provider failure).
            let mut st = lock(&shared.state);
            st.shutdown = true;
        }
        self.synth = Some(SynthThread {
            shared: shared.clone(),
            thread,
        });
        shared
    }

    /// A job that is no longer the controller's active job has been running
    /// for longer than twice the chunk timeout (the adapter ignores
    /// cancellation), or the active job's adapter call is stuck that long.
    fn synth_hung(&self) -> bool {
        let Some(s) = &self.synth else {
            return false;
        };
        let since = s.shared.busy_since_ms.load(Acquire);
        if since == 0 {
            return false;
        }
        let busy = s.shared.now_ms().saturating_sub(since);
        busy > 2 * self.chunk_timeout.as_millis() as u64
    }

    fn shutdown_synth(&mut self) {
        let Some(mut s) = self.synth.take() else {
            return;
        };
        lock(&s.shared.state).shutdown = true;
        s.shared.to_synth.notify_all();
        // Bounded wait; a hung adapter thread is detached.
        let deadline = Instant::now() + Duration::from_millis(200);
        while !s.shared.finished.load(Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        if s.shared.finished.load(Acquire) {
            if let Some(t) = s.thread.take() {
                let _ = t.join();
            }
        }
    }
}

fn synth_loop(
    shared: &SynthShared,
    factory: &dyn SynthesisFactory,
    rate: u32,
    driver: &DriverShared,
) {
    let mut instance: Option<Box<dyn SpeechSynthesizer>> = None;
    loop {
        let job = {
            let mut st = lock(&shared.state);
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(j) = st.jobs.pop_front() {
                    break j;
                }
                st = shared
                    .to_synth
                    .wait(st)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        {
            let st = lock(&shared.state);
            if shared.is_cancelled(&st, job.delivery, job.job) {
                continue;
            }
        }
        shared.busy_job.store(job.job, Release);
        shared.busy_since_ms.store(shared.now_ms(), Release);
        let result = catch_unwind(AssertUnwindSafe(|| {
            run_job(shared, factory, &mut instance, &job, rate, driver)
        }));
        let result = match result {
            Ok(r) => r,
            Err(_) => {
                // The instance may be inconsistent: drop it.
                instance = None;
                Err(CeError::new(
                    ErrorCategory::Provider,
                    "delivery.provider_panicked",
                    "the synthesizer panicked",
                ))
            }
        };
        shared.busy_since_ms.store(0, Release);
        shared.busy_job.store(0, Release);
        // Deliver the end unless the job was cancelled meanwhile.
        let mut st = lock(&shared.state);
        if !shared.is_cancelled(&st, job.delivery, job.job) {
            st.out.push_back(SynthMsg::End {
                delivery: job.delivery,
                job: job.job,
                result,
            });
        }
        drop(st);
        driver.wake.notify_one();
    }
}

/// Runs one job; `Err` is the job's failure. Cancellation returns `Ok`
/// (the end is then dropped as stale).
fn run_job(
    shared: &SynthShared,
    factory: &dyn SynthesisFactory,
    instance: &mut Option<Box<dyn SpeechSynthesizer>>,
    job: &SynthJobSpec,
    rate: u32,
    driver: &DriverShared,
) -> Result<(), CeError> {
    if instance.is_none() {
        *instance = Some(factory.create()?);
    }
    let Some(synth) = instance.as_mut() else {
        return Err(CeError::internal(
            codes::INTERNAL,
            "no synthesizer instance",
        ));
    };
    let spec = SynthesisJob {
        delivery: job.delivery,
        input: &job.input,
        sample_rate: rate,
        attempt: job.attempt,
    };
    let mut stream = synth.start(&spec)?;
    loop {
        {
            let st = lock(&shared.state);
            if shared.is_cancelled(&st, job.delivery, job.job) {
                return Ok(());
            }
        }
        let Some(chunk) = stream.next_chunk()? else {
            return Ok(());
        };
        // Progress: only a single stuck adapter call counts as hung.
        shared.busy_since_ms.store(shared.now_ms(), Release);
        // Bounded hand-off: wait for space, checking cancellation.
        let mut st = lock(&shared.state);
        loop {
            if shared.is_cancelled(&st, job.delivery, job.job) {
                return Ok(());
            }
            shared.busy_since_ms.store(shared.now_ms(), Release);
            let chunks = st
                .out
                .iter()
                .filter(|m| matches!(m, SynthMsg::Chunk { .. }))
                .count();
            if chunks < CHUNK_CHANNEL {
                break;
            }
            st = shared
                .to_synth
                .wait_timeout(st, TICK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        st.out.push_back(SynthMsg::Chunk {
            delivery: job.delivery,
            job: job.job,
            chunk,
        });
        drop(st);
        driver.wake.notify_one();
    }
}
