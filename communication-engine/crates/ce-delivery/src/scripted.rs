//! A deterministic **scripted** synthesizer for tests and evaluation.
//!
//! It renders text as a sequence of short tones, one per character
//! (silence for whitespace), shaped by the voice's prosody: rate shortens
//! the tones, pitch shift moves them, energy scales them. **This is not
//! speech and not anyone's voice**; its capabilities declare
//! `implementation: scripted`, and every event of an output using it says
//! `scripted: true`.
//!
//! Fault injection is planned per job (in submission order): failures at
//! start or at a chunk, duplicated, swapped, dropped, malformed or
//! wrong-rate chunks, a deterministic hang (released by the test), and a
//! panic.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use ce_core::CeError;
use ce_core::delivery::{AudioChunk, SynthesisCapabilities};
use ce_core::error::ErrorCategory;
use ce_core::semantic::Locality;
use ce_core::voice::{CreationMode, ImplementationKind, VoiceCreationConfig};

use crate::synth::{SpeechSynthesizer, SynthesisFactory, SynthesisJob, SynthesisStream};

/// Adapter id.
pub const SCRIPTED_ADAPTER: &str = "ce.delivery.scripted";
/// Tone length per character at rate 1.0, ms.
pub const MS_PER_CHAR: u32 = 30;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A gate a scripted hang waits on until a test releases it.
#[derive(Clone, Debug, Default)]
pub struct HangGate {
    inner: Arc<(Mutex<(bool, u32)>, Condvar)>,
}

impl HangGate {
    /// A closed gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Open the gate (every waiter continues; later waits pass).
    pub fn release(&self) {
        let (m, c) = &*self.inner;
        lock(m).0 = true;
        c.notify_all();
    }

    /// Number of threads that started waiting.
    pub fn waiters(&self) -> u32 {
        lock(&self.inner.0).1
    }

