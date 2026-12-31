//! Speech delivery inside the runtime core (Phase 9, ADR-0034/0035).
//!
//! * A host moves the `PlaybackWriter` of an open playback stream into
//!   [`Core::start_speech_output`]. The output runs on its own supervised
//!   driver and synthesis threads (`ce-delivery`); the core owns which
//!   streams have an output, and decides **policy** before anything reaches
//!   a synthesizer: the session must be active, remote synthesizers need
//!   `allow_remote` and `remote_processing` consent, and a voice that
//!   references a profile needs `voice_profile` consent, an authorization
//!   context of this session and an allowing [`VoiceUseAuthorizer`]. There
//!   is no default authorizer: without one, profile voices are denied.
//! * Events reach the core through a generation-tagged channel (Phase 7
//!   `tagged_sender`) and are admitted only from the output's current
//!   generation; stale ones are counted and dropped, never published.
//!   They are published as `EventPayload::Delivery` (operational) in the
//!   stream's session.
//! * Revocation: withdrawing `voice_profile` consent revokes queued and
//!   current profile deliveries; withdrawing `remote_processing` revokes
//!   everything on outputs with a remote synthesizer. The authorizer is also
//!   re-checked periodically by the driver.
//! * Audio facts are forwarded: reroute and default-device divergence are
//!   reported (`ReportAndContinue`); an invalidated or failed stream ends the
//!   output (`stream_ended`); closing the stream or session stops it.
//! * Session close and shutdown stop outputs after translations and before
//!   streams close. Housekeeping detects a stalled driver and abandons it.
//! * Delivery is not a pipeline stage: it acts on playback streams, which
//!   pipelines do not cover. The generation and abandoned-worker accounting
//!   are shared with the stages.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ce_audio::PlaybackWriter;
use ce_core::CeResult;
use ce_core::audio::{AudioDirection, AudioStreamState};
use ce_core::command::CommandOutcome;
use ce_core::delivery::{
    DeliveryControl, DeliveryEvent, OutputEndReason, OutputRouteChange, RevocationCause,
    SpeechDeliveryRequest, SpeechOutputConfig, SpeechOutputStatus, VoiceUse, VoiceUseAuthorizer,
    codes,
};
use ce_core::error::{CeError, ErrorCategory};
use ce_core::event::EventPayload;
use ce_core::ids::{AudioStreamId, DeliveryId, SessionId};
use ce_core::observability::{Level, Observation};
use ce_core::privacy::ConsentPurpose;
use ce_core::semantic::Locality;
use ce_core::session::SessionState;
use ce_delivery::worker::{OutputHandle, OutputSpec, VoicePolicyBinding, negotiate, spawn_output};
use ce_delivery::{Intake, RevocationScope, SynthesisFactory, SynthesisInput};
use ce_orchestrate::{Admission, admit};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::Core;
use super::pipeline::{Tagged, tagged_sender};
use crate::runtime::metrics::Metrics;

/// Capacity of the delivery event channel.
pub(crate) const DELIVERY_SIGNAL_CAPACITY: usize = 1024;
/// Most speech outputs running at once.
pub(crate) const MAX_SPEECH_OUTPUTS: usize = 8;
/// A driver that misses its heartbeat this long is abandoned.
const STALL_LIMIT: Duration = Duration::from_secs(2);
const FINISHED_KEPT: usize = 16;
/// A driver did not answer within the operation timeout.
const REPLY_TIMED_OUT: &str = "delivery.reply_timed_out";

struct Running {
    handle: OutputHandle,
    session: SessionId,
    generation: u64,
    remote: bool,
    /// The last status the core obtained (start, query, control); used
    /// only if the driver has to be abandoned.
    last_status: SpeechOutputStatus,
    /// Deliveries whose `Accepted` was published and whose `Ended` was
    /// not, with the last played time seen (ms). If the driver has to be
    /// abandoned, the core ends them on its behalf, so every accepted
    /// delivery still gets exactly one terminal event (audit F9-2).
    /// Bounded by the output's `max_queued` plus the current one.
    live: BTreeMap<DeliveryId, u64>,
}

