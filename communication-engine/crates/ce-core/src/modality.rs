//! Multimodal contracts: modalities, devices, permissions, alignment and
//! captions (Phase 13, ADR-0039).
//!
//! A session's modalities are **opt-in**: the host starts them with an
//! explicit [`ModalityPolicy`] naming what is enabled. The approved set is
//! closed ([`ModalityKind`]); anything else cannot be expressed, and a
//! modality the policy does not enable is refused with a typed error.
//!
//! * **Audio** wraps the existing Phase 2 capture path. Its devices come
//!   from the audio device catalog with session-scoped ids
//!   ([`ScopedDeviceId`]); its permission is *derived*: the user side from
//!   `Capture` consent, the platform side from the platform permission.
//!   Revocation stops capture through the existing gate.
//! * **Visual frames** are typed references to frames a host captured
//!   ([`VisualFrameRef`]): metadata only. The engine never receives or
//!   keeps pixels.
//! * **OCR** results are hypotheses about a referenced frame
//!   ([`OcrResult`]), normalized from an adapter's native output
//!   ([`RawOcr`]). No OCR capability ships (plan D-08, owner item A-4): the
//!   submission boundary is the adapter seam.
//! * **Captions** are accessibility output built from the session's own
//!   transcript revisions and, when a conversation runs, its speaker
//!   segments. They are never a new capture.
//!
//! Every observation travels in one envelope ([`ModalityObservation`])
//! aligned to the session's monotonic clock through the Phase 11 clock-map
//! rules, with its uncertainty. Gaps are reported, never synthesized.
//! Nothing here is persisted or exported.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::audio::{IdStability, StreamFormat, SupportedFormatRange};
use crate::conversation::SpeakerId;
use crate::error::CeError;
use crate::ids::AudioStreamId;
use crate::memory::{SyncDiscontinuity, SyncSegment, Visibility};
use crate::orchestration::TimingUncertainty;
use crate::speech::{LanguageTag, Score};
use crate::time::MonotonicTime;

/// Version of the modality contracts.
pub const MODALITY_SCHEMA_VERSION: u16 = 1;

/// Stable error codes.
pub mod codes {
    /// No modalities run for the session.
    pub const NOT_FOUND: &str = "modality.not_found";
    /// Modalities already run for the session.
    pub const ALREADY_STARTED: &str = "modality.already_started";
    /// The session is not active.
    pub const SESSION_NOT_OPEN: &str = "modality.session_not_open";
    /// The policy is invalid.
    pub const INVALID_POLICY: &str = "modality.invalid_policy";
    /// The modality is not enabled by the session's policy.
    pub const NOT_ENABLED: &str = "modality.not_enabled";
    /// The operation does not apply to this modality.
    pub const UNSUPPORTED: &str = "modality.unsupported";
    /// Capture of the modality is not permitted (user or platform).
    pub const PERMISSION_NOT_GRANTED: &str = "modality.permission_not_granted";
    /// The audio permission is derived from consent and the platform; it
    /// cannot be set directly.
    pub const DERIVED_PERMISSION: &str = "modality.derived_permission";
    /// The source does not exist in this session.
    pub const UNKNOWN_SOURCE: &str = "modality.unknown_source";
    /// The source is disconnected or failed.
    pub const SOURCE_UNAVAILABLE: &str = "modality.source_unavailable";
    /// The device does not exist in this session's view.
    pub const UNKNOWN_DEVICE: &str = "modality.unknown_device";
    /// The OCR result names a frame this session does not hold (never
    /// seen, or released by the bound).
    pub const UNKNOWN_FRAME: &str = "modality.unknown_frame";
    /// The frame's size or format is outside the source's declared
    /// capabilities.
    pub const FORMAT_MISMATCH: &str = "modality.format_mismatch";
    /// The input is malformed.
    pub const INVALID_INPUT: &str = "modality.invalid_input";
    /// The input is older than what the session already applied.
    pub const STALE: &str = "modality.stale";
    /// A bound was reached; nothing was changed.
    pub const CAPACITY: &str = "modality.capacity";
}

// ---------------------------------------------------------------- kinds

/// The approved modalities. Closed: a sensor or any other category is
/// not approved and cannot be expressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModalityKind {
    /// Microphone capture (Phase 2), wrapped.
    Audio,
    /// References to frames a host captured (metadata only).
    VisualFrame,
    /// Text read from a referenced frame (hypotheses).
    Ocr,
    /// Captions from the session's transcripts (accessibility output).
    Captions,
}

