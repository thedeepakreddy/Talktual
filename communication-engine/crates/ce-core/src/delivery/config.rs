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

/// Engine-wide speech delivery settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeliverySettings {
    /// Speech outputs open at once across the engine (1..=256). Each uses
    /// two threads while it runs. Default 8.
    pub max_outputs: u32,
}

impl Default for DeliverySettings {
    fn default() -> Self {
        Self { max_outputs: 8 }
    }
}

impl DeliverySettings {
    /// Validate.
    ///
    /// # Errors
    /// `config.delivery_invalid` if `max_outputs` is out of range.
    pub fn validate(&self) -> Result<(), CeError> {
        if (1..=256).contains(&self.max_outputs) {
            Ok(())
        } else {
            Err(CeError::invalid_config(
                "config.delivery_invalid",
                "delivery configuration value is invalid",
            )
            .with_context("field", "max_outputs")
            .with_context("allowed", "1..=256"))
        }
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn delivery_settings_are_bounded() {
        assert_eq!(DeliverySettings::default().max_outputs, 8);
        assert!(DeliverySettings::default().validate().is_ok());
        for ok in [1, 64, 256] {
            assert!(
                DeliverySettings { max_outputs: ok }.validate().is_ok(),
                "{ok}"
            );
        }
        for bad in [0, 257, u32::MAX] {
            let e = DeliverySettings { max_outputs: bad }
                .validate()
                .unwrap_err();
            assert_eq!(e.code(), "config.delivery_invalid", "{bad}");
        }
    }

    #[test]
    fn delivery_settings_parse_with_defaults_and_refuse_unknown_fields() {
        let d: DeliverySettings = serde_json::from_str("{}").unwrap();
        assert_eq!(d.max_outputs, 8);
        let d: DeliverySettings = serde_json::from_str(r#"{"max_outputs":64}"#).unwrap();
        assert_eq!(d.max_outputs, 64);
        assert!(serde_json::from_str::<DeliverySettings>(r#"{"max":64}"#).is_err());
        assert!(serde_json::from_str::<DeliverySettings>(r#"{"max_outputs":-1}"#).is_err());
    }
}
