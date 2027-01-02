//! The own-models catalogue: which translation directions and voices are
//! installed, where, and under which licence.
//!
//! One JSON file (`own-models.json`) at the root of the models directory,
//! written by `scripts/fetch-own-models.sh`. Paths are relative to that
//! directory; an absolute path or `..` is refused.

use std::path::{Component, Path, PathBuf};

use ce_core::speech::LanguageTag;
use ce_core::{CeError, ErrorCategory};
use serde::Deserialize;

/// File name of the catalogue.
pub const CATALOG_FILE: &str = "own-models.json";
/// Catalogue format version this crate reads.
pub const CATALOG_VERSION: u32 = 1;
/// Largest speaker number accepted (multi-speaker models have up to a few
/// hundred).
const MAX_SPEAKER: u32 = 10_000;
/// Most translation directions or voices in one catalogue.
pub const MAX_ENTRIES: usize = 512;

/// One translation direction.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Direction {
    /// Source language (primary subtag).
    pub from: String,
    /// Target language (primary subtag).
    pub to: String,
    /// Model directory, relative to the catalogue.
    pub path: String,
    /// Target-language token of a multi-target model (e.g. `>>tel<<`).
    #[serde(default)]
    pub target_token: Option<String>,
    /// Licence, as published.
    pub licence: String,
    /// Credit line for the credits page.
    pub credit: String,
}

/// One voice.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Voice {
    /// Language (primary subtag).
    pub lang: String,
    /// Voice id (e.g. `hu_HU-anna-medium`).
    pub id: String,
    /// Voice directory, relative to the catalogue.
    pub path: String,
    /// ONNX model file name inside `path`.
    pub model: String,
    /// espeak-ng voice for the phonemes (e.g. `hu`, `en-us`).
    pub espeak: String,
    /// Median speaking pitch, Hz (measured once; used to pick a voice by
    /// register). Measured at load when absent.
    #[serde(default)]
    pub f0_hz: Option<f32>,
    /// Speaker inside a multi-speaker model (required there; absent or 0
    /// for a single-speaker model). Several entries may share one model,
    /// one speaker each.
    #[serde(default)]
    pub speaker: Option<u32>,
    /// Licence, as published (dataset and base model).
    pub licence: String,
    /// Credit line for the credits page.
    pub credit: String,
}

/// The catalogue.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    /// Format version ([`CATALOG_VERSION`]).
    pub version: u32,
    /// Translation directions.
    #[serde(default)]
    pub translation: Vec<Direction>,
    /// Voices.
    #[serde(default)]
    pub voices: Vec<Voice>,
    /// Where the catalogue was read from (set by [`Catalog::open`]).
    #[serde(skip)]
    pub root: PathBuf,
}

fn invalid(message: &'static str) -> CeError {
    CeError::new(ErrorCategory::InvalidConfig, "own.catalog", message)
}

fn lang_ok(s: &str) -> bool {
    LanguageTag::parse(s).is_ok_and(|t| t.primary() == s)
}

