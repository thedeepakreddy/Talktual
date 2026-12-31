//! Server-authoritative usage, reconciliation, quotas and the audit trail
//! (ADR-0040 §Metering).
//!
//! * **Authoritative.** Only the gateway records usage, at the point the
//!   work is done; clients report nothing.
//! * **Duplicate resistant.** Every usage event has a dedupe key. A key the
//!   ledger has seen is refused and counted, so an idempotent replay or a
//!   re-delivered stream item is never counted twice.
//! * **Reconcilable.** Totals are kept apart from the bounded list of recent
//!   events, and the gateway compares them with counts kept by other parts
//!   (the session index, the audit trail, the streams).
//! * **Quotas.** Limits come from configuration only (D-11, A-6): none is
//!   built in, and without configuration nothing is limited. There is no
//!   pricing: dimensions are measures, not prices.

use std::collections::{BTreeMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::auth::ProjectId;
use crate::error::{ApiError, ApiErrorCategory};

/// A measured dimension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    /// Accepted requests that did work (replays excluded).
    Requests,
    /// Sessions the API created.
    SessionsCreated,
    /// Stream items delivered for the first time.
    StreamItemsDelivered,
}

impl Dimension {
    /// Every dimension, in order.
    pub const ALL: [Dimension; 3] = [
        Dimension::Requests,
        Dimension::SessionsCreated,
        Dimension::StreamItemsDelivered,
    ];

    /// Whether a quota can be enforced on it before the work happens.
    /// Stream delivery is governed by credit instead.
    pub const fn enforceable(self) -> bool {
        matches!(self, Dimension::Requests | Dimension::SessionsCreated)
    }
}

/// One usage event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UsageEvent {
    /// Ledger id.
    pub id: String,
    /// Project charged.
    pub project: ProjectId,
    /// Dimension.
    pub dimension: Dimension,
    /// Quantity.
    pub quantity: u64,
    /// When, Unix milliseconds.
    pub at_ms: u64,
    /// The operation, when a request caused it.
    pub operation: Option<&'static str>,
    /// The client's request id, when a request caused it.
    pub request_id: Option<String>,
    /// The gateway's correlation id.
    pub correlation_id: String,
    /// Audit label of the principal (`local`, `credential:<id>`).
    pub principal: String,
    /// The dedupe key.
    pub dedupe_key: String,
    /// Who recorded it.
    pub recorded_by: &'static str,
}

/// What a caller supplies to record usage.
#[derive(Clone, Debug)]
pub struct UsageDraft {
    /// Project charged.
    pub project: ProjectId,
    /// Dimension.
    pub dimension: Dimension,
    /// Quantity (zero is not recorded).
    pub quantity: u64,
    /// Operation.
    pub operation: Option<&'static str>,
    /// Request id.
    pub request_id: Option<String>,
    /// Correlation id.
    pub correlation_id: String,
    /// Principal label.
    pub principal: String,
    /// Dedupe key.
    pub dedupe_key: String,
}

/// The usage ledger, all projects.
#[derive(Debug)]
pub struct UsageLedger {
    recent: VecDeque<UsageEvent>,
    recent_cap: usize,
    totals: BTreeMap<(ProjectId, Dimension), u64>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    seen_cap: usize,
    duplicates: BTreeMap<ProjectId, u64>,
    next: u64,
}

impl UsageLedger {
    /// A ledger keeping `recent_cap` events and `seen_cap` dedupe keys.
    pub fn new(recent_cap: usize, seen_cap: usize) -> Self {
        Self {
            recent: VecDeque::new(),
            recent_cap: recent_cap.max(1),
            totals: BTreeMap::new(),
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            seen_cap: seen_cap.max(1),
            duplicates: BTreeMap::new(),
            next: 1,
        }
    }

