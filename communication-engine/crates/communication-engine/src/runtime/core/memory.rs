//! Phase 11: communication memory, timeline and REWIND (ADR-0037).
//!
//! Runs inline in the core: recording is bounded bookkeeping per published
//! envelope, so it needs no worker. Every envelope of a session with
//! running memory is observed right after it is published on the bus;
//! memory events carry it as their causation. Every retrieval re-checks
//! authorization: the session is active, its `Retention` consent is still
//! granted, and the cursor belongs to this session's memory. Withdrawing
//! consent erases the memory at once; closing the session or shutting down
//! erases it as well, so memory never outlasts its session.

use std::collections::BTreeMap;

use ce_core::CeResult;
use ce_core::command::CommandOutcome;
use ce_core::error::CeError;
use ce_core::event::{EventEnvelope, EventPayload};
use ce_core::ids::{EventId, SessionId};
use ce_core::memory::{
    CursorId, ErasureReason, MemoryErasure, MemoryEvent, MemoryOutcome, MemoryPolicy,
    MemoryStopReason, RewindRequest, StepRequest, TimelineQuery, codes,
};
use ce_core::observability::{Level, Observation};
use ce_core::privacy::{ConsentPurpose, ConsentState, DataClass};
use ce_core::session::SessionState;
use ce_core::time::MonotonicTime;
use ce_memory::{InMemoryJournal, Memory, StartContext};

use super::Core;

/// Memory of all sessions.
#[derive(Debug, Default)]
pub(super) struct MemoryState {
    memories: BTreeMap<SessionId, Memory>,
    /// Last generation per session (a restarted memory gets the next).
    generations: BTreeMap<SessionId, u64>,
}

fn not_found(session: SessionId) -> CeError {
    CeError::invalid_input(codes::NOT_FOUND, "no memory exists for this session")
        .with_context("session", session.to_string())
}

fn outcome(result: MemoryOutcome) -> CommandOutcome {
    CommandOutcome::Memory {
        result: Box::new(result),
    }
}

impl Core {
    /// The session is active and still consents to retention.
    fn memory_authorized(&self, session: SessionId) -> CeResult<()> {
        let Some(info) = self.sessions.get(&session) else {
            return Err(CeError::lifecycle(
                codes::SESSION_NOT_OPEN,
                "memory needs an active session",
            )
            .with_context("session", session.to_string()));
        };
        if info.state != SessionState::Active {
            return Err(CeError::lifecycle(
                codes::SESSION_NOT_OPEN,
                "memory needs an active session",
            )
            .with_context("session", session.to_string()));
        }
        match info.config.consent(ConsentPurpose::Retention) {
            ConsentState::Granted { .. } => Ok(()),
            ConsentState::Revoked { .. } => Err(CeError::invalid_config(
                codes::REVOKED,
                "retention consent was revoked and the memory erased",
            )),
            _ => Err(CeError::invalid_config(
                codes::NO_CONSENT,
                "the session has no granted retention consent",
            )),
        }
    }

    /// Publish what the session's memory produced.
    fn flush_memory(&mut self, session: SessionId, cause: Option<EventId>) {
        let events = match self.memory.memories.get_mut(&session) {
            Some(m) => m.take_events(),
            None => return,
        };
        self.emit_memory(session, events, cause);
    }

    fn emit_memory(
        &mut self,
        session: SessionId,
        events: Vec<MemoryEvent>,
        cause: Option<EventId>,
    ) {
        for e in events {
            self.emit_caused(
                EventPayload::Memory(e),
                DataClass::Operational,
                Some(session),
                cause,
            );
        }
    }

    /// Run one operation on an authorized session's memory and publish its
    /// events, also when the operation fails (a refusal may report a limit
    /// or a quarantine).
    fn memory_op(
        &mut self,
        session: SessionId,
        op: impl FnOnce(&mut Memory, MonotonicTime) -> CeResult<MemoryOutcome>,
    ) -> CeResult<CommandOutcome> {
        self.memory_authorized(session)?;
        let now = self.clock.monotonic();
        let m = self
            .memory
            .memories
            .get_mut(&session)
            .ok_or_else(|| not_found(session))?;
        let result = op(m, now);
        self.flush_memory(session, None);
        result.map(outcome)
    }

    pub(super) fn start_memory(
        &mut self,
        session: SessionId,
        policy: MemoryPolicy,
    ) -> CeResult<CommandOutcome> {
        let Some(info) = self.sessions.get(&session) else {
            return Err(CeError::lifecycle(
                codes::SESSION_NOT_OPEN,
                "memory needs an active session",
            ));
        };
        if info.state != SessionState::Active {
            return Err(CeError::lifecycle(
                codes::SESSION_NOT_OPEN,
                "memory needs an active session",
            ));
        }
        if self.memory.memories.contains_key(&session) {
            return Err(CeError::lifecycle(
                codes::ALREADY_EXISTS,
                "memory already exists for this session (stop and erase it first)",
            ));
        }
        let consent = info.config.consent(ConsentPurpose::Retention);
        let retention = info.config.retention;
        let generation = self.memory.generations.get(&session).copied().unwrap_or(0) + 1;
        let now = self.clock.monotonic();
        let mut memory = Memory::start(
            policy,
            StartContext {
                session,
                generation,
                retention: &retention,
                consent: &consent,
                now,
            },
            InMemoryJournal::default(),
        )?;
        self.memory.generations.insert(session, generation);
        let status = memory.status(now);
        self.log(
            Observation::log(Level::Info, "memory.started")
                .field("session", session)
                .field("generation", generation)
                .field("policy", status.policy_fingerprint.clone()),
        );
        self.memory.memories.insert(session, memory);
        self.flush_memory(session, None);
        Ok(outcome(MemoryOutcome::Status(Box::new(status))))
    }

