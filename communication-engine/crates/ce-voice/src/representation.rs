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
    ExtractorSpec, ImplementationKind, Normalization, RepresentationKind, RepresentationMeta,
    ResourceRequirements, SourceFormat, VOICE_SCHEMA_VERSION, VoiceCapabilities, VoiceLocality,
    VoiceOperation, VoiceProvenance, VoiceRepresentation,
};

use crate::analyzer::{AnalysisInputs, MIN_ACTIVE, MIN_VOICED, ltas_tilt};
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
/// Lowest band edge, Hz.
pub const STATS_BAND_LO_HZ: f64 = 100.0;
/// Highest band edge, Hz.
pub const STATS_BAND_HI_HZ: f64 = 7_600.0;
/// Band level scale, dB.
pub const STATS_BAND_SCALE_DB: f64 = 10.0;
/// f0 reference for log2(f0 / ref), Hz.
pub const STATS_F0_REF_HZ: f32 = 100.0;
/// f0 percentiles summarized.
pub const STATS_F0_PERCENTILES: [f32; 3] = [0.1, 0.5, 0.9];
/// Energy range scale, dB.
pub const STATS_ENERGY_SCALE_DB: f64 = 20.0;
/// Centroid scale, Hz.
pub const STATS_CENTROID_SCALE_HZ: f64 = 4_000.0;
/// Tilt scale, dB per octave.
pub const STATS_TILT_SCALE: f64 = 10.0;
/// HNR scale, dB.
pub const STATS_HNR_SCALE_DB: f64 = 20.0;

/// Every parameter that changes the values of a `ce.voice.stats`
/// representation, and nothing else (Phase 8.3).
///
/// **Included.** Parameters that change which frames contribute or what
/// each value is:
/// * framing: hop, frame-length rule, Hann window, mono mix by mean;
/// * pitch: f0 search range, YIN threshold, voicing limit;
/// * activity gate: absolute floor, floor margin, stationary cap, dynamic
///   range rule, floor percentile;
/// * spectral: centroid and tilt ranges;
/// * HNR clamps;
/// * representation: band count and edges, scalings, f0 reference and
///   percentiles.
///
/// **Excluded**, because they do not change any value:
/// * all of [`ce_core::voice::VoiceSettings`]: queue sizes, worker limits,
///   deadlines, result lifetimes, profile and grant limits, the locality
///   policy, and input limits, which only accept or refuse a clip;
/// * the eligibility minima (`MIN_VOICED`, `MIN_ACTIVE`, `STATS_MIN_RATE`),
///   which only decide whether a representation is produced;
/// * the clipping level, which affects quality flags only;
/// * dimensions and normalization, which are compared separately by
///   `compatibility`.
///
/// **Not a setting, and not covered.** The input sample rate. It changes
/// the frame length and spectral resolution. Whether to treat it as an
/// extraction condition is an open question recorded in
/// `phase-8-progress.md`.
///
/// **Versioning.** The canonical form starts with
/// `ce.voice.stats.extraction.v1`. Any change to the included parameters
/// changes the fingerprint (pinned in tests); a change to the form bumps
/// `v1`. The fingerprint is FNV-1a 64 (non-cryptographic): it separates
/// configurations and is no protection against forgery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatsExtractionConfig {
    /// Hop, ms.
    pub hop_ms: u32,
    /// Least frame duration, ms (frames are the next power of two).
    pub frame_min_ms: u32,
    /// f0 search range, Hz.
    pub f0_range_hz: (f32, f32),
    /// YIN absolute threshold.
    pub yin_threshold: f32,
    /// Voicing limit on the YIN minimum.
    pub voiced_max_cmndf: f32,
    /// Absolute activity floor, dBFS.
    pub active_min_dbfs: f32,
    /// Activity margin above the noise floor, dB.
    pub active_floor_margin_db: f32,
    /// Stationary-clip cap below the loudest frame, dB.
    pub active_below_max_db: f32,
    /// Least dynamic range for a floor-relative threshold, dB.
    pub min_dynamic_range_db: f32,
    /// Noise-floor percentile.
    pub floor_percentile: f32,
    /// Spectral centroid range, Hz.
    pub centroid_range_hz: (f32, f32),
    /// Spectral tilt regression range, Hz.
    pub tilt_range_hz: (f32, f32),
    /// HNR autocorrelation clamps.
    pub hnr_r_clamp: (f32, f32),
    /// Spectral bands.
    pub bands: usize,
    /// Band edges, Hz.
    pub band_range_hz: (f64, f64),
    /// Band level scale, dB.
    pub band_scale_db: f64,
    /// f0 reference, Hz.
    pub f0_ref_hz: f32,
    /// f0 percentiles.
    pub f0_percentiles: [f32; 3],
    /// Energy range scale, dB.
    pub energy_scale_db: f64,
    /// Centroid scale, Hz.
    pub centroid_scale_hz: f64,
    /// Tilt scale, dB per octave.
    pub tilt_scale: f64,
    /// HNR scale, dB.
    pub hnr_scale_db: f64,
}

