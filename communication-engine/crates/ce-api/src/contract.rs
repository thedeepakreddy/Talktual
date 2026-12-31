//! The v1 public contract catalog: versions, operations, scopes, frames
//! and the request bodies the gateway accepts (ADR-0040 §Contract).
//!
//! Compatibility rules:
//!
//! * Every frame carries the major version `v`. A server answers only the
//!   majors in [`SUPPORTED_VERSIONS`]; anything else is refused with
//!   `version.unsupported` and the supported list.
//! * Within a major, changes are additive only: new operations, new
//!   optional request fields, new response fields, new stream event kinds,
//!   new error codes. Each one bumps [`API_REVISION`]'s minor part.
//!   Clients ignore response fields and event kinds they do not know.
//! * Requests are strict: unknown fields are refused, so a typo is an error,
//!   not a silently ignored option. A client sends only the fields of the
//!   revision it targets.
//! * Removing or changing the meaning of anything is a breaking change and
//!   needs a new major at a new path (`/api/v2`). The deprecation window for
//!   the old major is the owner's decision (D-17); no operation is
//!   deprecated in v1.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// The major version this server speaks.
pub const API_VERSION: u32 = 1;
/// The `major.minor` revision of the catalog. The minor part grows with
/// additive changes only.
pub const API_REVISION: &str = "1.0";
/// Every major this server answers.
pub const SUPPORTED_VERSIONS: &[u32] = &[API_VERSION];
/// The schema version of the engine events a stream carries.
pub const EVENT_SCHEMA_VERSION: u16 = ce_core::event::EVENT_SCHEMA_VERSION;

/// What an operation does to server state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Changes nothing; safe to repeat.
    Read,
    /// Changes state.
    Write,
}

/// How an operation may be repeated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Idempotency {
    /// A read: repeating it changes nothing.
    Natural,
    /// A write that accepts an `idempotency_key`: a repeat with the same
    /// key and body returns the stored result instead of doing it again.
    Key,
    /// A write without keys: it must not be repeated blindly. Clients do
    /// not retry it; the SDK refuses to.
    Unsafe,
}

/// A permission a principal holds. Least privilege: each operation needs at
/// most one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Scope {
    /// Read health and readiness.
    #[serde(rename = "system:read")]
    SystemRead,
    /// Read the project's sessions.
    #[serde(rename = "sessions:read")]
    SessionsRead,
    /// Create and close the project's sessions.
    #[serde(rename = "sessions:write")]
    SessionsWrite,
    /// Open and resume event streams on the project's sessions.
    #[serde(rename = "streams:read")]
    StreamsRead,
    /// Receive the data of content-class events (transcripts, captions).
    /// Without it a stream carries only their kind.
    #[serde(rename = "content:read")]
    ContentRead,
    /// Read the project's usage and quotas.
    #[serde(rename = "usage:read")]
    UsageRead,
    /// Read the project's audit trail.
    #[serde(rename = "audit:read")]
    AuditRead,
    /// Create, list, rotate and revoke the project's API keys.
    #[serde(rename = "credentials:manage")]
    CredentialsManage,
}

impl Scope {
    /// Every scope, in order.
    pub const ALL: [Scope; 8] = [
        Scope::SystemRead,
        Scope::SessionsRead,
        Scope::SessionsWrite,
        Scope::StreamsRead,
        Scope::ContentRead,
        Scope::UsageRead,
        Scope::AuditRead,
        Scope::CredentialsManage,
    ];