impl ModalityKind {
    /// Every kind, in order.
    pub const ALL: [ModalityKind; 4] = [
        ModalityKind::Audio,
        ModalityKind::VisualFrame,
        ModalityKind::Ocr,
        ModalityKind::Captions,
    ];

    /// Stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            ModalityKind::Audio => "audio",
            ModalityKind::VisualFrame => "visual_frame",
            ModalityKind::Ocr => "ocr",
            ModalityKind::Captions => "captions",
        }
    }

    /// Whether the modality captures something (and so needs permission
    /// and shows in the capture indicator).
    pub fn captures(self) -> bool {
        matches!(self, ModalityKind::Audio | ModalityKind::VisualFrame)
    }
}

// ---------------------------------------------------------------- policy

/// What captions show. A user choice: there is no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionPreferences {
    /// Show partial (still changing) text, not only final text.
    pub partials: bool,
    /// Attribute captions to Phase 10 speakers when a conversation runs.
    pub speakers: bool,
}

/// Bounds of one session's modalities. Resource bounds, not policy values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModalityLimits {
    /// Registered sources.
    pub max_sources: u32,
    /// Frame references held per visual source for OCR linkage (the oldest
    /// are released).
    pub max_frames: u32,
    /// Regions in one OCR result.
    pub max_regions: u32,
    /// UTF-8 bytes of one OCR region's text.
    pub max_region_bytes: u32,
    /// Utterances tracked for captions (the oldest are released).
    pub max_caption_utterances: u32,
}

impl Default for ModalityLimits {
    fn default() -> Self {
        Self {
            max_sources: 4,
            max_frames: 64,
            max_regions: 256,
            max_region_bytes: 1_024,
            max_caption_utterances: 64,
        }
    }
}

/// Hard ceilings on [`ModalityLimits`].
pub const LIMIT_CEILINGS: ModalityLimits = ModalityLimits {
    max_sources: 16,
    max_frames: 1_024,
    max_regions: 4_096,
    max_region_bytes: 65_536,
    max_caption_utterances: 1_024,
};

/// What the host enables for a session. No `Default`: every field is a
/// host (or user) decision. Unknown fields are refused, here and in its
/// parts, so a misspelt bound cannot silently fall back to its default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalityPolicy {
    /// Enabled modalities (at least one, no repeats). `ocr` needs
    /// `visual_frame`.
    pub enabled: Vec<ModalityKind>,
    /// Caption preferences: required when `captions` is enabled, refused
    /// otherwise.
    #[serde(default)]
    pub captions: Option<CaptionPreferences>,
    /// Bounds.
    #[serde(default)]
    pub limits: ModalityLimits,
}

impl ModalityPolicy {
    /// Check the policy on its own.
    pub fn validate(&self) -> Result<(), CeError> {
        let bad = |what: &str| {
            CeError::invalid_config(codes::INVALID_POLICY, "invalid modality policy")
                .with_context("field", what.to_owned())
        };
        if self.enabled.is_empty() {
            return Err(bad("enabled"));
        }
        for (i, k) in self.enabled.iter().enumerate() {
            if self.enabled[..i].contains(k) {
                return Err(bad("enabled"));
            }
        }
        if self.enables(ModalityKind::Ocr) && !self.enables(ModalityKind::VisualFrame) {
            return Err(bad("enabled.ocr"));
        }
        if self.enables(ModalityKind::Captions) != self.captions.is_some() {
            return Err(bad("captions"));
        }
        let l = &self.limits;
        let c = &LIMIT_CEILINGS;
        for (name, v, max) in [
            ("max_sources", l.max_sources, c.max_sources),
            ("max_frames", l.max_frames, c.max_frames),
            ("max_regions", l.max_regions, c.max_regions),
            ("max_region_bytes", l.max_region_bytes, c.max_region_bytes),
            (
                "max_caption_utterances",
                l.max_caption_utterances,
                c.max_caption_utterances,
            ),
        ] {
            if v == 0 || v > max {
                return Err(bad(name));
            }
        }
        Ok(())
    }

    /// Whether `kind` is enabled.
    pub fn enables(&self, kind: ModalityKind) -> bool {
        self.enabled.contains(&kind)
    }
}

// ---------------------------------------------------------------- permission

/// A permission's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionStatus {
    /// Granted.
    Granted,
    /// Refused.
    Denied,
    /// Granted, then withdrawn.
    Revoked,
    /// Not asked or not known. Treated as **not granted**.
    Unknown,
}

/// Who decides a permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionSource {
    /// The user, through the host's consent flow.
    User,
    /// The operating system or browser.
    Platform,
}

