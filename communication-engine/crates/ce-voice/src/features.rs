//! Frame-level acoustic features of a mono clip (deterministic DSP).
//!
//! **Framing.**
//! * Frames are `n` samples, where `n` is the power of two nearest above
//!   32 ms (512 samples at 16 kHz, 2048 at 48 kHz).
//! * The hop is 10 ms.
//! * Frames are fully inside the clip, so a clip shorter than one frame has
//!   no frames.
//!
//! **Per frame.**
//! * RMS level in dBFS, using the Phase 3 `power_db`.
//! * Power spectrum: Hann window and FFT, using the Phase 3 `dsp::Fft`.
//! * Spectral centroid.
//! * YIN fundamental frequency:
//!   * de Cheveigné & Kawahara 2002: difference function, cumulative mean
//!     normalization, absolute threshold 0.15, parabolic interpolation;
//!   * the difference function is computed with an FFT cross-correlation
//!     and prefix energy sums, so the cost is O(n log n) per frame;
//!   * f0 is searched in 70–500 Hz, capped at a quarter of the sample rate.
//! * The normalized autocorrelation at the detected period, used for the
//!   harmonic-to-noise estimate.
//!
//! **Activity gate (offline, whole clip).**
//! * The noise floor is the 10th percentile of frame levels.
//! * A frame is **voiced** when its level is above −60 dBFS and YIN finds a
//!   period with a minimum ≤ 0.25.
//! * A frame is **active** when it is voiced, or when its level is above the
//!   energy threshold ([`activity_threshold`]):
//!   * floor + min(10 dB, half the floor-to-loudest range), when that range
//!     is at least 6 dB;
//!   * otherwise the loudest frame − 30 dB (a stationary clip).
//!
//!   Using voicing means quiet voiced passages (syllable troughs) never count
//!   as noise. Only unvoiced frames below the threshold do.
//!
//! The Phase 3 streaming VAD is not reused here: it is a causal detector
//! with hysteresis tuned for endpointing, whereas clip analysis can use the
//! whole clip's level distribution. Both are energy-based heuristics, and
//! neither is validated on real speech in this phase.
//!
//! **Bounds.** Work and memory are linear in the clip length, and the clip
//! is bounded by `VoiceInputLimits::max_clip_ms`. The budget (cancellation
//! and deadline) is checked before every frame.

use ce_audio_intel::dsp::{Fft, hann, power_db};

use crate::clip::{Budget, Interrupt, MonoClip};

/// Hop between frames, ms.
pub const HOP_MS: u32 = 10;
/// Least frame duration, ms (frames are the next power of two in samples).
pub const FRAME_MIN_MS: u32 = 32;
/// Percentile of frame levels taken as the noise floor.
pub const FLOOR_PERCENTILE: f32 = 0.10;
/// Lowest frequency of the spectral centroid, Hz.
pub const CENTROID_LO_HZ: f32 = 50.0;
/// Highest frequency of the spectral centroid (or Nyquist), Hz.
pub const CENTROID_HI_HZ: f32 = 8_000.0;
/// Lowest f0 searched, Hz.
pub const F0_MIN_HZ: f32 = 70.0;
/// Highest f0 searched, Hz.
pub const F0_MAX_HZ: f32 = 500.0;
/// YIN absolute threshold.
pub const YIN_THRESHOLD: f32 = 0.15;
/// A frame with a YIN minimum above this is unvoiced.
pub const VOICED_MAX_CMNDF: f32 = 0.25;
/// Absolute activity threshold, dBFS.
pub const ACTIVE_MIN_DBFS: f32 = -60.0;
/// Activity margin above the noise floor, dB.
pub const ACTIVE_FLOOR_MARGIN_DB: f32 = 10.0;
/// Activity cap below the loudest frame, dB (used only for clips without
/// enough dynamic range to have pauses).
pub const ACTIVE_BELOW_MAX_DB: f32 = 30.0;
/// Least loudest-to-floor range, dB, for a floor-relative threshold.
pub const MIN_DYNAMIC_RANGE_DB: f32 = 6.0;

