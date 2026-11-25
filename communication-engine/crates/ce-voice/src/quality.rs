//! Input quality assessment for voice analysis (heuristic, documented
//! thresholds; validated on synthetic signals only).
//!
//! | Issue | Rule | Effect |
//! |---|---|---|
//! | `silence` | loudest frame below −60 dBFS | unusable |
//! | `insufficient_speech` | active < `min_speech_ms`, or voiced < `min_speech_ms / 4` | unusable |
//! | `noisy` | SNR (active vs inactive frames) < 15 dB when ≥ 5 % of frames are inactive, or median harmonic-to-noise estimate < 5 dB | marginal |
//! | `clipping` | > 0.1 % of samples at \|x\| ≥ 0.999 | marginal |
//! | `low_sample_rate` | below 16 kHz | marginal |

use ce_audio_intel::dsp::power_db;
use ce_core::voice::{InputQuality, QualityIssue, QualityVerdict, VoiceInputLimits};

use crate::clip::MonoClip;
use crate::features::{ClipFeatures, percentile};

/// Loudest frame below this → silence, dBFS.
pub const SILENCE_MAX_DBFS: f32 = -60.0;
/// SNR below this → noisy, dB.
pub const NOISY_SNR_DB: f32 = 15.0;
/// Median HNR estimate below this → noisy, dB.
pub const NOISY_HNR_DB: f32 = 5.0;
/// Share of clipped samples above this → clipping.
pub const CLIPPING_RATIO: f32 = 0.001;
/// Share of clipped samples above this makes HNR unavailable.
pub const HNR_CLIPPED_RATIO: f32 = 0.01;
/// Below this sample rate spectral measures are limited.
pub const MIN_FULL_BAND_RATE: u32 = 16_000;
/// Least share of inactive frames for an SNR estimate.
pub const SNR_MIN_INACTIVE_SHARE: f32 = 0.05;

/// Power mean of levels in dB (mean of linear power, back to dB).
pub fn power_mean_db(levels: impl Iterator<Item = f32>) -> Option<f32> {
    let (mut sum, mut n) = (0.0f64, 0u32);
    for l in levels {
        sum += 10f64.powf(f64::from(l) / 10.0);
        n += 1;
    }
    (n > 0).then(|| power_db((sum / f64::from(n)) as f32))
}

/// Lower clamp of the normalized autocorrelation for HNR.
pub const HNR_R_MIN: f32 = 0.001;
/// Upper clamp (caps the HNR estimate at about 30 dB).
pub const HNR_R_MAX: f32 = 0.999;

/// HNR (dB) from a normalized autocorrelation at the period.
pub fn hnr_db(periodicity: f32) -> f32 {
    let r = periodicity.clamp(HNR_R_MIN, HNR_R_MAX);
    10.0 * (r / (1.0 - r)).log10()
}

/// Median HNR of voiced frames, if any.
pub fn median_hnr(features: &ClipFeatures) -> Option<f32> {
    let v: Vec<f32> = features.voiced().map(|f| hnr_db(f.periodicity)).collect();
    (!v.is_empty()).then(|| percentile(&v, 0.5))
}

/// Assess input quality.
pub fn assess(clip: &MonoClip, features: &ClipFeatures, limits: &VoiceInputLimits) -> InputQuality {
    let mut issues = Vec::new();
    let total_ms = clip.format.duration_ms;
    let active_ms = features.active_ms().min(total_ms);
    let voiced_ms = features.voiced_ms();
    let clipped_ratio = if clip.total_samples > 0 {
        (clip.clipped_samples as f64 / clip.total_samples as f64) as f32
    } else {
        0.0
    };
    let silent = features.frames.is_empty() || features.max_db < SILENCE_MAX_DBFS;
    if silent {
        issues.push(QualityIssue::Silence);
    }
    if active_ms < limits.min_speech_ms || voiced_ms < limits.min_speech_ms / 4 {
        issues.push(QualityIssue::InsufficientSpeech);
    }
    let n = features.frames.len();
    let inactive = features.frames.iter().filter(|f| !f.active).count();
    let snr_db = if n > 0 && inactive as f32 >= SNR_MIN_INACTIVE_SHARE * n as f32 && inactive < n {
        let s = power_mean_db(features.active().map(|f| f.level_db));
        let nz = power_mean_db(
            features
                .frames
                .iter()
                .filter(|f| !f.active)
                .map(|f| f.level_db),
        );
        match (s, nz) {
            (Some(s), Some(nz)) => Some(s - nz),
            _ => None,
        }
    } else {
        None
    };
    let noisy_snr = snr_db.is_some_and(|s| s < NOISY_SNR_DB);
    let noisy_hnr = median_hnr(features).is_some_and(|h| h < NOISY_HNR_DB);
    if !silent && (noisy_snr || noisy_hnr) {
        issues.push(QualityIssue::Noisy);
    }
    if clipped_ratio > CLIPPING_RATIO {
        issues.push(QualityIssue::Clipping);
    }
    if clip.format.sample_rate < MIN_FULL_BAND_RATE {
        issues.push(QualityIssue::LowSampleRate);
    }
    issues.sort();
    issues.dedup();
    let verdict = if issues.contains(&QualityIssue::Silence)
        || issues.contains(&QualityIssue::InsufficientSpeech)
    {
        QualityVerdict::Unusable
    } else if issues.is_empty() {
        QualityVerdict::Usable
    } else {
        QualityVerdict::Marginal
    };
    InputQuality {
        verdict,
        issues,
        speech_ms: active_ms,
        total_ms,
        snr_db: snr_db.filter(|s| s.is_finite()),
        clipped_ratio,
    }
}
