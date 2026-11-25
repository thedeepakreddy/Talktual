//! The analyzer boundary and `ce.voice.dsp`, the deterministic model-free
//! analyzer.
//!
//! `ce.voice.dsp` 1.0.0 computes the 11 built-in characteristics from
//! [`ClipFeatures`]. Each value is `Measured` when it comes from a defined
//! signal-processing method, and `Estimated` when it is a proxy:
//!
//! | Characteristic | Kind | Method | Minimum data |
//! |---|---|---|---|
//! | `pitch.median_hz` | measured | median YIN f0 of voiced frames | 20 voiced frames |
//! | `pitch.range_st` | measured | 12·log2(p90 / p10) of f0 | 20 voiced frames |
//! | `pitch.stability_st` | measured | median absolute f0 change between consecutive voiced frames, semitones | 10 pairs |
//! | `pitch.voiced_ratio` | measured | voiced / active frames | 1 active frame |
//! | `energy.mean_dbfs` | measured | power mean of active-frame levels | 1 active frame |
//! | `energy.range_db` | measured | p90 − p10 of active-frame levels | 10 active frames |
//! | `spectral.centroid_hz` | measured | mean centroid (50 Hz – min(8 kHz, Nyquist)) of voiced frames | 10 voiced frames |
//! | `spectral.tilt_db_per_octave` | measured | least-squares slope of the long-term average spectrum (dB vs log2 f), 100 Hz – min(5 kHz, Nyquist) | 10 active frames |
//! | `spectral.rolloff_hz` | measured | 85 % energy point of the long-term average spectrum above 50 Hz | 10 active frames |
//! | `quality.hnr_db` | estimated (0.5) | median of 10·log10(r / (1 − r)), r = normalized autocorrelation at the YIN period | 20 voiced frames; clipping ≤ 1 % |
//! | `prosody.energy_peak_rate_per_s` | estimated (0.3) | energy-envelope peaks (≥ 3 dB prominence, ≥ 100 ms apart) per second of active audio: a syllable-rate **proxy**, not words | 1 s active |
//!
//! "Measured" means "computed by the stated method". Accuracy on real speech
//! is **not validated** in Phase 8.2: the evidence is synthetic only. No
//! sensitive or subjective attribute is produced, and no descriptive labels.

use ce_core::CeError;
use ce_core::privacy::ConsentPurpose;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::{
    Characteristic, CharacteristicId, CharacteristicUnit, CharacteristicValue, Confidence,
    ImplementationKind, InputQuality, MeasurementConditions, ResourceRequirements,
    UnavailableReason, VOICE_SCHEMA_VERSION, VoiceCapabilities, VoiceCharacterization,
    VoiceLocality, VoiceOperation, VoiceProvenance,
};

use crate::clip::{Budget, Interrupt, MonoClip};
use crate::features::{ClipFeatures, percentile};
use crate::quality::{HNR_CLIPPED_RATIO, hnr_db, power_mean_db};

/// Everything an analyzer may use.
#[derive(Debug)]
pub struct AnalysisInputs<'a> {
    /// The clip (biometric).
    pub clip: &'a MonoClip,
    /// DSP frame features (computed once by the pipeline).
    pub features: &'a ClipFeatures,
    /// Quality assessment.
    pub quality: &'a InputQuality,
    /// Settings fingerprint for provenance.
    pub config_fingerprint: &'a str,
}

/// Why an analyzer produced nothing.
#[derive(Debug)]
pub enum AnalyzerError {
    /// Interrupted (cancel or deadline).
    Interrupted(Interrupt),
    /// Failed.
    Failed(CeError),
}

/// A replaceable voice analyzer.
pub trait VoiceAnalyzer: Send {
    /// Declared capabilities (must validate).
    fn capabilities(&self) -> VoiceCapabilities;
    /// Analyze; the pipeline validates the output.
    fn analyze(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        budget: &Budget,
    ) -> Result<VoiceCharacterization, AnalyzerError>;
}