    /// Stable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Scope::SystemRead => "system:read",
            Scope::SessionsRead => "sessions:read",
            Scope::SessionsWrite => "sessions:write",
            Scope::StreamsRead => "streams:read",
            Scope::ContentRead => "content:read",
            Scope::UsageRead => "usage:read",
            Scope::AuditRead => "audit:read",
            Scope::CredentialsManage => "credentials:manage",
        }
    }

    /// Every scope as a set.
    pub fn all() -> BTreeSet<Scope> {
        Scope::ALL.into_iter().collect()
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The v1 operations. The set is closed per revision; new operations are
/// additive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Operation {
    /// Versions, the catalog, limits and the caller's principal.
    SystemInfo,
    /// Health and readiness.
    SystemHealth,
    /// Present an API key for this connection.
    AuthAuthenticate,
    /// Create a session in the project.
    SessionsCreate,
    /// One of the project's sessions.
    SessionsGet,
    /// The project's sessions, newest first.
    SessionsList,
    /// Close a session the API created.
    SessionsClose,
    /// Open an event stream on a session.
    StreamsOpen,
    /// Re-attach a stream after a cursor.
    StreamsResume,
    /// Grant a stream more delivery credit.
    StreamsCredit,
    /// End a stream.
    StreamsCancel,
    /// The project's usage totals and recent usage events.
    UsageSummary,
    /// Compare the usage ledger with independent counters.
    UsageReconcile,
    /// Configured limits and their current use.
    QuotaStatus,
    /// The project's audit trail.
    AuditList,
    /// Create an API key (the secret is returned once).
    CredentialsCreate,
    /// The project's API keys (never their secrets).
    CredentialsList,
    /// Replace an API key's secret; the old one stops working.
    CredentialsRotate,
    /// Revoke an API key.
    CredentialsRevoke,
}

impl Operation {
    /// Every operation, in catalog order.
    pub const ALL: [Operation; 19] = [
        Operation::SystemInfo,
        Operation::SystemHealth,
        Operation::AuthAuthenticate,
        Operation::SessionsCreate,
        Operation::SessionsGet,
        Operation::SessionsList,
        Operation::SessionsClose,
        Operation::StreamsOpen,
        Operation::StreamsResume,
        Operation::StreamsCredit,
        Operation::StreamsCancel,
        Operation::UsageSummary,
        Operation::UsageReconcile,
        Operation::QuotaStatus,
        Operation::AuditList,
        Operation::CredentialsCreate,
        Operation::CredentialsList,
        Operation::CredentialsRotate,
        Operation::CredentialsRevoke,
    ];

