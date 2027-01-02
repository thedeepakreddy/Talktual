//! The espeak-ng process wrapper. Standard tools stand in for espeak-ng
//! (`sh -c 'exec cat'` echoes the text), so no phonemizer is needed; the
//! one test with the real espeak-ng is ignored unless asked for.

use std::time::Duration;

use ce_own_models::phonemize::{EspeakProcess, Phonemizer, phoneme_sentences};

fn shell(script: &str, timeout: Duration) -> EspeakProcess {
    EspeakProcess::with_prefix(
        "sh",
        vec!["-c".into(), script.into(), "sh".into()],
        2,
        timeout,
    )
}

const LONG: Duration = Duration::from_secs(20);

#[test]
fn runs_and_cleans() {
    let p = shell("exec cat", LONG);
    // espeak-ng marks a word read in another language: "(en)word(hu)".
    assert_eq!(
        p.phonemize("hu", "hello (en)world(hu)\n again").unwrap(),
        "hello world again"
    );
    assert_eq!(
        phoneme_sentences(&p, "en", "One, two. Three").unwrap(),
        ["One, two.", "Three"]
    );
}

#[test]
fn failures_are_errors() {
    let code = |p: &EspeakProcess, v: &str| p.phonemize(v, "x").unwrap_err().code().to_owned();
    assert_eq!(code(&shell("exit 3", LONG), "hu"), "own.phonemizer_failed");
    assert_eq!(
        code(&shell("exec head -c 70000 /dev/zero", LONG), "hu"),
        "own.phonemizer_io"
    );
    assert_eq!(
        code(&shell("exec cat", LONG), "hu; rm -rf"),
        "own.espeak_voice"
    );
    let missing = EspeakProcess::new("/nonexistent/espeak-ng", 1, LONG);
    assert_eq!(code(&missing, "hu"), "own.phonemizer_missing");
    let long = "a".repeat(ce_own_models::phonemize::MAX_CLAUSE_BYTES + 1);
    assert_eq!(
        shell("exec cat", LONG)
            .phonemize("hu", &long)
            .unwrap_err()
            .code(),
        "own.clause_too_long"
    );
}

#[test]
fn a_stuck_phonemizer_is_stopped() {
    // It never finishes by itself; the wrapper kills it at the limit.
    let p = shell("exec sleep 600", Duration::from_millis(200));
    assert_eq!(
        p.phonemize("hu", "x").unwrap_err().code(),
        "own.phonemizer_timeout"
    );
    // The slot is free again afterwards.
    assert_eq!(
        p.phonemize("hu", "x").unwrap_err().code(),
        "own.phonemizer_timeout"
    );
}

#[test]
#[ignore = "needs espeak-ng installed (CI installs it and runs this)"]
fn real_espeak_ng() {
    let p = EspeakProcess::new("espeak-ng", 2, Duration::from_secs(5));
    let s = phoneme_sentences(&p, "hu", "Jó napot kívánok! Mennyibe kerül ez?").unwrap();
    assert_eq!(s.len(), 2);
    assert!(s[0].contains("nˈɑpot") && s[0].ends_with('!'), "{s:?}");
    assert!(s[1].ends_with('?'), "{s:?}");
    // Numbers are read as words. The vowel of "four-" differs between
    // espeak-ng versions (1.51: fˈoːɹtiːn, 1.52: fˈɔːɹtiːn), so only what
    // both agree on is checked.
    let en = phoneme_sentences(&p, "en-us", "The train leaves at 14:35.").unwrap();
    assert!(
        en[0].contains("tiːn") && en[0].contains("fˈaɪv") && !en[0].contains(char::is_numeric),
        "{en:?}"
    );
}
