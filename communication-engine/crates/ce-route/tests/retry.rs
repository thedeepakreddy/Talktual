//! Retry budget and backoff. All values are synthetic.

mod common;

use ce_core::route::{Backoff, Budget, RetryPolicy};
use ce_route::retry::{NextAttempt, Operation, backoff_ms, is_retryable, may_begin, next_attempt};
use common::{ms, retry_policy};

#[test]
fn only_a_start_that_published_nothing_may_be_repeated() {
    assert!(is_retryable(Operation::WorkerStart { published: false }));
    assert!(!is_retryable(Operation::WorkerStart { published: true }));
    // The translation worker retries its own requests.
    assert!(!is_retryable(Operation::TranslationRequest));
}

#[test]
fn backoff_grows_to_its_cap_and_never_overflows() {
    let b = retry_policy().backoff;
    let waits: Vec<u64> = (1..=5).map(|n| backoff_ms(&b, n)).collect();
    assert_eq!(waits, [0, 10, 30, 50, 50]);
    let huge = Backoff {
        initial_ms: u64::MAX / 2,
        max_ms: u64::MAX,
        multiplier: u32::MAX,
    };
    assert_eq!(backoff_ms(&huge, u32::MAX), u64::MAX);
    let none = Backoff {
        initial_ms: 0,
        max_ms: 0,
        multiplier: 7,
    };
    assert_eq!(backoff_ms(&none, 9), 0);
}

#[test]
fn without_a_retry_policy_there_is_no_second_attempt() {
    assert_eq!(
        next_attempt(None, &Budget::default(), 1, ms(0), ms(0)),
        NextAttempt::Exhausted
    );
}

#[test]
fn attempts_are_bounded_by_count() {
    let p = retry_policy();
    let none = Budget::default();
    let next = |made, now| next_attempt(Some(&p), &none, made, ms(0), ms(now));
    assert_eq!(next(1, 5), NextAttempt::At(ms(15)));
    assert_eq!(next(2, 20), NextAttempt::At(ms(50)));
    assert_eq!(next(4, 100), NextAttempt::At(ms(150)));
    assert_eq!(next(5, 100), NextAttempt::Exhausted);
    // The policy's own budget can allow less, never more.
    let tight = Budget {
        max_attempts: Some(2),
        ..none
    };
    let wide = Budget {
        max_attempts: Some(50),
        ..none
    };
    assert_eq!(
        next_attempt(Some(&p), &tight, 2, ms(0), ms(1)),
        NextAttempt::Exhausted
    );
    assert_eq!(
        next_attempt(Some(&p), &wide, 5, ms(0), ms(1)),
        NextAttempt::Exhausted
    );
}

#[test]
fn attempts_are_bounded_by_time() {
    let p = RetryPolicy {
        max_elapsed_ms: 100,
        ..retry_policy()
    };
    let none = Budget::default();
    assert_eq!(
        next_attempt(Some(&p), &none, 1, ms(0), ms(90)),
        NextAttempt::At(ms(100))
    );
    // It would begin too late, so it is not even planned.
    assert_eq!(
        next_attempt(Some(&p), &none, 1, ms(0), ms(91)),
        NextAttempt::Exhausted
    );
}

#[test]
fn the_deadline_is_terminal() {
    let p = retry_policy();
    let b = Budget {
        deadline_ms: Some(100),
        ..Budget::default()
    };
    // Nothing begins at or after the deadline, the wait included.
    assert_eq!(
        next_attempt(Some(&p), &b, 1, ms(0), ms(89)),
        NextAttempt::At(ms(99))
    );
    for now in [90, 100, 5_000] {
        assert_eq!(
            next_attempt(Some(&p), &b, 1, ms(0), ms(now)),
            NextAttempt::DeadlineExceeded,
            "{now}"
        );
    }
    // Also when time ran on during the wait.
    assert_eq!(may_begin(&p, &b, 1, ms(0), ms(99)), NextAttempt::At(ms(99)));
    assert_eq!(
        may_begin(&p, &b, 1, ms(0), ms(100)),
        NextAttempt::DeadlineExceeded
    );
    let short = RetryPolicy {
        max_elapsed_ms: 50,
        ..p
    };
    assert_eq!(
        may_begin(&short, &b, 1, ms(0), ms(51)),
        NextAttempt::Exhausted
    );
    // Times near the end of the clock do not wrap around.
    let end = ce_core::time::MonotonicTime::from_nanos(u64::MAX);
    assert_eq!(
        next_attempt(Some(&p), &Budget::default(), 1, end, end),
        NextAttempt::At(end)
    );
}
