//! # ce-delivery — speech delivery and playback (Phase 9)
//!
//! Delivers synthesized speech from a Phase 8 voice through ordered,
//! bounded, paced and interruptible playback on an existing Phase 2
//! playback stream.
//!
//! * [`assembler`] — chunk sequencing: in order only; duplicates rejected;
//!   gaps fail the delivery (pure).
//! * [`controller`] — the per-output state machine: queue, synthesis
//!   scheduling, pacing by played frames, controls, corrections,
//!   deadlines and revocation (pure, deterministic).
//! * [`synth`] — the provider-neutral synthesizer adapter boundary.
//! * [`scripted`] — a deterministic scripted synthesizer (test tones, not
//!   speech) with fault injection.
//! * [`output`] — the output seam: the Phase 2 `PlaybackWriter`, or a
//!   deterministic memory double.
//! * [`worker`] — one output's supervised driver and synthesis threads.
//!
//! The contracts are in `ce_core::delivery`; the runtime stage is in the
//! `communication-engine` crate. See ADR-0034 and ADR-0035.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod assembler;
pub mod controller;
pub mod output;
pub mod scripted;
pub mod synth;
pub mod worker;

pub use assembler::{Assembled, ChunkAssembler};
pub use controller::{Action, ControllerSetup, DeliveryController, Intake, RevocationScope};
pub use output::{MemoryOutput, MemoryOutputControl, OutputPort, WriteOutcome};
pub use scripted::{Fault, HangGate, SCRIPTED_ADAPTER, ScriptedStats, ScriptedSynthesizer};
pub use synth::{
    SpeechSynthesizer, SynthesisFactory, SynthesisInput, SynthesisJob, SynthesisStream,
};