/// Adapter id.
pub const DSP_ANALYZER_ID: &str = "ce.voice.dsp";
/// Adapter version (bump on any method or threshold change).
pub const DSP_ANALYZER_VERSION: &str = "1.0.0";

/// The deterministic DSP analyzer.
#[derive(Debug, Default, Clone, Copy)]
pub struct DspAnalyzer;

/// Least voiced frames for pitch, HNR and the representation.
pub const MIN_VOICED: usize = 20;
const MIN_PAIRS: usize = 10;
/// Least active frames for energy and spectral measures.
pub const MIN_ACTIVE: usize = 10;
/// Spectral tilt regression range, low end, Hz.
pub const TILT_LO_HZ: f32 = 100.0;
/// Spectral tilt regression range, high end (or Nyquist), Hz.
pub const TILT_HI_HZ: f32 = 5_000.0;

fn id(s: &str) -> CharacteristicId {
    // Built-in ids are valid by construction (tested).
    CharacteristicId::parse(s)
        .unwrap_or_else(|_| unreachable!("built-in characteristic id {s} is valid"))
}

fn measured(value: f64, unit: CharacteristicUnit) -> CharacteristicValue {
    if value.is_finite() {
        CharacteristicValue::Measured { value, unit }
    } else {
        CharacteristicValue::Unavailable {
            reason: UnavailableReason::AnalyzerFailed,
        }
    }
}

fn estimated(value: f64, unit: CharacteristicUnit, confidence: f32) -> CharacteristicValue {
    if value.is_finite() {
        CharacteristicValue::Estimated {
            value,
            unit,
            confidence: Confidence::heuristic(confidence),
        }
    } else {
        CharacteristicValue::Unavailable {
            reason: UnavailableReason::AnalyzerFailed,
        }
    }
}

const fn unavailable(reason: UnavailableReason) -> CharacteristicValue {
    CharacteristicValue::Unavailable { reason }
}

/// Least-squares slope of y on x.
fn slope(points: &[(f64, f64)]) -> Option<f64> {
    let n = points.len() as f64;
    if points.len() < 2 {
        return None;
    }
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    (sxx > 1e-12).then(|| sxy / sxx)
}

/// Spectral tilt of the long-term spectrum, dB per octave.
pub fn ltas_tilt(f: &ClipFeatures) -> Option<f64> {
    let hi = TILT_HI_HZ.min(f.sample_rate as f32 / 2.0);
    let pts: Vec<(f64, f64)> = (1..f.ltas.len())
        .filter_map(|k| {
            let hz = f.bin_hz(k);
            ((TILT_LO_HZ..=hi).contains(&hz) && f.ltas[k] > 0.0)
                .then(|| (f64::from(hz).log2(), 10.0 * f.ltas[k].max(1e-20).log10()))
        })
        .collect();
    slope(&pts)
}

/// 85 % roll-off of the long-term spectrum above 50 Hz, Hz.
pub fn ltas_rolloff(f: &ClipFeatures) -> Option<f64> {
    let start = (1..f.ltas.len()).find(|k| f.bin_hz(*k) >= 50.0)?;
    let total: f64 = f.ltas[start..].iter().sum();
    if total <= 0.0 {
        return None;
    }
    let mut acc = 0.0;
    for k in start..f.ltas.len() {
        acc += f.ltas[k];
        if acc >= 0.85 * total {
            return Some(f64::from(f.bin_hz(k)));
        }
    }
    None
}

