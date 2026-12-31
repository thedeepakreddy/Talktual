//! Communication Engine modalities, devices, permissions and captions
//! (Phase 13, ADR-0039).
//!
//! Pure and synchronous: no I/O, no clock, no runtime. The runtime owns one
//! [`Modalities`] per session whose host started them, feeds it what it
//! needs (the audio device catalog, the derived audio permission, the
//! session's capture state, transcript revisions and speaker segments) and
//! publishes what it leaves in [`Modalities::take_events`].
//!
//! * **Closed set.** Only the [`ModalityKind`](ce_core::modality::ModalityKind)
//!   values exist; a modality the policy does not enable is refused with
//!   `modality.not_enabled`.
//! * **Permissions.** Audio is derived from `Capture` consent and the
//!   platform permission ([`permission::audio_permission`]), so it always
//!   agrees with the Phase 2 capture gate. Visual permission is reported by
//!   the host, per side (user, platform) and scope (session, source); both
//!   sides must be granted. Losing it refuses frames at once and releases
//!   the frames held for OCR.
//! * **Devices.** Audio input devices from the catalog, under ids scoped to
//!   the session; visual sources as the host declares them. No names.
//! * **Alignment.** Monotonic stamps are kept; source clocks are mapped
//!   with the Phase 11 clock-map rules ([`ce_memory::sync::SyncTrack`]). A
//!   time no segment covers is `unaligned`, never guessed.
//! * **Order.** Per-source delivery sequences: gaps are reported,
//!   duplicates ignored, late inputs inside the window accepted as
//!   reordered, older ones refused. Item revisions only move forward.
//! * **Captions.** Built from the session's transcript revisions and, when
//!   the user asks, its speaker segments.
//! * **Health.** Per modality; one failing never stops another.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod captions;
mod modalities;
pub mod normalize;
pub mod permission;
mod source;

pub use modalities::{AudioInput, MAX_DEVICES, Modalities, data_class};
pub use source::SEQUENCE_WINDOW;
