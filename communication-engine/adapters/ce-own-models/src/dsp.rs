//! Signal shaping for the own voice: resampling (which also carries the
//! pitch shift), loudness and a pitch estimate.
//!
//! How pitch and tempo are shaped (voice bank + shaping, ADR-0048):
//! the voice model is asked for speech `r` times longer than wanted
//! (its own duration control, which sounds natural), then the samples are
//! played back `r` times faster by resampling. Pitch rises by `r`, the
//! tempo lands where asked. Formants move with the pitch, like a
//! different-sized speaker; shifts are kept small for that reason.

use std::f64::consts::PI;

/// Zero crossings of the resampling kernel on each side.
const ZERO_CROSSINGS: f64 = 16.0;
/// Kernel table points per input sample.
const TABLE_RES: usize = 256;
/// Peak level after gain.
pub const PEAK: f32 = 0.98;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

/// Resample `input` from `from_hz` to `to_hz` (band-limited windowed
/// sinc, Kaiser window). Either rate may be fractional: resampling from
/// `rate · r` to `rate` plays the audio `r` times faster.
pub fn resample(input: &[f32], from_hz: f64, to_hz: f64) -> Vec<f32> {
    if input.is_empty() || !(from_hz > 0.0 && to_hz > 0.0) {
        return Vec::new();
    }
    let ratio = to_hz / from_hz;
    if (ratio - 1.0).abs() < 1e-9 {
        return input.to_vec();
    }
    let cutoff = ratio.min(1.0) * 0.97;
    let half = ZERO_CROSSINGS / cutoff;
    let beta = 8.6;
    let i0b = bessel_i0(beta);
    let n_table = (half * TABLE_RES as f64).ceil() as usize + 2;
    let table: Vec<f64> = (0..n_table)
        .map(|i| {
            let x = i as f64 / TABLE_RES as f64;
            if x >= half {
                return 0.0;
            }
            let s = if x == 0.0 {
                1.0
            } else {
                (PI * cutoff * x).sin() / (PI * cutoff * x)
            };
            let w = bessel_i0(beta * (1.0 - (x / half).powi(2)).sqrt()) / i0b;
            cutoff * s * w
        })
        .collect();
    let kernel = |x: f64| {
        let p = x.abs() * TABLE_RES as f64;
        let i = p as usize;
        if i + 1 >= table.len() {
            return 0.0;
        }
        let f = p - i as f64;
        table[i] * (1.0 - f) + table[i + 1] * f
    };
    let out_len = (input.len() as f64 * ratio).round() as usize;
    let last = input.len() as isize - 1;
    let mut out = Vec::with_capacity(out_len);
    for n in 0..out_len {
        let t = n as f64 / ratio;
        let lo = (t - half).floor() as isize + 1;
        let hi = (t + half).floor() as isize;
        let mut acc = 0.0;
        for k in lo.max(0)..=hi.min(last) {
            acc += f64::from(input[k as usize]) * kernel(t - k as f64);
        }
        out.push(acc as f32);
    }
    out
}

/// Multiply by `gain`, zero anything not finite, and scale down so no
/// sample passes [`PEAK`] (never clips).
pub fn apply_gain(samples: &mut [f32], gain: f32) {
    let mut peak = 0.0f32;
    for s in samples.iter_mut() {
        *s = if s.is_finite() { *s * gain } else { 0.0 };
        peak = peak.max(s.abs());
    }
    if peak > PEAK {
        let k = PEAK / peak;
        for s in samples.iter_mut() {
            *s *= k;
        }
    }
}

