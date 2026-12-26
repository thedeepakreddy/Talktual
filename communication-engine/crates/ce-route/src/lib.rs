//! Communication Engine routing and resilience logic (Phase 12, ADR-0038).
//!
//! Pure and synchronous: every function takes the time as an argument, no
//! function blocks, spawns, sleeps or reads a clock. The runtime owns the
//! state, the workers and the events; this crate decides.
//!
//! * [`policy`]: the policy in force from a host default and a session's own.
//! * [`router`]: which adapter runs, and why the others do not.
//! * [`governor`]: a resource snapshot from existing telemetry, and what an
//!   old or missing one means.
//! * [`circuit`]: closed, open, half-open.
//! * [`retry`]: how often, how long and when another route may start.

pub mod circuit;
pub mod governor;
pub mod policy;
pub mod retry;
pub mod router;
