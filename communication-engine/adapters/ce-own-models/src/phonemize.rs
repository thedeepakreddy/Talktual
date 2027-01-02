//! Text → phonemes for the voices, by running `espeak-ng` as a separate
//! program (decision D-27: it is GPL-3.0, so it is never linked into the
//! engine; it runs as its own process and is not distributed with it).
//!
//! Piper voices were trained on espeak-ng IPA in which clauses are joined
//! by their punctuation (`həlˈoʊ, hˌaʊ ɑːɹ juː?`) and each sentence is a
//! separate input. This module rebuilds that shape: it splits the text
//! into sentences and clauses itself, asks espeak-ng for each clause's
//! IPA, and puts the punctuation back.
//!
//! Every run is bounded: few at a time, a time limit (the process is
//! killed when it passes), limited input and output sizes.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use ce_core::{CeError, ErrorCategory};

/// Longest clause sent to the phonemizer, bytes.
pub const MAX_CLAUSE_BYTES: usize = 4_096;
/// Most output read from one run, bytes.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// Most clauses in one text.
pub const MAX_CLAUSES: usize = 128;

/// Turns one clause of text into IPA.
pub trait Phonemizer: Send + Sync + std::fmt::Debug {
    /// IPA of `text`, read as `voice` (an espeak-ng voice, e.g. `hu`).
    fn phonemize(&self, voice: &str, text: &str) -> Result<String, CeError>;
}

fn error(code: &'static str, message: &'static str) -> CeError {
    CeError::new(ErrorCategory::Internal, code, message)
}

/// `espeak-ng` as a separate process, one run per clause.
#[derive(Debug)]
pub struct EspeakProcess {
    program: PathBuf,
    /// Arguments before `-q --ipa -v VOICE` (empty for espeak-ng itself).
    prefix: Vec<String>,
    timeout: Duration,
    max_running: usize,
    running: Mutex<usize>,
    freed: Condvar,
}

impl EspeakProcess {
    /// `program` (usually `espeak-ng`), at most `max_running` at a time,
    /// each killed after `timeout`.
    pub fn new(program: impl Into<PathBuf>, max_running: usize, timeout: Duration) -> Self {
        Self::with_prefix(program, Vec::new(), max_running, timeout)
    }

    /// Like [`new`](Self::new), with arguments put before espeak-ng's own
    /// (for tests that stand in another program).
    pub fn with_prefix(
        program: impl Into<PathBuf>,
        prefix: Vec<String>,
        max_running: usize,
        timeout: Duration,
    ) -> Self {
        Self {
            program: program.into(),
            prefix,
            timeout,
            max_running: max_running.max(1),
            running: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    fn acquire(&self) -> Result<Slot<'_>, CeError> {
        let deadline = Instant::now() + self.timeout;
        let mut n = self.running.lock().unwrap_or_else(|p| p.into_inner());
        while *n >= self.max_running {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(error("own.phonemizer_busy", "the phonemizer is busy"));
            }
            n = self
                .freed
                .wait_timeout(n, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        *n += 1;
        Ok(Slot(self))
    }

    fn run(&self, voice: &str, text: &str) -> Result<String, CeError> {
        let mut child = Command::new(&self.program)
            .args(&self.prefix)
            .args(["-q", "--ipa", "-v", voice])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                error("own.phonemizer_missing", "the phonemizer cannot be started")
                    .with_context("detail", e.to_string())
            })?;
        // The clause is far smaller than a pipe's buffer: writing it all
        // before reading cannot block. A program that quit early makes the
        // write fail; its exit status below says why.
        let wrote = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(text.as_bytes()).is_ok(),
            None => false,
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error("own.phonemizer_io", "no phonemizer output"));
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut out = Vec::new();
            let r = stdout
                .take(MAX_OUTPUT_BYTES as u64 + 1)
                .read_to_end(&mut out)
                .map(|_| out);
            let _ = tx.send(r);
        });
        let got = rx.recv_timeout(self.timeout);
        if got.is_err() {
            // Too slow: stop it. Killing closes its output, so the reader
            // thread finishes too.
            let _ = child.kill();
        }
        let status = child.wait();
        let _ = reader.join();
        let out = match got {
            Ok(Ok(out)) => out,
            Ok(Err(_)) => return Err(error("own.phonemizer_io", "cannot read the phonemizer")),
            Err(_) => {
                return Err(error(
                    "own.phonemizer_timeout",
                    "the phonemizer took too long",
                ));
            }
        };
        // Checked first: reading stops at the limit, and the program then
        // dies of the closed pipe.
        if out.len() > MAX_OUTPUT_BYTES {
            return Err(error("own.phonemizer_io", "too much phonemizer output"));
        }
        if !status.is_ok_and(|s| s.success()) {
            return Err(error("own.phonemizer_failed", "the phonemizer failed"));
        }
        if !wrote {
            return Err(error(
                "own.phonemizer_io",
                "the phonemizer did not take the text",
            ));
        }
        String::from_utf8(out)
            .map_err(|_| error("own.phonemizer_io", "the phonemizer output is not text"))
    }
}

