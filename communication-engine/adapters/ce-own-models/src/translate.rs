//! The own translator (`talktual.own`): installed OPUS-MT directions,
//! other pairs through English.
//!
//! * A pair is supported when its direction is installed, or when both
//!   `source → en` and `en → target` are (two passes; the English text in
//!   between is never shown).
//! * Loaded directions are shared by every stream and kept in a bounded
//!   cache (least recently used first out). A direction runs one sentence
//!   at a time; streams on the same direction take turns.
//! * Text is translated sentence by sentence. A sentence the model cannot
//!   take is an error, never cut.
//! * Protection of numbers and names is the engine's: its fidelity check
//!   flags a translation that lost a number (`number_mismatch`). This
//!   adapter does not claim placeholders, so protected spans are not
//!   replaced before the model sees them.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ce_core::semantic::Locality;
use ce_core::speech::LanguageTag;
use ce_core::translation::{LanguagePair, TranslationCapabilities, TranslationConfig};
use ce_core::{CeError, ErrorCategory};
use communication_engine::translation::{
    AdapterOutcome, TranslationAdapter, TranslationFactory, TranslationRequest,
};

use crate::catalog::{Catalog, Direction};

/// Adapter id of the own translator and synthesizer.
pub const OWN_ID: &str = "talktual.own";
/// The pivot language.
pub const PIVOT: &str = "en";
/// Longest input, characters (the server's limit).
pub const MAX_INPUT_CHARS: u32 = 2_000;
/// Most sentences in one request.
pub const MAX_SENTENCES: usize = 32;
/// Default bound of loaded directions.
pub const DEFAULT_MAX_LOADED: usize = 8;

/// One loaded direction: translates one sentence.
pub trait SentenceTranslator: Send {
    /// Translate one sentence.
    fn translate_sentence(&mut self, text: &str) -> Result<String, CeError>;
}

impl SentenceTranslator for crate::marian::MarianModel {
    fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
        crate::marian::MarianModel::translate_sentence(self, text)
    }
}

/// Loads a direction from the catalogue.
pub trait DirectionLoader: Send + Sync + std::fmt::Debug {
    /// Load `direction` (expensive).
    fn load(
        &self,
        catalog: &Catalog,
        direction: &Direction,
    ) -> Result<Box<dyn SentenceTranslator>, CeError>;
}

/// The real loader: OPUS-MT on candle.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarianLoader;

impl DirectionLoader for MarianLoader {
    fn load(
        &self,
        catalog: &Catalog,
        direction: &Direction,
    ) -> Result<Box<dyn SentenceTranslator>, CeError> {
        Ok(Box::new(crate::marian::MarianModel::load(
            &catalog.resolve(&direction.path),
            direction.target_token.as_deref(),
        )?))
    }
}

type Loaded = Arc<Mutex<Box<dyn SentenceTranslator>>>;

struct Cache {
    /// (from, to, model), most recently used last.
    entries: VecDeque<(String, String, Loaded)>,
}

/// Directions shared by all streams.
struct Pool {
    catalog: Catalog,
    loader: Box<dyn DirectionLoader>,
    max_loaded: usize,
    cache: Mutex<Cache>,
    /// Serializes loading so one direction is never loaded twice at once.
    loading: Mutex<()>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("directions", &self.catalog.translation.len())
            .field("max_loaded", &self.max_loaded)
            .finish_non_exhaustive()
    }
}

impl Pool {
    fn cached(&self, from: &str, to: &str) -> Option<Loaded> {
        let mut c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let i = c
            .entries
            .iter()
            .position(|(f, t, _)| f == from && t == to)?;
        let e = c.entries.remove(i)?;
        let m = e.2.clone();
        c.entries.push_back(e);
        Some(m)
    }

    fn get(&self, from: &str, to: &str) -> Result<Loaded, CeError> {
        if let Some(m) = self.cached(from, to) {
            return Ok(m);
        }
        let _one = self.loading.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(m) = self.cached(from, to) {
            return Ok(m);
        }
        let d = self.catalog.direction(from, to).ok_or_else(|| {
            CeError::new(
                ErrorCategory::CapabilityResolution,
                "own.no_direction",
                "this translation direction is not installed",
            )
        })?;
        let model: Loaded = Arc::new(Mutex::new(self.loader.load(&self.catalog, d)?));
        let mut c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        while c.entries.len() >= self.max_loaded {
            // A stream still using it keeps its Arc until it finishes.
            c.entries.pop_front();
        }
        c.entries
            .push_back((from.to_owned(), to.to_owned(), model.clone()));
        Ok(model)
    }

    fn route(&self, from: &str, to: &str) -> Option<Vec<(String, String)>> {
        if self.catalog.direction(from, to).is_some() {
            return Some(vec![(from.into(), to.into())]);
        }
        if from != PIVOT
            && to != PIVOT
            && self.catalog.direction(from, PIVOT).is_some()
            && self.catalog.direction(PIVOT, to).is_some()
        {
            return Some(vec![(from.into(), PIVOT.into()), (PIVOT.into(), to.into())]);
        }
        None
    }