impl StatsExtractionConfig {
    /// The parameters `ce.voice.stats` 1.0.0 uses, taken from the
    /// constants the code itself uses.
    pub const CURRENT: StatsExtractionConfig = StatsExtractionConfig {
        hop_ms: crate::features::HOP_MS,
        frame_min_ms: crate::features::FRAME_MIN_MS,
        f0_range_hz: (crate::features::F0_MIN_HZ, crate::features::F0_MAX_HZ),
        yin_threshold: crate::features::YIN_THRESHOLD,
        voiced_max_cmndf: crate::features::VOICED_MAX_CMNDF,
        active_min_dbfs: crate::features::ACTIVE_MIN_DBFS,
        active_floor_margin_db: crate::features::ACTIVE_FLOOR_MARGIN_DB,
        active_below_max_db: crate::features::ACTIVE_BELOW_MAX_DB,
        min_dynamic_range_db: crate::features::MIN_DYNAMIC_RANGE_DB,
        floor_percentile: crate::features::FLOOR_PERCENTILE,
        centroid_range_hz: (
            crate::features::CENTROID_LO_HZ,
            crate::features::CENTROID_HI_HZ,
        ),
        tilt_range_hz: (crate::analyzer::TILT_LO_HZ, crate::analyzer::TILT_HI_HZ),
        hnr_r_clamp: (crate::quality::HNR_R_MIN, crate::quality::HNR_R_MAX),
        bands: STATS_BANDS,
        band_range_hz: (STATS_BAND_LO_HZ, STATS_BAND_HI_HZ),
        band_scale_db: STATS_BAND_SCALE_DB,
        f0_ref_hz: STATS_F0_REF_HZ,
        f0_percentiles: STATS_F0_PERCENTILES,
        energy_scale_db: STATS_ENERGY_SCALE_DB,
        centroid_scale_hz: STATS_CENTROID_SCALE_HZ,
        tilt_scale: STATS_TILT_SCALE,
        hnr_scale_db: STATS_HNR_SCALE_DB,
    };

