//! The own translator under load: a request never blocks past its
//! stream's budget. Stub models whose loads and sentences the test holds
//! and releases (no model files, no network). A held load or sentence
//! never finishes on its own, so each outcome is certain, not a race.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ce_core::speech::LanguageTag;
use ce_core::translation::TranslationConfig;
use ce_core::{CeError, ErrorCategory};
use ce_own_models::OwnTranslator;
use ce_own_models::catalog::{Catalog, Direction};
use ce_own_models::translate::{DirectionLoader, SentenceTranslator};
use communication_engine::translation::{
    AdapterOutcome, TranslationAdapter, TranslationFactory, TranslationRequest,
};

/// A gate the test opens; closed gates hold whoever waits on them.
#[derive(Debug, Default)]
struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
}

impl Gate {
    fn closed() -> Arc<Self> {
        Arc::new(Self::default())
    }
    fn opened() -> Arc<Self> {
        let g = Self::default();
        *g.open.lock().unwrap() = true;
        Arc::new(g)
    }
    fn pass(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.opened.wait(open).unwrap();
        }
    }
    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

#[derive(Debug)]
struct Loader {
    /// Every load waits here.
    gate: Arc<Gate>,
    /// Told when a load starts.
    started: Mutex<mpsc::Sender<String>>,
    running: AtomicUsize,
    most_at_once: AtomicUsize,
    loads: AtomicUsize,
    fail_next: AtomicUsize,
    panic_next: AtomicBool,
    /// Sentences that contain "HOLD" wait here (after telling `holding`).
    sentence_gate: Arc<Gate>,
    holding: Mutex<mpsc::Sender<()>>,
    sentences: Arc<AtomicUsize>,
}

struct Stub {
    gate: Arc<Gate>,
    holding: mpsc::Sender<()>,
    sentences: Arc<AtomicUsize>,
}

impl SentenceTranslator for Stub {
    fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
        self.sentences.fetch_add(1, Ordering::SeqCst);
        if text.contains("HOLD") {
            let _ = self.holding.send(());
            self.gate.pass();
        }
        if text.contains("SLOW") {
            // Returns only once 30 ms have passed: longer than the whole
            // budget of the stream in that test.
            let until = Instant::now() + Duration::from_millis(30);
            while Instant::now() < until {
                std::hint::spin_loop();
            }
        }
        Ok(format!("<{text}>"))
    }
}

impl DirectionLoader for Loader {
    fn load(&self, _c: &Catalog, d: &Direction) -> Result<Box<dyn SentenceTranslator>, CeError> {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_at_once.fetch_max(now, Ordering::SeqCst);
        self.loads.fetch_add(1, Ordering::SeqCst);
        let _ = self
            .started
            .lock()
            .unwrap()
            .send(format!("{}>{}", d.from, d.to));
        self.gate.pass();
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.panic_next.swap(false, Ordering::SeqCst) {
            panic!("the stub loader panics");
        }
        if self
            .fail_next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(CeError::new(
                ErrorCategory::Provider,
                "stub.load_failed",
                "the stub model is broken",
            ));
        }
        Ok(Box::new(Stub {
            gate: self.sentence_gate.clone(),
            holding: self.holding.lock().unwrap().clone(),
            sentences: self.sentences.clone(),
        }))
    }
}

const CATALOG: &str = r#"{"version":1,"translation":[
  {"from":"en","to":"hu","path":"a","licence":"l","credit":"c"},
  {"from":"hu","to":"en","path":"b","licence":"l","credit":"c"},
  {"from":"en","to":"de","path":"c","licence":"l","credit":"c"}]}"#;

struct Rig {
    t: OwnTranslator,
    loader: Arc<Loader>,
    load_started: mpsc::Receiver<String>,
    holding: mpsc::Receiver<()>,
}

/// Shares the loader with the test (the translator owns its box).
#[derive(Debug)]
struct Shared(Arc<Loader>);

impl DirectionLoader for Shared {
    fn load(&self, c: &Catalog, d: &Direction) -> Result<Box<dyn SentenceTranslator>, CeError> {
        self.0.load(c, d)
    }
}