    /// Record usage. Returns false for a duplicate key or a zero quantity.
    pub fn record(&mut self, draft: UsageDraft, at_ms: u64) -> bool {
        if draft.quantity == 0 {
            return false;
        }
        if self.seen.contains(&draft.dedupe_key) {
            *self.duplicates.entry(draft.project).or_insert(0) += 1;
            return false;
        }
        if self.seen_order.len() >= self.seen_cap {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        self.seen.insert(draft.dedupe_key.clone());
        self.seen_order.push_back(draft.dedupe_key.clone());
        *self
            .totals
            .entry((draft.project.clone(), draft.dimension))
            .or_insert(0) += draft.quantity;
        if self.recent.len() >= self.recent_cap {
            self.recent.pop_front();
        }
        let id = format!("use_{}", self.next);
        self.next += 1;
        self.recent.push_back(UsageEvent {
            id,
            project: draft.project,
            dimension: draft.dimension,
            quantity: draft.quantity,
            at_ms,
            operation: draft.operation,
            request_id: draft.request_id,
            correlation_id: draft.correlation_id,
            principal: draft.principal,
            dedupe_key: draft.dedupe_key,
            recorded_by: "ce-api gateway",
        });
        true
    }

    /// A project's total for one dimension.
    pub fn total(&self, project: &ProjectId, dimension: Dimension) -> u64 {
        self.totals
            .get(&(project.clone(), dimension))
            .copied()
            .unwrap_or(0)
    }

    /// A project's totals for every dimension.
    pub fn totals(&self, project: &ProjectId) -> BTreeMap<Dimension, u64> {
        Dimension::ALL
            .into_iter()
            .map(|d| (d, self.total(project, d)))
            .collect()
    }

    /// Duplicates refused for a project.
    pub fn duplicates(&self, project: &ProjectId) -> u64 {
        self.duplicates.get(project).copied().unwrap_or(0)
    }

    /// A project's most recent events, newest first.
    pub fn recent(&self, project: &ProjectId, limit: usize) -> Vec<UsageEvent> {
        self.recent
            .iter()
            .rev()
            .filter(|e| &e.project == project)
            .take(limit)
            .cloned()
            .collect()
    }
}

/// One line of a reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReconcileLine {
    /// Dimension.
    pub dimension: Dimension,
    /// The ledger's total.
    pub ledger: u64,
    /// The independent count.
    pub observed: u64,
    /// Where the independent count comes from.
    pub observed_from: &'static str,
    /// Whether they agree.
    pub matches: bool,
}

/// A quota window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuotaWindow {
    /// For the life of the gateway process.
    Total,
    /// Fixed windows aligned to the Unix epoch.
    Fixed {
        /// Window length in seconds (at least 1).
        seconds: u32,
    },
}

/// One configured limit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaLimit {
    /// What it limits (`requests` or `sessions_created`).
    pub dimension: Dimension,
    /// The project it applies to; absent means each project separately.
    pub project: Option<ProjectId>,
    /// The window.
    pub window: QuotaWindow,
    /// Most units per window (at least 1).
    pub max: u64,
}

/// Configured limits. Empty by default: nothing is limited until the owner
/// supplies values (A-6).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaConfig {
    /// The limits.
    pub limits: Vec<QuotaLimit>,
}

impl QuotaConfig {
    /// Validate the configuration.
    pub fn validate(&self) -> Result<(), ApiError> {
        for l in &self.limits {
            if !l.dimension.enforceable() {
                return Err(ApiError::invalid(
                    "quota.dimension_not_enforceable",
                    "only requests and sessions_created can be limited",
                ));
            }
            if l.max == 0 || matches!(l.window, QuotaWindow::Fixed { seconds: 0 }) {
                return Err(ApiError::invalid(
                    "quota.invalid",
                    "a limit needs a positive maximum and window",
                ));
            }
        }
        Ok(())
    }
}

/// One limit's state for a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuotaUse {
    /// Dimension.
    pub dimension: Dimension,
    /// Window.
    pub window: QuotaWindow,
    /// Maximum.
    pub max: u64,
    /// Used in the current window.
    pub used: u64,
    /// Left in the current window.
    pub remaining: u64,
    /// When the window resets, Unix milliseconds (fixed windows).
    pub resets_at_ms: Option<u64>,
}