/// What a permission covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "scope")]
pub enum PermissionScope {
    /// The whole modality for the session.
    Session,
    /// One source (a source-scoped state overrides the session-scoped one
    /// of the same permission source).
    Source {
        /// Source.
        source: SourceId,
    },
}

/// One recorded permission state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionState {
    /// Modality.
    pub modality: ModalityKind,
    /// State.
    pub status: PermissionStatus,
    /// Who decided.
    pub source: PermissionSource,
    /// Scope.
    pub scope: PermissionScope,
    /// When the engine recorded it.
    pub at: MonotonicTime,
}

/// A host's report of a permission (the engine stamps the time).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionReport {
    /// Modality: one that captures, other than `audio` (derived).
    pub modality: ModalityKind,
    /// State.
    pub status: PermissionStatus,
    /// Who decided.
    pub source: PermissionSource,
    /// Scope.
    pub scope: PermissionScope,
}

/// The permission that applies to one capture: both sides must be granted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectivePermission {
    /// The user side.
    pub user: PermissionStatus,
    /// The platform side.
    pub platform: PermissionStatus,
}

impl EffectivePermission {
    /// Capture may proceed only when both sides are granted.
    pub fn allows_capture(&self) -> bool {
        self.user == PermissionStatus::Granted && self.platform == PermissionStatus::Granted
    }
}

// ---------------------------------------------------------------- devices

/// A device id scoped to one session's modalities. Opaque: it does not
/// reveal the backend key or the engine-wide device id, and names are
/// never carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ScopedDeviceId(pub u32);

impl fmt::Display for ScopedDeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sdev_{}", self.0)
    }
}

/// Whether a device is present.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceLifecycle {
    /// Present.
    Connected,
    /// Gone (it may come back with the same scoped id).
    Disconnected,
    /// The host reported a failure.
    Failed,
}

/// Pixel layouts a visual source may declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    /// 8-bit RGB.
    Rgb8,
    /// 8-bit RGBA.
    Rgba8,
    /// 8-bit BGRA.
    Bgra8,
    /// 8-bit grey.
    Gray8,
    /// NV12.
    Nv12,
    /// I420.
    I420,
    /// JPEG-encoded.
    Jpeg,
    /// PNG-encoded.
    Png,
}

/// What a device can do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DeviceCapabilities {
    /// An audio device (from the Phase 2 catalog).
    Audio {
        /// Capture streams can be opened.
        capture: bool,
        /// Playback streams can be opened.
        playback: bool,
        /// It is the current default input.
        default_input: bool,
        /// Supported capture formats (sanitized).
        formats: Vec<SupportedFormatRange>,
        /// Preferred capture format, if reported.
        preferred: Option<StreamFormat>,
    },
    /// A visual source, as its host declared it.
    Visual(VisualCapabilities),
}

/// A visual source's declared capabilities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualCapabilities {
    /// Pixel formats it produces (at least one).
    pub formats: Vec<PixelFormat>,
    /// Largest frame width, pixels.
    pub max_width: u32,
    /// Largest frame height, pixels.
    pub max_height: u32,
}

/// Largest frame side the contracts accept, pixels.
pub const MAX_FRAME_SIDE: u32 = 65_535;

impl VisualCapabilities {
    /// Check the declaration.
    pub fn validate(&self) -> Result<(), CeError> {
        let bad = |what: &str| {
            CeError::invalid_input(codes::INVALID_INPUT, "invalid visual capabilities")
                .with_context("field", what.to_owned())
        };
        if self.formats.is_empty() {
            return Err(bad("formats"));
        }
        for (i, f) in self.formats.iter().enumerate() {
            if self.formats[..i].contains(f) {
                return Err(bad("formats"));
            }
        }
        if self.max_width == 0 || self.max_width > MAX_FRAME_SIDE {
            return Err(bad("max_width"));
        }
        if self.max_height == 0 || self.max_height > MAX_FRAME_SIDE {
            return Err(bad("max_height"));
        }
        Ok(())
    }
}

/// One device in a session's view. Carries no name and no backend key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDescriptor {
    /// Scoped id.
    pub id: ScopedDeviceId,
    /// Modality it serves.
    pub modality: ModalityKind,
    /// What it can do.
    pub capabilities: DeviceCapabilities,
    /// Whether it is present.
    pub lifecycle: DeviceLifecycle,
    /// How stable the identity behind `id` is.
    pub key_stability: IdStability,
    /// The backend family (`fake`, `cpal/alsa`, `network`, …) for audio;
    /// `None` for host sources. Never a device name.
    pub platform: Option<String>,
}