/// Speech-output bookkeeping owned by the core.
pub(crate) struct DeliveryState {
    tx: mpsc::Sender<Tagged<DeliveryEvent>>,
    running: BTreeMap<AudioStreamId, Running>,
    finished: BTreeMap<AudioStreamId, (SessionId, SpeechOutputStatus)>,
    finished_order: Vec<AudioStreamId>,
    abandoned: Vec<OutputHandle>,
}

impl std::fmt::Debug for DeliveryState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliveryState")
            .field("running", &self.running.len())
            .field("finished", &self.finished.len())
            .field("abandoned", &self.abandoned.len())
            .finish_non_exhaustive()
    }
}

impl DeliveryState {
    pub(crate) fn new(tx: mpsc::Sender<Tagged<DeliveryEvent>>) -> Self {
        Self {
            tx,
            running: BTreeMap::new(),
            finished: BTreeMap::new(),
            finished_order: Vec::new(),
            abandoned: Vec::new(),
        }
    }

    fn remember(&mut self, stream: AudioStreamId, session: SessionId, status: SpeechOutputStatus) {
        self.finished_order.retain(|s| *s != stream);
        self.finished_order.push(stream);
        self.finished.insert(stream, (session, status));
        while self.finished_order.len() > FINISHED_KEPT {
            let old = self.finished_order.remove(0);
            self.finished.remove(&old);
        }
    }
}

/// Synthesizers and the voice-use authorizer registered on the builder.
#[derive(Clone, Default)]
pub(crate) struct DeliveryProviders {
    pub(crate) synthesizers: Vec<Arc<dyn SynthesisFactory>>,
    pub(crate) authorizer: Option<Arc<dyn VoiceUseAuthorizer>>,
}

impl std::fmt::Debug for DeliveryProviders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliveryProviders")
            .field("synthesizers", &self.synthesizers.len())
            .field("authorizer", &self.authorizer.is_some())
            .finish()
    }
}

/// Why a speech output could not start; the writer is handed back when
/// it was not consumed.
pub(crate) struct StartRejected {
    pub(crate) error: CeError,
    pub(crate) writer: Option<PlaybackWriter>,
}

fn not_found(id: AudioStreamId) -> CeError {
    CeError::invalid_input(codes::NOT_FOUND, "no speech output exists for this stream")
        .with_context("stream", id.to_string())
}

fn unavailable() -> CeError {
    CeError::new(
        ErrorCategory::CapabilityResolution,
        codes::UNSUPPORTED_CAPABILITY,
        "speech output needs an audio backend",
    )
}

fn denied(message: &'static str) -> CeError {
    CeError::new(ErrorCategory::Unauthorized, codes::POLICY_DENIED, message)
}

fn unsupported(message: &'static str) -> CeError {
    CeError::new(
        ErrorCategory::CapabilityResolution,
        codes::UNSUPPORTED_CAPABILITY,
        message,
    )
}

fn ended() -> CeError {
    CeError::lifecycle(codes::OUTPUT_ENDED, "the speech output has ended")
}

/// A copy of `e` for the output's rejection counter and event (code,
/// category and message only).
fn mirror(e: &CeError) -> CeError {
    CeError::new(e.category(), e.code().to_owned(), e.message().to_owned())
}

impl Core {
    /// Abandoned output drivers whose threads are still alive.
    pub(super) fn delivery_abandoned_live(&self) -> usize {
        self.delivery
            .as_ref()
            .map(|s| s.abandoned.iter().filter(|h| !h.is_finished()).count())
            .unwrap_or(0)
    }

    fn delivery_mut(&mut self) -> CeResult<&mut DeliveryState> {
        self.delivery.as_mut().ok_or_else(unavailable)
    }

