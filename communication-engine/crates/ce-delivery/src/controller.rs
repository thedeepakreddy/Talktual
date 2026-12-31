//! The delivery controller (pure, deterministic).
//!
//! It owns one output's deliveries: the current one and a bounded queue
//! behind it. It decides which delivery is synthesized next, assembles
//! chunks in order, paces writes by the device's played-frame count,
//! applies controls, corrections, deadlines and revocations, and records
//! one terminal event per accepted delivery.
//!
//! Inputs are explicit (`now`, the output's progress, chunks, controls), so
//! every rule is unit-testable with a virtual clock and a
//! [`MemoryOutput`](crate::output::MemoryOutput). The driver thread
//! (`worker`) feeds it and carries out its [`Action`]s.
//!
//! ## Invariants
//!
//! * One delivery plays at a time; the next starts writing only after the
//!   device played every frame of the previous one (or it was cut).
//! * At most `lead_ms` of audio is handed to the output ahead of the
//!   device; a cut leaves at most that much (the *residual*) to play out.
//! * `Completed` only when the device played every frame **and** synthesis
//!   ended with no gap.
//! * A terminal delivery never plays again; chunks and synthesis ends of a
//!   cancelled or superseded job are stale and dropped.
//! * Every accepted delivery gets exactly one `Ended` event.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use ce_core::delivery::{
    AudioChunk, ChunkRejectReason, CompletedCorrection, DeliveryControl, DeliveryCounters,
    DeliveryEvent, DeliveryMode, DeliveryReceipt, DeliveryState, DeliverySummary,
    InterruptDisposition, SpeechOutputConfig, SynthesisPhase, UtteranceRef, codes,
};
use ce_core::error::{CeError, ErrorCategory};
use ce_core::ids::{AudioStreamId, DeliveryId};
use ce_core::orchestration::{LatencyMetric, LatencySummary};
use ce_core::privacy::RedactionPolicy;
use ce_core::time::MonotonicTime;
use ce_core::voice::CreationMode;
use ce_orchestrate::Reservoir;

use crate::assembler::{Assembled, ChunkAssembler};
use crate::output::{OutputPort, WriteOutcome};
use crate::synth::SynthesisInput;

/// Rejection events kept per delivery; beyond this only counters.
pub const MAX_REJECTION_EVENTS: u8 = 16;
/// Utterance keys remembered for corrections.
pub const MAX_UTTERANCES: usize = 256;
/// Ended deliveries remembered (for `stale` vs `not_found`).
pub const MAX_RECENT_ENDED: usize = 64;

/// Static facts of one output.
#[derive(Clone, Debug)]
pub struct ControllerSetup {
    /// Stream.
    pub stream: AudioStreamId,
    /// Configuration (validated).
    pub config: SpeechOutputConfig,
    /// Output (and synthesis) sample rate.
    pub sample_rate: u32,
    /// Output channels.
    pub output_channels: u16,
    /// Synthesis channels (1 or `output_channels`).
    pub synthesis_channels: u16,
    /// Largest write, frames.
    pub block_frames: usize,
}

/// An accepted request as the controller sees it.
#[derive(Debug)]
pub struct Intake {
    /// Id (assigned by the caller).
    pub delivery: DeliveryId,
    /// What to synthesize.
    pub input: SynthesisInput,
    /// Utterance identity.
    pub utterance: Option<UtteranceRef>,
    /// Explicit correction target.
    pub replaces: Option<DeliveryId>,
    /// Scheduling mode.
    pub mode: DeliveryMode,
    /// Start deadline, ms after acceptance.
    pub deadline_ms: Option<u32>,
    /// Whether the voice references a profile (subject to rechecks).
    pub references_profile: bool,
}

/// Work the driver must carry out for the controller.
#[derive(Debug)]
pub enum Action {
    /// Start a synthesis job.
    StartSynthesis {
        /// Delivery.
        delivery: DeliveryId,
        /// Job generation (chunks of other jobs are stale).
        job: u64,
        /// Attempt, 1-based.
        attempt: u8,
        /// Input.
        input: Arc<SynthesisInput>,
    },
    /// Cancel a synthesis job (cancelled, superseded, failed or timed out).
    CancelSynthesis {
        /// Delivery.
        delivery: DeliveryId,
        /// Job generation.
        job: u64,
    },
}

/// Which deliveries a revocation affects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevocationScope {
    /// Deliveries whose voice references a profile.
    ProfileVoices,
    /// Every delivery.
    All,
    /// One delivery.
    One(DeliveryId),
}

#[derive(Debug)]
struct Delivery {
    id: DeliveryId,
    state: DeliveryState,
    synthesis: SynthesisPhase,
    utterance: Option<UtteranceRef>,
    voice_mode: CreationMode,
    references_profile: bool,
    accepted_at: MonotonicTime,
    deadline: Option<MonotonicTime>,
    input: Option<Arc<SynthesisInput>>,
    assembler: ChunkAssembler,
    buffer: VecDeque<f32>,
    synthesized_frames: u64,
    written_frames: u64,
    start_mark: Option<u64>,
    end_mark: Option<u64>,
    job: u64,
    attempts: u8,
    chunks_seen: u64,
    synth_started_at: MonotonicTime,
    last_progress: MonotonicTime,
    first_chunk_recorded: bool,
    rejection_events: u8,
    last_progress_event: MonotonicTime,
    starving: bool,
}