// ---------------------------------------------------------------- sources

/// A source id, scoped to the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub u32);

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "src_{}", self.0)
    }
}

/// How a source stamps time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "clock")]
pub enum SourceClock {
    /// The host stamps the engine's monotonic clock directly.
    Monotonic,
    /// The source counts ticks of its own clock at `hz` (frame numbers at
    /// a frame rate, or a media clock). Mapped to monotonic time through
    /// the Phase 11 clock-map rules from the host's observations.
    Ticks {
        /// Ticks per second.
        hz: u32,
    },
}

/// What a host registers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSpec {
    /// `visual_frame` or `ocr`.
    pub modality: ModalityKind,
    /// Clock: required for `visual_frame`, refused for `ocr` (OCR results
    /// take the time of the frame they read).
    #[serde(default)]
    pub clock: Option<SourceClock>,
    /// Capabilities: required for `visual_frame`, refused for `ocr`.
    #[serde(default)]
    pub capabilities: Option<VisualCapabilities>,
}

/// A source's lifecycle as its host reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum SourceState {
    /// Present and producing.
    Connected,
    /// Gone.
    Disconnected,
    /// Failed (a short, stable host code, e.g. `camera_busy`).
    Failed {
        /// Code.
        code: String,
    },
}

/// Longest host failure code, characters.
pub const MAX_CODE_CHARS: usize = 48;

impl SourceState {
    /// Check the report.
    pub fn validate(&self) -> Result<(), CeError> {
        if let SourceState::Failed { code } = self {
            if code.is_empty()
                || code.chars().count() > MAX_CODE_CHARS
                || !code
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
            {
                return Err(CeError::invalid_input(
                    codes::INVALID_INPUT,
                    "a failure code is 1-48 ASCII letters, digits, '_', '.' or '-'",
                ));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- inputs

/// A time on a source's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceTime {
    /// Ticks on the source clock (`ticks` clocks only).
    #[serde(default)]
    pub ticks: Option<u64>,
    /// The engine monotonic time: the stamp itself for `monotonic` clocks;
    /// for `ticks` clocks, the host's observation of `ticks` on the engine
    /// clock, when it has one (it calibrates the map).
    #[serde(default)]
    pub at: Option<MonotonicTime>,
}

/// A break on a source's clock (restart, dropped frames).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceDiscontinuity {
    /// Frames or ticks lost, when known.
    #[serde(default)]
    pub lost: Option<u64>,
}

/// Integrity of a frame. The engine never sees pixels, so it cannot
/// verify a digest: one a host supplies is reported as asserted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "integrity")]
pub enum FrameIntegrity {
    /// No digest supplied.
    NotProvided,
    /// A digest the host computed; not verified by the engine.
    HostAsserted {
        /// Algorithm label.
        algorithm: String,
        /// Digest value.
        value: String,
    },
}

/// Longest digest algorithm label and value, characters.
pub const MAX_DIGEST_CHARS: usize = 128;

/// A frame a visual source captured.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameInput {
    /// Capture interval [start, end] on the source clock.
    pub interval: (SourceTime, SourceTime),
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// Pixel format.
    pub format: PixelFormat,
    /// Integrity.
    pub integrity: FrameIntegrity,
}

/// A rectangle in a frame's pixels (origin top-left).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    /// Left.
    pub x: u32,
    /// Top.
    pub y: u32,
    /// Width (> 0).
    pub width: u32,
    /// Height (> 0).
    pub height: u32,
}

/// How an adapter scales its confidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfidenceScale {
    /// [0, 1].
    Unit,
    /// [0, 100].
    Percent,
}

/// One text region as an OCR adapter reports it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawRegion {
    /// Text read.
    pub text: String,
    /// Where, in the frame's pixels.
    pub bounds: PixelRect,
    /// Adapter confidence on `scale`, when it gives one.
    #[serde(default)]
    pub confidence: Option<f32>,
    /// Language hypothesis (BCP-47), when it gives one.
    #[serde(default)]
    pub language: Option<String>,
}

/// A frame a source holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FrameKey {
    /// The visual source.
    pub source: SourceId,
    /// The frame's item number on it.
    pub item: u64,
}

/// An OCR adapter's native output for one frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawOcr {
    /// The frame read.
    pub frame: FrameKey,
    /// Regions (none means: no text found).
    pub regions: Vec<RawRegion>,
    /// Confidence scale of the adapter.
    pub scale: ConfidenceScale,
    /// What the confidence values mean.
    pub semantics: crate::intel::ScoreSemantics,
    /// Whole-result confidence, when the adapter gives one.
    #[serde(default)]
    pub confidence: Option<f32>,
    /// Whole-result language hypothesis, when the adapter gives one.
    #[serde(default)]
    pub language: Option<String>,
}

