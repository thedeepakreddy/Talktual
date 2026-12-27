//! The quiet moment that the bridge puts before every utterance
//! (`talktual_bridge::lead_in`).

use std::sync::{Arc, Mutex};

use ce_core::CeError;
use ce_core::speech::{AsrCapabilities, LanguageHint};
use ce_speech::fake::ScriptedFactory;
use ce_speech::{AdapterHypothesis, AsrAdapter, AsrFactory, LoadOutcome};
use talktual_bridge::lead_in::LeadIn;

/// Writes down what it is given; its hypothesis is the number of samples.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<Vec<f32>>>>);

impl AsrFactory for Recorder {
    fn capabilities(&self) -> AsrCapabilities {
        let mut c = ScriptedFactory::new(Vec::new()).capabilities();
        c.sample_rate = 1_000;
        c
    }
    fn create(&self) -> Result<Box<dyn AsrAdapter>, CeError> {
        Ok(Box::new(self.clone()))
    }
}

impl AsrAdapter for Recorder {
    fn load(&mut self) -> Result<LoadOutcome, CeError> {
        Ok(LoadOutcome { reused: true })
    }
    fn begin(&mut self, _: u64, _: &LanguageHint) -> Result<(), CeError> {
        Ok(())
    }
    fn accept(&mut self, samples: &[f32]) -> Result<Option<AdapterHypothesis>, CeError> {
        self.0.lock().unwrap().push(samples.to_vec());
        Ok(Some(AdapterHypothesis {
            text: samples.len().to_string(),
            ..Default::default()
        }))
    }
    fn finalize(&mut self) -> Result<AdapterHypothesis, CeError> {
        Ok(AdapterHypothesis {
            text: "end".into(),
            ..Default::default()
        })
    }
    fn reset(&mut self) {}
}

#[test]
fn every_utterance_starts_with_silence_and_nothing_else_changes() {
    let inner = Recorder::default();
    let heard = inner.0.clone();
    let factory = LeadIn::new(inner.clone(), 300);
    assert_eq!(factory.capabilities().adapter, inner.capabilities().adapter);
    let mut a = factory.create().unwrap();
    assert!(a.load().unwrap().reused);
    let quiet = |speech: &[f32]| [vec![0.0; 300], speech.to_vec()].concat();

    a.begin(0, &LanguageHint::Auto).unwrap();
    // The hypothesis of the first audio is not lost.
    let h = a.accept(&[0.5, 0.6]).unwrap().unwrap();
    assert_eq!(h.text, "302");
    a.accept(&[0.7]).unwrap();
    assert_eq!(a.finalize().unwrap().text, "end");
    a.begin(1, &LanguageHint::Auto).unwrap();
    a.accept(&[0.8]).unwrap();
    // Given up before any audio, then begun again: one silence, not two.
    a.reset();
    a.begin(2, &LanguageHint::Auto).unwrap();
    a.reset();
    a.begin(3, &LanguageHint::Auto).unwrap();
    a.accept(&[0.9]).unwrap();
    assert_eq!(
        *heard.lock().unwrap(),
        [quiet(&[0.5, 0.6]), vec![0.7], quiet(&[0.8]), quiet(&[0.9])]
    );
}
