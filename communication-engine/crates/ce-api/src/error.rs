//! The stable error envelope (ADR-0040 §Errors).
//!
//! An error names a closed public [`ApiErrorCategory`], a stable dotted
//! `code`, a message written for clients (never an internal message), the
//! request and correlation ids, whether repeating the same request may
//! succeed, and structured details that hold only operational values.
//! Engine errors are mapped by category; the engine's own code is kept as
//! the `engine_code` detail, its message and context are not.

use std::borrow::Cow;

use ce_core::error::{CeError, ErrorCategory};
use serde::Serialize;
use serde_json::{Map, Value};

/// Public error categories. Closed within a major version; new categories
/// are a breaking change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiErrorCategory {
    /// Malformed or invalid request.
    InvalidRequest,
    /// The frame's major version is not served.
    UnsupportedVersion,
    /// No valid principal for this request.
    Unauthenticated,
    /// The principal lacks the scope.
    Forbidden,
    /// No such resource in the caller's project (also what another
    /// project's resource looks like).
    NotFound,
    /// The resource is in a state that does not allow this.
    Conflict,
    /// A configured rate limit refused the request.
    RateLimited,
    /// A configured quota is used up.
    QuotaExceeded,
    /// The request's deadline passed before it finished.
    DeadlineExceeded,
    /// The frame is larger than the server accepts.
    PayloadTooLarge,
    /// The capability is unavailable (not approved, saturated, shutting
    /// down).
    Unavailable,
    /// The operation was cancelled.
    Cancelled,
    /// A server fault.
    Internal,
}

impl ApiErrorCategory {
    /// Stable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            ApiErrorCategory::InvalidRequest => "invalid_request",
            ApiErrorCategory::UnsupportedVersion => "unsupported_version",
            ApiErrorCategory::Unauthenticated => "unauthenticated",
            ApiErrorCategory::Forbidden => "forbidden",
            ApiErrorCategory::NotFound => "not_found",
            ApiErrorCategory::Conflict => "conflict",
            ApiErrorCategory::RateLimited => "rate_limited",
            ApiErrorCategory::QuotaExceeded => "quota_exceeded",
            ApiErrorCategory::DeadlineExceeded => "deadline_exceeded",
            ApiErrorCategory::PayloadTooLarge => "payload_too_large",
            ApiErrorCategory::Unavailable => "unavailable",
            ApiErrorCategory::Cancelled => "cancelled",
            ApiErrorCategory::Internal => "internal",
        }
    }
}

/// An error as clients receive it, inside a response frame that carries
/// the request id and the gateway's correlation id.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ApiError {
    /// Public category.
    pub category: ApiErrorCategory,
    /// Stable dotted code, e.g. `session.not_found`.
    pub code: Cow<'static, str>,
    /// Message safe for clients.
    pub message: Cow<'static, str>,
    /// Whether repeating the same request later may succeed.
    pub retryable: bool,
    /// Operational details only (no content, no secrets).
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub details: Map<String, Value>,
}

