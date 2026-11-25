//! `ce.voice.stats` — a statistical **acoustic** representation
//! (deterministic DSP).
//!
//! **What it is.** A 32-value summary of the clip's long-term spectral shape
//! and pitch and energy statistics, L2-normalized:
//! * values 0–23: log-spaced band levels of the long-term average spectrum,
//!   100–7600 Hz. They are dB relative to the band mean, so they describe
//!   spectral shape and do not depend on the recording level. Each is
//!   divided by 10.
//! * values 24–26: log2(f0 / 100 Hz) at the p10, median and p90 of the f0
//!   distribution;
//! * value 27: the voiced ratio;
//! * value 28: the energy range / 20 dB;
//! * value 29: the spectral centroid / 4 kHz;
//! * value 30: the spectral tilt / 10 dB per octave;
//! * value 31: the median HNR estimate / 20 dB.
//!
//! The scalings are fixed heuristics that put the groups on similar scales.
//! They are not learned weights.
//!
//! **What it is not.** It is not a speaker embedding and not an identity
//! feature. Two recordings of different people can be close, and two
//! recordings of one person in different rooms can be far apart. Its kind
//! is `acoustic_statistics`, never `identity_embedding`.
//!
//! **Requirements.** 16 kHz or more (the bands extend to 7.6 kHz), at least
//! 20 voiced frames and 10 active frames. Otherwise extraction is refused.
//! Nothing is zero-filled.
//!
//! **Biometric.** The values are biometric data (`DataClass::Biometric`).

use ce_core::CeError;
use ce_core::ids::RepresentationId;
use ce_core::privacy::{ConsentPurpose, DataClass};
use ce_core::voice::common::codes;
use ce_core::voice::{
    ImplementationKind, Normalization, RepresentationKind, RepresentationMeta,
    ResourceRequirements, VOICE_SCHEMA_VERSION, VoiceCapabilities, VoiceLocality, VoiceOperation,
    VoiceProvenance, VoiceRepresentation,
};

use crate::analyzer::{AnalysisInputs, ltas_tilt};
use crate::features::percentile;
use crate::quality::median_hnr;

/// Adapter id.
pub const STATS_REPRESENTER_ID: &str = "ce.voice.stats";
/// Adapter version (bump on any change to the vector definition).
pub const STATS_REPRESENTER_VERSION: &str = "1.0.0";
/// Dimensions.
pub const STATS_DIMS: usize = 32;
/// Spectral bands.
pub const STATS_BANDS: usize = 24;
/// Lowest sample rate accepted.
pub const STATS_MIN_RATE: u32 = 16_000;

/// A replaceable representation extractor.
pub trait Representer: Send {
    /// Declared capabilities.
    fn capabilities(&self) -> VoiceCapabilities;
    /// Extract one representation.
    fn extract(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        id: RepresentationId,
    ) -> Result<VoiceRepresentation, CeError>;
}

/// The statistical acoustic representer.
#[derive(Debug, Default, Clone, Copy)]
pub struct StatsRepresenter;

fn refuse(msg: &'static str) -> CeError {
    CeError::invalid_input(codes::REPRESENTATION_INVALID, msg)
}

impl StatsRepresenter {
    /// Static capabilities.
    pub fn describe() -> VoiceCapabilities {
        VoiceCapabilities {
            adapter: STATS_REPRESENTER_ID.into(),
            version: STATS_REPRESENTER_VERSION.into(),
            implementation: ImplementationKind::Dsp,
            locality: VoiceLocality::InProcess,
            deterministic: true,
            operations: [VoiceOperation::ExtractRepresentation]
                .into_iter()
                .collect(),
            characteristics: Vec::new(),
            representation_kinds: vec![RepresentationKind::AcousticStatistics],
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

impl Representer for StatsRepresenter {
    fn capabilities(&self) -> VoiceCapabilities {
        Self::describe()
    }

    fn extract(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        id: RepresentationId,
    ) -> Result<VoiceRepresentation, CeError> {
        let f = inputs.features;
        if f.sample_rate < STATS_MIN_RATE {
            return Err(refuse("acoustic statistics need 16 kHz or more"));
        }
        let f0: Vec<f32> = f.voiced().filter_map(|fr| fr.f0_hz).collect();
        let active: Vec<f32> = f.active().map(|fr| fr.level_db).collect();
        if f0.len() < 20 || active.len() < 10 || f.ltas_frames < 10 {
            return Err(refuse(
                "too little voiced speech for an acoustic representation",
            ));
        }
        // Log-spaced bands 100–7600 Hz.
        let (lo, hi) = (100.0f64.ln(), 7_600.0f64.ln());
        let mut bands = [0.0f64; STATS_BANDS];
        for (b, slot) in bands.iter_mut().enumerate() {
            let a = (lo + (hi - lo) * b as f64 / STATS_BANDS as f64).exp();
            let z = (lo + (hi - lo) * (b + 1) as f64 / STATS_BANDS as f64).exp();
            let (mut sum, mut n) = (0.0f64, 0u32);
            for k in 1..f.ltas.len() {
                let hz = f64::from(f.bin_hz(k));
                if hz >= a && hz < z {
                    sum += f.ltas[k];
                    n += 1;
                }
            }
            // A band narrower than one bin takes the nearest bin.
            if n == 0 {
                let k = ((a * f.frame_len as f64 / f64::from(f.sample_rate)).round() as usize)
                    .clamp(1, f.ltas.len() - 1);
                sum = f.ltas[k];
                n = 1;
            }
            *slot = 10.0 * (sum / f64::from(n)).max(1e-20).log10();
        }
        let mean = bands.iter().sum::<f64>() / STATS_BANDS as f64;
        let mut v: Vec<f64> = bands.iter().map(|b| (b - mean) / 10.0).collect();
        let l2 = |hz: f32| f64::from(hz / 100.0).log2();
        v.push(l2(percentile(&f0, 0.1)));
        v.push(l2(percentile(&f0, 0.5)));
        v.push(l2(percentile(&f0, 0.9)));
        let active_n = active.len() as f64;
        v.push(f0.len() as f64 / active_n);
        v.push(f64::from(percentile(&active, 0.9) - percentile(&active, 0.1)) / 20.0);
        let centroids: Vec<f64> = f.voiced().map(|fr| f64::from(fr.centroid_hz)).collect();
        v.push(centroids.iter().sum::<f64>() / centroids.len().max(1) as f64 / 4_000.0);
        v.push(ltas_tilt(f).unwrap_or(0.0) / 10.0);
        v.push(f64::from(median_hnr(f).unwrap_or(0.0)) / 20.0);
        let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        if !norm.is_finite() || norm <= 1e-12 || v.iter().any(|x| !x.is_finite()) {
            return Err(refuse("acoustic representation is degenerate"));
        }
        let values: Vec<f32> = v.iter().map(|x| (x / norm) as f32).collect();
        Ok(VoiceRepresentation {
            id,
            meta: RepresentationMeta {
                schema_version: VOICE_SCHEMA_VERSION,
                kind: RepresentationKind::AcousticStatistics,
                dims: STATS_DIMS as u32,
                normalization: Normalization::L2,
                provenance: VoiceProvenance {
                    adapter: STATS_REPRESENTER_ID.into(),
                    version: STATS_REPRESENTER_VERSION.into(),
                    implementation: ImplementationKind::Dsp,
                    locality: VoiceLocality::InProcess,
                    config_fingerprint: inputs.config_fingerprint.to_string(),
                },
                source_speech_ms: inputs.quality.speech_ms,
                quality: None,
                data_class: DataClass::Biometric,
            },
            values,
        })
    }
}