fn rig(load_gate: Arc<Gate>, sentence_gate: Arc<Gate>) -> Rig {
    let (started, load_started) = mpsc::channel();
    let (hold_tx, holding) = mpsc::channel();
    let loader = Arc::new(Loader {
        gate: load_gate,
        started: Mutex::new(started),
        running: AtomicUsize::new(0),
        most_at_once: AtomicUsize::new(0),
        loads: AtomicUsize::new(0),
        fail_next: AtomicUsize::new(0),
        panic_next: AtomicBool::new(false),
        sentence_gate,
        holding: Mutex::new(hold_tx),
        sentences: Arc::new(AtomicUsize::new(0)),
    });
    let c = Catalog::parse(CATALOG, Path::new("/m")).unwrap();
    Rig {
        t: OwnTranslator::new(c, Box::new(Shared(loader.clone())), 8),
        loader,
        load_started,
        holding,
    }
}

/// A stream whose budget is `deadline_ms` (the stall limit is longer).
fn stream(t: &OwnTranslator, deadline_ms: u64) -> Box<dyn TranslationAdapter> {
    let mut c = TranslationConfig::default();
    c.budget.deadline_ms = deadline_ms;
    c.budget.stall_timeout_ms = 60_000;
    t.create(&c).unwrap()
}

fn say(
    a: &mut dyn TranslationAdapter,
    from: &str,
    to: &str,
    text: &str,
) -> Result<String, CeError> {
    let (s, g) = (
        LanguageTag::parse(from).unwrap(),
        LanguageTag::parse(to).unwrap(),
    );
    match a.translate(&TranslationRequest {
        text,
        source: Some(&s),
        target: &g,
        partial: false,
        hints: &[],
        terms: &[],
        max_output_chars: 2_000,
    })? {
        AdapterOutcome::Translated { text, .. } => Ok(text),
        other => panic!("not translated: {other:?}"),
    }
}

fn timeout_code(r: Result<String, CeError>) -> String {
    let e = r.expect_err("must not be translated");
    assert_eq!(e.category(), ErrorCategory::Timeout, "{e:?}");
    e.code().to_owned()
}

#[test]
fn a_first_load_longer_than_the_budget_answers_not_in_time_then_serves() {
    let gate = Gate::closed();
    let r = rig(gate.clone(), Gate::opened());
    let mut a = stream(&r.t, 100);
    assert_eq!(
        timeout_code(say(a.as_mut(), "en", "hu", "Hello.")),
        "own.loading"
    );
    // The load goes on in the background, once.
    assert_eq!(r.load_started.recv().unwrap(), "en>hu");
    assert_eq!(
        timeout_code(say(a.as_mut(), "en", "hu", "Again.")),
        "own.loading"
    );
    gate.open();
    // A stream without a deadline of its own (preload) waits for it.
    r.t.preload("en", "hu").unwrap();
    assert_eq!(say(a.as_mut(), "en", "hu", "Hello.").unwrap(), "<Hello.>");
    assert_eq!(r.loader.loads.load(Ordering::SeqCst), 1);
}

#[test]
fn a_busy_direction_answers_not_in_time_and_frees_when_done() {
    let sentence_gate = Gate::closed();
    let r = rig(Gate::opened(), sentence_gate.clone());
    r.t.preload("en", "hu").unwrap();
    let t = r.t.clone();
    let holder = std::thread::spawn(move || {
        let mut a = stream(&t, 60_000);
        say(a.as_mut(), "en", "hu", "HOLD this.")
    });
    r.holding.recv().unwrap();
    // Another stream on the same direction gives up within its budget.
    let mut b = stream(&r.t, 60);
    assert_eq!(timeout_code(say(b.as_mut(), "en", "hu", "Hi.")), "own.busy");
    // Other directions are not held up.
    assert_eq!(say(b.as_mut(), "hu", "en", "Szia.").unwrap(), "<Szia.>");
    sentence_gate.open();
    assert_eq!(holder.join().unwrap().unwrap(), "<HOLD this.>");
    assert_eq!(say(b.as_mut(), "en", "hu", "Hi.").unwrap(), "<Hi.>");
}