/// What a host submits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum InputPayload {
    /// A frame (from a `visual_frame` source).
    Frame(FrameInput),
    /// An OCR result (from an `ocr` source).
    Ocr(RawOcr),
}

/// One input from a registered source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModalityInput {
    /// Source.
    pub source: SourceId,
    /// Delivery sequence on the source (increasing; gaps are missing
    /// inputs, repeats are duplicates).
    pub sequence: u64,
    /// Item on the source: the frame number, or the OCR result number.
    pub item: u64,
    /// Revision of the item (frames: always 0).
    pub revision: u32,
    /// A clock break before this input.
    #[serde(default)]
    pub discontinuity: Option<SourceDiscontinuity>,
    /// Payload.
    pub payload: InputPayload,
}

// ---------------------------------------------------------------- outputs

/// How an aligned time was obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "basis")]
pub enum AlignmentBasis {
    /// Stamped by the host on the engine clock.
    Stamped,
    /// Mapped through a calibrated clock-map segment.
    Mapped {
        /// Segment index on the source.
        segment: u32,
    },
    /// No mapping covers it: the time is unknown, not guessed.
    Unaligned,
}

/// A source time placed on the session's monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlignedTime {
    /// The source's own ticks, kept.
    pub ticks: Option<u64>,
    /// Monotonic time, when known.
    pub time: Option<MonotonicTime>,
    /// Consistency of the mapping (the segment's largest residual), ns;
    /// `None` when not measured. Not an absolute bound.
    pub uncertainty_ns: Option<u64>,
    /// Basis.
    pub basis: AlignmentBasis,
}

/// Why frame pixels are absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameRetention {
    /// The engine holds the reference metadata only, bounded by
    /// `max_frames`, for OCR linkage. Pixels never reach it.
    ReferenceOnly,
}

/// A captured frame, by reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualFrameRef {
    /// Frame.
    pub frame: FrameKey,
    /// Capture interval, aligned.
    pub interval: (AlignedTime, AlignedTime),
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// Pixel format.
    pub format: PixelFormat,
    /// Integrity.
    pub integrity: FrameIntegrity,
    /// Retention.
    pub retention: FrameRetention,
}

/// A rectangle relative to the frame: every value in [0, 1].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    /// Left.
    pub x: f32,
    /// Top.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// One region of text read from a frame: a hypothesis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrRegion {
    /// Text.
    pub text: String,
    /// Where, relative to the frame.
    pub bounds: NormalizedRect,
    /// Where, in the frame's pixels (the source coordinates).
    pub pixels: PixelRect,
    /// Confidence on [0, 1] with its semantics, when given.
    pub confidence: Option<Score>,
    /// Language hypothesis, when given.
    pub language: Option<LanguageTag>,
}

/// Text read from one frame. Always a hypothesis: the confidence, when
/// present, is the adapter's, with its declared semantics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    /// The frame read.
    pub frame: FrameKey,
    /// Regions, in the adapter's order.
    pub regions: Vec<OcrRegion>,
    /// Whole-result confidence, when given.
    pub confidence: Option<Score>,
    /// Whole-result language hypothesis, when given.
    pub language: Option<LanguageTag>,
    /// Time from the end of the frame's capture to the result's arrival,
    /// ns, when both are known on the engine clock.
    pub latency_ns: Option<u64>,
}

/// Lifecycle of a caption.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptionStatus {
    /// The text may still change.
    Partial,
    /// Final text.
    Final,
    /// The utterance was abandoned; the text is what was committed.
    Abandoned,
}

/// One caption: a view of one utterance's transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caption {
    /// Stream.
    pub stream: AudioStreamId,
    /// Utterance (Phase 4 numbering).
    pub utterance: u64,
    /// The transcript revision shown.
    pub transcript_revision: u32,
    /// Status.
    pub status: CaptionStatus,
    /// Text.
    pub text: String,
    /// Speaker (an opaque Phase 10 id), when attribution is on and known.
    /// Names stay with the host's own speaker list.
    pub speaker: Option<SpeakerId>,
}

/// Where an observation comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "origin")]
pub enum ObservationOrigin {
    /// A registered source.
    Source {
        /// Source.
        source: SourceId,
    },
    /// An audio stream of the session (captions).
    Stream {
        /// Stream.
        stream: AudioStreamId,
    },
}

