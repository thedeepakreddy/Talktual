//! Communication Engine multi-speaker conversation assembly (Phase 10,
//! ADR-0036).
//!
//! Turns Phase 4 transcript revisions plus non-biometric speaker evidence
//! (stream bindings, host and user assertions, normalized provider labels)
//! into speaker segments, turns and overlap intervals, with explicit
//! revisions and corrections. It never processes audio and never models a
//! voice; where evidence is missing the attribution is unknown.
//!
//! * [`Conversation`]: the deterministic, bounded assembler.
//! * [`eval`]: time-weighted attribution metrics against a reference.

mod assembler;
pub mod eval;
mod floor;

pub use assembler::{Conversation, UtteranceUpdate};
