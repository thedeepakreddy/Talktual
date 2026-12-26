//! Phase 10: multi-speaker conversation assembly (ADR-0036).
//!
//! Runs inline in the core: the assembler does bounded bookkeeping per
//! transcript revision and never blocks, so it needs no worker thread. Each
//! running conversation receives its session's transcript revisions right
//! after they are published; the events it produces carry the transcript
//! event as their causation. Transcripts are on the runtime monotonic clock
//! (Phase 4 maps stream frames onto Phase 2 capture times), which is the
//! clock of every conversation time value.

use std::collections::{BTreeMap, VecDeque};

use ce_conversation::{Conversation, UtteranceUpdate};
use ce_core::CeResult;
use ce_core::command::CommandOutcome;
use ce_core::conversation::{
    ConversationConfig, ConversationCorrection, ConversationEndReason, ConversationStatus,
    ProviderEvidence, SpeakerAssertion, codes,
};
use ce_core::error::CeError;
use ce_core::event::EventPayload;
use ce_core::ids::{AudioStreamId, EventId, SessionId};
use ce_core::observability::{Level, Observation};
use ce_core::session::SessionState;

use super::Core;

/// Finished conversations kept for status queries.
const FINISHED_KEPT: usize = 32;

/// Conversations of all sessions.
#[derive(Debug, Default)]
pub(super) struct ConversationState {
    running: BTreeMap<SessionId, Conversation>,
    finished: BTreeMap<SessionId, ConversationStatus>,
    finished_order: VecDeque<SessionId>,
}

impl ConversationState {
    fn remember(&mut self, session: SessionId, status: ConversationStatus) {
        self.finished_order.retain(|s| *s != session);
        self.finished_order.push_back(session);
        self.finished.insert(session, status);
        while self.finished_order.len() > FINISHED_KEPT {
            if let Some(old) = self.finished_order.pop_front() {
                self.finished.remove(&old);
            }
        }
    }
}

fn not_found(session: SessionId) -> CeError {
    CeError::invalid_input(codes::NOT_FOUND, "no conversation runs in this session")
        .with_context("session", session.to_string())
}

fn outcome(status: ConversationStatus) -> CommandOutcome {
    CommandOutcome::Conversation {
        status: Box::new(status),
    }
}

impl Core {
    fn conversation_session_active(&self, session: SessionId) -> CeResult<()> {
        match self.sessions.get(&session) {
            Some(s) if s.state == SessionState::Active => Ok(()),
            _ => Err(CeError::lifecycle(
                codes::SESSION_NOT_OPEN,
                "conversations need an active session",
            )
            .with_context("session", session.to_string())),
        }
    }

    /// Publish what the session's conversation produced.
    fn flush_conversation(&mut self, session: SessionId, cause: Option<EventId>) {
        let events = match self.conversations.running.get_mut(&session) {
            Some(c) => c.drain_events(),
            None => return,
        };
        for e in events {
            let class = e.data_class();
            self.emit_caused(EventPayload::Conversation(e), class, Some(session), cause);
        }
    }

    fn running_conversation(&mut self, session: SessionId) -> CeResult<&mut Conversation> {
        self.conversations
            .running
            .get_mut(&session)
            .ok_or_else(|| not_found(session))
    }

    pub(super) fn start_conversation(
        &mut self,
        session: SessionId,
        config: Option<ConversationConfig>,
    ) -> CeResult<CommandOutcome> {
        self.conversation_session_active(session)?;
        if self.conversations.running.contains_key(&session) {
            return Err(CeError::lifecycle(
                codes::ALREADY_RUNNING,
                "a conversation already runs in this session",
            ));
        }
        let conversation = Conversation::start(config.unwrap_or_default())?;
        let status = conversation.status();
        self.conversations.running.insert(session, conversation);
        self.log(
            Observation::log(Level::Info, "conversation.started")
                .field("session", session)
                .field("config", status.config_fingerprint.clone()),
        );
        self.flush_conversation(session, None);
        Ok(outcome(status))
    }

