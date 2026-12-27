//! Phase 13: modalities, devices, permissions and captions (ADR-0039).
//!
//! Runs inline in the core, like memory: each session whose host started
//! modalities has one [`Modalities`]. It learns of audio from the events
//! the core publishes (capture stream states, the platform permission, the
//! device catalog), of `Capture` consent from `update_consent` and the
//! housekeeping tick (consent goes stale with time), and builds captions
//! from the session's transcript revisions and speaker segments. Its own
//! events are published as `EventPayload::Modality`: OCR text and captions
//! `Content`, everything else `Operational`. Nothing is persisted; stopping,
//! closing the session or shutting down releases everything it held.

use std::collections::BTreeMap;

use ce_core::CeResult;
use ce_core::audio::{AudioEvent, ChannelMode, FormatPreference, PlatformPermission};
use ce_core::command::CommandOutcome;
use ce_core::conversation::ConversationEvent;
use ce_core::error::CeError;
use ce_core::event::{EventEnvelope, EventPayload};
use ce_core::ids::{EventId, SessionId};
use ce_core::modality::{
    ModalityInput, ModalityKind, ModalityOutcome, ModalityPolicy, ModalityStatus,
    ModalityStopReason, PermissionReport, ScopedDeviceId, SourceId, SourceSpec, SourceState, codes,
};
use ce_core::observability::{Level, Observation};
use ce_core::privacy::{ConsentPurpose, ConsentState};
use ce_core::session::SessionState;
use ce_core::speech::SpeechEvent;
use ce_core::time::MonotonicTime;
use ce_modality::permission::audio_permission;
use ce_modality::{AudioInput, Modalities, data_class};

use super::Core;

/// Modalities of all sessions.
#[derive(Debug, Default)]
pub(super) struct ModalityState {
    sessions: BTreeMap<SessionId, Modalities>,
    /// Last generation per session (restarted modalities get the next).
    generations: BTreeMap<SessionId, u64>,
}

fn not_found(session: SessionId) -> CeError {
    CeError::invalid_input(
        codes::NOT_FOUND,
        "no modalities are running for this session",
    )
    .with_context("session", session.to_string())
}

fn outcome(result: ModalityOutcome) -> CommandOutcome {
    CommandOutcome::Modality {
        result: Box::new(result),
    }
}