/// The energy threshold for a clip's floor and loudest frame: floor +
/// min(10 dB, half the dynamic range) when the clip spans at least 6 dB;
/// otherwise loudest − 30 dB (a stationary clip: everything above it).
pub fn activity_threshold(floor_db: f32, max_db: f32) -> f32 {
    let range = max_db - floor_db;
    let t = if range >= MIN_DYNAMIC_RANGE_DB {
        floor_db + ACTIVE_FLOOR_MARGIN_DB.min(range / 2.0)
    } else {
        max_db - ACTIVE_BELOW_MAX_DB
    };
    ACTIVE_MIN_DBFS.max(t)
}

/// Features of one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameFeatures {
    /// Frame level, dBFS.
    pub level_db: f32,
    /// Spectral centroid, Hz (0 for a silent frame).
    pub centroid_hz: f32,
    /// YIN f0 estimate, Hz, if a period was found in range.
    pub f0_hz: Option<f32>,
    /// YIN cumulative-mean-normalized difference at the chosen period.
    pub cmndf: f32,
    /// Normalized autocorrelation at the chosen period, [0, 1].
    pub periodicity: f32,
    /// Active (voiced, or above the energy threshold).
    pub active: bool,
    /// Voiced (periodic and above −60 dBFS; voiced frames are active).
    pub voiced: bool,
}

/// Features of a whole clip.
#[derive(Clone, Debug)]
pub struct ClipFeatures {
    /// Sample rate.
    pub sample_rate: u32,
    /// Frame length (= FFT size), samples.
    pub frame_len: usize,
    /// Hop, samples.
    pub hop: usize,
    /// Per-frame features.
    pub frames: Vec<FrameFeatures>,
    /// Noise floor (10th percentile of frame levels), dBFS.
    pub floor_db: f32,
    /// Loudest frame, dBFS.
    pub max_db: f32,
    /// Energy threshold used, dBFS.
    pub active_threshold_db: f32,
    /// Long-term average power spectrum of active frames (`frame_len/2 + 1`
    /// bins).
    pub ltas: Vec<f64>,
    /// Active frames that contributed to `ltas`.
    pub ltas_frames: u32,
}

impl ClipFeatures {
    /// Frequency of FFT bin `k`, Hz.
    pub fn bin_hz(&self, k: usize) -> f32 {
        k as f32 * self.sample_rate as f32 / self.frame_len as f32
    }

    /// Hop duration, ms.
    pub fn hop_ms(&self) -> f32 {
        self.hop as f32 * 1_000.0 / self.sample_rate as f32
    }

    /// Active frames.
    pub fn active(&self) -> impl Iterator<Item = &FrameFeatures> {
        self.frames.iter().filter(|f| f.active)
    }

    /// Voiced frames.
    pub fn voiced(&self) -> impl Iterator<Item = &FrameFeatures> {
        self.frames.iter().filter(|f| f.voiced)
    }

    /// Duration covered by active frames (hop-based), ms.
    pub fn active_ms(&self) -> u32 {
        (self.active().count() as f32 * self.hop_ms()).round() as u32
    }

    /// Duration covered by voiced frames, ms.
    pub fn voiced_ms(&self) -> u32 {
        (self.voiced().count() as f32 * self.hop_ms()).round() as u32
    }
}

/// Frame length for a sample rate: the power of two ≥ 32 ms.
pub fn frame_len(sample_rate: u32) -> usize {
    ((sample_rate as usize * FRAME_MIN_MS as usize).div_ceil(1_000)).next_power_of_two()
}

/// Percentile (nearest rank) of a non-empty slice; `p` in [0, 1].
pub fn percentile(values: &[f32], p: f32) -> f32 {
    let mut v: Vec<f32> = values.to_vec();
    v.sort_by(f32::total_cmp);
    let idx = ((p * v.len() as f32).ceil() as usize).clamp(1, v.len()) - 1;
    v[idx]
}