    /// The canonical form: fixed field order, Rust's exact shortest
    /// round-trip float formatting, and the fixed methods (window, mix).
    pub fn canonical(&self) -> String {
        format!(
            "ce.voice.stats.extraction.v1|window=hann|fft=pow2|mix=mean|hop_ms={}|frame_min_ms={}|f0={:?}|yin={:?}|voiced_max={:?}|active_min={:?}|floor_margin={:?}|below_max={:?}|min_range={:?}|floor_pct={:?}|centroid={:?}|tilt={:?}|hnr_clamp={:?}|bands={}|band_range={:?}|band_scale={:?}|f0_ref={:?}|f0_pct={:?}|energy_scale={:?}|centroid_scale={:?}|tilt_scale={:?}|hnr_scale={:?}",
            self.hop_ms,
            self.frame_min_ms,
            self.f0_range_hz,
            self.yin_threshold,
            self.voiced_max_cmndf,
            self.active_min_dbfs,
            self.active_floor_margin_db,
            self.active_below_max_db,
            self.min_dynamic_range_db,
            self.floor_percentile,
            self.centroid_range_hz,
            self.tilt_range_hz,
            self.hnr_r_clamp,
            self.bands,
            self.band_range_hz,
            self.band_scale_db,
            self.f0_ref_hz,
            self.f0_percentiles,
            self.energy_scale_db,
            self.centroid_scale_hz,
            self.tilt_scale,
            self.hnr_scale_db,
        )
    }

    /// FNV-1a 64 of the canonical form (16 lowercase hex digits).
    pub fn fingerprint(&self) -> String {
        ce_core::voice::common::fingerprint(&self.canonical())
    }
}

/// A replaceable representation extractor.
pub trait Representer: Send {
    /// Declared capabilities.
    fn capabilities(&self) -> VoiceCapabilities;
    /// The extraction fingerprint every representation it produces carries
    /// (16 lowercase hex digits). The pipeline rejects outputs that differ.
    fn extraction_fingerprint(&self) -> String;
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
    /// The extractor descriptor comparators recognize (Phase 8.5): this
    /// exact id, version, kind, normalization, fingerprint and shape, at
    /// 16 kHz or more.
    pub fn spec() -> ExtractorSpec {
        ExtractorSpec {
            adapter: STATS_REPRESENTER_ID.into(),
            version: STATS_REPRESENTER_VERSION.into(),
            implementation: ImplementationKind::Dsp,
            kind: RepresentationKind::AcousticStatistics,
            normalization: Normalization::L2,
            extraction_fingerprint: StatsExtractionConfig::CURRENT.fingerprint(),
            dims: Some(STATS_DIMS as u32),
            min_sample_rate_hz: STATS_MIN_RATE,
        }
    }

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

    fn extraction_fingerprint(&self) -> String {
        StatsExtractionConfig::CURRENT.fingerprint()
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
        if f0.len() < MIN_VOICED
            || active.len() < MIN_ACTIVE
            || (f.ltas_frames as usize) < MIN_ACTIVE
        {
            return Err(refuse(
                "too little voiced speech for an acoustic representation",
            ));
        }
        // Log-spaced bands 100–7600 Hz.
        let (lo, hi) = (STATS_BAND_LO_HZ.ln(), STATS_BAND_HI_HZ.ln());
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
        let mut v: Vec<f64> = bands
            .iter()
            .map(|b| (b - mean) / STATS_BAND_SCALE_DB)
            .collect();
        let l2 = |hz: f32| f64::from(hz / STATS_F0_REF_HZ).log2();
        for p in STATS_F0_PERCENTILES {
            v.push(l2(percentile(&f0, p)));
        }
        let active_n = active.len() as f64;
        v.push(f0.len() as f64 / active_n);
        v.push(
            f64::from(percentile(&active, 0.9) - percentile(&active, 0.1)) / STATS_ENERGY_SCALE_DB,
        );
        let centroids: Vec<f64> = f.voiced().map(|fr| f64::from(fr.centroid_hz)).collect();
        v.push(
            centroids.iter().sum::<f64>() / centroids.len().max(1) as f64 / STATS_CENTROID_SCALE_HZ,
        );
        v.push(ltas_tilt(f).unwrap_or(0.0) / STATS_TILT_SCALE);
        v.push(f64::from(median_hnr(f).unwrap_or(0.0)) / STATS_HNR_SCALE_DB);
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
                extraction_fingerprint: StatsExtractionConfig::CURRENT.fingerprint(),
                source: Some(SourceFormat::of_clip(&inputs.clip.format)),
            },
            values,
        })
    }
}
