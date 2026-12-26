//! The voice analysis pipeline (synchronous, bounded, cancellable).
//!
//! 1. **Input validation**: the Phase 8.1 contract (`AnalysisRequest::validate`)
//!    and the mix to mono. Malformed input returns `Err`.
//! 2. **Capability check**: the analyzer's declaration validates, the
//!    requested analyzer id matches, requested representation kinds have a
//!    representer, and requested characteristic ids are known (an unknown
//!    id is reported as missing, never invented).
//! 3. **Feature extraction**: shared DSP frame features (budget checked per
//!    frame).
//! 4. **Quality assessment and eligibility**: unusable input yields
//!    `Rejected { unusable_input }` with the quality report and no
//!    characterization.
//! 5. **Analyzer execution** under the budget.
//! 6. **Output validation**: the characterization contract, provenance
//!    naming the analyzer, only declared characteristics. A violation yields
//!    `Rejected { invalid_analyzer_output }`: failure never becomes
//!    success.
//! 7. **Assembly**: filtered to the requested characteristics. Requested
//!    but unsupported ones are reported as `Partial { missing }`.
//! 8. **Representations** (optional): each extraction is validated against
//!    the contract and the dimension limit, and must match the representer's
//!    declared adapter id, version, implementation kind and extraction
//!    fingerprint, and carry the clip's actual source format (Phase 8.5).
//!    A failure is reported per kind, never zero-filled.
//! 9. **Diagnostics**: operational counts and timings only.
//!
//! **Interruption.** Cancellation → `Rejected { cancelled }`; deadline →
//! `Rejected { deadline_exceeded }`. No result is computed from a
//! truncated clip. **Authorization** (grants, session consent) is not
//! decided here. The planned runtime job service that would enforce it
//! around a job does not exist (D5 deferred). A host calling the pipeline
//! directly must enforce consent itself. Only [`crate::VoiceLifecycle`]
//! operations enforce grants. This module never logs, stores or emits
//! audio or values.

use std::time::Instant;

use ce_core::CeError;
use ce_core::ids::{IdGenerator, RepresentationId, VoiceAnalysisId};
use ce_core::time::MonotonicTime;
use ce_core::voice::common::codes;
use ce_core::voice::{
    AnalysisRequest, AnalysisStatus, CharacteristicId, CharacteristicValue, QualityVerdict,
    RejectionReason, RepresentationKind, SourceFormat, VOICE_SCHEMA_VERSION, VoiceAnalysis,
    VoiceCharacterization, VoiceRepresentation, VoiceSettings,
};

use crate::analyzer::{AnalysisInputs, AnalyzerError, VoiceAnalyzer};
use crate::clip::{Budget, Interrupt, MonoClip};
use crate::features;
use crate::quality;
use crate::representation::Representer;

/// Operational diagnostics (no audio, no values).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnalysisDiagnostics {
    /// Frames analysed.
    pub frames: u32,
    /// Active frames.
    pub active_frames: u32,
    /// Voiced frames.
    pub voiced_frames: u32,
    /// Frame length (FFT size).
    pub frame_len: u32,
    /// Feature extraction time, µs.
    pub features_us: u64,
    /// Analyzer time, µs.
    pub analyzer_us: u64,
    /// Representation time, µs.
    pub representation_us: u64,
    /// Whether the analyzer output was rejected.
    pub invalid_output: bool,
    /// Representation kinds that failed, with error codes.
    pub representation_failures: Vec<(RepresentationKind, String)>,
}

/// The pipeline's output.
#[derive(Debug)]
pub struct AnalysisReport {
    /// Analysis result (no audio).
    pub analysis: VoiceAnalysis,
    /// Representations extracted (biometric; returned only to the
    /// authorized caller).
    pub representations: Vec<VoiceRepresentation>,
    /// Diagnostics.
    pub diagnostics: AnalysisDiagnostics,
}

/// The pipeline: one analyzer plus representers.
pub struct AnalysisPipeline {
    settings: VoiceSettings,
    analyzer: Box<dyn VoiceAnalyzer>,
    representers: Vec<Box<dyn Representer>>,
}

impl std::fmt::Debug for AnalysisPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalysisPipeline")
            .field("analyzer", &self.analyzer.capabilities().adapter)
            .field("representers", &self.representers.len())
            .finish()
    }
}

fn unsupported(msg: &'static str) -> CeError {
    CeError::new(
        ce_core::ErrorCategory::CapabilityResolution,
        codes::UNSUPPORTED,
        msg,
    )
}

