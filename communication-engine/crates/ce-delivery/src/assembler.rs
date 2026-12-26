//! Chunk sequencing (pure).
//!
//! A delivery's chunks must arrive as `sequence = 0, 1, 2, …`. The
//! assembler releases them **only in order**:
//!
//! * a chunk below the next expected sequence, or one already held, is a
//!   **duplicate** (rejected, reported; the delivery continues);
//! * a chunk ahead of the next expected one by at most `window` is **held**
//!   until the gap before it is filled;
//! * a chunk further ahead — or the end of synthesis while chunks are held
//!   — is a **gap**: the caller fails the delivery. Nothing is skipped or
//!   reordered silently.
//!
//! Memory is bounded by `window` held chunks.

use std::collections::BTreeMap;

use ce_core::delivery::AudioChunk;

/// What happened to a pushed chunk.
#[derive(Debug, PartialEq)]
pub enum Assembled {
    /// These chunks are now contiguous and released, in order.
    Ready(Vec<AudioChunk>),
    /// Held until the missing earlier chunks arrive.
    Held,
    /// Already received or below the next expected sequence.
    Duplicate,
    /// A chunk is missing beyond the reorder window.
    Gap {
        /// The sequence expected next.
        expected: u32,
        /// The sequence received.
        received: u32,
    },
}

/// Orders one delivery's chunks.
#[derive(Debug)]
pub struct ChunkAssembler {
    next: u32,
    window: u32,
    held: BTreeMap<u32, AudioChunk>,
}

impl ChunkAssembler {
    /// A new assembler; `window` is the reorder window (0: strictly in
    /// order).
    pub fn new(window: u16) -> Self {
        Self {
            next: 0,
            window: u32::from(window),
            held: BTreeMap::new(),
        }
    }

    /// The sequence expected next.
    pub fn next_expected(&self) -> u32 {
        self.next
    }

    /// Chunks held out of order.
    pub fn held(&self) -> usize {
        self.held.len()
    }

    /// Frames held out of order.
    pub fn held_frames(&self) -> u64 {
        self.held.values().map(|c| c.frames() as u64).sum()
    }

    /// Push a chunk.
    pub fn push(&mut self, chunk: AudioChunk) -> Assembled {
        let seq = chunk.sequence;
        if seq < self.next || self.held.contains_key(&seq) {
            return Assembled::Duplicate;
        }
        if seq == self.next {
            let mut ready = vec![chunk];
            self.next += 1;
            while let Some(c) = self.held.remove(&self.next) {
                ready.push(c);
                self.next += 1;
            }
            return Assembled::Ready(ready);
        }
        if seq - self.next <= self.window {
            self.held.insert(seq, chunk);
            Assembled::Held
        } else {
            Assembled::Gap {
                expected: self.next,
                received: seq,
            }
        }
    }

    /// Synthesis ended: `Err(expected)` when chunks are still held (a gap).
    pub fn finish(&self) -> Result<(), u32> {
        if self.held.is_empty() {
            Ok(())
        } else {
            Err(self.next)
        }
    }

    /// Drop everything held (cancel, failure).
    pub fn clear(&mut self) {
        self.held.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(sequence: u32) -> AudioChunk {
        AudioChunk {
            sequence,
            sample_rate: 16_000,
            channels: 1,
            samples: vec![sequence as f32 / 100.0; 160],
        }
    }

    fn seqs(a: &Assembled) -> Vec<u32> {
        match a {
            Assembled::Ready(v) => v.iter().map(|c| c.sequence).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn in_order_chunks_are_released_at_once() {
        let mut a = ChunkAssembler::new(4);
        for s in 0..5 {
            assert_eq!(seqs(&a.push(chunk(s))), vec![s]);
        }
        assert_eq!(a.next_expected(), 5);
        assert_eq!(a.finish(), Ok(()));
    }

    #[test]
    fn reordered_chunks_are_held_and_released_in_order_never_reordered() {
        let mut a = ChunkAssembler::new(4);
        assert_eq!(seqs(&a.push(chunk(0))), vec![0]);
        assert_eq!(a.push(chunk(2)), Assembled::Held);
        assert_eq!(a.push(chunk(3)), Assembled::Held);
        assert_eq!(a.held(), 2);
        assert_eq!(a.held_frames(), 320);
        assert_eq!(seqs(&a.push(chunk(1))), vec![1, 2, 3]);
        assert_eq!(a.held(), 0);
    }

    #[test]
    fn duplicates_and_late_chunks_are_rejected_without_side_effects() {
        let mut a = ChunkAssembler::new(4);
        a.push(chunk(0));
        a.push(chunk(2));
        assert_eq!(a.push(chunk(0)), Assembled::Duplicate);
        assert_eq!(a.push(chunk(2)), Assembled::Duplicate);
        assert_eq!(a.next_expected(), 1);
        assert_eq!(a.held(), 1);
    }

    #[test]
    fn a_chunk_beyond_the_window_is_a_gap() {
        let mut a = ChunkAssembler::new(2);
        a.push(chunk(0));
        assert_eq!(a.push(chunk(3)), Assembled::Held);
        assert_eq!(
            a.push(chunk(4)),
            Assembled::Gap {
                expected: 1,
                received: 4
            }
        );
        // Window 0: strictly in order.
        let mut strict = ChunkAssembler::new(0);
        assert_eq!(
            strict.push(chunk(1)),
            Assembled::Gap {
                expected: 0,
                received: 1
            }
        );
    }

    #[test]
    fn ending_with_held_chunks_is_a_gap_and_memory_is_bounded() {
        let mut a = ChunkAssembler::new(3);
        a.push(chunk(0));
        a.push(chunk(2));
        assert_eq!(a.finish(), Err(1));
        a.clear();
        assert_eq!(a.held(), 0);
        let mut b = ChunkAssembler::new(3);
        for s in 1..100 {
            let _ = b.push(chunk(s));
            assert!(b.held() <= 3);
        }
    }
}
