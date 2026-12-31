//! Resource snapshots: made from existing telemetry; unknown is safe.

mod common;

use ce_core::route::{Budget, RouteDomain};
use ce_route::governor::{
    DomainReading, QueueState, Readings, Telemetry, WorkerReading, assess, snapshot,
};
use common::ms;

fn worker(queued: u64, p95: Option<f32>) -> WorkerReading {
    WorkerReading {
        queued,
        processing_p95_ms: p95,
    }
}

fn readings() -> Readings {
    Readings {
        domains: vec![
            DomainReading {
                domain: RouteDomain::Recognition,
                worker_limit: 4,
                reports_queue: false,
                workers: vec![worker(0, Some(2.0))],
            },
            DomainReading {
                domain: RouteDomain::Translation,
                worker_limit: 8,
                reports_queue: true,
                workers: vec![worker(3, None), worker(4, Some(7.5)), worker(0, Some(1.0))],
            },
        ],
        abandoned_workers: 1,
        abandoned_limit: 16,
        starts_refused: 2,
    }
}

const T: RouteDomain = RouteDomain::Translation;
const R: RouteDomain = RouteDomain::Recognition;

#[test]
fn a_snapshot_adds_up_what_the_workers_report() {
    let s = snapshot(&readings(), ms(50));
    assert_eq!(s.sampled_at, ms(50));
    assert_eq!(
        (s.abandoned_workers, s.abandoned_limit, s.starts_refused),
        (1, 16, 2)
    );
    let (r, t) = (s.domains[0], s.domains[1]);
    assert_eq!((r.workers, r.worker_limit), (1, 4));
    assert_eq!(r.queued, None, "recognition reports no live queue depth");
    assert_eq!(r.processing_p95_ms, Some(2.0));
    assert_eq!((t.workers, t.queued), (3, Some(7)));
    assert_eq!(t.processing_p95_ms, Some(7.5), "the slowest worker");
    let idle = snapshot(
        &Readings {
            domains: vec![DomainReading {
                domain: T,
                worker_limit: 8,
                reports_queue: true,
                workers: vec![],
            }],
            ..readings()
        },
        ms(1),
    );
    assert_eq!(idle.domains[0].queued, Some(0));
    assert_eq!(idle.domains[0].processing_p95_ms, None, "nothing measured");
}

#[test]
fn nothing_is_applied_that_is_not_configured() {
    let s = snapshot(&readings(), ms(50));
    let t = assess(Some(&s), &Budget::default(), T, ms(9_999));
    assert_eq!(
        t,
        Telemetry {
            age_ms: Some(9_949),
            unknown: false,
            queue: QueueState::Open
        },
        "the age is reported; without a maximum it is not judged"
    );
}

#[test]
fn a_queue_bound_is_checked_against_the_snapshot() {
    let s = snapshot(&readings(), ms(50));
    let bound = |queue| Budget {
        queue: Some(queue),
        ..Budget::default()
    };
    assert_eq!(
        assess(Some(&s), &bound(8), T, ms(50)).queue,
        QueueState::Open
    );
    assert_eq!(
        assess(Some(&s), &bound(7), T, ms(50)).queue,
        QueueState::Reached
    );
}

#[test]
fn a_bound_that_cannot_be_checked_refuses() {
    let s = snapshot(&readings(), ms(50));
    let b = Budget {
        queue: Some(1_000),
        snapshot_max_age_ms: Some(100),
        ..Budget::default()
    };
    let ok = assess(Some(&s), &b, T, ms(150));
    assert_eq!((ok.unknown, ok.queue), (false, QueueState::Open));
    let stale = assess(Some(&s), &b, T, ms(151));
    assert_eq!(
        stale,
        Telemetry {
            age_ms: Some(101),
            unknown: true,
            queue: QueueState::Unverifiable
        }
    );
    let missing = assess(None, &b, T, ms(151));
    assert_eq!(
        missing,
        Telemetry {
            age_ms: None,
            unknown: true,
            queue: QueueState::Unverifiable
        }
    );
}

#[test]
fn stale_or_missing_telemetry_without_a_bound_is_only_marked() {
    let s = snapshot(&readings(), ms(50));
    let b = Budget {
        snapshot_max_age_ms: Some(10),
        ..Budget::default()
    };
    for t in [
        assess(Some(&s), &b, T, ms(500)),
        assess(None, &Budget::default(), T, ms(500)),
    ] {
        assert!(t.unknown);
        assert_eq!(t.queue, QueueState::Open);
    }
}

#[test]
fn a_queue_bound_does_not_apply_where_no_queue_is_reported() {
    let s = snapshot(&readings(), ms(50));
    let b = Budget {
        queue: Some(1),
        ..Budget::default()
    };
    let t = assess(Some(&s), &b, R, ms(50));
    assert_eq!((t.unknown, t.queue), (true, QueueState::Open));
}