    /// Stable wire name.
    pub const fn name(self) -> &'static str {
        match self {
            Operation::SystemInfo => "system.info",
            Operation::SystemHealth => "system.health",
            Operation::AuthAuthenticate => "auth.authenticate",
            Operation::SessionsCreate => "sessions.create",
            Operation::SessionsGet => "sessions.get",
            Operation::SessionsList => "sessions.list",
            Operation::SessionsClose => "sessions.close",
            Operation::StreamsOpen => "streams.open",
            Operation::StreamsResume => "streams.resume",
            Operation::StreamsCredit => "streams.credit",
            Operation::StreamsCancel => "streams.cancel",
            Operation::UsageSummary => "usage.summary",
            Operation::UsageReconcile => "usage.reconcile",
            Operation::QuotaStatus => "quota.status",
            Operation::AuditList => "audit.list",
            Operation::CredentialsCreate => "credentials.create",
            Operation::CredentialsList => "credentials.list",
            Operation::CredentialsRotate => "credentials.rotate",
            Operation::CredentialsRevoke => "credentials.revoke",
        }
    }

    /// The operation with this wire name.
    pub fn parse(name: &str) -> Option<Operation> {
        Operation::ALL.into_iter().find(|op| op.name() == name)
    }

    /// What it does to server state.
    pub const fn effect(self) -> Effect {
        match self.idempotency() {
            Idempotency::Natural => Effect::Read,
            Idempotency::Key | Idempotency::Unsafe => Effect::Write,
        }
    }

    /// How it may be repeated.
    pub const fn idempotency(self) -> Idempotency {
        match self {
            Operation::SystemInfo
            | Operation::SystemHealth
            | Operation::SessionsGet
            | Operation::SessionsList
            | Operation::UsageSummary
            | Operation::UsageReconcile
            | Operation::QuotaStatus
            | Operation::AuditList
            | Operation::CredentialsList => Idempotency::Natural,
            Operation::SessionsCreate | Operation::SessionsClose | Operation::CredentialsRevoke => {
                Idempotency::Key
            }
            // Authenticating binds the connection; opening, resuming,
            // crediting and cancelling a stream change delivery state;
            // creating or rotating a key returns a secret once and must
            // never be replayed from a store.
            Operation::AuthAuthenticate
            | Operation::StreamsOpen
            | Operation::StreamsResume
            | Operation::StreamsCredit
            | Operation::StreamsCancel
            | Operation::CredentialsCreate
            | Operation::CredentialsRotate => Idempotency::Unsafe,
        }
    }

    /// The scope it needs, if any. `system.info` and `auth.authenticate`
    /// need none (version negotiation and signing in).
    pub const fn scope(self) -> Option<Scope> {
        match self {
            Operation::SystemInfo | Operation::AuthAuthenticate => None,
            Operation::SystemHealth => Some(Scope::SystemRead),
            Operation::SessionsGet | Operation::SessionsList => Some(Scope::SessionsRead),
            Operation::SessionsCreate | Operation::SessionsClose => Some(Scope::SessionsWrite),
            Operation::StreamsOpen
            | Operation::StreamsResume
            | Operation::StreamsCredit
            | Operation::StreamsCancel => Some(Scope::StreamsRead),
            Operation::UsageSummary | Operation::UsageReconcile | Operation::QuotaStatus => {
                Some(Scope::UsageRead)
            }
            Operation::AuditList => Some(Scope::AuditRead),
            Operation::CredentialsCreate
            | Operation::CredentialsList
            | Operation::CredentialsRotate
            | Operation::CredentialsRevoke => Some(Scope::CredentialsManage),
        }
    }

    /// Whether the request must name a project.
    pub const fn project_scoped(self) -> bool {
        !matches!(self, Operation::SystemInfo | Operation::AuthAuthenticate)
    }

    /// Whether an anonymous connection may call it.
    pub const fn anonymous(self) -> bool {
        matches!(self, Operation::SystemInfo | Operation::AuthAuthenticate)
    }

    /// Its catalog entry.
    pub fn entry(self) -> CatalogEntry {
        CatalogEntry {
            op: self.name(),
            effect: self.effect(),
            idempotency: self.idempotency(),
            scope: self.scope(),
            project_scoped: self.project_scoped(),
            since: "1.0",
            deprecated: None,
        }
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A deprecation notice. None exists in v1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Deprecation {
    /// Revision that deprecated it.
    pub since: &'static str,
    /// What to use instead.
    pub replacement: Option<&'static str>,
}

/// One operation in the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CatalogEntry {
    /// Wire name.
    pub op: &'static str,
    /// Read or write.
    pub effect: Effect,
    /// How it may be repeated.
    pub idempotency: Idempotency,
    /// Scope it needs.
    pub scope: Option<Scope>,
    /// Whether requests name a project.
    pub project_scoped: bool,
    /// Revision that added it.
    pub since: &'static str,
    /// Set when deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<Deprecation>,
}

/// The catalog, in order.
pub fn catalog() -> Vec<CatalogEntry> {
    Operation::ALL.into_iter().map(Operation::entry).collect()
}

/// A request frame, after the version check. Unknown fields are refused.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestFrame {
    /// Major version.
    pub v: u32,
    /// Client request id (1 to 64 of `A-Z a-z 0-9 . _ : -`).
    pub id: String,
    /// Operation wire name.
    pub op: String,
    /// The project the request acts in.
    #[serde(default)]
    pub project: Option<String>,
    /// Only for operations whose idempotency is `key`.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Relative deadline in milliseconds from receipt (at least 1).
    #[serde(default)]
    pub deadline_ms: Option<u64>,
    /// Operation body; absent means `{}`.
    #[serde(default)]
    pub body: serde_json::Value,
}

/// `sessions.create`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSessionBody {
    /// Consumer-defined mode id (dot-namespaced, e.g. `example.chat`).
    #[serde(default)]
    pub mode: Option<String>,
}

/// A request naming one session.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionBody {
    /// Public session id.
    pub session: String,
}