fn relative_ok(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn file_name_ok(p: &str) -> bool {
    !p.is_empty() && Path::new(p).components().count() == 1 && relative_ok(p)
}

impl Catalog {
    /// Parse and validate catalogue text; `root` is its directory.
    pub fn parse(text: &str, root: &Path) -> Result<Self, CeError> {
        let mut c: Catalog = serde_json::from_str(text).map_err(|e| {
            invalid("the catalogue is not valid JSON of the expected shape")
                .with_context("detail", e.to_string())
        })?;
        if c.version != CATALOG_VERSION {
            return Err(invalid("unknown catalogue version"));
        }
        if c.translation.len() > MAX_ENTRIES || c.voices.len() > MAX_ENTRIES {
            return Err(invalid("too many catalogue entries"));
        }
        for d in &c.translation {
            if !lang_ok(&d.from) || !lang_ok(&d.to) || d.from == d.to {
                return Err(invalid("a direction has an invalid language pair")
                    .with_context("path", d.path.clone()));
            }
            if !relative_ok(&d.path) {
                return Err(invalid("a path must be relative, without '..'"));
            }
            if let Some(t) = &d.target_token
                && !(t.starts_with(">>") && t.ends_with("<<") && t.len() <= 16)
            {
                return Err(invalid("a target token looks like >>xxx<<"));
            }
        }
        for (i, d) in c.translation.iter().enumerate() {
            if c.translation[..i]
                .iter()
                .any(|e| e.from == d.from && e.to == d.to)
            {
                return Err(invalid("a direction is listed twice"));
            }
        }
        for v in &c.voices {
            if !lang_ok(&v.lang) {
                return Err(invalid("a voice has an invalid language"));
            }
            if !relative_ok(&v.path) || !file_name_ok(&v.model) {
                return Err(invalid("a voice path must be relative, without '..'"));
            }
            if v.espeak.is_empty()
                || !v
                    .espeak
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                return Err(invalid("an espeak voice is letters, digits and '-'"));
            }
            if v.f0_hz.is_some_and(|f| !(50.0..=500.0).contains(&f)) {
                return Err(invalid("a voice pitch is 50..=500 Hz"));
            }
            if v.speaker.is_some_and(|s| s > MAX_SPEAKER) {
                return Err(invalid("a voice speaker is out of range"));
            }
        }
        for (i, v) in c.voices.iter().enumerate() {
            if c.voices[..i].iter().any(|w| w.id == v.id) {
                return Err(invalid("a voice is listed twice"));
            }
        }
        c.root = root.to_path_buf();
        Ok(c)
    }

    /// Read `dir/own-models.json`.
    pub fn open(dir: &Path) -> Result<Self, CeError> {
        let text = std::fs::read_to_string(dir.join(CATALOG_FILE))
            .map_err(|e| invalid("cannot read the own-models catalogue").with_source(e))?;
        Self::parse(&text, dir)
    }

    /// Absolute location of a catalogue path.
    pub fn resolve(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// The direction `from → to`, if installed.
    pub fn direction(&self, from: &str, to: &str) -> Option<&Direction> {
        self.translation
            .iter()
            .find(|d| d.from == from && d.to == to)
    }

    /// Voices of `lang`, in catalogue order.
    pub fn voices_of<'a>(&'a self, lang: &'a str) -> impl Iterator<Item = &'a Voice> + 'a {
        self.voices.iter().filter(move |v| v.lang == lang)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"version":1,
      "translation":[{"from":"en","to":"hu","path":"mt/opus-mt-en-hu","licence":"Apache-2.0 OR CC-BY-4.0","credit":"Helsinki-NLP"},
                     {"from":"en","to":"te","path":"mt/opus-mt-en-dra","target_token":">>tel<<","licence":"x","credit":"y"}],
      "voices":[{"lang":"hu","id":"hu_HU-anna-medium","path":"voice/anna","model":"hu.onnx","espeak":"hu","licence":"CC0","credit":"z"}]}"#;

    #[test]
    fn parses_and_resolves() {
        let c = Catalog::parse(GOOD, Path::new("/m")).unwrap();
        assert_eq!(c.direction("en", "hu").unwrap().path, "mt/opus-mt-en-hu");
        assert!(c.direction("hu", "en").is_none());
        assert_eq!(c.voices_of("hu").count(), 1);
        assert_eq!(c.resolve("voice/anna"), Path::new("/m/voice/anna"));
    }

    #[test]
    fn voices_may_share_a_model_one_speaker_each() {
        let two = GOOD.replace(
            r#""credit":"z"}]"#,
            r#""credit":"z","speaker":0},{"lang":"hu","id":"hu-2","path":"voice/anna","model":"hu.onnx","espeak":"hu","speaker":3,"licence":"CC0","credit":"z"}]"#,
        );
        let c = Catalog::parse(&two, Path::new("/m")).unwrap();
        let speakers: Vec<_> = c.voices_of("hu").map(|v| v.speaker).collect();
        assert_eq!(speakers, vec![Some(0), Some(3)]);
        assert_eq!(
            Catalog::parse(GOOD, Path::new("/m")).unwrap().voices[0].speaker,
            None
        );
    }

    #[test]
    fn refuses_bad_entries() {
        for bad in [
            GOOD.replace("mt/opus-mt-en-hu", "../escape"),
            GOOD.replace("mt/opus-mt-en-hu", "/abs"),
            GOOD.replace("\"hu.onnx\"", "\"a/b.onnx\""),
            GOOD.replace("\"to\":\"hu\"", "\"to\":\"en\""),
            GOOD.replace("\"to\":\"hu\"", "\"to\":\"hu-HU\""),
            GOOD.replace(">>tel<<", "tel"),
            GOOD.replace("\"espeak\":\"hu\"", "\"espeak\":\"hu; rm\""),
            GOOD.replace("\"version\":1", "\"version\":2"),
            GOOD.replace("\"espeak\":\"hu\"", "\"espeak\":\"hu\",\"f0_hz\":20"),
            GOOD.replace("\"licence\":\"CC0\",", ""),
            GOOD.replace("\"espeak\":\"hu\"", "\"espeak\":\"hu\",\"speaker\":10001"),
            GOOD.replace("\"espeak\":\"hu\"", "\"espeak\":\"hu\",\"speaker\":-1"),
            GOOD.replace("\"espeak\":\"hu\"", "\"espeak\":\"hu\",\"speaker\":\"3\""),
            GOOD.replace(
                "{\"from\":\"en\",\"to\":\"te\"",
                "{\"from\":\"en\",\"to\":\"hu\"",
            ),
        ] {
            assert!(Catalog::parse(&bad, Path::new("/m")).is_err(), "{bad}");
        }
    }
}