/// Energy-envelope peak rate per second of active audio (proxy).
pub fn energy_peak_rate(f: &ClipFeatures) -> Option<f64> {
    let active_s = f64::from(f.active_ms()) / 1_000.0;
    if active_s < 1.0 {
        return None;
    }
    let lv: Vec<f32> = f
        .frames
        .iter()
        .map(|fr| if fr.active { fr.level_db } else { f.floor_db })
        .collect();
    let n = lv.len();
    let smooth: Vec<f32> = (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(2), (i + 3).min(n));
            lv[a..b].iter().sum::<f32>() / (b - a) as f32
        })
        .collect();
    let sep = (100.0 / f.hop_ms()).round().max(1.0) as usize;
    let around = 3 * sep;
    let mut peaks = 0u32;
    let mut last: Option<usize> = None;
    for i in 1..n.saturating_sub(1) {
        if !f.frames[i].active {
            continue;
        }
        let (a, b) = (i.saturating_sub(sep), (i + sep + 1).min(n));
        if smooth[a..b].iter().any(|v| *v > smooth[i]) {
            continue;
        }
        let (c, d) = (i.saturating_sub(around), (i + around + 1).min(n));
        let left = smooth[c..=i].iter().copied().fold(f32::MAX, f32::min);
        let right = smooth[i..d].iter().copied().fold(f32::MAX, f32::min);
        if smooth[i] - left.max(right) < 3.0 {
            continue;
        }
        if last.is_some_and(|l| i - l < sep) {
            continue;
        }
        peaks += 1;
        last = Some(i);
    }
    Some(f64::from(peaks) / active_s)
}

/// Compute every built-in characteristic.
pub fn characteristics(
    inputs: &AnalysisInputs<'_>,
    budget: &Budget,
) -> Result<Vec<Characteristic>, Interrupt> {
    let f = inputs.features;
    budget.check()?;
    let conditions = MeasurementConditions {
        speech_ms: inputs.quality.speech_ms,
        sample_rate: f.sample_rate,
        snr_db: inputs.quality.snr_db,
    };
    let f0: Vec<f32> = f.voiced().filter_map(|fr| fr.f0_hz).collect();
    let voiced_n = f0.len();
    let active: Vec<f32> = f.active().map(|fr| fr.level_db).collect();
    let insufficient = unavailable(UnavailableReason::InsufficientSpeech);
    let st = |a: f32, b: f32| 12.0 * f64::from(a / b).log2();

    let pitch_median = if voiced_n >= MIN_VOICED {
        measured(f64::from(percentile(&f0, 0.5)), CharacteristicUnit::Hz)
    } else {
        insufficient.clone()
    };
    let pitch_range = if voiced_n >= MIN_VOICED {
        measured(
            st(percentile(&f0, 0.9), percentile(&f0, 0.1)),
            CharacteristicUnit::Semitones,
        )
    } else {
        insufficient.clone()
    };
    let pairs: Vec<f32> = f
        .frames
        .windows(2)
        .filter_map(|w| match (w[0].f0_hz, w[1].f0_hz) {
            (Some(a), Some(b)) => Some(st(b, a).abs() as f32),
            _ => None,
        })
        .collect();
    let stability = if pairs.len() >= MIN_PAIRS {
        measured(
            f64::from(percentile(&pairs, 0.5)),
            CharacteristicUnit::Semitones,
        )
    } else {
        insufficient.clone()
    };
    let voiced_ratio = if active.is_empty() {
        insufficient.clone()
    } else {
        measured(
            voiced_n as f64 / active.len() as f64,
            CharacteristicUnit::Ratio,
        )
    };
    let energy_mean = match power_mean_db(active.iter().copied()) {
        Some(v) => measured(f64::from(v), CharacteristicUnit::Dbfs),
        None => insufficient.clone(),
    };
    let energy_range = if active.len() >= MIN_ACTIVE {
        measured(
            f64::from(percentile(&active, 0.9) - percentile(&active, 0.1)),
            CharacteristicUnit::Db,
        )
    } else {
        insufficient.clone()
    };
    budget.check()?;
    let centroids: Vec<f64> = f.voiced().map(|fr| f64::from(fr.centroid_hz)).collect();
    let centroid = if centroids.len() >= MIN_ACTIVE {
        measured(
            centroids.iter().sum::<f64>() / centroids.len() as f64,
            CharacteristicUnit::Hz,
        )
    } else {
        insufficient.clone()
    };
    let enough_ltas = f.ltas_frames as usize >= MIN_ACTIVE;
    let tilt = match ltas_tilt(f).filter(|_| enough_ltas) {
        Some(v) => measured(v, CharacteristicUnit::DbPerOctave),
        None => insufficient.clone(),
    };
    let rolloff = match ltas_rolloff(f).filter(|_| enough_ltas) {
        Some(v) => measured(v, CharacteristicUnit::Hz),
        None => insufficient.clone(),
    };
    let hnr = if inputs.quality.clipped_ratio > HNR_CLIPPED_RATIO {
        unavailable(UnavailableReason::Clipped)
    } else if voiced_n >= MIN_VOICED {
        let v: Vec<f32> = f.voiced().map(|fr| hnr_db(fr.periodicity)).collect();
        estimated(f64::from(percentile(&v, 0.5)), CharacteristicUnit::Db, 0.5)
    } else {
        insufficient.clone()
    };
    let rate = match energy_peak_rate(f) {
        Some(v) => estimated(v, CharacteristicUnit::PerSecond, 0.3),
        None => insufficient,
    };
    let values = [
        (builtin::PITCH_MEDIAN_HZ, pitch_median),
        (builtin::PITCH_RANGE_ST, pitch_range),
        (builtin::PITCH_STABILITY_ST, stability),
        (builtin::VOICED_RATIO, voiced_ratio),
        (builtin::ENERGY_MEAN_DBFS, energy_mean),
        (builtin::ENERGY_RANGE_DB, energy_range),
        (builtin::SPECTRAL_CENTROID_HZ, centroid),
        (builtin::SPECTRAL_TILT_DB_OCT, tilt),
        (builtin::SPECTRAL_ROLLOFF_HZ, rolloff),
        (builtin::HNR_DB, hnr),
        (builtin::RATE_PROXY_PER_S, rate),
    ];
    Ok(values
        .into_iter()
        .map(|(i, value)| Characteristic {
            id: id(i),
            value,
            conditions,
        })
        .collect())
}

