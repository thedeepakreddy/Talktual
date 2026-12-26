//! Speech output configuration (Phase 9).

use serde::{Deserialize, Serialize};

use crate::error::CeError;

use super::codes;

/// What an interrupt does to the deliveries queued behind the current one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptDisposition {
    /// Keep them, in order (default).
    #[default]
    KeepQueued,
    /// Cancel them all, in order.
    DiscardQueued,
}

/// What a correction does when the delivery it corrects already completed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletedCorrection {
    /// Play the correction (default).
    #[default]
    Play,
    /// Reject it as stale.
    Drop,
}

/// Configuration of one speech output (one playback stream). Bounded and
/// validated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpeechOutputConfig {
    /// Synthesizer adapter id; `None`: the first registered one that fits.
    pub synthesizer: Option<String>,
    /// Most audio handed to the output ahead of the device, ms
    /// (20..=1000). Bounds pause, interrupt and revocation residual.
    pub lead_ms: u32,
    /// Deliveries waiting behind the current one (1..=64).
    pub max_queued: u16,
    /// Assembled, unwritten audio kept per delivery, ms (100..=30000).
    pub max_buffered_ms: u32,
    /// Out-of-order chunks held while waiting for a missing one (0..=32).
    pub reorder_window: u16,
    /// Longest wait for the next chunk of a running synthesis, ms
    /// (50..=60000).
    pub chunk_timeout_ms: u32,
    /// Synthesis attempts per delivery (1..=3). A retry happens only before
    /// the first chunk was accepted (the restart is then idempotent).
    pub max_synthesis_attempts: u8,
    /// Interrupt disposition.
    pub interrupt_disposition: InterruptDisposition,
    /// Correction of a completed delivery.
    pub completed_correction: CompletedCorrection,
    /// Progress event interval, ms (0: off; else 50..=10000).
    pub progress_interval_ms: u32,
    /// Permit a remote synthesizer (also needs `remote_processing` consent).
    pub allow_remote: bool,
}

impl Default for SpeechOutputConfig {
    fn default() -> Self {
        Self {
            synthesizer: None,
            lead_ms: 120,
            max_queued: 8,
            max_buffered_ms: 4_000,
            reorder_window: 8,
            chunk_timeout_ms: 5_000,
            max_synthesis_attempts: 1,
            interrupt_disposition: InterruptDisposition::KeepQueued,
            completed_correction: CompletedCorrection::Play,
            progress_interval_ms: 250,
            allow_remote: false,
        }
    }
}

impl SpeechOutputConfig {
    /// Bounds.
    pub fn validate(&self) -> Result<(), CeError> {
        let range = |name: &'static str, v: u64, lo: u64, hi: u64| {
            if (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(CeError::invalid_input(
                    codes::INVALID_REQUEST,
                    "speech output configuration is out of range",
                )
                .with_context("field", name)
                .with_context("value", v.to_string()))
            }
        };
        range("lead_ms", self.lead_ms.into(), 20, 1_000)?;
        range("max_queued", self.max_queued.into(), 1, 64)?;
        range("max_buffered_ms", self.max_buffered_ms.into(), 100, 30_000)?;
        range("reorder_window", self.reorder_window.into(), 0, 32)?;
        range("chunk_timeout_ms", self.chunk_timeout_ms.into(), 50, 60_000)?;
        range(
            "max_synthesis_attempts",
            self.max_synthesis_attempts.into(),
            1,
            3,
        )?;
        if self.progress_interval_ms != 0 {
            range(
                "progress_interval_ms",
                self.progress_interval_ms.into(),
                50,
                10_000,
            )?;
        }
        if let Some(s) = &self.synthesizer {
            if !super::id_ok(s) {
                return Err(CeError::invalid_input(
                    codes::INVALID_REQUEST,
                    "synthesizer id is malformed",
                ));
            }
        }
        Ok(())
    }
}