/// Median pitch of voiced speech, Hz (normalized autocorrelation over
/// 40 ms frames, 60–400 Hz). `None` when too little is voiced.
pub fn estimate_f0(samples: &[f32], rate: u32) -> Option<f32> {
    let rate_f = f64::from(rate);
    let frame = (rate_f * 0.040) as usize;
    let hop = (rate_f * 0.010) as usize;
    let min_lag = (rate_f / 400.0) as usize;
    let max_lag = (rate_f / 60.0) as usize;
    if frame == 0 || hop == 0 || samples.len() < frame + max_lag {
        return None;
    }
    let energy = |a: &[f32]| a.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>();
    let loudest = samples
        .windows(frame)
        .step_by(hop)
        .map(energy)
        .fold(0.0f64, f64::max);
    if loudest <= 0.0 {
        return None;
    }
    let mut pitches = Vec::new();
    let mut start = 0;
    while start + frame + max_lag <= samples.len() {
        let x = &samples[start..start + frame];
        let ex = energy(x);
        if ex > loudest * 0.05 {
            let mut scores = Vec::with_capacity(max_lag - min_lag + 1);
            for lag in min_lag..=max_lag {
                let y = &samples[start + lag..start + lag + frame];
                let num: f64 = x
                    .iter()
                    .zip(y)
                    .map(|(&a, &b)| f64::from(a) * f64::from(b))
                    .sum();
                let den = (ex * energy(y)).sqrt();
                scores.push(if den > 0.0 { num / den } else { 0.0 });
            }
            let best = scores.iter().copied().fold(f64::MIN, f64::max);
            if best > 0.6 {
                // The first peak close to the best avoids picking a
                // multiple of the period (an octave too low).
                if let Some(mut i) = scores.iter().position(|&s| s >= best * 0.9) {
                    while i + 1 < scores.len() && scores[i + 1] > scores[i] {
                        i += 1;
                    }
                    // Between lags: the top of a parabola through three.
                    let mut lag = (min_lag + i) as f64;
                    if i > 0 && i + 1 < scores.len() {
                        let (a, b, c) = (scores[i - 1], scores[i], scores[i + 1]);
                        let d = a - 2.0 * b + c;
                        if d < 0.0 {
                            lag += 0.5 * (a - c) / d;
                        }
                    }
                    pitches.push((rate_f / lag) as f32);
                }
            }
        }
        start += hop;
    }
    if pitches.len() < 5 {
        return None;
    }
    pitches.sort_by(f32::total_cmp);
    Some(pitches[pitches.len() / 2])
}

/// Semitones → frequency ratio.
pub fn ratio_of(semitones: f32) -> f64 {
    2f64.powf(f64::from(semitones) / 12.0)
}

/// Frequency ratio `to / from` in semitones.
pub fn semitones(from_hz: f32, to_hz: f32) -> f32 {
    12.0 * (to_hz / from_hz).log2()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(f0: f64, rate: u32, secs: f64) -> Vec<f32> {
        let n = (f64::from(rate) * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                // A voice-like tone: the fundamental and two harmonics.
                (0.5 * (2.0 * PI * f0 * t).sin()
                    + 0.3 * (2.0 * PI * 2.0 * f0 * t).sin()
                    + 0.2 * (2.0 * PI * 3.0 * f0 * t).sin()) as f32
            })
            .collect()
    }

    #[test]
    fn resamples_accurately() {
        let f = 1000.0;
        let input: Vec<f32> = (0..22050)
            .map(|i| (2.0 * PI * f * i as f64 / 22050.0).sin() as f32)
            .collect();
        let out = resample(&input, 22050.0, 24000.0);
        assert_eq!(out.len(), 24000);
        let worst = (200..23800)
            .map(|n| (out[n] - (2.0 * PI * f * n as f64 / 24000.0).sin() as f32).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 2e-3, "error {worst}");
        assert_eq!(resample(&input, 24000.0, 24000.0), input);
        assert!(resample(&[], 1.0, 2.0).is_empty());
    }

    #[test]
    fn faster_playback_raises_pitch() {
        let input = tone(150.0, 22050, 1.0);
        let r = ratio_of(4.0);
        let out = resample(&input, 22050.0 * r, 24000.0);
        let f0 = estimate_f0(&out, 24000).unwrap();
        assert!((f0 / (150.0 * r as f32) - 1.0).abs() < 0.03, "{f0}");
        // Shorter by the same ratio.
        assert!(((out.len() as f64 / 24000.0) * r - 1.0).abs() < 0.01);
    }

    #[test]
    fn estimates_pitch() {
        for f0 in [95.0, 130.0, 210.0, 280.0] {
            let got = estimate_f0(&tone(f0, 22050, 0.6), 22050).unwrap();
            assert!((f64::from(got) / f0 - 1.0).abs() < 0.03, "{f0} → {got}");
        }
        assert_eq!(estimate_f0(&vec![0.0; 22050], 22050), None);
        assert_eq!(estimate_f0(&[0.1; 10], 22050), None);
    }

    #[test]
    fn gain_never_clips() {
        let mut a = vec![0.5, -0.9, f32::NAN, 0.2];
        apply_gain(&mut a, 2.0);
        assert!(a.iter().all(|v| v.is_finite() && v.abs() <= PEAK));
        assert!((a[1] + PEAK).abs() < 1e-6);
        assert_eq!(a[2], 0.0);
        let mut b = vec![0.1, -0.2];
        apply_gain(&mut b, 0.5);
        assert_eq!(b, [0.05, -0.1]);
        assert!((semitones(100.0, 200.0) - 12.0).abs() < 1e-5);
    }
}
