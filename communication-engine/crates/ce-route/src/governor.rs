//! Resource governor (CE-P12-R005).
//!
//! A [`ResourceSnapshot`] is put together from telemetry the engine already
//! has: worker counts and limits, translation queue depths, processing
//! percentiles, abandoned workers and refused starts. CPU, GPU, memory and
//! thermal state are not measured, and nothing here estimates them.
//!
//! **Unknown is safe.** A missing or stale snapshot never admits more than
//! the engine's own admission would:
//!
//! * the decision is marked `telemetry_unknown`;
//! * a configured queue bound that cannot be checked refuses;
//! * no order ever depends on resources, so there is no preference to skip;
//! * the engine's admission limits apply in any case.

use std::time::Duration;

use ce_core::route::{Budget, DomainLoad, ResourceSnapshot, RouteDomain};
use ce_core::time::MonotonicTime;

/// One worker's telemetry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkerReading {
    /// Inputs waiting.
    pub queued: u64,
    /// 95th percentile of adapter processing time, ms, once measured.
    pub processing_p95_ms: Option<f32>,
}

/// One domain's telemetry.
#[derive(Clone, Debug, PartialEq)]
pub struct DomainReading {
    /// Domain.
    pub domain: RouteDomain,
    /// Engine limit on running workers.
    pub worker_limit: u32,
    /// Its workers report a live queue depth.
    pub reports_queue: bool,
    /// Running workers.
    pub workers: Vec<WorkerReading>,
}

/// Everything a snapshot is made of.
#[derive(Clone, Debug, PartialEq)]
pub struct Readings {
    /// Per routed domain.
    pub domains: Vec<DomainReading>,
    /// Abandoned workers still alive.
    pub abandoned_workers: u32,
    /// Engine limit on them.
    pub abandoned_limit: u32,
    /// Starts refused because of them.
    pub starts_refused: u64,
}

/// Put a snapshot together.
pub fn snapshot(r: &Readings, now: MonotonicTime) -> ResourceSnapshot {
    ResourceSnapshot {
        sampled_at: now,
        domains: r
            .domains
            .iter()
            .map(|d| DomainLoad {
                domain: d.domain,
                workers: u32::try_from(d.workers.len()).unwrap_or(u32::MAX),
                worker_limit: d.worker_limit,
                queued: d
                    .reports_queue
                    .then(|| d.workers.iter().map(|w| w.queued).sum()),
                processing_p95_ms: d
                    .workers
                    .iter()
                    .filter_map(|w| w.processing_p95_ms)
                    .reduce(f32::max),
            })
            .collect(),
        abandoned_workers: r.abandoned_workers,
        abandoned_limit: r.abandoned_limit,
        starts_refused: r.starts_refused,
    }
}

/// What the snapshot says about the configured queue bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueState {
    /// No bound is set, or the queue is below it.
    Open,
    /// The bound is reached.
    Reached,
    /// The bound cannot be checked.
    Unverifiable,
}

/// A snapshot judged at decision time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Telemetry {
    /// Age, ms (`None`: no snapshot).
    pub age_ms: Option<u64>,
    /// Missing, stale, or silent about a configured bound.
    pub unknown: bool,
    /// The queue bound.
    pub queue: QueueState,
}

/// Judge `snapshot` for a decision in `domain`.
pub fn assess(
    snapshot: Option<&ResourceSnapshot>,
    budget: &Budget,
    domain: RouteDomain,
    now: MonotonicTime,
) -> Telemetry {
    let age = snapshot.map(|s| now.saturating_since(s.sampled_at));
    let current = age.is_some_and(|age| {
        budget
            .snapshot_max_age_ms
            .is_none_or(|max| age <= Duration::from_millis(max))
    });
    let load = snapshot.and_then(|s| s.domains.iter().find(|d| d.domain == domain));
    let (queue, covered) = match (budget.queue, load) {
        (None, _) => (QueueState::Open, true),
        // The domain has no live queue depth, so the bound cannot apply.
        (Some(_), Some(DomainLoad { queued: None, .. })) if current => (QueueState::Open, false),
        (
            Some(max),
            Some(DomainLoad {
                queued: Some(q), ..
            }),
        ) if current => {
            if *q >= u64::from(max) {
                (QueueState::Reached, true)
            } else {
                (QueueState::Open, true)
            }
        }
        (Some(_), _) => (QueueState::Unverifiable, false),
    };
    Telemetry {
        age_ms: age.map(|a| u64::try_from(a.as_millis()).unwrap_or(u64::MAX)),
        unknown: !current || !covered,
        queue,
    }
}
