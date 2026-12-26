//! The output seam: where delivered audio goes.
//!
//! Production: the existing Phase 2 [`PlaybackWriter`] (moved into the
//! engine). Tests: [`MemoryOutput`], a deterministic double whose "device"
//! plays exactly the frames a test asks for.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ce_audio::{PlaybackProgress, PlaybackWriter};
use ce_core::{CeError, ErrorCategory};

/// Result of one write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    /// Accepted.
    Written,
    /// No room now (the stream's own queue is full): try again later.
    Full,
}

/// Where a speech output writes. Writes never block.
pub trait OutputPort: Send + std::fmt::Debug {
    /// Device-side progress.
    fn progress(&self) -> PlaybackProgress;
    /// Frames queued on the stream since it was created, including any the
    /// host wrote before the output took it over. With
    /// `progress().played_frames` it gives the position the output starts
    /// from.
    fn written_frames(&self) -> u64;
    /// Queue interleaved samples (at most [`OutputPort::max_write_frames`]
    /// frames). `Err` means the stream is gone (closed, failed, revoked).
    fn write(&mut self, samples: Vec<f32>) -> Result<WriteOutcome, CeError>;
    /// Largest write, in frames.
    fn max_write_frames(&self) -> usize;
    /// Sample rate and channels of the stream.
    fn format(&self) -> (u32, u16);
}

impl OutputPort for PlaybackWriter {
    fn progress(&self) -> PlaybackProgress {
        PlaybackWriter::progress(self)
    }

    fn written_frames(&self) -> u64 {
        PlaybackWriter::written_frames(self)
    }

    fn write(&mut self, samples: Vec<f32>) -> Result<WriteOutcome, CeError> {
        match self.try_write(samples) {
            Ok(_) => Ok(WriteOutcome::Written),
            Err(e) if e.category() == ErrorCategory::QueueSaturated => Ok(WriteOutcome::Full),
            Err(e) => Err(e),
        }
    }

    fn max_write_frames(&self) -> usize {
        self.info().block_frames as usize
    }

    fn format(&self) -> (u32, u16) {
        let f = &self.info().format.delivered;
        (f.sample_rate, f.channels)
    }
}

#[derive(Debug, Default)]
struct MemoryInner {
    queued: std::collections::VecDeque<f32>,
    played: Vec<f32>,
    played_frames: u64,
    silence_frames: u64,
    closed: bool,
    full: bool,
    writes: u64,
    written_frames: u64,
}

/// A deterministic output double. Its "device" consumes frames only when a
/// test calls [`MemoryOutputControl::play`]. Test code: it locks.
#[derive(Debug)]
pub struct MemoryOutput {
    inner: Arc<Mutex<MemoryInner>>,
    rate: u32,
    channels: u16,
    block: usize,
}

/// The test side of a [`MemoryOutput`].
#[derive(Clone, Debug)]
pub struct MemoryOutputControl {
    inner: Arc<Mutex<MemoryInner>>,
    channels: u16,
}

fn lock(m: &Mutex<MemoryInner>) -> MutexGuard<'_, MemoryInner> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MemoryOutput {
    /// A new output and its control.
    pub fn new(rate: u32, channels: u16, block_frames: usize) -> (Self, MemoryOutputControl) {
        let inner = Arc::new(Mutex::new(MemoryInner::default()));
        (
            Self {
                inner: inner.clone(),
                rate,
                channels,
                block: block_frames.max(1),
            },
            MemoryOutputControl { inner, channels },
        )
    }
}

impl OutputPort for MemoryOutput {
    fn progress(&self) -> PlaybackProgress {
        let i = lock(&self.inner);
        PlaybackProgress {
            played_frames: i.played_frames,
            silence_frames: i.silence_frames,
            underrun_frames: 0,
        }
    }

    fn written_frames(&self) -> u64 {
        lock(&self.inner).written_frames
    }

    fn write(&mut self, samples: Vec<f32>) -> Result<WriteOutcome, CeError> {
        let mut i = lock(&self.inner);
        if i.closed {
            return Err(CeError::new(
                ErrorCategory::Lifecycle,
                "audio.stream_closed",
                "the playback stream is no longer accepting data",
            ));
        }
        if i.full {
            return Ok(WriteOutcome::Full);
        }
        i.writes += 1;
        i.written_frames += (samples.len() / usize::from(self.channels.max(1))) as u64;
        i.queued.extend(samples);
        Ok(WriteOutcome::Written)
    }

    fn max_write_frames(&self) -> usize {
        self.block
    }

    fn format(&self) -> (u32, u16) {
        (self.rate, self.channels)
    }
}

impl MemoryOutputControl {
    /// The device plays up to `frames` frames; missing data is silence.
    /// Returns the frames of data played.
    pub fn play(&self, frames: u64) -> u64 {
        let mut i = lock(&self.inner);
        let ch = usize::from(self.channels.max(1));
        let avail = (i.queued.len() / ch) as u64;
        let n = frames.min(avail);
        for _ in 0..n as usize * ch {
            if let Some(s) = i.queued.pop_front() {
                i.played.push(s);
            }
        }
        i.played_frames += n;
        i.silence_frames += frames - n;
        n
    }

    /// Frames written but not yet played.
    pub fn pending_frames(&self) -> u64 {
        let i = lock(&self.inner);
        (i.queued.len() / usize::from(self.channels.max(1))) as u64
    }

    /// Everything played so far (interleaved).
    pub fn played(&self) -> Vec<f32> {
        lock(&self.inner).played.clone()
    }

    /// Frames played so far.
    pub fn played_frames(&self) -> u64 {
        lock(&self.inner).played_frames
    }

    /// Number of accepted writes.
    pub fn writes(&self) -> u64 {
        lock(&self.inner).writes
    }

    /// Make the stream fail (device lost): writes return an error.
    pub fn close(&self) {
        lock(&self.inner).closed = true;
    }

    /// Make the stream's own queue report full (or not).
    pub fn set_full(&self, full: bool) {
        lock(&self.inner).full = full;
    }
}
