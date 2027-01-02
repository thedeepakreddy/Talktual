//! The own translator with a stub model (no model files, no network).

use std::path::Path;
use std::sync::{Arc, Mutex};

use ce_core::speech::LanguageTag;
use ce_core::translation::TranslationConfig;
use ce_core::{CeError, ErrorCategory};
use ce_own_models::catalog::{Catalog, Direction};
use ce_own_models::translate::{DirectionLoader, SentenceTranslator, sentences};
use ce_own_models::{OWN_ID, OwnTranslator};
use communication_engine::translation::{
    AdapterOutcome, TranslationAdapter, TranslationFactory, TranslationRequest,
};

/// Marks each sentence with its direction: "hello" → "[en>hu hello]".
#[derive(Debug, Default)]
struct StubLoader {
    loads: Arc<Mutex<Vec<String>>>,
}

struct Stub(String);

impl SentenceTranslator for Stub {
    fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
        if text.contains("FAIL") {
            return Err(CeError::new(ErrorCategory::Internal, "stub.fail", "stub"));
        }
        Ok(format!("[{} {text}]", self.0))
    }
}

impl DirectionLoader for StubLoader {
    fn load(&self, _c: &Catalog, d: &Direction) -> Result<Box<dyn SentenceTranslator>, CeError> {
        let id = format!("{}>{}", d.from, d.to);
        self.loads.lock().unwrap().push(id.clone());
        Ok(Box::new(Stub(id)))
    }
}

const CATALOG: &str = r#"{"version":1,"translation":[
  {"from":"en","to":"hu","path":"a","licence":"l","credit":"c"},
  {"from":"hu","to":"en","path":"b","licence":"l","credit":"c"},
  {"from":"en","to":"de","path":"c","licence":"l","credit":"c"},
  {"from":"fr","to":"de","path":"d","licence":"l","credit":"c"}]}"#;

fn translator(max_loaded: usize) -> (OwnTranslator, Arc<Mutex<Vec<String>>>) {
    let loader = StubLoader::default();
    let loads = loader.loads.clone();
    let c = Catalog::parse(CATALOG, Path::new("/m")).unwrap();
    (OwnTranslator::new(c, Box::new(loader), max_loaded), loads)
}

fn tag(s: &str) -> LanguageTag {
    LanguageTag::parse(s).unwrap()
}

fn run(
    t: &mut OwnTranslator,
    from: Option<&str>,
    to: &str,
    text: &str,
) -> Result<AdapterOutcome, CeError> {
    let source = from.map(tag);
    let target = tag(to);
    t.translate(&TranslationRequest {
        text,
        source: source.as_ref(),
        target: &target,
        partial: false,
        hints: &[],
        terms: &[],
        max_output_chars: 500,
    })
}

fn text(o: AdapterOutcome) -> String {
    match o {
        AdapterOutcome::Translated { text, .. } => text,
        other => panic!("not translated: {other:?}"),
    }
}

#[test]
fn capabilities_list_direct_and_pivot_pairs() {
    let (t, loads) = translator(4);
    let caps = t.capabilities();
    assert_eq!(caps.adapter, OWN_ID);
    assert_eq!(caps.locality, ce_core::semantic::Locality::InProcess);
    assert!(!caps.partial_input && !caps.placeholders);
    let has = |s: &str, g: &str| caps.supports(&tag(s), &tag(g));
    assert!(has("en", "hu") && has("hu", "en") && has("fr", "de"));
    assert!(has("hu", "de"), "hu → en → de");
    assert!(!has("de", "hu"), "no de → en");
    assert!(!has("fr", "en") && !has("de", "en"));
    // Capabilities never load a model.
    assert!(loads.lock().unwrap().is_empty());
}

#[test]
fn direct_pivot_and_sentences() {
    let (mut t, loads) = translator(4);
    assert_eq!(
        text(run(&mut t, Some("en"), "hu", "Hello there.").unwrap()),
        "[en>hu Hello there.]"
    );
    assert_eq!(
        text(run(&mut t, Some("hu"), "de", "Szia! Hogy vagy?").unwrap()),
        "[en>de [hu>en Szia!] [hu>en Hogy vagy?]]"
    );
    // Each direction loaded once, then shared.
    run(&mut t, Some("en"), "hu", "Again.").unwrap();
    let mut other = t.create(&TranslationConfig::default()).unwrap();
    let source = tag("en");
    let target = tag("hu");
    other
        .translate(&TranslationRequest {
            text: "From another stream.",
            source: Some(&source),
            target: &target,
            partial: false,
            hints: &[],
            terms: &[],
            max_output_chars: 500,
        })
        .unwrap();
    assert_eq!(*loads.lock().unwrap(), ["en>hu", "hu>en", "en>de"]);
}

#[test]
fn unsupported_unknown_source_and_errors() {
    let (mut t, _) = translator(4);
    assert_eq!(
        run(&mut t, Some("de"), "hu", "x").unwrap(),
        AdapterOutcome::UnsupportedPair
    );
    assert_eq!(
        run(&mut t, None, "hu", "x").unwrap(),
        AdapterOutcome::NoCoverage
    );
    assert_eq!(
        run(&mut t, Some("en"), "hu", "   ").unwrap(),
        AdapterOutcome::NoCoverage
    );
    // A model failure is an error, never an invented or partial text.
    assert_eq!(
        run(&mut t, Some("en"), "hu", "Fine. FAIL here.")
            .unwrap_err()
            .code(),
        "stub.fail"
    );
    // Output longer than allowed is refused.
    let long = "word ".repeat(120);
    assert_eq!(
        run(&mut t, Some("en"), "hu", &long).unwrap_err().code(),
        "own.output_too_long"
    );
}

#[test]
fn cache_is_bounded() {
    let (mut t, loads) = translator(2);
    for (s, g) in [("en", "hu"), ("hu", "en"), ("en", "de"), ("en", "hu")] {
        run(&mut t, Some(s), g, "x").unwrap();
    }
    // en>hu was evicted by en>de and loaded again.
    assert_eq!(*loads.lock().unwrap(), ["en>hu", "hu>en", "en>de", "en>hu"]);
}

#[test]
fn sentence_split() {
    assert_eq!(
        sentences("One. Two! Three? Four").unwrap(),
        ["One.", "Two!", "Three?", "Four"]
    );
    assert_eq!(
        sentences("It costs 3.50 euros.").unwrap(),
        ["It costs 3.50 euros."]
    );
    assert_eq!(
        sentences("Wait... what?! \"Yes.\" ok").unwrap(),
        ["Wait...", "what?!", "\"Yes.\"", "ok"]
    );
    assert_eq!(sentences("你好。谢谢！").unwrap(), ["你好。", "谢谢！"]);
    assert!(sentences("").unwrap().is_empty());
    assert!(sentences(&"a. ".repeat(40)).is_err());
}