impl AnalysisPipeline {
    /// Build; validates settings and every declaration.
    pub fn new(
        settings: VoiceSettings,
        analyzer: Box<dyn VoiceAnalyzer>,
        representers: Vec<Box<dyn Representer>>,
    ) -> Result<Self, CeError> {
        settings.validate()?;
        analyzer.capabilities().validate()?;
        for r in &representers {
            r.capabilities().validate()?;
            if !ce_core::voice::extraction_fingerprint_ok(&r.extraction_fingerprint()) {
                return Err(CeError::invalid_input(
                    codes::REPRESENTATION_INVALID,
                    "a representer must declare a well-formed extraction fingerprint",
                ));
            }
        }
        Ok(Self {
            settings,
            analyzer,
            representers,
        })
    }

    /// Settings.
    pub fn settings(&self) -> &VoiceSettings {
        &self.settings
    }

    /// Representation kinds the registered representers produce (Phase 8.4).
    pub fn representation_kinds(&self) -> Vec<RepresentationKind> {
        let mut v: Vec<RepresentationKind> = self
            .representers
            .iter()
            .flat_map(|r| r.capabilities().representation_kinds)
            .collect();
        v.sort_by_key(|k| format!("{k:?}"));
        v.dedup();
        v
    }

    /// Run one analysis.
    pub fn run(
        &mut self,
        req: &AnalysisRequest,
        ids: &dyn IdGenerator,
        now: MonotonicTime,
        budget: &Budget,
    ) -> Result<AnalysisReport, CeError> {
        // 1. Input.
        let clip = MonoClip::from_request(req, &self.settings.input)?;
        // 2. Capabilities.
        let caps = self.analyzer.capabilities();
        if req
            .options
            .analyzer
            .as_ref()
            .is_some_and(|a| *a != caps.adapter)
        {
            return Err(unsupported("the requested analyzer is not available"));
        }
        for kind in &req.options.representations {
            if !self
                .representers
                .iter()
                .any(|r| r.capabilities().representation_kinds.contains(kind))
            {
                return Err(unsupported(
                    "no representer supports the requested representation kind",
                ));
            }
        }
        let id = VoiceAnalysisId::generate(ids);
        let fp = self.settings.fingerprint();
        // 3. Features.
        let t0 = Instant::now();
        let feats = features::extract(&clip, budget);
        let mut diag = AnalysisDiagnostics {
            frame_len: features::frame_len(clip.format.sample_rate) as u32,
            ..Default::default()
        };
        diag.features_us = t0.elapsed().as_micros() as u64;
        let empty_quality = || ce_core::voice::InputQuality {
            verdict: QualityVerdict::Unusable,
            issues: vec![ce_core::voice::QualityIssue::InsufficientSpeech],
            speech_ms: 0,
            total_ms: clip.format.duration_ms,
            snr_db: None,
            clipped_ratio: 0.0,
        };
        let feats = match feats {
            Ok(f) => f,
            Err(i) => {
                let reason = match i {
                    Interrupt::Cancelled => RejectionReason::Cancelled,
                    Interrupt::Deadline => RejectionReason::DeadlineExceeded,
                };
                return Ok(rejected(id, req, &clip, empty_quality(), reason, now, diag));
            }
        };
        diag.frames = feats.frames.len() as u32;
        diag.active_frames = feats.active().count() as u32;
        diag.voiced_frames = feats.voiced().count() as u32;
        // 4. Quality and eligibility.
        let quality = quality::assess(&clip, &feats, &self.settings.input);
        if quality.verdict == QualityVerdict::Unusable {
            return Ok(rejected(
                id,
                req,
                &clip,
                quality,
                RejectionReason::UnusableInput,
                now,
                diag,
            ));
        }
        let inputs = AnalysisInputs {
            clip: &clip,
            features: &feats,
            quality: &quality,
            config_fingerprint: &fp,
        };
        // 5. Execute.
        let t1 = Instant::now();
        let out = self.analyzer.analyze(&inputs, budget);
        diag.analyzer_us = t1.elapsed().as_micros() as u64;
        let set = match out {
            Ok(c) => c,
            Err(AnalyzerError::Interrupted(Interrupt::Cancelled)) => {
                return Ok(rejected(
                    id,
                    req,
                    &clip,
                    quality,
                    RejectionReason::Cancelled,
                    now,
                    diag,
                ));
            }
            Err(AnalyzerError::Interrupted(Interrupt::Deadline)) => {
                return Ok(rejected(
                    id,
                    req,
                    &clip,
                    quality,
                    RejectionReason::DeadlineExceeded,
                    now,
                    diag,
                ));
            }
            Err(AnalyzerError::Failed(_)) => {
                return Ok(rejected(
                    id,
                    req,
                    &clip,
                    quality,
                    RejectionReason::AnalyzerFailed,
                    now,
                    diag,
                ));
            }
        };
        // 6. Validate output.
        let declared_ok = set.provenance.adapter == caps.adapter
            && set
                .characteristics
                .iter()
                .all(|c| caps.characteristics.contains(&c.id));
        if set.validate().is_err() || !declared_ok {
            diag.invalid_output = true;
            return Ok(rejected(
                id,
                req,
                &clip,
                quality,
                RejectionReason::InvalidAnalyzerOutput,
                now,
                diag,
            ));
        }
        if budget.check().is_err() {
            let reason = if budget.cancel.is_cancelled() {
                RejectionReason::Cancelled
            } else {
                RejectionReason::DeadlineExceeded
            };
            return Ok(rejected(id, req, &clip, quality, reason, now, diag));
        }
        // 7. Assemble.
        let (characterization, missing) = select(set, &req.options.characteristics);
        let status = if missing.is_empty() {
            AnalysisStatus::Complete
        } else {
            AnalysisStatus::Partial { missing }
        };
        // 8. Representations.
        let t2 = Instant::now();
        let mut representations = Vec::new();
        for kind in &req.options.representations {
            if budget.check().is_err() {
                diag.representation_failures
                    .push((*kind, "voice.interrupted".into()));
                continue;
            }
            let r = self
                .representers
                .iter_mut()
                .find(|r| r.capabilities().representation_kinds.contains(kind));
            let Some(r) = r else { continue };
            let declared = r.capabilities();
            let fingerprint = r.extraction_fingerprint();
            match r.extract(&inputs, RepresentationId::generate(ids)) {
                // Accepted only when it is valid, of the requested kind and
                // consistent with the representer's declaration (same
                // adapter id, version, implementation kind and extraction
                // fingerprint) and with the actual clip (source format,
                // Phase 8.5).
                Ok(rep)
                    if rep.meta.kind == *kind
                        && rep.meta.provenance.adapter == declared.adapter
                        && rep.meta.provenance.version == declared.version
                        && rep.meta.provenance.implementation == declared.implementation
                        && rep.meta.extraction_fingerprint == fingerprint
                        && rep.meta.source == Some(SourceFormat::of_clip(&clip.format))
                        && rep
                            .validate(self.settings.resources.max_representation_dims)
                            .is_ok() =>
                {
                    representations.push(rep);
                }
                Ok(_) => diag
                    .representation_failures
                    .push((*kind, codes::REPRESENTATION_INVALID.into())),
                Err(e) => diag
                    .representation_failures
                    .push((*kind, e.code().to_string())),
            }
        }
        diag.representation_us = t2.elapsed().as_micros() as u64;
        let analysis = VoiceAnalysis {
            id,
            schema_version: VOICE_SCHEMA_VERSION,
            subject: req.subject.clone(),
            format: clip.format,
            quality,
            status,
            characterization: Some(characterization),
            completed_at: now,
        };
        analysis.validate()?;
        Ok(AnalysisReport {
            analysis,
            representations,
            diagnostics: diag,
        })
    }
}