    fn output_generation(&self, id: AudioStreamId) -> Option<u64> {
        self.delivery
            .as_ref()
            .and_then(|s| s.running.get(&id))
            .map(|r| r.generation)
    }

    /// Capabilities of every registered synthesizer (no model is loaded).
    pub(super) fn list_synthesizers(&self) -> CommandOutcome {
        CommandOutcome::Synthesizers {
            adapters: self
                .delivery_providers
                .synthesizers
                .iter()
                .map(|f| f.capabilities())
                .collect(),
        }
    }

    fn session_active(&self, session: SessionId) -> CeResult<()> {
        match self.sessions.get(&session) {
            Some(s) if s.state == SessionState::Active => Ok(()),
            Some(_) => Err(CeError::lifecycle(
                codes::STALE,
                "the stream's session is closing",
            )),
            None => Err(CeError::lifecycle(
                codes::STALE,
                "the stream's session is not open",
            )),
        }
    }

    fn consent_granted(&self, session: SessionId, purpose: ConsentPurpose) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|s| s.config.consent(purpose).is_granted())
    }

    /// Checks before an output may start (the writer is still the host's).
    fn prepare_output(
        &mut self,
        writer: &PlaybackWriter,
        config: &SpeechOutputConfig,
    ) -> CeResult<Arc<dyn SynthesisFactory>> {
        config.validate()?;
        if self.state != ce_core::lifecycle::RuntimeState::Running {
            return Err(CeError::lifecycle(
                "runtime.not_running",
                "speech output needs a running runtime",
            ));
        }
        let info = writer.info();
        let (id, session) = (info.id, info.session_id);
        {
            let audio = self.audio.as_ref().ok_or_else(unavailable)?;
            let (stream, state, ended) = audio.stream(id).ok_or_else(|| {
                CeError::invalid_input("audio.unknown_stream", "no such audio stream")
                    .with_context("stream", id.to_string())
            })?;
            if stream.direction != AudioDirection::Playback {
                return Err(CeError::invalid_input(
                    "delivery.not_playback",
                    "speech output needs a playback stream",
                ));
            }
            if ended
                || !writer.is_open()
                || matches!(
                    state,
                    AudioStreamState::Closed
                        | AudioStreamState::Failed
                        | AudioStreamState::Invalidated
                )
            {
                return Err(CeError::new(
                    ErrorCategory::Device,
                    codes::DEVICE_UNAVAILABLE,
                    "the playback stream has ended",
                ));
            }
        }
        self.session_active(session)?;
        let factory = match &config.synthesizer {
            Some(sid) => self
                .delivery_providers
                .synthesizers
                .iter()
                .find(|f| f.capabilities().adapter == *sid)
                .cloned()
                .ok_or_else(|| {
                    unsupported("no synthesizer with this id is registered")
                        .with_context("synthesizer", sid.clone())
                })?,
            None => self
                .delivery_providers
                .synthesizers
                .first()
                .cloned()
                .ok_or_else(|| unsupported("no speech synthesizer is registered"))?,
        };
        let caps = factory.capabilities();
        if caps.locality == Locality::Remote {
            if !config.allow_remote {
                return Err(denied(
                    "the synthesizer is remote and the output does not allow remote synthesis",
                ));
            }
            if !self.consent_granted(session, ConsentPurpose::RemoteProcessing) {
                return Err(denied(
                    "remote synthesis needs remote_processing consent on the session",
                ));
            }
        }
        let fmt = &info.format.delivered;
        negotiate(&caps, fmt.sample_rate, fmt.channels)?;
        let state = self.delivery_mut()?;
        if state.running.contains_key(&id) {
            return Err(CeError::lifecycle(
                "delivery.already_running",
                "this stream already has a speech output",
            ));
        }
        if state.running.len() >= MAX_SPEECH_OUTPUTS {
            return Err(CeError::new(
                ErrorCategory::QueueSaturated,
                "delivery.capacity_exhausted",
                "the maximum number of speech outputs has been reached",
            )
            .with_context("max", MAX_SPEECH_OUTPUTS.to_string()));
        }
        self.admit_worker_start_named("delivery")?;
        Ok(factory)
    }

    /// Start a speech output on the writer's playback stream.
    pub(super) async fn start_speech_output(
        &mut self,
        writer: PlaybackWriter,
        config: Option<SpeechOutputConfig>,
    ) -> Result<CommandOutcome, StartRejected> {
        let config = config.unwrap_or_default();
        let factory = match self.prepare_output(&writer, &config) {
            Ok(f) => f,
            Err(error) => {
                return Err(StartRejected {
                    error,
                    writer: Some(writer),
                });
            }
        };
        let (id, session) = (writer.info().id, writer.info().session_id);
        let remote = factory.capabilities().locality == Locality::Remote;
        let generation = self.next_generation();
        let Some(state) = self.delivery.as_ref() else {
            return Err(StartRejected {
                error: unavailable(),
                writer: Some(writer),
            });
        };
        let events = tagged_sender(generation, state.tx.clone(), self.metrics.clone());
        let handle = match spawn_output(OutputSpec {
            stream: id,
            session,
            config: config.clone(),
            synthesizer: factory,
            authorizer: self.delivery_providers.authorizer.clone(),
            clock: self.clock.clone(),
            port: Box::new(writer),
            events,
        }) {
            Ok(h) => h,
            Err(error) => {
                self.discard_generation(generation);
                return Err(StartRejected {
                    error,
                    writer: None,
                });
            }
        };
        let synth = handle.synthesis().clone();
        let placeholder = SpeechOutputStatus {
            stream: id,
            session,
            synthesizer: synth.adapter.clone(),
            scripted: synth.scripted(),
            format: handle.format(),
            capabilities: handle.capabilities(),
            ended: None,
            current: None,
            queued: Vec::new(),
            counters: Default::default(),
            latency: Vec::new(),
        };
        if let Some(state) = self.delivery.as_mut() {
            state.running.insert(
                id,
                Running {
                    handle,
                    session,
                    generation,
                    remote,
                    last_status: placeholder,
                    live: BTreeMap::new(),
                },
            );
        }
        Metrics::inc(&self.metrics.speech_outputs_started, 1);
        self.log(
            Observation::log(Level::Info, "delivery.output_started")
                .field("stream", id)
                .field("synthesizer", synth.adapter.as_str())
                .field("scripted", synth.scripted())
                .field("locality", format!("{:?}", synth.locality)),
        );
        self.query_speech_output(id)
            .await
            .map_err(|error| StartRejected {
                error,
                writer: None,
            })
    }

    /// Wait (bounded) for a reply from an output's driver while processing
    /// delivery events, so a driver blocked on a full event channel can
    /// always make progress.
    async fn await_output<T>(&mut self, rx: oneshot::Receiver<T>) -> CeResult<T> {
        let deadline = Instant::now() + self.config.audio.operation_timeout();
        tokio::pin!(rx);
        loop {
            tokio::select! {
                biased;
                r = &mut rx => return r.map_err(|_| ended()),
                () = tokio::time::sleep_until(deadline) => {
                    return Err(CeError::new(
                        ErrorCategory::Timeout,
                        REPLY_TIMED_OUT,
                        "the speech output did not answer in time",
                    ));
                }
                Some(sig) = super::recv_opt(&mut self.delivery_rx) => self.handle_delivery_signal(sig),
            }
        }
    }

    fn running_output(&self, id: AudioStreamId) -> CeResult<&Running> {
        self.delivery
            .as_ref()
            .ok_or_else(unavailable)?
            .running
            .get(&id)
            .ok_or_else(|| not_found(id))
    }

    /// Policy for one request: session, remote consent, capabilities and,
    /// for profile voices, consent and authorization. Fails closed.
    fn authorize_delivery(
        &self,
        id: AudioStreamId,
        request: &SpeechDeliveryRequest,
    ) -> CeResult<Option<VoicePolicyBinding>> {
        let r = self.running_output(id)?;
        self.session_active(r.session)?;
        if r.remote && !self.consent_granted(r.session, ConsentPurpose::RemoteProcessing) {
            return Err(denied(
                "remote synthesis needs remote_processing consent on the session",
            ));
        }
        let caps = r.handle.synthesis();
        if !caps.modes.contains(&request.voice.mode) {
            return Err(
                unsupported("the synthesizer cannot speak with this voice mode")
                    .with_context("mode", format!("{:?}", request.voice.mode)),
            );
        }
        if request.text.chars().count() > caps.max_text_chars as usize {
            return Err(unsupported(
                "the text is longer than the synthesizer accepts",
            ));
        }
        let language_ok = match &request.language {
            Some(lang) if !caps.languages.is_empty() => {
                caps.languages.iter().any(|l| l.primary() == lang.primary())
            }
            _ => true,
        };
        if !language_ok {
            return Err(unsupported("the synthesizer does not speak this language"));
        }
        if !request.references_profile() {
            return Ok(None);
        }
        if !self.consent_granted(r.session, ConsentPurpose::VoiceProfile) {
            return Err(denied(
                "a profile voice needs voice_profile consent on the session",
            ));
        }
        let Some(context) = request.authorization.clone() else {
            return Err(denied("a profile voice needs an authorization context"));
        };
        if context.session != r.session {
            return Err(denied(
                "the authorization context belongs to another session",
            ));
        }
        let Some(authorizer) = self.delivery_providers.authorizer.as_ref() else {
            return Err(denied(
                "no voice-use authorizer is configured; profile voices are denied",
            ));
        };
        let profile = request.voice.profile;
        let mode = request.voice.mode;
        match authorizer.authorize_voice_use(&VoiceUse {
            context: &context,
            profile,
            mode,
        }) {
            ce_core::voice::PolicyDecision::Allow { .. } => Ok(Some(VoicePolicyBinding {
                context,
                profile,
                mode,
            })),
            ce_core::voice::PolicyDecision::Deny { reason } => {
                Err(denied("voice use was denied by policy")
                    .with_context("reason", format!("{reason:?}")))
            }
        }
    }

    /// Accept (or reject) a delivery request.
    pub(super) async fn deliver_speech(
        &mut self,
        id: AudioStreamId,
        request: SpeechDeliveryRequest,
    ) -> CeResult<CommandOutcome> {
        let policy = match self.authorize_delivery(id, &request) {
            Ok(p) => p,
            Err(e) => {
                Metrics::inc(&self.metrics.deliveries_rejected, 1);
                if let Ok(r) = self.running_output(id) {
                    r.handle.record_rejection(mirror(&e));
                }
                self.log(
                    Observation::log(Level::Info, "delivery.rejected")
                        .field("stream", id)
                        .field("code", e.code().to_owned()),
                );
                return Err(e);
            }
        };
        let references_profile = request.references_profile();
        let SpeechDeliveryRequest {
            text,
            language,
            voice,
            utterance,
            replaces,
            mode,
            deadline_ms,
            ..
        } = request;
        let intake = Intake {
            delivery: DeliveryId::generate(self.ids.as_ref()),
            input: SynthesisInput {
                text,
                language,
                voice: voice.config,
                mode: voice.mode,
            },
            utterance,
            replaces,
            mode,
            deadline_ms,
            references_profile,
        };
        let delivery = intake.delivery;
        let rx = self.running_output(id)?.handle.deliver(intake, policy)?;
        let reply = match self.await_output(rx).await {
            Ok(reply) => reply,
            Err(e) => {
                // The host is told the request failed, so it must never
                // play: if the driver accepts it later, it is cancelled
                // right after (requests are handled in order; audit F9-3).
                if e.code() == REPLY_TIMED_OUT {
                    if let Ok(r) = self.running_output(id) {
                        let _ = r.handle.control(DeliveryControl::Cancel { delivery });
                    }
                }
                return Err(e);
            }
        };
        match reply {
            Ok(receipt) => {
                Metrics::inc(&self.metrics.deliveries_accepted, 1);
                Ok(CommandOutcome::DeliveryAccepted { receipt })
            }
            Err(e) => {
                Metrics::inc(&self.metrics.deliveries_rejected, 1);
                Err(e)
            }
        }
    }

    /// Apply a control; returns the status after it.
    pub(super) async fn control_delivery(
        &mut self,
        id: AudioStreamId,
        control: DeliveryControl,
    ) -> CeResult<CommandOutcome> {
        let rx = self.running_output(id)?.handle.control(control)?;
        self.await_output(rx).await??;
        self.query_speech_output(id).await
    }

    /// Current or final status.
    pub(super) async fn query_speech_output(
        &mut self,
        id: AudioStreamId,
    ) -> CeResult<CommandOutcome> {
        let state = self.delivery_mut()?;
        if let Some(r) = state.running.get(&id) {
            let rx = r.handle.status()?;
            let status = self.await_output(rx).await;
            match status {
                Ok(status) => {
                    if let Some(r) = self.delivery.as_mut().and_then(|s| s.running.get_mut(&id)) {
                        r.last_status = status.clone();
                    }
                    return Ok(CommandOutcome::SpeechOutput {
                        status: Box::new(status),
                    });
                }
                Err(e) if e.code() != codes::OUTPUT_ENDED => return Err(e),
                // Ended meanwhile: its final status is below.
                Err(_) => {}
            }
        }
        self.delivery_mut()?
            .finished
            .get(&id)
            .map(|(_, s)| CommandOutcome::SpeechOutput {
                status: Box::new(s.clone()),
            })
            .ok_or_else(|| not_found(id))
    }

    /// Stop an output (live deliveries are cancelled); waits (bounded).
    pub(super) async fn stop_speech_output(
        &mut self,
        id: AudioStreamId,
    ) -> CeResult<CommandOutcome> {
        let state = self.delivery_mut()?;
        match state.running.get(&id) {
            Some(r) => r.handle.stop(OutputEndReason::Stopped),
            None => {
                return state
                    .finished
                    .get(&id)
                    .map(|(_, s)| CommandOutcome::SpeechOutput {
                        status: Box::new(s.clone()),
                    })
                    .ok_or_else(|| not_found(id));
            }
        }
        let deadline = Instant::now() + self.config.audio.operation_timeout();
        self.await_outputs_end(&[id], deadline).await;
        self.query_speech_output(id).await
    }

    /// Process one delivery event.
    pub(super) fn handle_delivery_signal(&mut self, tagged: Tagged<DeliveryEvent>) {
        let Tagged { generation, signal } = tagged;
        let stream = signal.stream();
        match admit(self.output_generation(stream), generation) {
            Admission::Current => {}
            Admission::Stale { .. } => {
                Metrics::inc(&self.metrics.stale_outputs_rejected, 1);
                self.log(
                    Observation::log(Level::Debug, "delivery.stale_event_rejected")
                        .field("stream", stream)
                        .field("generation", generation)
                        .field("event", signal.name()),
                );
                return;
            }
        }
        let Some(running) = self
            .delivery
            .as_mut()
            .and_then(|s| s.running.get_mut(&stream))
        else {
            return;
        };
        let session = running.session;
        match &signal {
            DeliveryEvent::Accepted { delivery, .. } => {
                running.live.insert(*delivery, 0);
            }
            DeliveryEvent::PlaybackProgress {
                delivery,
                played_ms,
                ..
            } => {
                if let Some(p) = running.live.get_mut(delivery) {
                    *p = (*p).max(*played_ms);
                }
            }
            DeliveryEvent::Ended { delivery, .. } => {
                running.live.remove(delivery);
            }
            _ => {}
        }
        if let DeliveryEvent::OutputEnded { reason, status, .. } = &signal {
            let (reason, status) = (*reason, (**status).clone());
            if let Some(state) = self.delivery.as_mut() {
                if let Some(mut r) = state.running.remove(&stream) {
                    let _ = r.handle.join_if_finished();
                    if !r.handle.is_finished() {
                        state.abandoned.push(r.handle);
                    }
                    state.remember(stream, session, status);
                }
            }
            if reason == OutputEndReason::Failed || reason == OutputEndReason::StreamEnded {
                Metrics::inc(&self.metrics.speech_output_failures, 1);
            }
            self.log(
                Observation::log(Level::Info, "delivery.output_ended")
                    .field("stream", stream)
                    .field("reason", format!("{reason:?}")),
            );
        }
        let class = signal.data_class();
        self.emit_classified(EventPayload::Delivery(signal), class, Some(session));
    }

    // ------------------------------------------------------------ audio hooks

    /// Stop the output on `stream` (non-blocking), if any.
    pub(super) fn end_speech_output(&self, stream: AudioStreamId, reason: OutputEndReason) {
        if let Some(r) = self.delivery.as_ref().and_then(|s| s.running.get(&stream)) {
            r.handle.stop(reason);
        }
    }

    /// Report a route change of `stream` to its output, if any.
    pub(super) fn speech_output_route_changed(
        &self,
        stream: AudioStreamId,
        change: OutputRouteChange,
    ) {
        if let Some(r) = self.delivery.as_ref().and_then(|s| s.running.get(&stream)) {
            r.handle.route_changed(change);
        }
    }

    /// Consent changed on `session`: revoke what it no longer covers.
    pub(super) fn enforce_delivery_consent(&self, session: SessionId) {
        let Some(state) = self.delivery.as_ref() else {
            return;
        };
        let voice = self.consent_granted(session, ConsentPurpose::VoiceProfile);
        let remote = self.consent_granted(session, ConsentPurpose::RemoteProcessing);
        for r in state.running.values().filter(|r| r.session == session) {
            if !voice {
                r.handle.revoke(
                    RevocationScope::ProfileVoices,
                    RevocationCause::VoiceProfileConsent,
                );
            }
            if r.remote && !remote {
                r.handle.revoke(
                    RevocationScope::All,
                    RevocationCause::RemoteProcessingConsent,
                );
            }
        }
    }

    // ------------------------------------------------------------ lifecycle

    fn give_up_output(&mut self, stream: AudioStreamId, timed_out: bool) {
        let Some(state) = self.delivery.as_mut() else {
            return;
        };
        let Some(mut r) = state.running.remove(&stream) else {
            return;
        };
        r.handle.abandon();
        let rate = r.handle.format().sample_rate;
        let known: BTreeMap<DeliveryId, u64> = r
            .last_status
            .current
            .iter()
            .chain(r.last_status.queued.iter())
            .map(|d| (d.delivery, d.played_frames * 1_000 / u64::from(rate.max(1))))
            .collect();
        let mut status = r.last_status;
        status.ended = Some(OutputEndReason::Failed);
        status.current = None;
        status.queued.clear();
        let session = r.session;
        let live: Vec<(DeliveryId, u64)> = r
            .live
            .iter()
            .map(|(d, p)| (*d, (*p).max(known.get(d).copied().unwrap_or(0))))
            .collect();
        state.remember(stream, session, status.clone());
        state.abandoned.push(r.handle);
        Metrics::inc(&self.metrics.speech_output_failures, 1);
        let code = if timed_out {
            "delivery.stop_timed_out"
        } else {
            "delivery.output_stalled"
        };
        self.log(Observation::log(Level::Warn, code).field("stream", stream));
        // The driver sends nothing more: end its live deliveries and the
        // output on its behalf (each delivery still ends exactly once).
        // Played times are the last the core saw; `status` is the last one
        // the core obtained and may be stale.
        let error = CeError::internal(codes::INTERNAL, "the speech output stopped responding")
            .with_context(
                "cause",
                if timed_out {
                    "stop_timed_out"
                } else {
                    "stalled"
                },
            )
            .report(&ce_core::privacy::RedactionPolicy::DEFAULT);
        for (delivery, played_ms) in live {
            self.emit(
                EventPayload::Delivery(DeliveryEvent::Ended {
                    stream,
                    delivery,
                    outcome: ce_core::delivery::DeliveryState::Failed,
                    played_ms,
                    residual_ms: 0,
                    error: Some(error.clone()),
                }),
                Some(session),
            );
        }
        self.emit(
            EventPayload::Delivery(DeliveryEvent::OutputEnded {
                stream,
                reason: OutputEndReason::Failed,
                status: Box::new(status),
            }),
            Some(session),
        );
    }

    /// Housekeeping: reap exited drivers, detect stalls.
    pub(super) fn delivery_housekeeping(&mut self) {
        let Some(state) = self.delivery.as_mut() else {
            return;
        };
        state
            .abandoned
            .retain_mut(|h| h.join_if_finished().is_none());
        let stalled: Vec<AudioStreamId> = state
            .running
            .iter()
            .filter(|(_, r)| r.handle.stalled(STALL_LIMIT))
            .map(|(s, _)| *s)
            .collect();
        for s in stalled {
            self.give_up_output(s, false);
        }
    }

    async fn await_outputs_end(&mut self, ids: &[AudioStreamId], deadline: Instant) {
        loop {
            let pending = self
                .delivery
                .as_ref()
                .is_some_and(|s| ids.iter().any(|i| s.running.contains_key(i)));
            if !pending {
                return;
            }
            tokio::select! {
                biased;
                () = tokio::time::sleep_until(deadline) => break,
                Some(sig) = super::recv_opt(&mut self.delivery_rx) => self.handle_delivery_signal(sig),
                Some(signal) = super::recv_opt(&mut self.audio_rx) => self.handle_audio_signal(signal),
                Some(ingress) = self.ingress_rx.recv() => self.handle_ingress(ingress),
            }
        }
        let late: Vec<AudioStreamId> = self
            .delivery
            .as_ref()
            .map(|s| {
                ids.iter()
                    .filter(|i| s.running.contains_key(i))
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        for stream in late {
            self.give_up_output(stream, true);
        }
    }

    /// Stop every output of `session` (or all) and wait (bounded).
    pub(super) async fn stop_all_speech_outputs(
        &mut self,
        session: Option<SessionId>,
        reason: OutputEndReason,
        deadline: Instant,
    ) {
        let ids: Vec<AudioStreamId> = match self.delivery.as_ref() {
            Some(s) => s
                .running
                .iter()
                .filter(|(_, r)| session.is_none_or(|x| x == r.session))
                .map(|(i, r)| {
                    r.handle.stop(reason);
                    *i
                })
                .collect(),
            None => return,
        };
        if !ids.is_empty() {
            self.await_outputs_end(&ids, deadline).await;
        }
    }

    /// Statuses for health: the last known of running outputs, then
    /// recently finished ones.
    pub(super) fn speech_output_statuses(&self) -> Vec<SpeechOutputStatus> {
        let Some(s) = self.delivery.as_ref() else {
            return Vec::new();
        };
        s.running
            .values()
            .map(|r| r.last_status.clone())
            .chain(
                s.finished_order
                    .iter()
                    .filter_map(|i| s.finished.get(i).map(|f| f.1.clone())),
            )
            .collect()
    }

    /// Wait (bounded) for abandoned drivers; returns how many still run.
    pub(super) async fn drain_delivery(&mut self, deadline: Instant) -> usize {
        loop {
            let Some(s) = self.delivery.as_mut() else {
                return 0;
            };
            s.abandoned.retain_mut(|h| h.join_if_finished().is_none());
            if s.abandoned.is_empty() || Instant::now() >= deadline {
                return s.abandoned.len();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