/// Enforces configured limits.
#[derive(Debug, Default)]
pub struct QuotaEnforcer {
    config: QuotaConfig,
    used: BTreeMap<(usize, ProjectId), (u64, u64)>,
}

impl QuotaEnforcer {
    /// An enforcer for `config` (validated by the caller).
    pub fn new(config: QuotaConfig) -> Self {
        Self {
            config,
            used: BTreeMap::new(),
        }
    }

    /// Whether any limit is configured.
    pub fn configured(&self) -> bool {
        !self.config.limits.is_empty()
    }

    fn window_start(window: QuotaWindow, now_ms: u64) -> u64 {
        match window {
            QuotaWindow::Total => 0,
            QuotaWindow::Fixed { seconds } => {
                let len = u64::from(seconds) * 1_000;
                now_ms - now_ms % len
            }
        }
    }

    fn applies(l: &QuotaLimit, project: &ProjectId, dimension: Dimension) -> bool {
        l.dimension == dimension && l.project.as_ref().is_none_or(|p| p == project)
    }

    fn used_now(&self, i: usize, l: &QuotaLimit, project: &ProjectId, now_ms: u64) -> u64 {
        let start = Self::window_start(l.window, now_ms);
        match self.used.get(&(i, project.clone())) {
            Some((s, n)) if *s == start => *n,
            _ => 0,
        }
    }

    /// Refuse if `quantity` more would exceed a limit.
    pub fn check(
        &self,
        project: &ProjectId,
        dimension: Dimension,
        quantity: u64,
        now_ms: u64,
    ) -> Result<(), ApiError> {
        for (i, l) in self.config.limits.iter().enumerate() {
            if !Self::applies(l, project, dimension) {
                continue;
            }
            let used = self.used_now(i, l, project, now_ms);
            if used.saturating_add(quantity) > l.max {
                let err = match l.window {
                    QuotaWindow::Total => ApiError::new(
                        ApiErrorCategory::QuotaExceeded,
                        "quota.exceeded",
                        "the project's configured quota is used up",
                    ),
                    QuotaWindow::Fixed { seconds } => {
                        let start = Self::window_start(l.window, now_ms);
                        let reset = start + u64::from(seconds) * 1_000;
                        ApiError::new(
                            ApiErrorCategory::RateLimited,
                            "quota.rate_limited",
                            "the project's configured rate limit refused the request",
                        )
                        .detail("retry_after_ms", reset - now_ms)
                    }
                };
                return Err(err
                    .detail(
                        "dimension",
                        serde_json::to_value(dimension).unwrap_or_default(),
                    )
                    .detail("limit", l.max));
            }
        }
        Ok(())
    }

    /// Count `quantity` against every applicable limit.
    pub fn consume(
        &mut self,
        project: &ProjectId,
        dimension: Dimension,
        quantity: u64,
        now_ms: u64,
    ) {
        for (i, l) in self.config.limits.iter().enumerate() {
            if !Self::applies(l, project, dimension) {
                continue;
            }
            let start = Self::window_start(l.window, now_ms);
            let entry = self.used.entry((i, project.clone())).or_insert((start, 0));
            if entry.0 != start {
                *entry = (start, 0);
            }
            entry.1 = entry.1.saturating_add(quantity);
        }
    }

    /// The project's limits and their use.
    pub fn status(&self, project: &ProjectId, now_ms: u64) -> Vec<QuotaUse> {
        self.config
            .limits
            .iter()
            .enumerate()
            .filter(|(_, l)| l.project.as_ref().is_none_or(|p| p == project))
            .map(|(i, l)| {
                let used = self.used_now(i, l, project, now_ms);
                QuotaUse {
                    dimension: l.dimension,
                    window: l.window,
                    max: l.max,
                    used,
                    remaining: l.max.saturating_sub(used),
                    resets_at_ms: match l.window {
                        QuotaWindow::Total => None,
                        QuotaWindow::Fixed { seconds } => {
                            Some(Self::window_start(l.window, now_ms) + u64::from(seconds) * 1_000)
                        }
                    },
                }
            })
            .collect()
    }
}