/// A rejected report (no characterization, no representations).
fn rejected(
    id: VoiceAnalysisId,
    req: &AnalysisRequest,
    clip: &MonoClip,
    quality: ce_core::voice::InputQuality,
    reason: RejectionReason,
    now: MonotonicTime,
    diagnostics: AnalysisDiagnostics,
) -> AnalysisReport {
    AnalysisReport {
        analysis: VoiceAnalysis {
            id,
            schema_version: VOICE_SCHEMA_VERSION,
            subject: req.subject.clone(),
            format: clip.format,
            quality,
            status: AnalysisStatus::Rejected { reason },
            characterization: None,
            completed_at: now,
        },
        representations: Vec::new(),
        diagnostics,
    }
}

/// Keep the requested characteristics (all when none requested); report
/// requested ids that are absent or `Unsupported` as missing.
fn select(
    mut set: VoiceCharacterization,
    wanted: &[CharacteristicId],
) -> (VoiceCharacterization, Vec<CharacteristicId>) {
    let mut missing = Vec::new();
    if !wanted.is_empty() {
        set.characteristics.retain(|c| wanted.contains(&c.id));
        for w in wanted {
            let present = set
                .characteristics
                .iter()
                .any(|c| &c.id == w && c.value != CharacteristicValue::Unsupported);
            if !present && !missing.contains(w) {
                missing.push(w.clone());
            }
        }
    } else {
        for c in &set.characteristics {
            if c.value == CharacteristicValue::Unsupported {
                missing.push(c.id.clone());
            }
        }
    }
    (set, missing)
}
