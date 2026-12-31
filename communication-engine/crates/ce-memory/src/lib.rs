//! Communication Engine session memory, timeline and REWIND (Phase 11,
//! ADR-0037).
//!
//! Pure and synchronous: no I/O, no clock, no runtime. The runtime calls
//! [`Memory::observe`] for every published envelope of a session whose
//! host started memory, and the query, REWIND and erasure methods on
//! command. Every method that can change state leaves its events in
//! [`Memory::take_events`].
//!
//! * **Gate.** [`Memory::start`] refuses without granted `Retention`
//!   consent, with an invalid policy, or with a retention that outlasts the
//!   session's.
//! * **Journal.** Records are sealed (`fnv1a64`, non-cryptographic) and
//!   verified on every read. A failure quarantines the record: it leaves
//!   the indexes, is never returned, and leaves a gap.
//! * **Store.** [`JournalStore`] is the seam; [`InMemoryJournal`] the only
//!   implementation. Nothing is written to disk.
//! * **Indexes.** By (event time, sequence), by (recording time, sequence)
//!   and by utterance. [`Memory::rebuild`] rebuilds them from the store.
//! * **Clock maps.** [`sync`] fits frame/time points per stream under the
//!   ADR-0032 re-anchor rule.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod classify;
pub mod integrity;
mod memory;
pub mod store;
pub mod sync;

pub use memory::{
    IndexSnapshot, MAX_GAPS, MAX_KIND_CHARS, MAX_QUERY_KINDS, MAX_STREAMS, Memory, RebuildReport,
    StartContext,
};
pub use store::{InMemoryJournal, JournalStore, StoreError};