    fn wait(&self) {
        let (m, c) = &*self.inner;
        let mut g = lock(m);
        g.1 += 1;
        while !g.0 {
            g = c.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// One injected fault.
#[derive(Clone, Debug)]
pub enum Fault {
    /// `start` fails.
    FailStart,
    /// `next_chunk` fails instead of producing chunk `at`.
    FailAt(u32),
    /// Chunk `at` is produced twice.
    Duplicate(u32),
    /// Chunks `at` and `at + 1` are produced in swapped order.
    Swap(u32),
    /// Chunk `at` is never produced (a gap).
    Drop(u32),
    /// Chunk `at` contains a NaN.
    Malformed(u32),
    /// Chunk `at` claims another sample rate.
    WrongRate(u32),
    /// Before chunk `at`, block until the gate is released.
    Hang(u32, HangGate),
    /// Panic instead of producing chunk `at`.
    Panic(u32),
}

/// Observations of the scripted synthesizer (no text).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptedStats {
    /// Instances created.
    pub instances: u32,
    /// Jobs started (including failed starts).
    pub starts: u32,
    /// Chunks produced.
    pub chunks: u64,
    /// Text lengths of started jobs (chars), in order.
    pub text_chars: Vec<usize>,
}

#[derive(Debug, Default)]
struct Shared {
    plans: VecDeque<Vec<Fault>>,
    stats: ScriptedStats,
}

/// Factory of scripted synthesizers. Clones share plans and stats.
#[derive(Clone, Debug)]
pub struct ScriptedSynthesizer {
    shared: Arc<Mutex<Shared>>,
    rates: Vec<u32>,
    chunk_ms: u32,
    locality: Locality,
    adapter: String,
}

impl Default for ScriptedSynthesizer {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptedSynthesizer {
    /// Mono, 100 ms chunks, rates 16/24/44.1/48 kHz, in process.
    pub fn new() -> Self {
        Self {
            shared: Arc::default(),
            rates: vec![16_000, 24_000, 44_100, 48_000],
            chunk_ms: 100,
            locality: Locality::InProcess,
            adapter: SCRIPTED_ADAPTER.to_owned(),
        }
    }

    /// Only these sample rates.
    pub fn with_rates(mut self, rates: Vec<u32>) -> Self {
        self.rates = rates;
        self
    }

    /// Chunk length, ms (10..=1000).
    pub fn with_chunk_ms(mut self, ms: u32) -> Self {
        self.chunk_ms = ms.clamp(10, 1_000);
        self
    }

    /// Declare another locality (to exercise remote-provider policy).
    pub fn with_locality(mut self, locality: Locality, adapter: &str) -> Self {
        self.locality = locality;
        self.adapter = adapter.to_owned();
        self
    }

    /// Faults for the next job (jobs consume plans in start order).
    pub fn plan(&self, faults: Vec<Fault>) {
        lock(&self.shared).plans.push_back(faults);
    }

    /// Statistics so far.
    pub fn stats(&self) -> ScriptedStats {
        lock(&self.shared).stats.clone()
    }

    /// The exact samples a fault-free job renders (mono).
    pub fn render(text: &str, voice: &VoiceCreationConfig, sample_rate: u32) -> Vec<f32> {
        let p = &voice.prosody;
        let rate = if p.rate.is_finite() && p.rate > 0.0 {
            p.rate
        } else {
            1.0
        };
        let per_char = ((u64::from(sample_rate) * u64::from(MS_PER_CHAR)) as f32 / 1_000.0 / rate)
            .round()
            .max(1.0) as usize;
        let pitch = 2f32.powf(p.pitch_shift_st / 12.0);
        let amp = (0.2 * p.energy).clamp(0.0, 0.9);
        let mut out = Vec::with_capacity(text.chars().count() * per_char);
        for c in text.chars() {
            if c.is_whitespace() {
                out.extend(std::iter::repeat_n(0.0, per_char));
                continue;
            }
            let f = (200.0 + (u32::from(c) % 40) as f32 * 10.0) * pitch;
            for n in 0..per_char {
                let env = ((n.min(per_char - 1 - n) as f32) / 32.0).min(1.0);
                out.push(amp * env * (TAU * f * n as f32 / sample_rate as f32).sin());
            }
        }
        out
    }
}

impl SynthesisFactory for ScriptedSynthesizer {
    fn capabilities(&self) -> SynthesisCapabilities {
        SynthesisCapabilities {
            adapter: self.adapter.clone(),
            version: "1".to_owned(),
            implementation: ImplementationKind::Scripted,
            locality: self.locality,
            modes: vec![
                CreationMode::Preset,
                CreationMode::Parametric,
                CreationMode::ProfileBased,
            ],
            sample_rates: self.rates.clone(),
            channels: 1,
            languages: Vec::new(),
            max_text_chars: 4_000,
        }
    }

    fn create(&self) -> Result<Box<dyn SpeechSynthesizer>, CeError> {
        lock(&self.shared).stats.instances += 1;
        Ok(Box::new(Instance {
            factory: self.clone(),
        }))
    }
}

struct Instance {
    factory: ScriptedSynthesizer,
}

impl SpeechSynthesizer for Instance {
    fn capabilities(&self) -> SynthesisCapabilities {
        self.factory.capabilities()
    }

    fn start(&mut self, job: &SynthesisJob<'_>) -> Result<Box<dyn SynthesisStream + '_>, CeError> {
        let faults = {
            let mut s = lock(&self.factory.shared);
            s.stats.starts += 1;
            s.stats.text_chars.push(job.input.text.chars().count());
            s.plans.pop_front().unwrap_or_default()
        };
        if faults.iter().any(|f| matches!(f, Fault::FailStart)) {
            return Err(CeError::new(
                ErrorCategory::Provider,
                "scripted.start_failed",
                "scripted synthesizer failed to start",
            ));
        }
        let samples =
            ScriptedSynthesizer::render(&job.input.text, &job.input.voice, job.sample_rate);
        let per_chunk =
            (u64::from(job.sample_rate) * u64::from(self.factory.chunk_ms) / 1_000).max(1) as usize;
        let mut chunks: Vec<AudioChunk> = samples
            .chunks(per_chunk)
            .enumerate()
            .map(|(i, s)| AudioChunk {
                sequence: i as u32,
                sample_rate: job.sample_rate,
                channels: 1,
                samples: s.to_vec(),
            })
            .collect();
        // Static faults reshape the chunk list.
        let mut plan: Vec<Step> = Vec::new();
        for f in &faults {
            match f {
                Fault::Malformed(at) => {
                    if let Some(c) = chunks.get_mut(*at as usize) {
                        c.samples[0] = f32::NAN;
                    }
                }
                Fault::WrongRate(at) => {
                    if let Some(c) = chunks.get_mut(*at as usize) {
                        c.sample_rate = if c.sample_rate == 16_000 {
                            24_000
                        } else {
                            16_000
                        };
                    }
                }
                _ => {}
            }
        }
        for c in chunks {
            let at = c.sequence;
            for f in &faults {
                match f {
                    Fault::FailAt(x) if *x == at => plan.push(Step::Fail),
                    Fault::Hang(x, g) if *x == at => plan.push(Step::Hang(g.clone())),
                    Fault::Panic(x) if *x == at => plan.push(Step::Panic),
                    _ => {}
                }
            }
            if faults
                .iter()
                .any(|f| matches!(f, Fault::Drop(x) if *x == at))
            {
                continue;
            }
            let dup = faults
                .iter()
                .any(|f| matches!(f, Fault::Duplicate(x) if *x == at));
            if dup {
                plan.push(Step::Chunk(c.clone()));
            }
            plan.push(Step::Chunk(c));
        }
        for f in &faults {
            if let Fault::Swap(at) = f {
                let i = plan
                    .iter()
                    .position(|s| matches!(s, Step::Chunk(c) if c.sequence == *at));
                let j = plan
                    .iter()
                    .position(|s| matches!(s, Step::Chunk(c) if c.sequence == *at + 1));
                if let (Some(i), Some(j)) = (i, j) {
                    plan.swap(i, j);
                }
            }
        }
        Ok(Box::new(Stream {
            steps: plan.into(),
            shared: self.factory.shared.clone(),
        }))
    }
}

enum Step {
    Chunk(AudioChunk),
    Fail,
    Hang(HangGate),
    Panic,
}

struct Stream {
    steps: VecDeque<Step>,
    shared: Arc<Mutex<Shared>>,
}

impl SynthesisStream for Stream {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, CeError> {
        loop {
            match self.steps.pop_front() {
                None => return Ok(None),
                Some(Step::Chunk(c)) => {
                    lock(&self.shared).stats.chunks += 1;
                    return Ok(Some(c));
                }
                Some(Step::Fail) => {
                    return Err(CeError::new(
                        ErrorCategory::Provider,
                        "scripted.chunk_failed",
                        "scripted synthesizer failed",
                    ));
                }
                Some(Step::Hang(g)) => g.wait(),
                Some(Step::Panic) => panic!("scripted synthesizer panic"),
            }
        }
    }
}