    pub(super) fn stop_memory(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, now| {
            m.stop(MemoryStopReason::Requested, now);
            Ok(MemoryOutcome::Status(Box::new(m.status(now))))
        })
    }

    pub(super) fn query_memory(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, now| {
            Ok(MemoryOutcome::Status(Box::new(m.status(now))))
        })
    }

    pub(super) fn query_timeline(
        &mut self,
        session: SessionId,
        query: &TimelineQuery,
    ) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, now| {
            Ok(MemoryOutcome::Page(Box::new(m.query(query, now)?)))
        })
    }

    pub(super) fn open_rewind(
        &mut self,
        session: SessionId,
        request: &RewindRequest,
    ) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, now| {
            Ok(MemoryOutcome::Cursor(Box::new(
                m.open_cursor(request, now)?,
            )))
        })
    }

    pub(super) fn seek_rewind(
        &mut self,
        session: SessionId,
        cursor: CursorId,
        position: MonotonicTime,
    ) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, _| {
            Ok(MemoryOutcome::Cursor(Box::new(m.seek(cursor, position)?)))
        })
    }

    pub(super) fn step_rewind(
        &mut self,
        session: SessionId,
        cursor: CursorId,
        step: &StepRequest,
    ) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, now| {
            Ok(MemoryOutcome::Window(Box::new(m.step(cursor, step, now)?)))
        })
    }

    pub(super) fn close_rewind(
        &mut self,
        session: SessionId,
        cursor: CursorId,
    ) -> CeResult<CommandOutcome> {
        self.memory_op(session, |m, _| {
            Ok(MemoryOutcome::Cursor(Box::new(m.close_cursor(cursor)?)))
        })
    }

    /// Stop (when recording) and erase a session's memory, publishing the
    /// events. `None` when the session has no memory.
    fn erase_session_memory(
        &mut self,
        session: SessionId,
        stop: MemoryStopReason,
        reason: ErasureReason,
    ) -> Option<MemoryErasure> {
        let now = self.clock.monotonic();
        let mut m = self.memory.memories.remove(&session)?;
        m.stop(stop, now);
        let report = m.erase();
        let generation = m.generation();
        let mut events = m.take_events();
        events.push(MemoryEvent::Erased {
            generation,
            report,
            reason,
        });
        drop(m);
        self.log(
            Observation::log(
                if report.verified {
                    Level::Info
                } else {
                    Level::Error
                },
                "memory.erased",
            )
            .field("session", session)
            .field("generation", generation)
            .field("reason", format!("{reason:?}"))
            .field("items", report.total())
            .field("verified", report.verified),
        );
        self.emit_memory(session, events, None);
        Some(report)
    }

    pub(super) fn erase_memory(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        // Erasure needs an open session but not consent: a host may always
        // erase.
        match self.sessions.get(&session) {
            Some(info) if info.state == SessionState::Active => {}
            _ => {
                return Err(CeError::lifecycle(
                    codes::SESSION_NOT_OPEN,
                    "memory needs an active session",
                ));
            }
        }
        let report = self
            .erase_session_memory(
                session,
                MemoryStopReason::Requested,
                ErasureReason::Requested,
            )
            .ok_or_else(|| not_found(session))?;
        if !report.verified {
            return Err(CeError::internal(
                codes::STORE_ERROR,
                "memory erasure could not be verified",
            )
            .with_context("remaining", report.remaining.to_string()));
        }
        Ok(outcome(MemoryOutcome::Erased(report)))
    }

    /// Retention consent changed: anything but granted erases at once.
    pub(super) fn memory_consent_changed(&mut self, session: SessionId, state: ConsentState) {
        if state.is_granted() {
            return;
        }
        self.erase_session_memory(session, MemoryStopReason::Revoked, ErasureReason::Revoked);
    }

    /// The session is closing: its memory ends and is erased.
    pub(super) fn memory_session_closed(&mut self, session: SessionId) {
        self.erase_session_memory(
            session,
            MemoryStopReason::SessionClosed,
            ErasureReason::SessionClosed,
        );
    }

    /// Shutdown: every memory ends and is erased.
    pub(super) fn memory_shutdown(&mut self) {
        let sessions: Vec<SessionId> = self.memory.memories.keys().copied().collect();
        for s in sessions {
            self.erase_session_memory(s, MemoryStopReason::Shutdown, ErasureReason::Shutdown);
        }
    }

    /// Release expired records (housekeeping tick).
    pub(super) fn memory_housekeeping(&mut self) {
        if self.memory.memories.is_empty() {
            return;
        }
        let now = self.clock.monotonic();
        let sessions: Vec<SessionId> = self.memory.memories.keys().copied().collect();
        for s in sessions {
            if let Some(m) = self.memory.memories.get_mut(&s) {
                m.expire(now);
            }
            self.flush_memory(s, None);
        }
    }

    /// Observe a published envelope.
    pub(super) fn memory_observe(&mut self, envelope: &EventEnvelope) {
        let Some(session) = envelope.session_id else {
            return;
        };
        if matches!(envelope.payload, EventPayload::Memory(_)) {
            return;
        }
        let audio = &self.audio;
        let Some(m) = self.memory.memories.get_mut(&session) else {
            return;
        };
        let rate = |stream| audio.as_ref().and_then(|a| a.sample_rate(stream));
        m.observe(envelope, &rate, self.clock.monotonic());
        self.flush_memory(session, Some(envelope.id));
    }
}
