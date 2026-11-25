//! Communication Engine voice intelligence (Phase 8.2 analysis foundation,
//! Phase 8.3 representation integrity and characterization comparison).
//!
//! **Model-free and deterministic.** Everything here is signal processing on
//! a bounded clip:
//! * [`analyzer`]: the analyzer boundary and `ce.voice.dsp` (pitch, energy,
//!   spectrum, HNR estimate, energy-peak rate proxy);
//! * [`quality`]: input quality assessment;
//! * [`characterization`]: descriptive per-characteristic comparison and
//!   update of characterizations (Phase 8.3; no score, no identity meaning);
//! * [`representation`]: `ce.voice.stats`, a 32-value **acoustic**
//!   representation (not a speaker embedding);
//! * [`similarity`]: `ce.voice.cosine`, uncalibrated acoustic similarity
//!   (not identity verification);
//! * [`pipeline`]: validation → features → quality → analyzer → output
//!   validation → representations → diagnostics;
//! * [`features`], [`clip`]: framing, YIN pitch, spectra, the activity gate,
//!   and cancellation and deadlines;
//! * [`scripted`]: scripted test analyzer, representer and comparator
//!   (labelled scripted, never real capability);
//! * [`synth`]: synthetic voice-like test signals (not speech).
//!
//! **Not here.** Grants, profiles, enrollment, the job service, runtime
//! integration, voice creation and any model. Nothing is logged, stored or
//! sent anywhere. Accuracy on real speech is **not validated**.

pub mod analyzer;
pub mod characterization;
pub mod clip;
pub mod features;
pub mod pipeline;
pub mod quality;
pub mod representation;
pub mod scripted;
pub mod similarity;
pub mod synth;

pub use analyzer::{AnalysisInputs, AnalyzerError, DspAnalyzer, VoiceAnalyzer};
pub use clip::{Budget, CancelToken, Interrupt, MonoClip};
pub use pipeline::{AnalysisDiagnostics, AnalysisPipeline, AnalysisReport};
pub use representation::{Representer, StatsExtractionConfig, StatsRepresenter};
pub use similarity::{Comparator, CosineComparator, cosine};