/// What an observation carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ObservationPayload {
    /// A frame reference.
    Frame(VisualFrameRef),
    /// An OCR hypothesis.
    Ocr(OcrResult),
    /// A caption.
    Caption(Caption),
}

/// Who may see an observation, and where it may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModalityAccess {
    /// The session's host only.
    pub visibility: Visibility,
    /// Never persisted by the engine.
    pub persisted: bool,
    /// Never exported by the engine.
    pub exportable: bool,
}

impl ModalityAccess {
    /// The only access Phase 13 grants.
    pub const SESSION_ONLY: ModalityAccess = ModalityAccess {
        visibility: Visibility::Session,
        persisted: false,
        exportable: false,
    };
}

/// The canonical envelope of one modality observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModalityObservation {
    /// Modality.
    pub modality: ModalityKind,
    /// Origin.
    pub origin: ObservationOrigin,
    /// Item on the origin.
    pub item: u64,
    /// Revision of the item.
    pub revision: u32,
    /// The revision it replaces, if any.
    pub supersedes: Option<u32>,
    /// Interval it describes, aligned.
    pub interval: (AlignedTime, AlignedTime),
    /// It arrived after an input with a higher sequence.
    pub reordered: bool,
    /// Payload.
    pub payload: ObservationPayload,
    /// Access.
    pub access: ModalityAccess,
}

// ---------------------------------------------------------------- health and status

/// Why a modality is degraded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum DegradedReason {
    /// The capture stream's device went away.
    DeviceLost,
    /// The capture stream failed.
    StreamFailed,
    /// No source of the modality is connected.
    SourceDisconnected,
    /// A source failed (the host's code).
    SourceFailed {
        /// Code.
        code: String,
    },
}

/// The health of one enabled modality.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "health")]
pub enum ModalityHealth {
    /// Enabled; nothing connected or capturing yet.
    Idle,
    /// Working.
    Active,
    /// Not working; the other modalities continue.
    Degraded {
        /// Why.
        reason: DegradedReason,
    },
    /// Capture is not permitted.
    Blocked {
        /// The permission that applies.
        permission: EffectivePermission,
    },
}

/// Why modalities stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModalityStopReason {
    /// The host asked.
    Requested,
    /// The session closed.
    SessionClosed,
    /// The engine shut down.
    Shutdown,
}

/// A source's clock map: Phase 11 segments on the source's own clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceAlignment {
    /// Clock.
    pub clock: SourceClock,
    /// Calibrated segments (bounded; the oldest are released). `anchor_frame`
    /// and `frames` count ticks.
    pub segments: Vec<SyncSegment>,
    /// Discontinuities (bounded).
    pub discontinuities: Vec<SyncDiscontinuity>,
    /// Observations that could not be placed.
    pub uncalibrated: u64,
    /// Segments released by the bound.
    pub released_segments: u64,
    /// Absolute error of the engine clock itself: `unknown`.
    pub absolute: TimingUncertainty,
}

/// Counters of one source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCounters {
    /// Inputs accepted.
    pub accepted: u64,
    /// Inputs refused.
    pub rejected: u64,
    /// Duplicates ignored.
    pub duplicates: u64,
    /// Accepted after a higher sequence.
    pub reordered: u64,
    /// Sequences skipped and never received (missing inputs).
    pub missing: u64,
    /// Accepted with no time mapping.
    pub unaligned: u64,
}

/// One source's status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStatus {
    /// Id.
    pub id: SourceId,
    /// Modality.
    pub modality: ModalityKind,
    /// The device it appears as (visual sources).
    pub device: Option<ScopedDeviceId>,
    /// Lifecycle.
    pub state: SourceState,
    /// Effective capture permission (sources that capture).
    pub permission: Option<EffectivePermission>,
    /// Clock map (sources with a clock).
    pub alignment: Option<SourceAlignment>,
    /// Frames held for OCR linkage.
    pub frames_held: u32,
    /// Counters.
    pub counters: SourceCounters,
}

/// One enabled modality's status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModalityView {
    /// Kind.
    pub kind: ModalityKind,
    /// Health.
    pub health: ModalityHealth,
    /// Effective session-scope permission (modalities that capture).
    pub permission: Option<EffectivePermission>,
}

/// Captions' status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionsStatus {
    /// Preferences.
    pub preferences: CaptionPreferences,
    /// Captions published.
    pub published: u64,
    /// Utterances tracked.
    pub utterances: u32,
    /// Utterances released by the bound.
    pub released: u64,
}

