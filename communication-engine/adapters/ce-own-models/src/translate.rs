//! The own translator (`talktual.own`): installed OPUS-MT directions,
//! other pairs through English.
//!
//! * A pair is supported when its direction is installed, or when both
//!   `source → en` and `en → target` are (two passes; the English text in
//!   between is never shown).
//! * Loaded directions are shared by every stream and kept in a bounded
//!   cache (least recently used first out). A direction runs one sentence
//!   at a time; streams on the same direction take turns.
//! * A request never blocks past its stream's budget (the sooner of its
//!   deadline and the engine's stall limit). It waits for its turn, or
//!   for a first load (in the background, one load at a time), half of
//!   the budget at most, and starts no sentence after four fifths of it.
//!   Past that it answers "not in time" (a `Timeout` error): the engine
//!   reports that utterance untranslated and the stream goes on.
//! * Text is translated sentence by sentence. A sentence the model cannot
//!   take is an error, never cut.
//! * Protection of numbers and names is the engine's: its fidelity check
//!   flags a translation that lost a number (`number_mismatch`). This
//!   adapter does not claim placeholders, so protected spans are not
//!   replaced before the model sees them.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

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

/// A loaded direction. It runs one sentence at a time: a request takes
/// the model out while it translates and puts it back when done (also if
/// a sentence panics); the next waiting request takes it then.
struct Loaded {
    model: Mutex<Option<Box<dyn SentenceTranslator>>>,
    returned: Condvar,
}

impl Loaded {
    fn new(model: Box<dyn SentenceTranslator>) -> Self {
        Self {
            model: Mutex::new(Some(model)),
            returned: Condvar::new(),
        }
    }

    /// This direction's model once its turn comes, waiting until `until`
    /// at most.
    fn turn(&self, until: Option<Instant>) -> Result<Turn<'_>, CeError> {
        let mut slot = lock(&self.model);
        loop {
            if let Some(model) = slot.take() {
                return Ok(Turn {
                    owner: self,
                    model: Some(model),
                });
            }
            slot = wait(&self.returned, slot, until).ok_or_else(|| {
                CeError::new(
                    ErrorCategory::Timeout,
                    "own.busy",
                    "the translation model is busy with other people",
                )
            })?;
        }
    }
}

/// A direction's model while one request uses it.
struct Turn<'a> {
    owner: &'a Loaded,
    model: Option<Box<dyn SentenceTranslator>>,
}

impl Turn<'_> {
    fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
        match self.model.as_deref_mut() {
            Some(m) => m.translate_sentence(text),
            None => Err(CeError::new(
                ErrorCategory::Internal,
                "own.turn_empty",
                "the translation model was already returned",
            )),
        }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *lock(&self.owner.model) = self.model.take();
        self.owner.returned.notify_one();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Wait on `cv` until woken, or until `until` has passed (then `None`).
fn wait<'a, T>(
    cv: &Condvar,
    guard: MutexGuard<'a, T>,
    until: Option<Instant>,
) -> Option<MutexGuard<'a, T>> {
    match until {
        None => Some(cv.wait(guard).unwrap_or_else(|p| p.into_inner())),
        Some(t) => {
            let now = Instant::now();
            if now >= t {
                return None;
            }
            Some(
                cv.wait_timeout(guard, t - now)
                    .unwrap_or_else(|p| p.into_inner())
                    .0,
            )
        }
    }
}

/// A direction being loaded, or the failure of its last attempt.
enum Load {
    /// Loading (attempt number).
    Running(u64),
    /// That attempt failed: the requests that waited for it get its error;
    /// the next request tries again.
    Failed(u64, CeError),
}

struct Cache {
    /// (from, to, model), most recently used last.
    entries: VecDeque<(String, String, Arc<Loaded>)>,
    /// At most one load runs at a time (each takes the CPU and memory of a
    /// model); one entry per direction.
    loads: Vec<(String, String, Load)>,
    attempts: u64,
}

impl Cache {
    fn touch(&mut self, from: &str, to: &str) -> Option<Arc<Loaded>> {
        let i = self
            .entries
            .iter()
            .position(|(f, t, _)| f == from && t == to)?;
        let e = self.entries.remove(i)?;
        let m = e.2.clone();
        self.entries.push_back(e);
        Some(m)
    }

    fn load(&self, from: &str, to: &str) -> Option<&Load> {
        self.loads
            .iter()
            .find(|(f, t, _)| f == from && t == to)
            .map(|(_, _, l)| l)
    }

    fn forget_load(&mut self, from: &str, to: &str) {
        self.loads.retain(|(f, t, _)| !(f == from && t == to));
    }

    fn loading(&self) -> bool {
        self.loads
            .iter()
            .any(|(_, _, l)| matches!(l, Load::Running(_)))
    }
}

