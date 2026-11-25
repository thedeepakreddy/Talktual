//! Voice intelligence and voice creation contracts (Phase 8).
//!
//! Contracts only: no logic, no model, no storage. Implementations live in
//! the `ce-voice` crate (Phase 8.2 onwards).
//!
//! **Voice data is biometric.** Audio, characteristic values,
//! representation values and profile contents are never logged, never put
//! in events, never persisted and never sent off the device by default.
//! Every operation needs the session's `voice_profile` consent **and** an
//! operation-scoped [`VoiceGrant`].
//!
//! **What these contracts do not claim.**
//! * Acoustic similarity is not speaker identity. No identity verification
//!   or identification exists.
//! * Voice creation is contracts plus a scripted test adapter. No real
//!   generation exists.
//! * Fingerprints are non-cryptographic.
//!
//! Modules:
//! * [`common`]: schema version, subject refs, confidence, provenance,
//!   error codes, fingerprint;
//! * [`config`]: validated, bounded, fingerprinted settings;
//! * [`characteristic`]: extensible characteristics with prohibited
//!   sensitive namespaces;
//! * [`analysis`]: requests, input quality, results;
//! * [`representation`]: representations and their compatibility;
//! * [`similarity`]: comparisons and consistency (not verification);
//! * [`policy`]: scopes, grants, decisions;
//! * [`profile`]: profiles and their lifecycle;
//! * [`enrollment`]: the enrollment state machine and outcome classes;
//! * [`erasure`]: the erasure workflow and its report (Phase 8.4);
//! * [`audit`]: privacy-safe audit records (Phase 8.4);
//! * [`creation`]: creation and adaptation contracts;
//! * [`capability`]: honest adapter capabilities;
//! * [`event`]: job states, events, counters, status.

pub mod analysis;
pub mod audit;
pub mod capability;
pub mod characteristic;
pub mod common;
pub mod config;
pub mod creation;
pub mod enrollment;
pub mod erasure;
pub mod event;
pub mod policy;
pub mod profile;
pub mod representation;
pub mod similarity;

pub use analysis::{
    AnalysisOptions, AnalysisRequest, AnalysisStatus, ClipFormat, InputProvenance, InputQuality,
    InputSource, QualityIssue, QualityVerdict, RejectionReason, VoiceAnalysis,
};
pub use audit::{AUDIT_SCHEMA_VERSION, AuditSubsystem, VoiceAuditRecord};
pub use capability::{ResourceRequirements, VoiceCapabilities, VoiceOperation};
pub use characteristic::{
    CHARACTERIZATION_LIMITATIONS, Characteristic, CharacteristicComparison,
    CharacteristicDifference, CharacteristicId, CharacteristicUnit, CharacteristicValue,
    CharacterizationComparison, CharacterizationCompatibility, CharacterizationIncompatibility,
    CharacterizationLimitation, CharacterizationUpdate, DescriptiveLabel, LabelSource,
    MeasurementConditions, PROHIBITED_NAMESPACES, UnavailableReason, UpdateOutcome,
    VoiceCharacterization, characterization_compatibility,
};
pub use common::{
    Confidence, FINGERPRINT_ALGORITHM, ImplementationKind, SubjectRef, VOICE_SCHEMA_VERSION,
    VoiceLocality, VoiceProvenance,
};
pub use config::{VoiceInputLimits, VoiceLocalityPolicy, VoiceResourceLimits, VoiceSettings};
pub use creation::{
    AdaptationKind, AdaptationRequest, ArtifactRef, CreationMode, CreationRequest, CreationResult,
    ExtensionValue, ProsodySettings, VoiceCreationConfig,
};
pub use enrollment::{
    EnrollmentFailure, EnrollmentOutcome, EnrollmentRequest, EnrollmentRequirements,
    EnrollmentState, EnrollmentStatus,
};
pub use erasure::{
    ErasureCause, ErasureState, MAX_ERASURE_TRACE, VoiceErasureReport, VoiceErasureTarget,
};
pub use event::{CancelReason, JobState, VoiceCounters, VoiceEvent, VoiceStatus};
pub use policy::{
    DenyReason, GRANT_SCHEMA_VERSION, GrantRequest, GrantStatus, PolicyDecision, PurposeRef,
    RequestContext, VoiceGrant, VoiceScope,
};
pub use profile::{ProfileIntegrity, ProfileKind, ProfileProvenance, ProfileStatus, VoiceProfile};
pub use representation::{
    Compatibility, DescriptorFault, ExtractorSpec, IncompatibilityReason, Normalization,
    RepresentationKind, RepresentationMeta, RepresentationSummary, SOURCE_MAX_CHANNELS,
    SOURCE_RATE_MAX_HZ, SOURCE_RATE_MIN_HZ, SourceFormat, VoiceRepresentation, compatibility,
    decide_comparison, extraction_fingerprint_ok,
};
pub use similarity::{
    ComparisonLimitation, ComparisonOutcome, ComparisonRequest, ComparisonTarget,
    ConsistencyReport, ConsistencyRequest, ConsistencyVerdict, SimilarityKind, SimilarityScore,
    SimilaritySemantics,
};
