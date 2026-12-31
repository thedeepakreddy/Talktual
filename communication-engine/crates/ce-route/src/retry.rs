//! Retry budget and backoff (CE-P12-R007).
//!
//! Bounded by count **and** by time. The schedule is exponential, capped at
//! `max_ms`, without jitter: the same failures give the same schedule.

use std::time::Duration;

use ce_core::route::{Backoff, Budget, RetryPolicy};
use ce_core::time::MonotonicTime;

/// An operation that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// A worker start.
    WorkerStart {
        /// It has published output.
        published: bool,
    },
    /// A translation request inside a running worker.
    TranslationRequest,
}

/// Whether the operation may be tried again on another route.
///
/// Starting a worker that has published nothing is idempotent. Once it has
/// published, a second start could repeat or contradict what was published.
/// A translation request is retried by the worker itself
/// (`TranslationBudget::max_retries`), never here as well.
pub fn is_retryable(op: Operation) -> bool {
    matches!(op, Operation::WorkerStart { published: false })
}

/// Whether and when the next attempt may begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextAttempt {
    /// Not before this time.
    At(MonotonicTime),
    /// The attempts or the retry time are used up.
    Exhausted,
    /// The execution's deadline forbids it.
    DeadlineExceeded,
}

/// The wait before attempt `attempt` (the first is 1 and never waits), ms.
pub fn backoff_ms(b: &Backoff, attempt: u32) -> u64 {
    if attempt < 2 {
        return 0;
    }
    u64::from(b.multiplier)
        .checked_pow(attempt - 2)
        .and_then(|growth| b.initial_ms.checked_mul(growth))
        .map_or_else(
            // Only a non-zero wait overflows into the cap.
            || if b.initial_ms == 0 { 0 } else { b.max_ms },
            |wait| wait.min(b.max_ms),
        )
}

/// Decide about the attempt after `made` attempts, the first of which was
/// requested at `started`.
pub fn next_attempt(
    policy: Option<&RetryPolicy>,
    budget: &Budget,
    made: u32,
    started: MonotonicTime,
    now: MonotonicTime,
) -> NextAttempt {
    let Some(policy) = policy else {
        return NextAttempt::Exhausted;
    };
    let wait = backoff_ms(&policy.backoff, made.saturating_add(1)).saturating_mul(1_000_000);
    let at = MonotonicTime::from_nanos(now.as_nanos().saturating_add(wait));
    may_begin(policy, budget, made, started, at)
}

/// Whether an attempt after `made` attempts may begin at `now` (used again
/// when a wait is over: the policy may have changed meanwhile).
pub fn may_begin(
    policy: &RetryPolicy,
    budget: &Budget,
    made: u32,
    started: MonotonicTime,
    now: MonotonicTime,
) -> NextAttempt {
    let most = budget
        .max_attempts
        .map_or(policy.max_attempts, |b| b.min(policy.max_attempts));
    if made >= most {
        return NextAttempt::Exhausted;
    }
    let elapsed = now.saturating_since(started);
    if budget
        .deadline_ms
        .is_some_and(|d| elapsed >= Duration::from_millis(d))
    {
        return NextAttempt::DeadlineExceeded;
    }
    if elapsed > Duration::from_millis(policy.max_elapsed_ms) {
        return NextAttempt::Exhausted;
    }
    NextAttempt::At(now)
}