/// `sessions.list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListBody {
    /// Most entries to return (capped by the server's list limit).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `streams.open`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenStreamBody {
    /// Public session id.
    pub session: String,
    /// Deliver the data of content-class events. Needs `content:read`.
    #[serde(default)]
    pub include_content: bool,
    /// Items the server may send before the client grants more (at least
    /// 1, at most the stream capacity). Absent means the stream capacity.
    #[serde(default)]
    pub credit: Option<u32>,
}

/// `streams.resume`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeStreamBody {
    /// Stream id.
    pub stream: String,
    /// The last sequence the client holds (0 for none).
    pub after: u64,
    /// New credit, as in `streams.open`.
    #[serde(default)]
    pub credit: Option<u32>,
}

/// `streams.credit`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreditBody {
    /// Stream id.
    pub stream: String,
    /// Items to add to the credit (at least 1).
    pub credit: u32,
}

/// A request naming one stream.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamBody {
    /// Stream id.
    pub stream: String,
}

/// `auth.authenticate`.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticateBody {
    /// The API key.
    pub key: String,
}

impl fmt::Debug for AuthenticateBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthenticateBody { key: <redacted> }")
    }
}

/// `credentials.create`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCredentialBody {
    /// Scopes, a subset of the caller's.
    pub scopes: Vec<Scope>,
    /// Expiry as Unix milliseconds; absent means no expiry.
    #[serde(default)]
    pub expires_at_ms: Option<u64>,
}

/// A request naming one credential.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialBody {
    /// Credential id.
    pub credential: String,
}

/// `audit.list` and `usage.summary`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentBody {
    /// Most entries to return (capped by the server's list limit).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Whether `s` is a valid client-chosen token (request ids, idempotency
/// keys): 1 to `max` of `A-Z a-z 0-9 . _ : -`.
pub fn valid_token(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_round_trips_and_has_one_scope_at_most() {
        for op in Operation::ALL {
            assert_eq!(Operation::parse(op.name()), Some(op));
            assert_eq!(op.anonymous(), op.scope().is_none(), "{op}");
            assert_eq!(op.anonymous(), !op.project_scoped(), "{op}");
        }
        assert_eq!(Operation::parse("sessions.delete"), None);
        let names: BTreeSet<_> = Operation::ALL.iter().map(|o| o.name()).collect();
        assert_eq!(names.len(), Operation::ALL.len());
    }

    #[test]
    fn reads_are_natural_and_secrets_are_never_replayed() {
        for op in Operation::ALL {
            assert_eq!(
                op.effect() == Effect::Read,
                op.idempotency() == Idempotency::Natural
            );
        }
        // A stored response holding a secret would hand it out twice.
        assert_eq!(
            Operation::CredentialsCreate.idempotency(),
            Idempotency::Unsafe
        );
        assert_eq!(
            Operation::CredentialsRotate.idempotency(),
            Idempotency::Unsafe
        );
    }

    #[test]
    fn scopes_keep_their_wire_names() {
        for s in Scope::ALL {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
            let back: Scope = serde_json::from_value(serde_json::json!(s.as_str())).unwrap();
            assert_eq!(back, s);
        }
    }

    #[test]
    fn frames_refuse_unknown_fields_and_bodies_hide_keys() {
        let ok: RequestFrame =
            serde_json::from_str(r#"{"v":1,"id":"r1","op":"system.info"}"#).unwrap();
        assert_eq!(ok.body, serde_json::Value::Null);
        assert!(
            serde_json::from_str::<RequestFrame>(r#"{"v":1,"id":"r1","op":"x","extra":1}"#)
                .is_err()
        );
        let body: AuthenticateBody = serde_json::from_str(r#"{"key":"cek_1.abc"}"#).unwrap();
        assert!(!format!("{body:?}").contains("abc"));
    }

    #[test]
    fn tokens_are_bounded_and_plain() {
        assert!(valid_token("req-1:a.b_c", 64));
        assert!(!valid_token("", 64));
        assert!(!valid_token("a b", 64));
        assert!(!valid_token("é", 64));
        assert!(!valid_token(&"a".repeat(65), 64));
    }
}
