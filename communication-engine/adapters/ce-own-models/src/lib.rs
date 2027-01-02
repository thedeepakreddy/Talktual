//! Talktual's own models as Communication Engine adapters (lean launch,
//! step L1; plan: `docs/platform/13-lean-launch.md`, audit:
//! `docs/platform/14-model-audit.md`).
//!
//! * [`catalog`]: which directions and voices are installed.
//! * [`spm`]: SentencePiece unigram tokenizer (pure Rust).
//! * [`marian`]: one OPUS-MT direction on candle.
//! * [`translate`]: the `talktual.own` translator (pivot through English).

pub mod catalog;
pub mod legacy_pth;
pub mod marian;
pub mod spm;
pub mod translate;

pub use catalog::Catalog;
pub use translate::{OWN_ID, OwnTranslator};