/// A session's modalities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModalityStatus {
    /// Generation (a restart gets the next).
    pub generation: u64,
    /// Enabled modalities, with health and permission.
    pub modalities: Vec<ModalityView>,
    /// What is capturing now (the capture indicator).
    pub capturing: Vec<ModalityKind>,
    /// Devices in the session's view.
    pub devices: Vec<DeviceDescriptor>,
    /// Registered sources.
    pub sources: Vec<SourceStatus>,
    /// Recorded permission states, latest per (modality, source, scope).
    pub permissions: Vec<PermissionState>,
    /// Captions, when enabled.
    pub captions: Option<CaptionsStatus>,
    /// Bounds.
    pub limits: ModalityLimits,
}

/// A submission's outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum ModalityOutcome {
    /// Status.
    Status(Box<ModalityStatus>),
    /// A source.
    Source(Box<SourceStatus>),
    /// The input was accepted and published.
    Accepted(Box<ModalityObservation>),
    /// The input repeated one already applied; nothing was published.
    Duplicate {
        /// Source.
        source: SourceId,
        /// Its sequence.
        sequence: u64,
    },
    /// A negotiated capture format.
    Format(Box<crate::audio::ResolvedFormat>),
}

/// Modality events. `Operational` except observations, which carry the
/// data class of what they show (frame metadata `Operational`, OCR text
/// and captions `Content`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "modality_event")]
#[non_exhaustive]
pub enum ModalityEvent {
    /// Modalities started.
    Started {
        /// Generation.
        generation: u64,
        /// Enabled modalities.
        enabled: Vec<ModalityKind>,
    },
    /// An observation.
    Observation(Box<ModalityObservation>),
    /// Inputs were skipped on a source (sequences never received so far).
    Gap {
        /// Source.
        source: SourceId,
        /// First missing sequence.
        from_sequence: u64,
        /// Last missing sequence.
        to_sequence: u64,
    },
    /// A permission changed.
    PermissionChanged {
        /// The new state.
        state: PermissionState,
    },
    /// A device appeared, changed or went away.
    DeviceChanged {
        /// Device.
        device: DeviceDescriptor,
    },
    /// A source's lifecycle changed.
    SourceChanged {
        /// Source.
        source: SourceId,
        /// State.
        state: SourceState,
    },
    /// What is capturing changed (the capture indicator).
    Capturing {
        /// Modalities capturing now.
        modalities: Vec<ModalityKind>,
    },
    /// A modality's health changed.
    Health {
        /// Kind.
        modality: ModalityKind,
        /// Health.
        health: ModalityHealth,
    },
    /// Modalities stopped.
    Stopped {
        /// Generation.
        generation: u64,
        /// Why.
        reason: ModalityStopReason,
    },
}