struct Slot<'a>(&'a EspeakProcess);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut n = self.0.running.lock().unwrap_or_else(|p| p.into_inner());
        *n -= 1;
        self.0.freed.notify_one();
    }
}

impl Phonemizer for EspeakProcess {
    fn phonemize(&self, voice: &str, text: &str) -> Result<String, CeError> {
        if voice.is_empty() || !voice.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(CeError::new(
                ErrorCategory::InvalidConfig,
                "own.espeak_voice",
                "an espeak voice is letters, digits and '-'",
            ));
        }
        if text.len() > MAX_CLAUSE_BYTES {
            return Err(CeError::new(
                ErrorCategory::InvalidInput,
                "own.clause_too_long",
                "a clause is too long to speak",
            ));
        }
        let _slot = self.acquire()?;
        Ok(clean(&self.run(voice, text)?))
    }
}

/// espeak-ng's IPA made ready for a voice: language-switch marks such as
/// `(en)` removed, lines joined, spaces collapsed.
pub fn clean(ipa: &str) -> String {
    let mut out = String::with_capacity(ipa.len());
    let mut depth = 0u32;
    for c in ipa.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            c if c.is_whitespace() => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim_end().to_owned()
}

/// One clause: its text and the punctuation that ended it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clause {
    /// Text without the ending punctuation.
    pub text: String,
    /// `,` `;` `:` `.` `!` `?` (CJK forms mapped to these), if any.
    pub punct: Option<char>,
}

fn clause_end(c: char) -> Option<(char, bool)> {
    // (punctuation for the voice, ends the sentence)
    Some(match c {
        ',' | '、' | '，' => (',', false),
        ';' | '；' => (';', false),
        ':' | '：' => (':', false),
        '.' | '。' | '…' => ('.', true),
        '!' | '！' => ('!', true),
        '?' | '？' => ('?', true),
        _ => return None,
    })
}

/// Split text into sentences of clauses. A `.` or `,` between digits
/// (`3.50`, `1,500`) and `:` in a time (`14:35`) do not split.
pub fn clauses(text: &str) -> Vec<Vec<Clause>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut sentences = Vec::new();
    let mut current = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        let Some((punct, ends)) = clause_end(c) else {
            i += 1;
            continue;
        };
        let digit = |j: Option<usize>| {
            j.and_then(|j| chars.get(j))
                .is_some_and(|&(_, d)| d.is_ascii_digit())
        };
        if matches!(c, '.' | ',' | ':') && digit(i.checked_sub(1)) && digit(Some(i + 1)) {
            i += 1;
            continue;
        }
        // A run of punctuation ("?!", "...") counts once.
        let mut j = i + 1;
        let mut ends = ends;
        while let Some(&(_, d)) = chars.get(j) {
            match clause_end(d) {
                Some((_, e)) => {
                    ends |= e;
                    j += 1;
                }
                None => break,
            }
        }
        let body = text[start..at].trim();
        if !body.is_empty() {
            current.push(Clause {
                text: body.to_owned(),
                punct: Some(punct),
            });
        }
        start = chars.get(j).map_or(text.len(), |&(k, _)| k);
        if ends && !current.is_empty() {
            sentences.push(std::mem::take(&mut current));
        }
        i = j;
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        current.push(Clause {
            text: rest.to_owned(),
            punct: None,
        });
    }
    if !current.is_empty() {
        sentences.push(current);
    }
    sentences
}