fn names(kinds: &[ModalityKind]) -> String {
    kinds
        .iter()
        .map(|k| k.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

impl Core {
    fn modality_session_open(&self, session: SessionId) -> CeResult<()> {
        match self.sessions.get(&session) {
            Some(info) if info.state == SessionState::Active => Ok(()),
            _ => Err(CeError::lifecycle(
                codes::SESSION_NOT_OPEN,
                "modalities need an active session",
            )
            .with_context("session", session.to_string())),
        }
    }

    /// The session's audio as the capture gate sees it now.
    fn modality_audio_input(&self, session: SessionId) -> AudioInput {
        let consent = self
            .sessions
            .get(&session)
            .map_or(ConsentState::Unknown, |s| {
                s.config.consent(ConsentPurpose::Capture)
            });
        let platform = self
            .audio
            .as_ref()
            .map_or(PlatformPermission::Unknown, |a| a.permission());
        AudioInput {
            permission: audio_permission(consent, platform, self.capture_authorization(session)),
            capture: self
                .audio
                .as_ref()
                .map(|a| a.capture_states(session))
                .unwrap_or_default(),
        }
    }

    /// Publish what the session's modalities produced.
    fn flush_modalities(&mut self, session: SessionId, cause: Option<EventId>) {
        let events = match self.modalities.sessions.get_mut(&session) {
            Some(m) => m.take_events(),
            None => return,
        };
        for e in events {
            let class = data_class(&e);
            self.emit_caused(EventPayload::Modality(e), class, Some(session), cause);
        }
    }

    /// Run one operation on an active session's modalities and publish
    /// their events.
    fn modality_op(
        &mut self,
        session: SessionId,
        op: impl FnOnce(&mut Modalities, MonotonicTime) -> CeResult<ModalityOutcome>,
    ) -> CeResult<CommandOutcome> {
        self.modality_session_open(session)?;
        let now = self.clock.monotonic();
        let m = self
            .modalities
            .sessions
            .get_mut(&session)
            .ok_or_else(|| not_found(session))?;
        let result = op(m, now);
        self.flush_modalities(session, None);
        result.map(outcome)
    }

    pub(super) async fn start_modalities(
        &mut self,
        session: SessionId,
        policy: ModalityPolicy,
    ) -> CeResult<CommandOutcome> {
        self.modality_session_open(session)?;
        if self.modalities.sessions.contains_key(&session) {
            return Err(CeError::lifecycle(
                codes::ALREADY_STARTED,
                "modalities already run for this session (stop them first)",
            ));
        }
        if policy.enables(ModalityKind::Audio) {
            if self.audio.is_none() {
                return Err(CeError::invalid_input(
                    codes::UNSUPPORTED,
                    "the audio modality needs an audio backend",
                )
                .with_context("modality", "audio"));
            }
            // A current device view. A failed enumeration is already
            // published; the view then starts from the last catalog and
            // follows the next one.
            if let Err(e) = self.refresh_catalog().await {
                self.log(
                    Observation::log(Level::Warn, "modality.catalog_unavailable")
                        .field("session", session)
                        .field("error", &e),
                );
            }
        }
        let generation = self
            .modalities
            .generations
            .get(&session)
            .copied()
            .unwrap_or(0)
            + 1;
        let now = self.clock.monotonic();
        let audio = self.modality_audio_input(session);
        let enabled = names(&policy.enabled);
        let m = Modalities::start(
            generation,
            policy,
            audio,
            self.audio.as_ref().and_then(|a| a.catalog()),
            now,
        )?;
        let status = m.status();
        self.modalities.generations.insert(session, generation);
        self.log(
            Observation::log(Level::Info, "modality.started")
                .field("session", session)
                .field("generation", generation)
                .field("enabled", enabled),
        );
        self.modalities.sessions.insert(session, m);
        self.flush_modalities(session, None);
        Ok(outcome(ModalityOutcome::Status(Box::new(status))))
    }

    /// Stop a session's modalities and publish the last events; `None`
    /// when none run.
    fn end_modalities(
        &mut self,
        session: SessionId,
        reason: ModalityStopReason,
    ) -> Option<ModalityStatus> {
        let mut m = self.modalities.sessions.remove(&session)?;
        m.stop(reason);
        let status = m.status();
        let events = m.take_events();
        self.log(
            Observation::log(Level::Info, "modality.stopped")
                .field("session", session)
                .field("generation", m.generation())
                .field("reason", format!("{reason:?}")),
        );
        drop(m);
        for e in events {
            let class = data_class(&e);
            self.emit_caused(EventPayload::Modality(e), class, Some(session), None);
        }
        Some(status)
    }

    pub(super) fn stop_modalities(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        self.modality_session_open(session)?;
        let status = self
            .end_modalities(session, ModalityStopReason::Requested)
            .ok_or_else(|| not_found(session))?;
        Ok(outcome(ModalityOutcome::Status(Box::new(status))))
    }

    pub(super) fn query_modalities(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        self.modality_op(session, |m, _| {
            Ok(ModalityOutcome::Status(Box::new(m.status())))
        })
    }

    pub(super) fn register_modality_source(
        &mut self,
        session: SessionId,
        spec: SourceSpec,
    ) -> CeResult<CommandOutcome> {
        self.modality_op(session, |m, _| {
            Ok(ModalityOutcome::Source(Box::new(m.register_source(spec)?)))
        })
    }

    pub(super) fn set_modality_source_state(
        &mut self,
        session: SessionId,
        source: SourceId,
        state: SourceState,
    ) -> CeResult<CommandOutcome> {
        self.modality_op(session, |m, _| {
            Ok(ModalityOutcome::Source(Box::new(
                m.set_source_state(source, state)?,
            )))
        })
    }

    pub(super) fn report_modality_permission(
        &mut self,
        session: SessionId,
        report: PermissionReport,
    ) -> CeResult<CommandOutcome> {
        self.modality_op(session, |m, now| {
            m.report_permission(report, now)?;
            Ok(ModalityOutcome::Status(Box::new(m.status())))
        })
    }

    pub(super) fn submit_modality(
        &mut self,
        session: SessionId,
        input: ModalityInput,
    ) -> CeResult<CommandOutcome> {
        self.modality_op(session, |m, now| m.submit(input, now))
    }

    pub(super) fn negotiate_device_format(
        &mut self,
        session: SessionId,
        device: ScopedDeviceId,
        preference: &FormatPreference,
        channel_mode: ChannelMode,
    ) -> CeResult<CommandOutcome> {
        self.modality_op(session, |m, _| {
            Ok(ModalityOutcome::Format(Box::new(m.negotiate(
                device,
                preference,
                channel_mode,
            )?)))
        })
    }

    // ---------------------------------------------------------------- hooks

    /// Bring one session's audio view up to date.
    fn modality_audio_changed(&mut self, session: SessionId, cause: Option<EventId>) {
        if !self.modalities.sessions.contains_key(&session) {
            return;
        }
        let audio = self.modality_audio_input(session);
        let now = self.clock.monotonic();
        if let Some(m) = self.modalities.sessions.get_mut(&session) {
            m.set_audio(audio, now);
        }
        self.flush_modalities(session, cause);
    }

    fn modality_sessions(&self) -> Vec<SessionId> {
        self.modalities.sessions.keys().copied().collect()
    }

    /// `Capture` consent changed (`update_consent`).
    pub(super) fn modality_consent_changed(&mut self, session: SessionId) {
        self.modality_audio_changed(session, None);
    }

    /// Housekeeping tick: consent can go stale with time.
    pub(super) fn modality_housekeeping(&mut self) {
        for s in self.modality_sessions() {
            self.modality_audio_changed(s, None);
        }
    }

    /// The session is closing: its modalities end.
    pub(super) fn modality_session_closed(&mut self, session: SessionId) {
        self.end_modalities(session, ModalityStopReason::SessionClosed);
    }

    /// Shutdown: every session's modalities end.
    pub(super) fn modality_shutdown(&mut self) {
        for s in self.modality_sessions() {
            self.end_modalities(s, ModalityStopReason::Shutdown);
        }
    }

    /// Observe a published envelope.
    pub(super) fn modality_observe(&mut self, envelope: &EventEnvelope) {
        if self.modalities.sessions.is_empty() {
            return;
        }
        let cause = Some(envelope.id);
        match &envelope.payload {
            EventPayload::Audio(AudioEvent::StreamStateChanged { .. }) => {
                if let Some(s) = envelope.session_id {
                    self.modality_audio_changed(s, cause);
                }
            }
            EventPayload::Audio(AudioEvent::PermissionChanged { .. }) => {
                for s in self.modality_sessions() {
                    self.modality_audio_changed(s, cause);
                }
            }
            // The catalog is already replaced when this is published.
            EventPayload::Audio(AudioEvent::DevicesEnumerated { .. }) => {
                let Some(catalog) = self.audio.as_ref().and_then(|a| a.catalog()) else {
                    return;
                };
                for m in self.modalities.sessions.values_mut() {
                    m.set_catalog(catalog);
                }
                for s in self.modality_sessions() {
                    self.flush_modalities(s, cause);
                }
            }
            EventPayload::Speech(SpeechEvent::Transcript(r)) => {
                let Some(s) = envelope.session_id else {
                    return;
                };
                if let Some(m) = self.modalities.sessions.get_mut(&s) {
                    m.transcript(r);
                    self.flush_modalities(s, cause);
                }
            }
            EventPayload::Conversation(ConversationEvent::Segment(seg)) => {
                let Some(s) = envelope.session_id else {
                    return;
                };
                if let Some(m) = self.modalities.sessions.get_mut(&s) {
                    m.segment(seg);
                    self.flush_modalities(s, cause);
                }
            }
            _ => {}
        }
    }
}
