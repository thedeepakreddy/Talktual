//! Phase 8.8 pinned evaluation gate (`phase-8-plan.md` §15, E-18).
//!
//! Two layers:
//! * **Snapshot.** `eval::report` (every deterministic table) must equal
//!   `tests/data/evaluation.snapshot.md` byte for byte. The tables in
//!   `docs/phases/phase-8-evaluation.md` are the same text. Changing the
//!   analyzer, the representer, the comparator, the lifecycle or the
//!   evaluation means re-recording both:
//!   `cargo run --release -p ce-voice --example evaluate_voice` and copy
//!   everything before "## E-10".
//! * **Properties** that must hold whatever the exact numbers are: the
//!   §15 claims (monotone degradation with noise, rejection of input with
//!   no voice, determinism, validation, refusal of incompatible pairs,
//!   uncalibrated scores, separation on synthetic generators, and every
//!   lifecycle scenario matching its contract).
//!
//! The snapshot is recorded on x86_64 Linux. Values are rounded to the
//! printed precision; a platform whose `libm` differs in the last bits
//! could in principle change a rounded digit.
//!
//! Synthetic signals only: none of this is evidence about real voices.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ce_core::ids::IdGenerator;
use ce_core::voice::{QualityIssue, QualityVerdict};
use ce_voice::eval;

#[derive(Debug, Default)]
struct Seq(AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> uuid::Uuid {
        uuid::Uuid::from_u128(u128::from(self.0.fetch_add(1, Ordering::Relaxed) + 1))
    }
}

const SNAPSHOT: &str = include_str!("data/evaluation.snapshot.md");

#[test]
fn the_deterministic_report_matches_the_pinned_snapshot() {
    let a = eval::report(&Seq::default(), Arc::new(Seq::default())).unwrap();
    let b = eval::report(&Seq::default(), Arc::new(Seq::default())).unwrap();
    assert_eq!(a, b, "the report is deterministic");
    if a != SNAPSHOT {
        for (i, (x, y)) in a.lines().zip(SNAPSHOT.lines()).enumerate() {
            assert_eq!(x, y, "first difference at line {}", i + 1);
        }
        panic!(
            "line counts differ: report {} vs snapshot {}",
            a.lines().count(),
            SNAPSHOT.lines().count()
        );
    }
}

#[test]
fn pitch_is_measured_across_the_f0_range_and_rates() {
    let rows = eval::pitch_grid(&Seq::default()).unwrap();
    assert_eq!(rows.len(), eval::F0_GRID.len() * eval::RATES.len());
    for r in &rows {
        let e = r
            .error_pct
            .unwrap_or_else(|| panic!("{} unmeasured", r.label));
        assert!(e < 0.5, "{} at {} Hz: {e} %", r.label, r.rate);
        assert!(!r.rejected);
    }
    // 8 kHz is flagged, not refused.
    assert!(
        rows.iter()
            .filter(|r| r.rate == 8_000)
            .all(|r| r.issues.contains(&QualityIssue::LowSampleRate))
    );
}

#[test]
fn degradation_with_noise_is_monotone_and_ends_in_rejection() {
    let rows = eval::noise_sweep(&Seq::default()).unwrap();
    let per = eval::SNR_DB.len();
    for series in rows.chunks(per) {
        // Pitch error does not improve as the SNR falls (until rejection),
        // within the measurement's resolution: steps smaller than
        // `RESOLUTION_PCT` (0.01 percentage points) are noise of the median
        // estimate, not improvement. Overall it must clearly degrade.
        const RESOLUTION_PCT: f64 = 0.01;
        let errs: Vec<f64> = series.iter().map_while(|r| r.error_pct).collect();
        assert!(errs.len() >= per - 1, "{series:?}");
        assert!(
            errs.windows(2).all(|w| w[1] >= w[0] - RESOLUTION_PCT),
            "{errs:?}"
        );
        assert!(errs[errs.len() - 1] > errs[0] * 10.0, "{errs:?}");
        // 0 dB SNR is rejected.
        assert!(series.last().unwrap().rejected);
    }
    // With pauses, the SNR estimate falls with the set SNR and noise is
    // flagged from 15 dB down.
    let paused = &rows[per..];
    let est: Vec<f32> = paused.iter().filter_map(|r| r.snr_db).collect();
    assert!(est.windows(2).all(|w| w[1] < w[0]), "{est:?}");
    for (r, snr) in paused.iter().zip(eval::SNR_DB) {
        if let Some(db) = snr {
            if (5.0..=15.0).contains(&db) {
                assert!(r.issues.contains(&QualityIssue::Noisy), "{}", r.label);
            }
        }
    }
}

#[test]
fn full_scale_clipping_is_flagged() {
    let rows = eval::clipping(&Seq::default()).unwrap();
    assert!(rows[0].issues.is_empty());
    for r in rows.iter().filter(|r| r.label.starts_with("saturated")) {
        assert!(r.issues.contains(&QualityIssue::Clipping), "{}", r.label);
        assert_eq!(r.verdict, QualityVerdict::Marginal);
    }
    // Documented limitation: limiting below full scale is not detected.
    for r in rows.iter().filter(|r| r.label.starts_with("limited")) {
        assert_eq!(r.clipped_ratio, 0.0, "{}", r.label);
    }
}

#[test]
fn voiced_share_tracks_the_known_tone_share() {
    for r in eval::voiced_share(&Seq::default()).unwrap() {
        assert!(r.abs_error <= 0.05, "{r:?}");
    }
}

#[test]
fn inputs_with_no_voice_are_rejected() {
    for r in eval::rejection(&Seq::default()).unwrap() {
        assert!(r.rejected, "{}", r.label);
        assert_eq!(r.verdict, QualityVerdict::Unusable, "{}", r.label);
        assert!(r.measured_hz.is_none(), "{}", r.label);
    }
}

#[test]
fn representations_are_deterministic_and_malformed_copies_are_rejected() {
    let r = eval::representation(&Seq::default()).unwrap();
    assert!(r.deterministic && r.values_bit_identical && r.valid_accepted);
    assert_eq!(r.dims, 32);
    assert_eq!(r.malformed.len(), 7);
    assert!(r.malformed.iter().all(|(_, rejected)| *rejected), "{r:?}");
}

#[test]
fn incompatible_rates_are_refused_and_equal_rates_compared() {
    let (extractions, cells) = eval::compatibility(&Seq::default()).unwrap();
    // Below 16 kHz extraction is refused by design.
    assert!(
        extractions
            .iter()
            .any(|x| x.rate < 16_000 && x.outcome.is_err())
    );
    // Not vacuous: both an equal-rate and a cross-rate pair must exist
    // (finding V-4 of the 8.8 review).
    assert!(cells.iter().any(|c| c.a_rate == c.b_rate));
    assert!(cells.iter().any(|c| c.a_rate != c.b_rate));
    for c in cells {
        if c.a_rate == c.b_rate {
            assert_eq!(c.verdict, "compared");
        } else {
            assert!(c.verdict.contains("SampleRateMismatch"), "{c:?}");
        }
    }
}

#[test]
fn synthetic_generators_separate_and_scores_are_uncalibrated() {
    let s = eval::similarity(&Seq::default()).unwrap();
    assert!(s.all_uncalibrated);
    assert!(s.min_within > s.max_between, "{s:?}");
}

#[test]
fn every_lifecycle_scenario_matches_its_contract() {
    let rows = eval::enrollment_scenarios(Arc::new(Seq::default())).unwrap();
    assert!(rows.len() >= 10);
    for r in rows {
        assert_eq!(r.observed, r.expected, "{}", r.scenario);
    }
}