#[test]
fn a_model_returned_by_a_panicking_sentence_serves_the_next_request() {
    struct Panics;
    impl SentenceTranslator for Panics {
        fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
            if text.contains("BOOM") {
                panic!("the stub sentence panics");
            }
            Ok(format!("({text})"))
        }
    }
    #[derive(Debug)]
    struct L;
    impl DirectionLoader for L {
        fn load(
            &self,
            _c: &Catalog,
            _d: &Direction,
        ) -> Result<Box<dyn SentenceTranslator>, CeError> {
            Ok(Box::new(Panics))
        }
    }
    let c = Catalog::parse(CATALOG, Path::new("/m")).unwrap();
    let t = OwnTranslator::new(c, Box::new(L), 8);
    let mut a = stream(&t, 100);
    let boom = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = say(a.as_mut(), "en", "hu", "BOOM.");
    }));
    assert!(boom.is_err());
    // The model went back (it did not stay "in use" for ever).
    let mut b = stream(&t, 100);
    assert_eq!(say(b.as_mut(), "en", "hu", "Fine.").unwrap(), "(Fine.)");
}

#[test]
fn a_failed_load_is_reported_to_its_waiters_and_tried_again_later() {
    let r = rig(Gate::opened(), Gate::opened());
    r.loader.fail_next.store(1, Ordering::SeqCst);
    let mut a = stream(&r.t, 60_000);
    let e = say(a.as_mut(), "en", "hu", "Hello.").unwrap_err();
    assert_eq!(
        e.code(),
        "stub.load_failed",
        "the load's own error, not a timeout"
    );
    assert_eq!(say(a.as_mut(), "en", "hu", "Hello.").unwrap(), "<Hello.>");
    assert_eq!(r.loader.loads.load(Ordering::SeqCst), 2);
    // A panicking load is an error too, and the next one works.
    r.loader.panic_next.store(true, Ordering::SeqCst);
    let e = say(a.as_mut(), "en", "de", "Hello.").unwrap_err();
    assert_eq!(e.code(), "own.load_panicked");
    assert_eq!(say(a.as_mut(), "en", "de", "Hello.").unwrap(), "<Hello.>");
}

#[test]
fn one_load_at_a_time_and_each_direction_once() {
    let gate = Gate::closed();
    let r = rig(gate.clone(), Gate::opened());
    let mut waiters = Vec::new();
    for (from, to) in [
        ("en", "hu"),
        ("en", "hu"),
        ("hu", "en"),
        ("en", "de"),
        ("hu", "en"),
    ] {
        let t = r.t.clone();
        waiters.push(std::thread::spawn(move || {
            let mut a = stream(&t, 60_000);
            say(a.as_mut(), from, to, "Hello.")
        }));
    }
    // The first load is held; no second one starts meanwhile.
    let first = r.load_started.recv().unwrap();
    assert!(
        r.load_started.try_recv().is_err(),
        "a second load started beside {first}"
    );
    gate.open();
    for w in waiters {
        assert_eq!(w.join().unwrap().unwrap(), "<Hello.>");
    }
    assert_eq!(r.loader.most_at_once.load(Ordering::SeqCst), 1);
    assert_eq!(
        r.loader.loads.load(Ordering::SeqCst),
        3,
        "each direction loaded once"
    );
}

#[test]
fn a_long_text_stops_starting_sentences_when_its_time_is_up() {
    let r = rig(Gate::opened(), Gate::opened());
    r.t.preload("en", "hu").unwrap();
    // Budget 20 ms: no sentence starts after 16 ms. The first sentence
    // takes 30 ms, so the second is never started.
    let mut a = stream(&r.t, 20);
    let before = r.loader.sentences.load(Ordering::SeqCst);
    assert_eq!(
        timeout_code(say(a.as_mut(), "en", "hu", "SLOW one. Two. Three.")),
        "own.too_slow"
    );
    assert_eq!(r.loader.sentences.load(Ordering::SeqCst) - before, 1);
    // Through English: the same limit covers both passes.
    let mut b = stream(&r.t, 60_000);
    assert_eq!(say(b.as_mut(), "hu", "en", "Two.").unwrap(), "<Two.>");
}