/// One audited request. No bodies, no secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AuditRecord {
    /// When, Unix milliseconds.
    pub at_ms: u64,
    /// Gateway correlation id.
    pub correlation_id: String,
    /// Client request id, when valid.
    pub request_id: Option<String>,
    /// Operation, when known.
    pub op: Option<&'static str>,
    /// Project, when resolved.
    pub project: Option<ProjectId>,
    /// Principal label (`anonymous` when none).
    pub principal: String,
    /// `ok` or the error code.
    pub outcome: String,
    /// Whether a stored result was replayed.
    pub replayed: bool,
}

/// Per-project audit counts, kept apart from the bounded list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AuditCounts {
    /// Requests that did work.
    pub ok: u64,
    /// Replayed requests.
    pub replayed: u64,
    /// Refused or failed requests.
    pub refused: u64,
}

/// The audit trail.
#[derive(Debug)]
pub struct AuditLog {
    recent: VecDeque<AuditRecord>,
    cap: usize,
    counts: BTreeMap<ProjectId, AuditCounts>,
    unscoped_refused: u64,
}

impl AuditLog {
    /// A trail keeping `cap` records.
    pub fn new(cap: usize) -> Self {
        Self {
            recent: VecDeque::new(),
            cap: cap.max(1),
            counts: BTreeMap::new(),
            unscoped_refused: 0,
        }
    }

    /// Append a record.
    pub fn record(&mut self, r: AuditRecord) {
        let ok = r.outcome == "ok";
        match &r.project {
            Some(p) => {
                let c = self.counts.entry(p.clone()).or_default();
                match (ok, r.replayed) {
                    (true, true) => c.replayed += 1,
                    (true, false) => c.ok += 1,
                    (false, _) => c.refused += 1,
                }
            }
            None if !ok => self.unscoped_refused += 1,
            None => {}
        }
        if self.recent.len() >= self.cap {
            self.recent.pop_front();
        }
        self.recent.push_back(r);
    }

    /// A project's counts.
    pub fn counts(&self, project: &ProjectId) -> AuditCounts {
        self.counts.get(project).copied().unwrap_or_default()
    }

    /// Refusals that named no project (malformed frames, anonymous calls).
    pub fn unscoped_refused(&self) -> u64 {
        self.unscoped_refused
    }