#[derive(Debug, Default)]
struct UtteranceState {
    max_revision: u32,
    live: Vec<DeliveryId>,
    completed: bool,
}

/// The controller of one output.
#[derive(Debug)]
pub struct DeliveryController {
    setup: ControllerSetup,
    lead_frames: u64,
    buffer_cap_frames: u64,
    current: Option<Delivery>,
    queue: VecDeque<Delivery>,
    utterances: BTreeMap<String, UtteranceState>,
    utterance_order: VecDeque<String>,
    recent_ended: VecDeque<(DeliveryId, DeliveryState)>,
    /// Stream position (frames) at which this output's audio begins: what
    /// was queued on the stream before the output took it over. Read once,
    /// at the first tick.
    origin: Option<u64>,
    written: u64,
    played: u64,
    next_job: u64,
    active_job: Option<(DeliveryId, u64)>,
    ended: bool,
    counters: DeliveryCounters,
    queue_wait: Reservoir,
    first_chunk: Reservoir,
    residual: Reservoir,
    events: Vec<DeliveryEvent>,
    actions: Vec<Action>,
}

fn ms_to_frames(ms: u64, rate: u32) -> u64 {
    ms * u64::from(rate) / 1_000
}

fn frames_to_ms(frames: u64, rate: u32) -> u64 {
    if rate == 0 {
        0
    } else {
        frames * 1_000 / u64::from(rate)
    }
}

fn plus_ms(t: MonotonicTime, ms: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(t.as_nanos().saturating_add(ms.saturating_mul(1_000_000)))
}

fn elapsed_ms(now: MonotonicTime, since: MonotonicTime) -> u64 {
    now.saturating_since(since).as_millis() as u64
}

fn err(category: ErrorCategory, code: &'static str, message: &'static str) -> CeError {
    CeError::new(category, code, message)
}