impl DspAnalyzer {
    /// Static capabilities.
    pub fn describe() -> VoiceCapabilities {
        VoiceCapabilities {
            adapter: DSP_ANALYZER_ID.into(),
            version: DSP_ANALYZER_VERSION.into(),
            implementation: ImplementationKind::Dsp,
            locality: VoiceLocality::InProcess,
            deterministic: true,
            operations: [VoiceOperation::Analyze, VoiceOperation::Characterize]
                .into_iter()
                .collect(),
            characteristics: builtin::ALL.iter().map(|s| id(s)).collect(),
            representation_kinds: Vec::new(),
            comparison_methods: Vec::new(),
            creation_modes: Vec::new(),
            adaptation_kinds: Vec::new(),
            languages: Vec::new(),
            input_sample_rates: Vec::new(),
            output_formats: Vec::new(),
            streaming: false,
            offline: true,
            resources: ResourceRequirements::default(),
            consent_requirements: vec![ConsentPurpose::VoiceProfile],
        }
    }
}

impl VoiceAnalyzer for DspAnalyzer {
    fn capabilities(&self) -> VoiceCapabilities {
        Self::describe()
    }

    fn analyze(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        budget: &Budget,
    ) -> Result<VoiceCharacterization, AnalyzerError> {
        let characteristics =
            characteristics(inputs, budget).map_err(AnalyzerError::Interrupted)?;
        Ok(VoiceCharacterization {
            schema_version: VOICE_SCHEMA_VERSION,
            characteristics,
            labels: Vec::new(),
            provenance: VoiceProvenance {
                adapter: DSP_ANALYZER_ID.into(),
                version: DSP_ANALYZER_VERSION.into(),
                implementation: ImplementationKind::Dsp,
                locality: VoiceLocality::InProcess,
                config_fingerprint: inputs.config_fingerprint.to_string(),
            },
        })
    }
}
