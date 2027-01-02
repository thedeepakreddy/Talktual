//! Translate stdin lines with the installed models:
//! `translate MODELS_DIR FROM TO [tsv] < lines` (prints time per line; with
//! `tsv`: `ms<TAB>source<TAB>translation`, or `!` and the outcome).
#![allow(clippy::print_stdout)]
use ce_core::speech::LanguageTag;
use communication_engine::translation::{AdapterOutcome, TranslationAdapter, TranslationRequest};
use std::io::BufRead;

fn main() {
    let mut a = std::env::args().skip(1);
    let (dir, from, to) = (
        a.next().expect("MODELS_DIR"),
        a.next().expect("FROM"),
        a.next().expect("TO"),
    );
    let tsv = a.next().as_deref() == Some("tsv");
    let flat = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let catalog = ce_own_models::Catalog::open(std::path::Path::new(&dir)).expect("catalogue");
    let mut t = ce_own_models::OwnTranslator::marian(catalog, 4);
    let (s, g) = (
        LanguageTag::parse(&from).unwrap(),
        LanguageTag::parse(&to).unwrap(),
    );
    let t0 = std::time::Instant::now();
    t.preload(&from, &to).ok();
    println!("# load {} ms", t0.elapsed().as_millis());
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let req = TranslationRequest {
            text: &line,
            source: Some(&s),
            target: &g,
            partial: false,
            hints: &[],
            terms: &[],
            max_output_chars: 4000,
        };
        let t0 = std::time::Instant::now();
        let out = t.translate(&req);
        let ms = t0.elapsed().as_millis();
        match out {
            Ok(AdapterOutcome::Translated { text, .. }) if tsv => {
                println!("{ms}\t{}\t{}", flat(&line), flat(&text))
            }
            Ok(AdapterOutcome::Translated { text, .. }) => {
                println!("{ms:>5} ms | {line} => {text}")
            }
            other if tsv => println!("{ms}\t{}\t!{}", flat(&line), flat(&format!("{other:?}"))),
            other => println!("{ms:>5} ms | {line} => {other:?}"),
        }
    }
}