impl DeliveryController {
    /// A new controller.
    pub fn new(setup: ControllerSetup) -> Self {
        let rate = setup.sample_rate;
        Self {
            lead_frames: ms_to_frames(setup.config.lead_ms.into(), rate).max(1),
            buffer_cap_frames: ms_to_frames(setup.config.max_buffered_ms.into(), rate).max(1),
            setup,
            current: None,
            queue: VecDeque::new(),
            utterances: BTreeMap::new(),
            utterance_order: VecDeque::new(),
            recent_ended: VecDeque::new(),
            origin: None,
            written: 0,
            played: 0,
            next_job: 0,
            active_job: None,
            ended: false,
            counters: DeliveryCounters::default(),
            queue_wait: Reservoir::default(),
            first_chunk: Reservoir::default(),
            residual: Reservoir::default(),
            events: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// Static facts.
    pub fn setup(&self) -> &ControllerSetup {
        &self.setup
    }

    /// Events produced since the last call, in causal order.
    pub fn take_events(&mut self) -> Vec<DeliveryEvent> {
        std::mem::take(&mut self.events)
    }

    /// Actions produced since the last call.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    /// Whether the output ended.
    pub fn is_ended(&self) -> bool {
        self.ended
    }

    /// Whether no delivery is live.
    pub fn is_idle(&self) -> bool {
        self.current.is_none() && self.queue.is_empty()
    }

    /// Counters.
    pub fn counters(&self) -> DeliveryCounters {
        self.counters
    }

    /// Frames handed to the output but not yet played.
    pub fn outstanding_frames(&self) -> u64 {
        self.written.saturating_sub(self.played)
    }

    /// The running synthesis job, if any.
    pub fn active_job(&self) -> Option<(DeliveryId, u64)> {
        self.active_job
    }

    /// Ids of live deliveries whose voice references a profile.
    pub fn profile_deliveries(&self) -> Vec<DeliveryId> {
        self.iter()
            .filter(|d| d.references_profile)
            .map(|d| d.id)
            .collect()
    }

    /// The delivery currently writing (or paused), if it started.
    pub fn writing_delivery(&self) -> Option<DeliveryId> {
        self.current
            .as_ref()
            .filter(|d| matches!(d.state, DeliveryState::Playing))
            .map(|d| d.id)
    }

    fn iter(&self) -> impl Iterator<Item = &Delivery> {
        self.current.iter().chain(self.queue.iter())
    }

    fn find_mut(&mut self, id: DeliveryId) -> Option<&mut Delivery> {
        if self.current.as_ref().is_some_and(|d| d.id == id) {
            return self.current.as_mut();
        }
        self.queue.iter_mut().find(|d| d.id == id)
    }

    fn is_live(&self, id: DeliveryId) -> bool {
        self.iter().any(|d| d.id == id)
    }

    fn rate(&self) -> u32 {
        self.setup.sample_rate
    }

    // ------------------------------------------------------------ intake

    /// Accept a request (already validated and authorized by the caller).
    /// On error nothing changed except the `rejected` counter and a
    /// `Rejected` event.
    pub fn accept(
        &mut self,
        intake: Intake,
        now: MonotonicTime,
    ) -> Result<DeliveryReceipt, CeError> {
        match self.try_accept(intake, now) {
            Ok(r) => Ok(r),
            Err(e) => {
                self.reject(&e);
                Err(e)
            }
        }
    }

    /// Record a rejection decided elsewhere (policy, validation).
    pub fn reject(&mut self, e: &CeError) {
        self.counters.rejected += 1;
        self.events.push(DeliveryEvent::Rejected {
            stream: self.setup.stream,
            code: e.code().to_owned(),
            category: e.category(),
        });
    }

    fn try_accept(
        &mut self,
        intake: Intake,
        now: MonotonicTime,
    ) -> Result<DeliveryReceipt, CeError> {
        if self.ended {
            return Err(err(
                ErrorCategory::Lifecycle,
                codes::OUTPUT_ENDED,
                "the speech output has ended",
            ));
        }
        let policy = self.setup.config.completed_correction;
        let mut targets: Vec<DeliveryId> = Vec::new();
        if let Some(u) = &intake.utterance {
            if let Some(st) = self.utterances.get(&u.key) {
                if u.revision <= st.max_revision {
                    return Err(err(
                        ErrorCategory::InvalidInput,
                        codes::STALE,
                        "the utterance revision is not newer than the latest accepted one",
                    )
                    .with_context("revision", u.revision.to_string())
                    .with_context("latest", st.max_revision.to_string()));
                }
                if st.live.is_empty() && st.completed && policy == CompletedCorrection::Drop {
                    return Err(err(
                        ErrorCategory::InvalidInput,
                        codes::STALE,
                        "the corrected utterance already played",
                    ));
                }
                targets.extend(st.live.iter().copied());
            }
        }
        if let Some(r) = intake.replaces {
            if self.is_live(r) {
                if !targets.contains(&r) {
                    targets.push(r);
                }
            } else if let Some((_, outcome)) = self.recent_ended.iter().find(|(id, _)| *id == r) {
                if *outcome == DeliveryState::Completed && policy == CompletedCorrection::Drop {
                    return Err(err(
                        ErrorCategory::InvalidInput,
                        codes::STALE,
                        "the replaced delivery already played",
                    ));
                }
            } else {
                return Err(err(
                    ErrorCategory::InvalidInput,
                    codes::NOT_FOUND,
                    "the replaced delivery is unknown",
                )
                .with_context("delivery", r.to_string()));
            }
        }
        // Capacity, computed before anything changes (atomic intake).
        let targets_queued = self
            .queue
            .iter()
            .filter(|d| targets.contains(&d.id))
            .count();
        let discard = intake.mode == DeliveryMode::Interrupt
            && self.setup.config.interrupt_disposition == InterruptDisposition::DiscardQueued;
        let mut queued_after = if discard {
            1
        } else {
            self.queue.len() - targets_queued + 1
        };
        // An interrupting request moves a not-yet-started current back
        // into the queue.
        if intake.mode == DeliveryMode::Interrupt
            && !discard
            && self
                .current
                .as_ref()
                .is_some_and(|d| d.state == DeliveryState::Pending && !targets.contains(&d.id))
        {
            queued_after += 1;
        }
        let max = usize::from(self.setup.config.max_queued);
        if queued_after > max {
            return Err(err(
                ErrorCategory::QueueSaturated,
                codes::QUEUE_FULL,
                "the delivery queue is full",
            )
            .with_context("capacity", max.to_string()));
        }

        // Apply.
        let current_targeted = self
            .current
            .as_ref()
            .is_some_and(|d| targets.contains(&d.id));
        let mut insert_at = self
            .queue
            .iter()
            .position(|d| targets.contains(&d.id))
            .unwrap_or(usize::MAX);
        for t in &targets {
            self.end(*t, DeliveryState::Superseded, None, now);
        }
        if intake.mode == DeliveryMode::Interrupt {
            if let Some(cur) = &self.current {
                if cur.state == DeliveryState::Pending {
                    let cur = self.current.take();
                    if let Some(cur) = cur {
                        self.queue.push_front(cur);
                    }
                } else {
                    let id = cur.id;
                    self.end(id, DeliveryState::Interrupted, None, now);
                }
            }
            if discard {
                self.discard_queued(now);
            }
            insert_at = 0;
        } else if current_targeted {
            insert_at = 0;
        }
        let insert_at = insert_at.min(self.queue.len());
        let id = intake.delivery;
        let delivery = Delivery {
            id,
            state: DeliveryState::Pending,
            synthesis: SynthesisPhase::NotStarted,
            utterance: intake.utterance.clone(),
            voice_mode: intake.input.mode,
            references_profile: intake.references_profile,
            accepted_at: now,
            deadline: intake.deadline_ms.map(|d| plus_ms(now, d.into())),
            input: Some(Arc::new(intake.input)),
            assembler: ChunkAssembler::new(self.setup.config.reorder_window),
            buffer: VecDeque::new(),
            synthesized_frames: 0,
            written_frames: 0,
            start_mark: None,
            end_mark: None,
            job: 0,
            attempts: 0,
            chunks_seen: 0,
            synth_started_at: now,
            last_progress: now,
            first_chunk_recorded: false,
            rejection_events: 0,
            last_progress_event: now,
            starving: false,
        };
        self.queue.insert(insert_at, delivery);
        if let Some(u) = &intake.utterance {
            self.remember_utterance(u, id);
        }
        let position = insert_at + usize::from(self.current.is_some());
        let position = u16::try_from(position).unwrap_or(u16::MAX);
        self.counters.accepted += 1;
        self.counters.max_queued = self
            .counters
            .max_queued
            .max(u16::try_from(self.queue.len()).unwrap_or(u16::MAX));
        self.events.push(DeliveryEvent::Accepted {
            stream: self.setup.stream,
            delivery: id,
            position,
            utterance: intake.utterance,
            voice_mode: self.queue[insert_at].voice_mode,
        });
        self.schedule_synthesis(now);
        Ok(DeliveryReceipt {
            delivery: id,
            position,
            superseded: targets,
        })
    }

    fn remember_utterance(&mut self, u: &UtteranceRef, id: DeliveryId) {
        if !self.utterances.contains_key(&u.key) {
            while self.utterances.len() >= MAX_UTTERANCES {
                // Evict the oldest key without live deliveries.
                let Some(pos) = self
                    .utterance_order
                    .iter()
                    .position(|k| self.utterances.get(k).is_none_or(|s| s.live.is_empty()))
                else {
                    break;
                };
                if let Some(k) = self.utterance_order.remove(pos) {
                    self.utterances.remove(&k);
                }
            }
            self.utterance_order.push_back(u.key.clone());
        }
        let st = self.utterances.entry(u.key.clone()).or_default();
        st.max_revision = u.revision;
        st.live.push(id);
        st.completed = false;
    }

    fn discard_queued(&mut self, now: MonotonicTime) {
        let ids: Vec<DeliveryId> = self.queue.iter().map(|d| d.id).collect();
        for id in ids {
            self.end(id, DeliveryState::Cancelled, None, now);
        }
    }

    // ------------------------------------------------------------ endings

    /// End a live delivery with a terminal `outcome`. Returns false if it
    /// is not live (already terminal or unknown).
    fn end(
        &mut self,
        id: DeliveryId,
        outcome: DeliveryState,
        error: Option<CeError>,
        now: MonotonicTime,
    ) -> bool {
        let is_current = self.current.as_ref().is_some_and(|d| d.id == id);
        let mut d = if is_current {
            match self.current.take() {
                Some(d) => d,
                None => return false,
            }
        } else {
            match self.queue.iter().position(|d| d.id == id) {
                Some(i) => match self.queue.remove(i) {
                    Some(d) => d,
                    None => return false,
                },
                None => return false,
            }
        };
        debug_assert!(
            d.state.can_transition(outcome),
            "{:?} → {:?}",
            d.state,
            outcome
        );
        let rate = self.rate();
        let (played, residual) = match d.start_mark {
            Some(start) => {
                let end = start + d.written_frames;
                let played = self.played.clamp(start, end) - start;
                let residual = end.saturating_sub(self.played.max(start));
                (played, residual)
            }
            None => (0, 0),
        };
        let residual = if outcome == DeliveryState::Completed {
            0
        } else {
            residual
        };
        if d.start_mark.is_some() && outcome != DeliveryState::Completed {
            self.residual.record(frames_to_ms(residual, rate) as f32);
        }
        if self.active_job.is_some_and(|(a, _)| a == id) {
            self.actions.push(Action::CancelSynthesis {
                delivery: id,
                job: d.job,
            });
            self.active_job = None;
        }
        d.state = outcome;
        d.buffer.clear();
        d.assembler.clear();
        d.input = None;
        if let Some(u) = &d.utterance {
            if let Some(st) = self.utterances.get_mut(&u.key) {
                st.live.retain(|x| *x != id);
                if outcome == DeliveryState::Completed {
                    st.completed = true;
                }
            }
        }
        match outcome {
            DeliveryState::Completed => self.counters.completed += 1,
            DeliveryState::Interrupted => self.counters.interrupted += 1,
            DeliveryState::Skipped => self.counters.skipped += 1,
            DeliveryState::Cancelled => self.counters.cancelled += 1,
            DeliveryState::Superseded => self.counters.superseded += 1,
            DeliveryState::Revoked => self.counters.revoked += 1,
            DeliveryState::Expired => self.counters.expired += 1,
            _ => self.counters.failed += 1,
        }
        if self.recent_ended.len() >= MAX_RECENT_ENDED {
            self.recent_ended.pop_front();
        }
        self.recent_ended.push_back((id, outcome));
        self.events.push(DeliveryEvent::Ended {
            stream: self.setup.stream,
            delivery: id,
            outcome,
            played_ms: frames_to_ms(played, rate),
            residual_ms: frames_to_ms(residual, rate),
            error: error.map(|e| e.report(&RedactionPolicy::DEFAULT)),
        });
        self.schedule_synthesis(now);
        true
    }

    fn fail(&mut self, id: DeliveryId, error: CeError, now: MonotonicTime) {
        self.end(id, DeliveryState::Failed, Some(error), now);
    }

    /// Revoke deliveries (authorization or consent withdrawn). Queued ones
    /// never play; the current one stops at once (its residual plays out).
    /// Returns how many were revoked; emits `PolicyRevoked` when any.
    pub fn revoke(
        &mut self,
        scope: RevocationScope,
        cause: ce_core::delivery::RevocationCause,
        now: MonotonicTime,
    ) -> u32 {
        let ids: Vec<DeliveryId> = self
            .iter()
            .filter(|d| match scope {
                RevocationScope::All => true,
                RevocationScope::ProfileVoices => d.references_profile,
                RevocationScope::One(x) => d.id == x,
            })
            .map(|d| d.id)
            .collect();
        let error = err(
            ErrorCategory::Unauthorized,
            codes::POLICY_DENIED,
            "authorization or consent for this voice was withdrawn",
        );
        let mut n = 0;
        for id in ids {
            if self.end(id, DeliveryState::Revoked, Some(error.clone()), now) {
                n += 1;
            }
        }
        if n > 0 {
            self.events.push(DeliveryEvent::PolicyRevoked {
                stream: self.setup.stream,
                cause,
                affected: n,
            });
        }
        n
    }

    /// End the output: every live delivery ends with `outcome` (and
    /// `error`); later requests are rejected.
    pub fn end_output(
        &mut self,
        outcome: DeliveryState,
        error: Option<CeError>,
        now: MonotonicTime,
    ) {
        let ids: Vec<DeliveryId> = self.iter().map(|d| d.id).collect();
        for id in ids {
            self.end(id, outcome, error.clone(), now);
        }
        self.ended = true;
        if let Some((d, job)) = self.active_job.take() {
            self.actions
                .push(Action::CancelSynthesis { delivery: d, job });
        }
    }

    // ------------------------------------------------------------ controls

    /// Apply a control.
    pub fn control(
        &mut self,
        control: &DeliveryControl,
        now: MonotonicTime,
    ) -> Result<(), CeError> {
        if self.ended {
            return Err(err(
                ErrorCategory::Lifecycle,
                codes::OUTPUT_ENDED,
                "the speech output has ended",
            ));
        }
        let stream = self.setup.stream;
        let nothing = || {
            err(
                ErrorCategory::InvalidInput,
                codes::NOT_FOUND,
                "no delivery is playing",
            )
        };
        match control {
            DeliveryControl::Pause => {
                let cur = self
                    .current
                    .as_mut()
                    .or(self.queue.front_mut())
                    .ok_or_else(nothing)?;
                if !cur.state.can_transition(DeliveryState::Paused) {
                    return Err(cur.state.illegal(DeliveryState::Paused));
                }
                cur.state = DeliveryState::Paused;
                self.events.push(DeliveryEvent::PlaybackPaused {
                    stream,
                    delivery: cur.id,
                });
                Ok(())
            }
            DeliveryControl::Resume => {
                let cur = self
                    .current
                    .as_mut()
                    .or(self.queue.front_mut())
                    .ok_or_else(nothing)?;
                if cur.state != DeliveryState::Paused {
                    return Err(cur.state.illegal(DeliveryState::Playing));
                }
                cur.state = DeliveryState::Playing;
                self.events.push(DeliveryEvent::PlaybackResumed {
                    stream,
                    delivery: cur.id,
                });
                Ok(())
            }
            DeliveryControl::Skip => {
                let cur = self
                    .current
                    .as_ref()
                    .or(self.queue.front())
                    .ok_or_else(nothing)?;
                if !cur.state.can_transition(DeliveryState::Skipped) {
                    return Err(cur.state.illegal(DeliveryState::Skipped));
                }
                let id = cur.id;
                self.end(id, DeliveryState::Skipped, None, now);
                Ok(())
            }
            DeliveryControl::Interrupt => {
                if let Some(cur) = &self.current {
                    if cur.state.can_transition(DeliveryState::Interrupted) {
                        let id = cur.id;
                        self.end(id, DeliveryState::Interrupted, None, now);
                    }
                }
                if self.setup.config.interrupt_disposition == InterruptDisposition::DiscardQueued {
                    // The not-yet-started current is queued work too.
                    if let Some(cur) = &self.current {
                        let id = cur.id;
                        self.end(id, DeliveryState::Cancelled, None, now);
                    }
                    self.discard_queued(now);
                }
                Ok(())
            }
            DeliveryControl::Cancel { delivery } => {
                if self.end(*delivery, DeliveryState::Cancelled, None, now) {
                    Ok(())
                } else if self.recent_ended.iter().any(|(id, _)| id == delivery) {
                    Err(err(
                        ErrorCategory::InvalidInput,
                        codes::STALE,
                        "the delivery already ended",
                    ))
                } else {
                    Err(err(
                        ErrorCategory::InvalidInput,
                        codes::NOT_FOUND,
                        "no such delivery on this output",
                    ))
                }
            }
            DeliveryControl::CancelAll => {
                let ids: Vec<DeliveryId> = self.iter().map(|d| d.id).collect();
                for id in ids {
                    self.end(id, DeliveryState::Cancelled, None, now);
                }
                Ok(())
            }
            DeliveryControl::Replay { .. } => Err(err(
                ErrorCategory::CapabilityResolution,
                codes::CONTROL_UNSUPPORTED,
                "replay is not supported: played audio is not retained",
            )
            .with_context("control", control.name())),
        }
    }

    // ------------------------------------------------------------ synthesis

    /// Start the next synthesis job, in **play order**. A job running for
    /// a delivery behind one that still needs synthesis (an interrupting
    /// request or a correction was inserted ahead of it) is preempted: it
    /// is cancelled and its delivery — never written yet, since only the
    /// head writes — restarts from scratch later. Without this, a head
    /// waiting for synthesis behind a backpressured job would deadlock.
    fn schedule_synthesis(&mut self, now: MonotonicTime) {
        if self.ended {
            return;
        }
        let max_attempts = self.setup.config.max_synthesis_attempts;
        let needs =
            |d: &Delivery| d.synthesis == SynthesisPhase::NotStarted && d.attempts < max_attempts;
        let Some(need_pos) = self.iter().position(needs) else {
            return;
        };
        if let Some((active, job)) = self.active_job {
            let active_pos = self.iter().position(|d| d.id == active);
            match active_pos {
                Some(p) if p < need_pos => return,
                Some(_) => {
                    self.actions.push(Action::CancelSynthesis {
                        delivery: active,
                        job,
                    });
                    self.active_job = None;
                    if let Some(d) = self.find_mut(active) {
                        debug_assert!(d.start_mark.is_none());
                        d.synthesis = SynthesisPhase::NotStarted;
                        d.attempts = d.attempts.saturating_sub(1);
                        d.assembler.clear();
                        d.buffer.clear();
                        d.synthesized_frames = 0;
                        d.chunks_seen = 0;
                        d.first_chunk_recorded = false;
                    }
                    self.counters.synthesis_preemptions += 1;
                }
                None => self.active_job = None,
            }
        }
        let stream = self.setup.stream;
        let job = self.next_job + 1;
        let Some(d) = self
            .current
            .iter_mut()
            .chain(self.queue.iter_mut())
            .find(|d| needs(d))
        else {
            return;
        };
        let Some(input) = d.input.clone() else {
            return;
        };
        self.next_job = job;
        d.job = job;
        d.attempts += 1;
        d.synthesis = SynthesisPhase::Running;
        d.synth_started_at = now;
        d.last_progress = now;
        let (delivery, attempt) = (d.id, d.attempts);
        self.active_job = Some((delivery, job));
        self.actions.push(Action::StartSynthesis {
            delivery,
            job,
            attempt,
            input,
        });
        self.events.push(DeliveryEvent::SynthesisStarted {
            stream,
            delivery,
            attempt,
        });
    }

    /// Whether the driver may hand over the next chunk of the running job
    /// (false: that delivery's buffer is full — backpressure).
    pub fn accepts_chunk(&self) -> bool {
        let Some((id, _)) = self.active_job else {
            return true;
        };
        self.iter().find(|d| d.id == id).is_none_or(|d| {
            (d.buffer.len() / usize::from(self.setup.output_channels.max(1))) as u64
                + d.assembler.held_frames()
                < self.buffer_cap_frames
        })
    }

    /// A chunk from synthesis job `job` of `delivery`.
    pub fn on_chunk(
        &mut self,
        delivery: DeliveryId,
        job: u64,
        chunk: AudioChunk,
        now: MonotonicTime,
    ) {
        let stream = self.setup.stream;
        let (rate, syn_ch, out_ch) = (
            self.setup.sample_rate,
            self.setup.synthesis_channels,
            usize::from(self.setup.output_channels.max(1)),
        );
        let first_chunk = &mut self.first_chunk;
        let counters = &mut self.counters;
        let d = match self
            .current
            .iter_mut()
            .chain(self.queue.iter_mut())
            .find(|d| d.id == delivery)
        {
            Some(d) if d.job == job && d.synthesis == SynthesisPhase::Running => d,
            _ => {
                counters.chunks_stale += 1;
                return;
            }
        };
        let sequence = chunk.sequence;
        let bad = chunk.check().or_else(|| {
            (chunk.sample_rate != rate || chunk.channels != syn_ch)
                .then_some(ChunkRejectReason::FormatMismatch)
        });
        let mut events = Vec::new();
        let mut failure: Option<CeError> = None;
        if let Some(reason) = bad {
            counters.chunks_rejected += 1;
            events.push(DeliveryEvent::ChunkRejected {
                stream,
                delivery,
                sequence,
                reason,
            });
            failure = Some(
                err(
                    ErrorCategory::Provider,
                    codes::MALFORMED_CHUNK,
                    "the synthesizer produced a malformed chunk",
                )
                .with_context("reason", format!("{reason:?}").to_lowercase()),
            );
        } else {
            d.last_progress = now;
            d.chunks_seen += 1;
            match d.assembler.push(chunk) {
                Assembled::Ready(chunks) => {
                    for c in chunks {
                        let frames = c.frames();
                        if syn_ch == 1 && out_ch > 1 {
                            for s in c.samples {
                                d.buffer.extend(std::iter::repeat_n(s, out_ch));
                            }
                        } else {
                            d.buffer.extend(c.samples);
                        }
                        d.synthesized_frames += frames as u64;
                        counters.chunks += 1;
                    }
                    if !d.first_chunk_recorded {
                        d.first_chunk_recorded = true;
                        first_chunk.record(elapsed_ms(now, d.synth_started_at) as f32);
                    }
                }
                Assembled::Held => {}
                Assembled::Duplicate => {
                    counters.chunks_rejected += 1;
                    if d.rejection_events < MAX_REJECTION_EVENTS {
                        d.rejection_events += 1;
                        events.push(DeliveryEvent::ChunkRejected {
                            stream,
                            delivery,
                            sequence,
                            reason: ChunkRejectReason::Duplicate,
                        });
                    }
                }
                Assembled::Gap { expected, received } => {
                    events.push(DeliveryEvent::ChunkGap {
                        stream,
                        delivery,
                        expected,
                        received: Some(received),
                    });
                    failure = Some(
                        err(
                            ErrorCategory::Provider,
                            codes::MALFORMED_CHUNK,
                            "a chunk is missing",
                        )
                        .with_context("expected", expected.to_string()),
                    );
                }
            }
        }
        self.events.extend(events);
        if let Some(e) = failure {
            self.stop_synthesis(delivery);
            self.fail(delivery, e, now);
        }
    }

    fn stop_synthesis(&mut self, delivery: DeliveryId) {
        if let Some(d) = self.find_mut(delivery) {
            d.synthesis = SynthesisPhase::Stopped;
        }
    }

    /// Synthesis job `job` of `delivery` ended.
    pub fn on_synthesis_end(
        &mut self,
        delivery: DeliveryId,
        job: u64,
        result: Result<(), CeError>,
        now: MonotonicTime,
    ) {
        let max_attempts = self.setup.config.max_synthesis_attempts;
        let stream = self.setup.stream;
        let Some(d) = self
            .current
            .iter_mut()
            .chain(self.queue.iter_mut())
            .find(|d| d.id == delivery)
            .filter(|d| d.job == job && d.synthesis == SynthesisPhase::Running)
        else {
            return;
        };
        if self.active_job == Some((delivery, job)) {
            self.active_job = None;
        }
        let failure = match result {
            Ok(()) => match d.assembler.finish() {
                Err(expected) => {
                    self.events.push(DeliveryEvent::ChunkGap {
                        stream,
                        delivery,
                        expected,
                        received: None,
                    });
                    Some(
                        err(
                            ErrorCategory::Provider,
                            codes::MALFORMED_CHUNK,
                            "synthesis ended with a chunk missing",
                        )
                        .with_context("expected", expected.to_string()),
                    )
                }
                Ok(()) if d.synthesized_frames == 0 => Some(err(
                    ErrorCategory::Provider,
                    codes::PROVIDER_FAILED,
                    "synthesis produced no audio",
                )),
                Ok(()) => {
                    d.synthesis = SynthesisPhase::Finished;
                    d.input = None;
                    None
                }
            },
            Err(e) if d.attempts < max_attempts && d.chunks_seen == 0 => {
                // Idempotent restart: nothing of this job was accepted.
                let _ = e;
                d.synthesis = SynthesisPhase::NotStarted;
                self.counters.synthesis_retries += 1;
                None
            }
            Err(e) => {
                let code = e.code().to_owned();
                Some(if code == codes::PROVIDER_TIMEOUT {
                    e
                } else {
                    err(
                        ErrorCategory::Provider,
                        codes::PROVIDER_FAILED,
                        "the synthesizer failed",
                    )
                    .with_context("cause", code)
                })
            }
        };
        if let Some(e) = failure {
            self.stop_synthesis(delivery);
            self.fail(delivery, e, now);
        } else {
            self.schedule_synthesis(now);
        }
    }

    // ------------------------------------------------------------ playback

    /// Advance: completion, deadlines, synthesis timeouts, promotion,
    /// paced writes, starvation and progress. `Err` means the output stream
    /// is gone; the caller ends the output.
    pub fn tick(&mut self, now: MonotonicTime, port: &mut dyn OutputPort) -> Result<(), CeError> {
        if self.ended {
            return Ok(());
        }
        let progress = port.progress();
        // Positions are stream positions: audio the host queued before the
        // output took the stream over plays first and is not ours (audit
        // F9-1). Nothing is written before the first tick.
        let origin = *self.origin.get_or_insert_with(|| {
            let queued = port.written_frames();
            self.written = queued;
            queued
        });
        self.played = progress.played_frames.max(self.played);
        self.counters.frames_played = self.played.saturating_sub(origin);
        self.check_deadlines(now);
        self.check_synthesis_timeout(now);
        // Bounded: each iteration completes or starts one delivery.
        for _ in 0..=usize::from(self.setup.config.max_queued) + 1 {
            self.check_completion(now);
            if self.current.is_none() {
                match self.queue.pop_front() {
                    Some(d) => self.current = Some(d),
                    None => break,
                }
            }
            self.write(now, port)?;
            if self.current.is_some() {
                break;
            }
        }
        self.observe(now);
        Ok(())
    }

    fn check_deadlines(&mut self, now: MonotonicTime) {
        let expired: Vec<DeliveryId> = self
            .iter()
            .filter(|d| d.state == DeliveryState::Pending && d.deadline.is_some_and(|t| now >= t))
            .map(|d| d.id)
            .collect();
        for id in expired {
            self.end(
                id,
                DeliveryState::Expired,
                Some(err(
                    ErrorCategory::Timeout,
                    codes::DEADLINE_EXCEEDED,
                    "playback did not start before the deadline",
                )),
                now,
            );
        }
    }

    fn check_synthesis_timeout(&mut self, now: MonotonicTime) {
        let Some((id, job)) = self.active_job else {
            return;
        };
        let backpressured = !self.accepts_chunk();
        let timeout = u64::from(self.setup.config.chunk_timeout_ms);
        let Some(d) = self.find_mut(id) else {
            return;
        };
        if backpressured {
            // Waiting on us, not on the provider.
            d.last_progress = now;
            return;
        }
        if elapsed_ms(now, d.last_progress) >= timeout {
            self.actions
                .push(Action::CancelSynthesis { delivery: id, job });
            self.on_synthesis_end(
                id,
                job,
                Err(err(
                    ErrorCategory::Timeout,
                    codes::PROVIDER_TIMEOUT,
                    "the synthesizer did not produce the next chunk in time",
                )),
                now,
            );
        }
    }

    fn check_completion(&mut self, now: MonotonicTime) {
        let done = self.current.as_ref().is_some_and(|d| {
            d.state == DeliveryState::Playing && d.end_mark.is_some_and(|e| self.played >= e)
        });
        if done {
            if let Some(id) = self.current.as_ref().map(|d| d.id) {
                self.end(id, DeliveryState::Completed, None, now);
            }
        }
    }

    fn write(&mut self, now: MonotonicTime, port: &mut dyn OutputPort) -> Result<(), CeError> {
        let stream = self.setup.stream;
        let ch = usize::from(self.setup.output_channels.max(1));
        let block = self.setup.block_frames.max(1);
        let lead = self.lead_frames;
        let Some(d) = self.current.as_mut() else {
            return Ok(());
        };
        if !matches!(d.state, DeliveryState::Pending | DeliveryState::Playing) {
            return Ok(());
        }
        let mut wrote = false;
        loop {
            let outstanding = self.written.saturating_sub(self.played);
            let room = lead.saturating_sub(outstanding) as usize;
            let buffered = d.buffer.len() / ch;
            let n = room.min(buffered).min(block);
            if n == 0 {
                break;
            }
            let samples: Vec<f32> = d.buffer.iter().take(n * ch).copied().collect();
            match port.write(samples) {
                Ok(WriteOutcome::Written) => {
                    d.buffer.drain(..n * ch);
                    if d.start_mark.is_none() {
                        d.start_mark = Some(self.written);
                        d.state = DeliveryState::Playing;
                        let wait = elapsed_ms(now, d.accepted_at);
                        self.queue_wait.record(wait as f32);
                        self.events.push(DeliveryEvent::PlaybackStarted {
                            stream,
                            delivery: d.id,
                            queue_wait_ms: u32::try_from(wait).unwrap_or(u32::MAX),
                        });
                    }
                    self.written += n as u64;
                    d.written_frames += n as u64;
                    self.counters.frames_written += n as u64;
                    wrote = true;
                }
                Ok(WriteOutcome::Full) => break,
                Err(e) => return Err(e),
            }
        }
        if d.synthesis == SynthesisPhase::Finished && d.buffer.is_empty() && d.end_mark.is_none() {
            if let Some(start) = d.start_mark {
                d.end_mark = Some(start + d.written_frames);
            }
        }
        // Starvation: data is still coming but the device ran dry.
        if d.state == DeliveryState::Playing
            && d.buffer.is_empty()
            && d.synthesis == SynthesisPhase::Running
            && self.written <= self.played
        {
            self.counters.starved_ticks += 1;
            if !d.starving {
                d.starving = true;
                self.events.push(DeliveryEvent::OutputStarved {
                    stream,
                    delivery: d.id,
                });
            }
        } else if wrote {
            d.starving = false;
        }
        Ok(())
    }

    fn observe(&mut self, now: MonotonicTime) {
        let interval = u64::from(self.setup.config.progress_interval_ms);
        if interval == 0 {
            return;
        }
        let (stream, rate, played) = (self.setup.stream, self.rate(), self.played);
        let Some(d) = self.current.as_mut() else {
            return;
        };
        let Some(start) = d.start_mark else {
            return;
        };
        if d.state == DeliveryState::Playing && elapsed_ms(now, d.last_progress_event) >= interval {
            d.last_progress_event = now;
            let mine = played.clamp(start, start + d.written_frames) - start;
            self.events.push(DeliveryEvent::PlaybackProgress {
                stream,
                delivery: d.id,
                played_ms: frames_to_ms(mine, rate),
                total_ms: (d.synthesis == SynthesisPhase::Finished)
                    .then(|| frames_to_ms(d.synthesized_frames, rate)),
            });
        }
    }

    // ------------------------------------------------------------ status

    fn summary(&self, d: &Delivery) -> DeliverySummary {
        let played = d
            .start_mark
            .map_or(0, |s| self.played.clamp(s, s + d.written_frames) - s);
        DeliverySummary {
            delivery: d.id,
            state: d.state,
            synthesis: d.synthesis,
            utterance: d.utterance.clone(),
            voice_mode: d.voice_mode,
            played_frames: played,
            synthesized_frames: d.synthesized_frames,
        }
    }

    /// The current delivery's summary.
    pub fn current(&self) -> Option<DeliverySummary> {
        self.current.as_ref().map(|d| self.summary(d))
    }

    /// Queued deliveries, in play order.
    pub fn queued(&self) -> Vec<DeliverySummary> {
        self.queue.iter().map(|d| self.summary(d)).collect()
    }

    /// Latency summaries.
    pub fn latency(&self) -> Vec<LatencySummary> {
        [
            (LatencyMetric::DeliveryQueueWait, &self.queue_wait),
            (LatencyMetric::SynthesisFirstChunk, &self.first_chunk),
            (LatencyMetric::DeliveryResidual, &self.residual),
        ]
        .into_iter()
        .filter_map(|(m, r)| r.summary(m))
        .collect()
    }
}