    fn finish_conversation(
        &mut self,
        session: SessionId,
        reason: ConversationEndReason,
    ) -> Option<ConversationStatus> {
        let c = self.conversations.running.get_mut(&session)?;
        c.stop(reason);
        self.flush_conversation(session, None);
        let c = self.conversations.running.remove(&session)?;
        let status = c.status();
        self.log(
            Observation::log(Level::Info, "conversation.stopped")
                .field("session", session)
                .field("reason", format!("{reason:?}"))
                .field("segments", status.counters.segments)
                .field("turns", status.counters.turns),
        );
        self.conversations.remember(session, status.clone());
        Some(status)
    }

    pub(super) fn stop_conversation(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        self.finish_conversation(session, ConversationEndReason::Stopped)
            .map(outcome)
            .ok_or_else(|| not_found(session))
    }

    /// Stop the conversations of `session` (all when `None`).
    pub(super) fn stop_conversations(
        &mut self,
        session: Option<SessionId>,
        reason: ConversationEndReason,
    ) {
        let ids: Vec<SessionId> = self
            .conversations
            .running
            .keys()
            .filter(|s| session.is_none_or(|x| x == **s))
            .copied()
            .collect();
        for id in ids {
            self.finish_conversation(id, reason);
        }
    }

    pub(super) fn reset_conversation(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        let now = self.clock.monotonic();
        let c = self.running_conversation(session)?;
        c.reset(now);
        let status = c.status();
        self.flush_conversation(session, None);
        Ok(outcome(status))
    }

    pub(super) fn query_conversation(&mut self, session: SessionId) -> CeResult<CommandOutcome> {
        if let Some(c) = self.conversations.running.get(&session) {
            return Ok(outcome(c.status()));
        }
        self.conversations
            .finished
            .get(&session)
            .cloned()
            .map(outcome)
            .ok_or_else(|| not_found(session))
    }

    /// Run one conversation operation and publish its events, also when it
    /// fails (a refused operation may report a limit).
    fn conversation_op(
        &mut self,
        session: SessionId,
        op: impl FnOnce(&mut Conversation, ce_core::time::MonotonicTime) -> CeResult<()>,
    ) -> CeResult<CommandOutcome> {
        self.conversation_session_active(session)?;
        let now = self.clock.monotonic();
        let c = self.running_conversation(session)?;
        let result = op(c, now);
        let status = c.status();
        self.flush_conversation(session, None);
        result.map(|()| outcome(status))
    }

    pub(super) fn assert_speaker(
        &mut self,
        session: SessionId,
        assertion: SpeakerAssertion,
    ) -> CeResult<CommandOutcome> {
        self.conversation_op(session, |c, now| c.assert_speaker(&assertion, now))
    }

    pub(super) fn submit_speaker_evidence(
        &mut self,
        session: SessionId,
        evidence: ProviderEvidence,
    ) -> CeResult<CommandOutcome> {
        self.conversation_op(session, |c, now| c.submit_evidence(&evidence, now))
    }

    pub(super) fn correct_conversation(
        &mut self,
        session: SessionId,
        correction: ConversationCorrection,
    ) -> CeResult<CommandOutcome> {
        self.conversation_op(session, |c, now| c.correct(&correction, now))
    }

    /// Hand a published transcript revision to the session's conversation.
    pub(super) fn conversation_transcript(
        &mut self,
        session: Option<SessionId>,
        update: UtteranceUpdate,
        cause: EventId,
    ) {
        let Some(session) = session else { return };
        let Some(c) = self.conversations.running.get_mut(&session) else {
            return;
        };
        c.apply(update);
        self.flush_conversation(session, Some(cause));
    }

    /// The recognition of `stream` ended: open utterances are cancelled.
    pub(super) fn conversation_stream_ended(
        &mut self,
        session: Option<SessionId>,
        stream: AudioStreamId,
        cause: EventId,
    ) {
        let Some(session) = session else { return };
        let Some(c) = self.conversations.running.get_mut(&session) else {
            return;
        };
        c.stream_ended(stream);
        self.flush_conversation(session, Some(cause));
    }
}