/// Directions shared by all streams.
struct Pool {
    catalog: Catalog,
    loader: Box<dyn DirectionLoader>,
    max_loaded: usize,
    cache: Mutex<Cache>,
    /// Woken when a load ends.
    load_ended: Condvar,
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
    /// The loaded direction, loading it first (in the background, one at a
    /// time) if needed. Waits until `until` at most.
    fn get(
        self: &Arc<Self>,
        from: &str,
        to: &str,
        until: Option<Instant>,
    ) -> Result<Arc<Loaded>, CeError> {
        let mut c = lock(&self.cache);
        let mut mine = None;
        loop {
            if let Some(m) = c.touch(from, to) {
                return Ok(m);
            }
            match c.load(from, to) {
                Some(Load::Failed(attempt, e)) if mine == Some(*attempt) => return Err(e.clone()),
                Some(Load::Running(attempt)) => mine = Some(*attempt),
                // Not loaded, or an earlier attempt failed: load it once no
                // other load runs.
                _ if !c.loading() => mine = Some(self.start_load(&mut c, from, to)?),
                _ => {}
            }
            c = wait(&self.load_ended, c, until).ok_or_else(|| {
                CeError::new(
                    ErrorCategory::Timeout,
                    "own.loading",
                    "the translation model is still loading",
                )
            })?;
        }
    }

    fn start_load(self: &Arc<Self>, c: &mut Cache, from: &str, to: &str) -> Result<u64, CeError> {
        let d = self.catalog.direction(from, to).cloned().ok_or_else(|| {
            CeError::new(
                ErrorCategory::CapabilityResolution,
                "own.no_direction",
                "this translation direction is not installed",
            )
        })?;
        c.attempts += 1;
        let attempt = c.attempts;
        c.forget_load(from, to);
        c.loads
            .push((from.to_owned(), to.to_owned(), Load::Running(attempt)));
        let pool = Arc::clone(self);
        let (f, t) = (from.to_owned(), to.to_owned());
        let spawned = std::thread::Builder::new()
            .name("own-translation-load".into())
            .spawn(move || pool.finish_load(&f, &t, attempt, &d));
        if spawned.is_err() {
            c.forget_load(from, to);
            return Err(CeError::new(
                ErrorCategory::Internal,
                "own.load_thread",
                "could not start loading the translation model",
            ));
        }
        Ok(attempt)
    }

    /// On the load thread.
    fn finish_load(&self, from: &str, to: &str, attempt: u64, d: &Direction) {
        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.loader.load(&self.catalog, d)
        }))
        .unwrap_or_else(|_| {
            Err(CeError::new(
                ErrorCategory::Internal,
                "own.load_panicked",
                "loading the translation model failed",
            ))
        });
        let mut c = lock(&self.cache);
        c.forget_load(from, to);
        match loaded {
            Ok(model) => {
                while c.entries.len() >= self.max_loaded {
                    // A stream still using it keeps its Arc until it finishes.
                    c.entries.pop_front();
                }
                c.entries
                    .push_back((from.to_owned(), to.to_owned(), Arc::new(Loaded::new(model))));
            }
            Err(e) => c
                .loads
                .push((from.to_owned(), to.to_owned(), Load::Failed(attempt, e))),
        }
        drop(c);
        self.load_ended.notify_all();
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

    fn translate(
        self: &Arc<Self>,
        from: &str,
        to: &str,
        text: &str,
        limits: Option<Limits>,
    ) -> Result<Option<String>, CeError> {
        let Some(route) = self.route(from, to) else {
            return Ok(None);
        };
        let start = Instant::now();
        let wait_until = limits.map(|l| start + l.wait);
        let stop_by = limits.map(|l| start + l.work);
        let mut current = text.to_owned();
        for (f, t) in route {
            let model = self.get(&f, &t, wait_until)?;
            let mut turn = model.turn(wait_until)?;
            let mut out = String::with_capacity(current.len() + 16);
            for sentence in sentences(&current)? {
                if stop_by.is_some_and(|s| Instant::now() >= s) {
                    return Err(CeError::new(
                        ErrorCategory::Timeout,
                        "own.too_slow",
                        "the translation would not be ready in time",
                    ));
                }
                let translated = turn.translate_sentence(sentence)?;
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

/// How long one request may take, from its stream's budget.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Waiting for its directions: a first load, or their turn.
    wait: Duration,
    /// No sentence is started after this.
    work: Duration,
}

impl Limits {
    /// From the sooner of the stream's deadline and the engine's stall
    /// limit: a result after the deadline is discarded, and a worker
    /// blocked past the stall limit is given up together with its stream.
    fn of(config: &TranslationConfig) -> Self {
        let budget = config
            .budget
            .deadline_ms
            .min(config.budget.stall_timeout_ms);
        Self {
            wait: Duration::from_millis(budget / 2),
            work: Duration::from_millis(budget.saturating_mul(4) / 5),
        }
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
    /// A stream's limits (none for the factory itself, e.g. preloading).
    limits: Option<Limits>,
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
                    loads: Vec::new(),
                    attempts: 0,
                }),
                load_ended: Condvar::new(),
            }),
            limits: None,
        }
    }

    /// The real translator for `catalog`.
    pub fn marian(catalog: Catalog, max_loaded: usize) -> Self {
        Self::new(catalog, Box::new(MarianLoader), max_loaded)
    }

    /// Load a direction now (e.g. at start-up).
    pub fn preload(&self, from: &str, to: &str) -> Result<(), CeError> {
        self.pool.get(from, to, None).map(|_| ())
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

    fn create(&self, config: &TranslationConfig) -> Result<Box<dyn TranslationAdapter>, CeError> {
        Ok(Box::new(Self {
            pool: Arc::clone(&self.pool),
            limits: Some(Limits::of(config)),
        }))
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
        match self.pool.translate(
            source.primary(),
            request.target.primary(),
            request.text,
            self.limits,
        )? {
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
