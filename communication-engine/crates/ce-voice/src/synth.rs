//! Deterministic **synthetic voice-like signals** for tests and evaluation.
//!
//! The source is a harmonic tone at a set f0, with optional vibrato and
//! seeded jitter and a per-octave spectral roll-off. It goes through two
//! formant-like resonators and a syllabic envelope with optional pauses.
//!
//! **This is not speech and not anyone's voice.** Results on it say nothing
//! about real speakers.

use std::f32::consts::PI;

use ce_audio_intel::synth::Rng;

/// Parameters of a synthetic voice-like signal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SynthVoice {
    /// Fundamental frequency, Hz.
    pub f0: f32,
    /// Vibrato depth, fraction of f0 (0.02 = ±2 %).
    pub vibrato: f32,
    /// Random per-cycle jitter, fraction of f0.
    pub jitter: f32,
    /// Harmonic roll-off, dB per octave (negative).
    pub tilt_db_per_octave: f32,
    /// First resonance, Hz.
    pub formant1: f32,
    /// Second resonance, Hz.
    pub formant2: f32,
    /// Syllables per second (envelope rate; 0: steady).
    pub syllable_rate: f32,
    /// Share of time in pauses (0..0.8): silent gaps between syllable groups.
    pub pause_ratio: f32,
    /// Peak amplitude.
    pub amplitude: f32,
    /// Seed for jitter.
    pub seed: u64,
}

impl Default for SynthVoice {
    fn default() -> Self {
        Self {
            f0: 140.0,
            vibrato: 0.0,
            jitter: 0.0,
            tilt_db_per_octave: -12.0,
            formant1: 600.0,
            formant2: 1_500.0,
            syllable_rate: 4.0,
            pause_ratio: 0.2,
            amplitude: 0.5,
            seed: 1,
        }
    }
}

/// Generate `secs` seconds at `rate`.
pub fn voice(p: &SynthVoice, rate: u32, secs: f32) -> Vec<f32> {
    let n = (secs * rate as f32) as usize;
    let mut rng = Rng::new(p.seed);
    let r = rate as f32;
    let res = |fc: f32, bw: f32| {
        let rr = (-PI * bw / r).exp();
        let th = 2.0 * PI * fc / r;
        (2.0 * rr * th.cos(), -rr * rr, 1.0 - rr)
    };
    let (a1, a2, g1) = res(p.formant1, 120.0);
    let (b1, b2, g2) = res(p.formant2, 180.0);
    let (mut y1, mut y2, mut z1, mut z2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut phase = 0.0f32;
    let mut jit = 0.0f32;
    let group = 1.0f32; // seconds per syllable group + pause
    let mut out: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / r;
            let f0 = p.f0 * (1.0 + p.vibrato * (2.0 * PI * 5.0 * t).sin() + jit);
            let prev = phase;
            phase += f0 / r;
            phase -= phase.floor();
            if phase < prev {
                jit = p.jitter * rng.next_f32();
            }
            let src: f32 = (1..=40)
                .take_while(|k| *k as f32 * f0 < 0.45 * r)
                .map(|k| {
                    let gain = 10f32.powf(p.tilt_db_per_octave * (k as f32).log2() / 20.0);
                    gain * (2.0 * PI * k as f32 * phase).sin()
                })
                .sum();
            let y = g1 * src + a1 * y1 + a2 * y2;
            y2 = y1;
            y1 = y;
            let z = g2 * src + b1 * z1 + b2 * z2;
            z2 = z1;
            z1 = z;
            let in_group = (t % group) / group;
            let speaking = in_group < 1.0 - p.pause_ratio;
            let env = if !speaking {
                0.0
            } else if p.syllable_rate > 0.0 {
                0.35 + 0.65 * (0.5 - 0.5 * (2.0 * PI * p.syllable_rate * t).cos())
            } else {
                1.0
            };
            env * (y + 0.6 * z + 0.3 * src)
        })
        .collect();
    let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(1e-9);
    for v in &mut out {
        *v *= p.amplitude / peak;
    }
    out
}