struct Yin {
    fft2: Fft,
    n: usize,
    min_lag: usize,
    max_lag: usize,
    w: usize,
    a_re: Vec<f32>,
    a_im: Vec<f32>,
    b_re: Vec<f32>,
    b_im: Vec<f32>,
    prefix: Vec<f64>,
    d: Vec<f32>,
}

impl Yin {
    fn new(rate: u32, n: usize) -> Self {
        let f_max = F0_MAX_HZ.min(rate as f32 / 4.0);
        let min_lag = ((rate as f32 / f_max).floor() as usize).max(2);
        let max_lag = ((rate as f32 / F0_MIN_HZ).ceil() as usize).min(n / 2);
        let w = n - max_lag;
        Self {
            fft2: Fft::new(2 * n),
            n,
            min_lag,
            max_lag,
            w,
            a_re: vec![0.0; 2 * n],
            a_im: vec![0.0; 2 * n],
            b_re: vec![0.0; 2 * n],
            b_im: vec![0.0; 2 * n],
            prefix: vec![0.0; n + 1],
            d: vec![0.0; max_lag + 2],
        }
    }

    /// (f0, cmndf, periodicity) for one frame `x` of length `n`.
    fn run(&mut self, x: &[f32], rate: u32) -> (Option<f32>, f32, f32) {
        let (n, w) = (self.n, self.w);
        self.a_re.fill(0.0);
        self.b_re.fill(0.0);
        self.a_im.fill(0.0);
        self.b_im.fill(0.0);
        self.a_re[..w].copy_from_slice(&x[..w]);
        self.b_re[..n].copy_from_slice(&x[..n]);
        self.prefix[0] = 0.0;
        let mut acc = 0.0f64;
        for (p, v) in self.prefix[1..].iter_mut().zip(&x[..n]) {
            acc += f64::from(*v) * f64::from(*v);
            *p = acc;
        }
        self.fft2.forward(&mut self.a_re, &mut self.a_im);
        self.fft2.forward(&mut self.b_re, &mut self.b_im);
        // conj(A) * B → cross-correlation r[τ] = Σ a_j b_{j+τ}.
        for (((are, aim), br), bi) in self
            .a_re
            .iter_mut()
            .zip(self.a_im.iter_mut())
            .zip(&self.b_re)
            .zip(&self.b_im)
        {
            let (ar, ai) = (*are, *aim);
            *are = ar * br + ai * bi;
            *aim = ar * bi - ai * br;
        }
        self.fft2.inverse(&mut self.a_re, &mut self.a_im);
        let e0 = self.prefix[w];
        if e0 <= 1e-12 {
            return (None, 1.0, 0.0);
        }
        // Difference function and its cumulative mean normalization.
        self.d[0] = 1.0;
        let mut running = 0.0f64;
        let mut best = (usize::MAX, f32::INFINITY);
        let mut first_below: Option<usize> = None;
        for tau in 1..=self.max_lag {
            let et = self.prefix[tau + w] - self.prefix[tau];
            let r = f64::from(self.a_re[tau]);
            let dt = (e0 + et - 2.0 * r).max(0.0);
            running += dt;
            let cm = if running > 0.0 {
                (dt * tau as f64 / running) as f32
            } else {
                1.0
            };
            self.d[tau] = cm;
            if tau >= self.min_lag {
                if cm < best.1 {
                    best = (tau, cm);
                }
                if first_below.is_none() && cm < YIN_THRESHOLD {
                    first_below = Some(tau);
                }
            }
        }
        // Absolute threshold: the first dip below it, walked to its local
        // minimum; otherwise the global minimum.
        let tau = match first_below {
            Some(mut t) => {
                while t < self.max_lag && self.d[t + 1] < self.d[t] {
                    t += 1;
                }
                t
            }
            None => best.0,
        };
        if tau == usize::MAX || tau < self.min_lag || tau >= self.max_lag {
            return (None, best.1.min(1.0), 0.0);
        }
        let cm = self.d[tau];
        // Parabolic interpolation around the minimum.
        let (y0, y1, y2) = (self.d[tau - 1], self.d[tau], self.d[tau + 1]);
        let denom = y0 - 2.0 * y1 + y2;
        let shift = if denom.abs() > 1e-9 {
            (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let period = tau as f32 + shift;
        let et = self.prefix[tau + w] - self.prefix[tau];
        let r = f64::from(self.a_re[tau]);
        let periodicity = if et > 1e-12 {
            (r / (e0 * et).sqrt()).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        (Some(rate as f32 / period), cm, periodicity)
    }
}

/// Extract frame features. `Err` only when interrupted (cancel or deadline).
///
/// Two passes keep memory linear in frames, not in frames × bins: levels
/// first (to place the activity gate), then spectra and pitch, accumulating
/// the long-term spectrum on the fly.
pub fn extract(clip: &MonoClip, budget: &Budget) -> Result<ClipFeatures, Interrupt> {
    let rate = clip.format.sample_rate;
    let n = frame_len(rate);
    let hop = (rate as usize * HOP_MS as usize / 1_000).max(1);
    let x = &clip.samples;
    let count = if x.len() >= n {
        (x.len() - n) / hop + 1
    } else {
        0
    };
    // Pass 1: levels.
    let mut levels = Vec::with_capacity(count);
    for f in 0..count {
        if f % 64 == 0 {
            budget.check()?;
        }
        let seg = &x[f * hop..f * hop + n];
        let ms = seg
            .iter()
            .map(|v| f64::from(*v) * f64::from(*v))
            .sum::<f64>()
            / n as f64;
        levels.push(power_db(ms as f32));
    }
    let (floor_db, max_db) = if levels.is_empty() {
        (-120.0, -120.0)
    } else {
        (
            percentile(&levels, FLOOR_PERCENTILE),
            levels.iter().copied().fold(f32::MIN, f32::max),
        )
    };
    let threshold = activity_threshold(floor_db, max_db);
    // Pass 2: spectra and pitch.
    let fft = Fft::new(n);
    let window = hann(n);
    let mut yin = Yin::new(rate, n);
    let (mut re, mut im) = (vec![0.0f32; n], vec![0.0f32; n]);
    let bins = n / 2 + 1;
    let centroid_hi = CENTROID_HI_HZ.min(rate as f32 / 2.0);
    let mut ltas = vec![0.0f64; bins];
    let mut ltas_frames = 0u32;
    let mut frames = Vec::with_capacity(count);
    for (f, &level_db) in levels.iter().enumerate() {
        budget.check()?;
        let seg = &x[f * hop..f * hop + n];
        let (f0, cmndf, periodicity) = yin.run(seg, rate);
        let voiced = level_db > ACTIVE_MIN_DBFS && f0.is_some() && cmndf <= VOICED_MAX_CMNDF;
        let active = voiced || (level_db > threshold && level_db > ACTIVE_MIN_DBFS);
        for i in 0..n {
            re[i] = seg[i] * window[i];
            im[i] = 0.0;
        }
        fft.forward(&mut re, &mut im);
        let (mut num, mut den) = (0.0f64, 0.0f64);
        for k in 0..bins {
            let p = f64::from(re[k] * re[k] + im[k] * im[k]);
            let hz = k as f32 * rate as f32 / n as f32;
            if (CENTROID_LO_HZ..=centroid_hi).contains(&hz) {
                num += f64::from(hz) * p;
                den += p;
            }
            if active {
                ltas[k] += p;
            }
        }
        if active {
            ltas_frames += 1;
        }
        let centroid_hz = if den > 1e-12 { (num / den) as f32 } else { 0.0 };
        frames.push(FrameFeatures {
            level_db,
            centroid_hz,
            f0_hz: if voiced { f0 } else { None },
            cmndf,
            periodicity,
            active,
            voiced,
        });
    }
    if ltas_frames > 0 {
        for v in &mut ltas {
            *v /= f64::from(ltas_frames);
        }
    }
    Ok(ClipFeatures {
        sample_rate: rate,
        frame_len: n,
        hop,
        frames,
        floor_db,
        max_db,
        active_threshold_db: threshold,
        ltas,
        ltas_frames,
    })
}