    /// A project's most recent records, newest first.
    pub fn recent(&self, project: &ProjectId, limit: usize) -> Vec<AuditRecord> {
        self.recent
            .iter()
            .rev()
            .filter(|r| r.project.as_ref() == Some(project))
            .take(limit)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> ProjectId {
        ProjectId::new(s).unwrap()
    }

    fn draft(project: &str, key: &str, q: u64) -> UsageDraft {
        UsageDraft {
            project: p(project),
            dimension: Dimension::Requests,
            quantity: q,
            operation: Some("system.health"),
            request_id: None,
            correlation_id: "gw_1".into(),
            principal: "local".into(),
            dedupe_key: key.into(),
        }
    }

    #[test]
    fn duplicates_are_refused_and_counted_and_totals_outlive_the_list() {
        let mut l = UsageLedger::new(2, 100);
        assert!(l.record(draft("a", "k1", 1), 1));
        assert!(!l.record(draft("a", "k1", 1), 2));
        assert!(!l.record(draft("a", "k0", 0), 2));
        assert!(l.record(draft("a", "k2", 3), 3));
        assert!(l.record(draft("a", "k3", 1), 4));
        assert!(l.record(draft("b", "k4", 7), 5));
        assert_eq!(l.total(&p("a"), Dimension::Requests), 5);
        assert_eq!(l.total(&p("b"), Dimension::Requests), 7);
        assert_eq!(l.duplicates(&p("a")), 1);
        // Only two events are kept, but the totals stay whole.
        assert_eq!(l.recent(&p("a"), 10).len(), 1);
        assert_eq!(l.recent(&p("b"), 10)[0].quantity, 7);
    }

    #[test]
    fn no_configuration_limits_nothing() {
        let q = QuotaEnforcer::new(QuotaConfig::default());
        assert!(!q.configured());
        assert!(q.check(&p("a"), Dimension::Requests, u64::MAX, 0).is_ok());
        assert!(q.status(&p("a"), 0).is_empty());
    }

    #[test]
    fn fixed_windows_reset_and_totals_do_not() {
        // Test values only; no limit ships with the crate.
        let cfg = QuotaConfig {
            limits: vec![
                QuotaLimit {
                    dimension: Dimension::Requests,
                    project: None,
                    window: QuotaWindow::Fixed { seconds: 10 },
                    max: 2,
                },
                QuotaLimit {
                    dimension: Dimension::SessionsCreated,
                    project: Some(p("a")),
                    window: QuotaWindow::Total,
                    max: 1,
                },
            ],
        };
        cfg.validate().unwrap();
        let mut q = QuotaEnforcer::new(cfg);
        let a = p("a");
        for _ in 0..2 {
            q.check(&a, Dimension::Requests, 1, 1_000).unwrap();
            q.consume(&a, Dimension::Requests, 1, 1_000);
        }
        let e = q.check(&a, Dimension::Requests, 1, 9_999).unwrap_err();
        assert_eq!(e.category, ApiErrorCategory::RateLimited);
        assert!(e.retryable);
        assert_eq!(e.details["retry_after_ms"], 1);
        // Another project has its own window.
        assert!(q.check(&p("b"), Dimension::Requests, 1, 9_999).is_ok());
        // The next window is fresh.
        assert!(q.check(&a, Dimension::Requests, 1, 10_000).is_ok());
        q.consume(&a, Dimension::SessionsCreated, 1, 0);
        let e = q
            .check(&a, Dimension::SessionsCreated, 1, 99_999_999)
            .unwrap_err();
        assert_eq!(e.category, ApiErrorCategory::QuotaExceeded);
        assert!(!e.retryable);
        assert!(q.check(&p("b"), Dimension::SessionsCreated, 5, 0).is_ok());
        let st = q.status(&a, 10_000);
        assert_eq!(st.len(), 2);
        assert_eq!((st[0].used, st[0].remaining), (0, 2));
        assert_eq!(st[0].resets_at_ms, Some(20_000));
    }

    #[test]
    fn invalid_limits_are_refused() {
        let bad = |dimension, window, max| QuotaConfig {
            limits: vec![QuotaLimit {
                dimension,
                project: None,
                window,
                max,
            }],
        };
        assert!(
            bad(Dimension::StreamItemsDelivered, QuotaWindow::Total, 1)
                .validate()
                .is_err()
        );
        assert!(
            bad(Dimension::Requests, QuotaWindow::Total, 0)
                .validate()
                .is_err()
        );
        assert!(
            bad(Dimension::Requests, QuotaWindow::Fixed { seconds: 0 }, 1)
                .validate()
                .is_err()
        );
    }

    #[test]
    fn audit_counts_survive_the_bound() {
        let mut a = AuditLog::new(1);
        for (outcome, replayed) in [("ok", false), ("ok", true), ("session.not_found", false)] {
            a.record(AuditRecord {
                at_ms: 0,
                correlation_id: "gw".into(),
                request_id: None,
                op: None,
                project: Some(p("x")),
                principal: "local".into(),
                outcome: outcome.into(),
                replayed,
            });
        }
        assert_eq!(
            a.counts(&p("x")),
            AuditCounts {
                ok: 1,
                replayed: 1,
                refused: 1
            }
        );
        assert_eq!(a.recent(&p("x"), 10).len(), 1);
    }
}