/// The phoneme string of each sentence of `text`, in the shape the voices
/// were trained on.
pub fn phoneme_sentences(
    phonemizer: &dyn Phonemizer,
    voice: &str,
    text: &str,
) -> Result<Vec<String>, CeError> {
    let sentences = clauses(text);
    if clause_count(&sentences) > MAX_CLAUSES {
        return Err(CeError::new(
            ErrorCategory::InvalidInput,
            "own.too_many_clauses",
            "too many clauses to speak at once",
        ));
    }
    let mut out = Vec::with_capacity(sentences.len());
    for sentence in &sentences {
        let s = phoneme_sentence(phonemizer, voice, sentence)?;
        if !s.is_empty() {
            out.push(s);
        }
    }
    Ok(out)
}

/// Clause count of split text (to bound it before any work).
pub fn clause_count(sentences: &[Vec<Clause>]) -> usize {
    sentences.iter().map(Vec::len).sum()
}

/// The phoneme string of one sentence (empty if nothing is speakable).
pub fn phoneme_sentence(
    phonemizer: &dyn Phonemizer,
    voice: &str,
    sentence: &[Clause],
) -> Result<String, CeError> {
    let mut s = String::new();
    for clause in sentence {
        let ipa = phonemizer.phonemize(voice, &clause.text)?;
        if ipa.is_empty() {
            continue;
        }
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&ipa);
        if let Some(p) = clause.punct {
            s.push(p);
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &str) -> Vec<Vec<(String, Option<char>)>> {
        clauses(s)
            .into_iter()
            .map(|v| v.into_iter().map(|c| (c.text, c.punct)).collect())
            .collect()
    }

    #[test]
    fn splits_sentences_and_clauses() {
        assert_eq!(
            texts("Hello, how are you? Fine!"),
            vec![
                vec![
                    ("Hello".into(), Some(',')),
                    ("how are you".into(), Some('?'))
                ],
                vec![("Fine".into(), Some('!'))],
            ]
        );
        assert_eq!(
            texts("It is 3.50 at 14:35, 1,500 Ft"),
            vec![vec![
                ("It is 3.50 at 14:35".into(), Some(',')),
                ("1,500 Ft".into(), None)
            ]]
        );
        assert_eq!(
            texts("Wait... what?!"),
            vec![
                vec![("Wait".into(), Some('.'))],
                vec![("what".into(), Some('?'))]
            ]
        );
        assert_eq!(
            texts("你好，谢谢。"),
            vec![vec![("你好".into(), Some(',')), ("谢谢".into(), Some('.'))]]
        );
        assert!(texts("  ").is_empty());
        assert!(texts("?!").is_empty());
    }

    #[test]
    fn cleans_espeak_output() {
        assert_eq!(
            clean("ˈɛz (en)fˈoʊn(hu) ˌeːʃ\n mˈɛɲ \n"),
            "ˈɛz fˈoʊn ˌeːʃ mˈɛɲ"
        );
        assert_eq!(clean(" a  b\tc "), "a b c");
    }

    #[derive(Debug)]
    struct Upper;
    impl Phonemizer for Upper {
        fn phonemize(&self, _v: &str, t: &str) -> Result<String, CeError> {
            Ok(t.to_uppercase())
        }
    }

    #[test]
    fn rebuilds_the_trained_shape() {
        assert_eq!(
            phoneme_sentences(&Upper, "en", "Hello, you. Bye").unwrap(),
            ["HELLO, YOU.", "BYE"]
        );
        let many = "a, ".repeat(MAX_CLAUSES + 1);
        assert!(phoneme_sentences(&Upper, "en", &many).is_err());
    }
}
