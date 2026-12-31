//! Communication Engine versioned public API (Phase 14, ADR-0040).
//!
//! The engine's own interfaces stay internal. This crate is the one surface
//! external clients use:
//!
//! * [`contract`]: the v1 operation catalog, request frames and bodies,
//!   scopes, effects and idempotency classes;
//! * [`error`]: the stable error envelope; engine errors are mapped to
//!   public categories and their messages are dropped;
//! * [`auth`]: projects, principals and the API-key lifecycle behind a
//!   digest seam (no hashing library is approved yet: A-5);
//! * [`stream`]: resumable, credit-based event streams with cursors, gaps
//!   and a terminal item;
//! * [`metering`]: server-authoritative usage with dedupe keys and
//!   reconciliation, configured quotas only (A-6), and the audit trail;
//! * [`gateway`]: the transport-neutral pipeline a host (the Talktual
//!   bridge) drives.
//!
//! The crate starts no task and opens no socket: the host owns transport,
//! threads and the engine.

#![forbid(unsafe_code)]

pub mod auth;
pub mod contract;
pub mod error;
pub mod gateway;
pub mod metering;
pub mod stream;

pub use auth::{
    CredentialBackend, LocalPrincipal, OsRandomSecrets, Principal, ProjectId, SecretDigest,
    SecretSource,
};
pub use contract::{API_REVISION, API_VERSION, Operation, Scope};
pub use error::{ApiError, ApiErrorCategory};
pub use gateway::{Connection, Gateway, GatewayConfig, Outbound, ResponseFrame};
pub use metering::{QuotaConfig, QuotaLimit, QuotaWindow};