impl ApiError {
    /// A new error.
    pub fn new(
        category: ApiErrorCategory,
        code: impl Into<Cow<'static, str>>,
        message: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            category,
            code: code.into(),
            message: message.into(),
            retryable: matches!(
                category,
                ApiErrorCategory::RateLimited | ApiErrorCategory::DeadlineExceeded
            ),
            details: Map::new(),
        }
    }

    /// Add an operational detail.
    pub fn detail(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.details.insert(key.to_owned(), value.into());
        self
    }

    /// Override retryability.
    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    /// `invalid_request`.
    pub fn invalid(code: &'static str, message: &'static str) -> Self {
        Self::new(ApiErrorCategory::InvalidRequest, code, message)
    }

    /// `not_found`, identical for unknown ids and other projects' ids.
    pub fn not_found(code: &'static str) -> Self {
        Self::new(
            ApiErrorCategory::NotFound,
            code,
            "no such resource in this project",
        )
    }

    /// `conflict`.
    pub fn conflict(code: &'static str, message: &'static str) -> Self {
        Self::new(ApiErrorCategory::Conflict, code, message)
    }

    /// `unavailable`.
    pub fn unavailable(code: &'static str, message: &'static str) -> Self {
        Self::new(ApiErrorCategory::Unavailable, code, message)
    }

    /// Map an engine error. The engine's message and context are dropped;
    /// its code is kept as `engine_code`.
    pub fn from_engine(e: &CeError) -> Self {
        let (category, code, message) = match e.category() {
            ErrorCategory::InvalidConfig | ErrorCategory::InvalidInput => (
                ApiErrorCategory::InvalidRequest,
                "engine.invalid_input",
                "the engine refused the input",
            ),
            ErrorCategory::Lifecycle => (
                ApiErrorCategory::Conflict,
                "engine.lifecycle",
                "the resource is not in a state that allows this",
            ),
            ErrorCategory::CapabilityResolution => (
                ApiErrorCategory::Unavailable,
                "engine.capability_unavailable",
                "the capability is not available",
            ),
            ErrorCategory::QueueSaturated => (
                ApiErrorCategory::Unavailable,
                "engine.saturated",
                "the engine is busy",
            ),
            ErrorCategory::Cancelled => (
                ApiErrorCategory::Cancelled,
                "engine.cancelled",
                "the operation was cancelled",
            ),
            ErrorCategory::Timeout => (
                ApiErrorCategory::DeadlineExceeded,
                "engine.timeout",
                "the engine did not answer in time",
            ),
            ErrorCategory::Provider | ErrorCategory::Device => (
                ApiErrorCategory::Unavailable,
                "engine.provider_failed",
                "a provider failed",
            ),
            ErrorCategory::Unauthorized => (
                ApiErrorCategory::Forbidden,
                "engine.not_permitted",
                "consent or permission does not allow this",
            ),
            ErrorCategory::Shutdown => (
                ApiErrorCategory::Unavailable,
                "engine.shutdown",
                "the engine is shutting down",
            ),
            _ => (
                ApiErrorCategory::Internal,
                "engine.internal",
                "internal error",
            ),
        };
        Self::new(category, code, message)
            .retryable(e.is_retryable())
            .detail("engine_code", e.code().to_owned())
    }
}

/// Strip quoted values from a parser message so a malformed body never
/// echoes what it held (field names in backticks stay).
pub fn sanitize_parse_message(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut quoted = false;
    for c in message.chars() {
        if c == '"' {
            if !quoted {
                out.push_str("\"…\"");
            }
            quoted = !quoted;
        } else if !quoted {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_errors_keep_their_code_but_not_their_message() {
        let e = CeError::new(
            ErrorCategory::Provider,
            "asr.vendor_exploded",
            "vendor X at host Y failed",
        );
        let api = ApiError::from_engine(&e);
        assert_eq!(api.category, ApiErrorCategory::Unavailable);
        assert_eq!(api.details["engine_code"], "asr.vendor_exploded");
        let json = serde_json::to_string(&api).unwrap();
        assert!(!json.contains("vendor X"), "{json}");
        let busy = ApiError::from_engine(&CeError::new(
            ErrorCategory::QueueSaturated,
            "q.full",
            "full",
        ));
        assert!(busy.retryable);
    }

    #[test]
    fn parse_messages_lose_their_values() {
        let m = r#"invalid type: string "secret-value", expected u32 at line 1 column 9"#;
        let s = sanitize_parse_message(m);
        assert!(!s.contains("secret"), "{s}");
        assert!(s.contains("expected u32"));
        assert_eq!(
            sanitize_parse_message("unknown field `x`, expected `y`"),
            "unknown field `x`, expected `y`"
        );
    }

    #[test]
    fn envelope_shape_is_stable() {
        let e = ApiError::not_found("session.not_found");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({
                "category": "not_found",
                "code": "session.not_found",
                "message": "no such resource in this project",
                "retryable": false
            })
        );
    }
}