impl ModalityEvent {
    /// Stable kind name, safe to log.
    pub fn kind(&self) -> &'static str {
        match self {
            ModalityEvent::Started { .. } => "started",
            ModalityEvent::Observation(_) => "observation",
            ModalityEvent::Gap { .. } => "gap",
            ModalityEvent::PermissionChanged { .. } => "permission_changed",
            ModalityEvent::DeviceChanged { .. } => "device_changed",
            ModalityEvent::SourceChanged { .. } => "source_changed",
            ModalityEvent::Capturing { .. } => "capturing",
            ModalityEvent::Health { .. } => "health",
            ModalityEvent::Stopped { .. } => "stopped",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(enabled: Vec<ModalityKind>) -> ModalityPolicy {
        let captions = enabled
            .contains(&ModalityKind::Captions)
            .then_some(CaptionPreferences {
                partials: true,
                speakers: false,
            });
        ModalityPolicy {
            enabled,
            captions,
            limits: ModalityLimits::default(),
        }
    }

    fn field(r: Result<(), CeError>) -> String {
        let e = r.unwrap_err();
        assert_eq!(e.code(), codes::INVALID_POLICY);
        e.context()
            .iter()
            .find(|c| c.key == "field")
            .map(|c| c.value.clone())
            .unwrap()
    }

    #[test]
    fn a_policy_names_what_it_enables_and_nothing_is_implied() {
        policy(vec![ModalityKind::Audio]).validate().unwrap();
        policy(ModalityKind::ALL.to_vec()).validate().unwrap();
        assert_eq!(field(policy(vec![]).validate()), "enabled");
        assert_eq!(
            field(policy(vec![ModalityKind::Audio, ModalityKind::Audio]).validate()),
            "enabled"
        );
        assert_eq!(
            field(policy(vec![ModalityKind::Ocr]).validate()),
            "enabled.ocr"
        );
        let mut p = policy(vec![ModalityKind::Captions]);
        p.captions = None;
        assert_eq!(field(p.validate()), "captions");
        let mut p = policy(vec![ModalityKind::Audio]);
        p.captions = Some(CaptionPreferences {
            partials: false,
            speakers: false,
        });
        assert_eq!(field(p.validate()), "captions");
        let mut p = policy(vec![ModalityKind::Audio]);
        p.limits.max_frames = 0;
        assert_eq!(field(p.validate()), "max_frames");
        p.limits.max_frames = LIMIT_CEILINGS.max_frames + 1;
        assert_eq!(field(p.validate()), "max_frames");
    }

    #[test]
    fn unapproved_modalities_cannot_be_expressed() {
        for k in ModalityKind::ALL {
            let s = serde_json::to_string(&k).unwrap();
            assert_eq!(s, format!("\"{}\"", k.as_str()));
            assert_eq!(serde_json::from_str::<ModalityKind>(&s).unwrap(), k);
        }
        for bad in ["\"sensor\"", "\"camera\"", "\"lidar\"", "\"\"", "1"] {
            assert!(serde_json::from_str::<ModalityKind>(bad).is_err(), "{bad}");
        }
        let p: Result<ModalityPolicy, _> =
            serde_json::from_str(r#"{"enabled":["audio","sensor"]}"#);
        assert!(p.is_err());
    }

    #[test]
    fn capture_needs_both_sides_granted() {
        use PermissionStatus::*;
        for user in [Granted, Denied, Revoked, Unknown] {
            for platform in [Granted, Denied, Revoked, Unknown] {
                let p = EffectivePermission { user, platform };
                assert_eq!(p.allows_capture(), user == Granted && platform == Granted);
            }
        }
        assert!(ModalityKind::Audio.captures());
        assert!(ModalityKind::VisualFrame.captures());
        assert!(!ModalityKind::Ocr.captures());
        assert!(!ModalityKind::Captions.captures());
    }

    #[test]
    fn visual_capabilities_and_failure_codes_are_checked() {
        let ok = VisualCapabilities {
            formats: vec![PixelFormat::Rgba8],
            max_width: 1920,
            max_height: 1080,
        };
        ok.validate().unwrap();
        for bad in [
            VisualCapabilities {
                formats: vec![],
                ..ok.clone()
            },
            VisualCapabilities {
                formats: vec![PixelFormat::Rgba8, PixelFormat::Rgba8],
                ..ok.clone()
            },
            VisualCapabilities {
                max_width: 0,
                ..ok.clone()
            },
            VisualCapabilities {
                max_height: MAX_FRAME_SIDE + 1,
                ..ok.clone()
            },
        ] {
            assert_eq!(bad.validate().unwrap_err().code(), codes::INVALID_INPUT);
        }
        SourceState::Connected.validate().unwrap();
        SourceState::Failed {
            code: "camera_busy".into(),
        }
        .validate()
        .unwrap();
        for code in ["", "has space", "ünïcode", &"x".repeat(MAX_CODE_CHARS + 1)] {
            let s = SourceState::Failed {
                code: code.to_owned(),
            };
            assert!(s.validate().is_err(), "{code}");
        }
    }

    #[test]
    fn contracts_keep_their_wire_shape() {
        let input: ModalityInput = serde_json::from_str(
            r#"{"source":1,"sequence":4,"item":4,"revision":0,
                "payload":{"kind":"frame","interval":[{"ticks":120,"at":5000},{"ticks":121}],
                "width":640,"height":480,"format":"rgba8","integrity":{"integrity":"not_provided"}}}"#,
        )
        .unwrap();
        assert_eq!(input.source, SourceId(1));
        assert!(matches!(input.payload, InputPayload::Frame(_)));
        let scope: PermissionScope =
            serde_json::from_str(r#"{"scope":"source","source":2}"#).unwrap();
        assert_eq!(
            scope,
            PermissionScope::Source {
                source: SourceId(2)
            }
        );
        assert_eq!(ScopedDeviceId(3).to_string(), "sdev_3");
        assert_eq!(SourceId(3).to_string(), "src_3");
        let e = ModalityEvent::Capturing {
            modalities: vec![ModalityKind::Audio],
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["modality_event"], "capturing");
        assert_eq!(e.kind(), "capturing");
        // Session-only access is what travels with every observation.
        assert_eq!(
            serde_json::to_value(ModalityAccess::SESSION_ONLY).unwrap(),
            serde_json::json!({"visibility": "session", "persisted": false, "exportable": false})
        );
    }
}