    fn translate(&self, from: &str, to: &str, text: &str) -> Result<Option<String>, CeError> {
        let Some(route) = self.route(from, to) else {
            return Ok(None);
        };
        let mut current = text.to_owned();
        for (f, t) in route {
            let model = self.get(&f, &t)?;
            let mut m = model.lock().unwrap_or_else(|p| p.into_inner());
            let mut out = String::with_capacity(current.len() + 16);
            for sentence in sentences(&current)? {
                let translated = m.translate_sentence(sentence)?;
                if !out.is_empty() && !translated.is_empty() {
                    out.push(' ');
                }
                out.push_str(translated.trim());
            }
            current = out;
        }
        Ok(Some(current))
    }
}

/// Split text after `.`, `!`, `?`, `。`, `！`, `？` (and their run) when
/// followed by whitespace or the end. At most [`MAX_SENTENCES`].
pub fn sentences(text: &str) -> Result<Vec<&str>, CeError> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '.' | '!' | '?' | '。' | '！' | '？') {
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if matches!(
                    d,
                    '.' | '!' | '?' | '。' | '！' | '？' | '"' | '\'' | ')' | '»' | '”'
                ) {
                    end = j + d.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let at_break = chars.peek().is_none_or(|&(_, d)| d.is_whitespace()) || c > '\u{3000}';
            if at_break {
                let s = text[start..end].trim();
                if !s.is_empty() {
                    out.push(s);
                }
                start = end;
            }
        }
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        out.push(rest);
    }
    if out.len() > MAX_SENTENCES {
        return Err(CeError::new(
            ErrorCategory::InvalidInput,
            "own.too_many_sentences",
            "too many sentences in one request",
        ));
    }
    Ok(out)
}

/// The own translator.
#[derive(Clone, Debug)]
pub struct OwnTranslator {
    pool: Arc<Pool>,
}

impl OwnTranslator {
    /// Directions of `catalog`, loaded by `loader`, at most `max_loaded`
    /// at a time (≥ 2, so a pivot's two passes fit).
    pub fn new(catalog: Catalog, loader: Box<dyn DirectionLoader>, max_loaded: usize) -> Self {
        Self {
            pool: Arc::new(Pool {
                catalog,
                loader,
                max_loaded: max_loaded.max(2),
                cache: Mutex::new(Cache {
                    entries: VecDeque::new(),
                }),
                loading: Mutex::new(()),
            }),
        }
    }

    /// The real translator for `catalog`.
    pub fn marian(catalog: Catalog, max_loaded: usize) -> Self {
        Self::new(catalog, Box::new(MarianLoader), max_loaded)
    }

    /// Load a direction now (e.g. at start-up).
    pub fn preload(&self, from: &str, to: &str) -> Result<(), CeError> {
        self.pool.get(from, to).map(|_| ())
    }

    /// Every supported pair (direct and through English).
    pub fn pairs(&self) -> Vec<LanguagePair> {
        let mut langs: Vec<&str> = self
            .pool
            .catalog
            .translation
            .iter()
            .flat_map(|d| [d.from.as_str(), d.to.as_str()])
            .collect();
        langs.sort_unstable();
        langs.dedup();
        let mut out = Vec::new();
        for s in &langs {
            for t in &langs {
                if s != t
                    && self.pool.route(s, t).is_some()
                    && let (Ok(source), Ok(target)) = (LanguageTag::parse(s), LanguageTag::parse(t))
                {
                    out.push(LanguagePair { source, target });
                }
            }
        }
        out
    }
}

impl TranslationFactory for OwnTranslator {
    fn capabilities(&self) -> TranslationCapabilities {
        TranslationCapabilities {
            adapter: OWN_ID.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            locality: Locality::InProcess,
            pairs: self.pairs(),
            detects_source: false,
            incremental_output: false,
            // Finals only: partial revisions would spend CPU on text that
            // is about to change.
            partial_input: false,
            context_hints: false,
            terminology: false,
            placeholders: false,
            max_input_chars: MAX_INPUT_CHARS,
            deterministic: false,
            requires_load: true,
            score_semantics: None,
            model: None,
        }
    }

    fn create(&self, _config: &TranslationConfig) -> Result<Box<dyn TranslationAdapter>, CeError> {
        Ok(Box::new(self.clone()))
    }
}

impl TranslationAdapter for OwnTranslator {
    fn translate(&mut self, request: &TranslationRequest<'_>) -> Result<AdapterOutcome, CeError> {
        let Some(source) = request.source else {
            return Ok(AdapterOutcome::NoCoverage);
        };
        if request.text.trim().is_empty() {
            return Ok(AdapterOutcome::NoCoverage);
        }
        match self
            .pool
            .translate(source.primary(), request.target.primary(), request.text)?
        {
            None => Ok(AdapterOutcome::UnsupportedPair),
            Some(text) if text.trim().is_empty() => Ok(AdapterOutcome::NoCoverage),
            Some(text) => {
                if text.chars().count() > request.max_output_chars as usize {
                    return Err(CeError::new(
                        ErrorCategory::InvalidInput,
                        "own.output_too_long",
                        "the translation is longer than allowed",
                    ));
                }
                Ok(AdapterOutcome::Translated {
                    text,
                    score: None,
                    detected_source: None,
                })
            }
        }
    }
}
