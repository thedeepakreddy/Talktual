//! The bridge's virtual loudspeaker (Phase 9): the output device whose
//! "playback" is audio sent to the browser.
//!
//! A CE playback stream needs a device that takes samples at its own pace.
//! `play` is that device: every 20 ms of real time it pulls 20 ms from the
//! stream's [`PlaybackEndpoint`], as a sound card's callback would, and
//! hands the block to the connection, which sends it as one binary frame
//! (`protocol.rs`, "Audio to the client"). Silent blocks are not sent; the
//! position in the next frame shows the gap.
//!
//! So "played" means handed to the browser's socket. The browser plays it a
//! little later (its own buffer), and CE cannot see that part.
//!
//! A client that reads too slowly stalls the device, as a blocked sound
//! card would: nothing is queued beyond [`QUEUE_BLOCKS`].

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ce_audio::{BackendDevice, BackendStream, OpenSpec, PlaybackEndpoint};
use ce_core::audio::{
    BufferSizeRange, IdStability, SampleFormat, StreamFormat, SupportedFormatRange,
};
use ce_core::{CeError, ErrorCategory};
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Key of the single virtual output device.
pub const DEVICE_KEY: &str = "talktual-browser-speaker";
/// Rate of the audio sent to the client.
pub const SAMPLE_RATE: u32 = 24_000;
/// Frames in one block (20 ms).
pub const BLOCK_FRAMES: usize = 480;
/// Blocks that may wait for the socket (200 ms).
pub const QUEUE_BLOCKS: usize = 10;
/// Most a late device makes up for; the rest of the delay is lost (100 ms).
const CATCH_UP_FRAMES: u64 = 2_400;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct SlotState {
    endpoint: Option<PlaybackEndpoint>,
    running: bool,
}

/// Where a playback stream's audio is taken from.
#[derive(Clone, Debug, Default)]
pub struct SpeakerSlot {
    state: Arc<Mutex<SlotState>>,
}

impl SpeakerSlot {
    /// Fill `out` with what the stream has (silence where it has nothing).
    /// False once the stream is closed.
    pub(crate) fn pull(&self, out: &mut [i16]) -> bool {
        let mut s = lock(&self.state);
        let running = s.running;
        let Some(ep) = s.endpoint.as_mut() else {
            return false;
        };
        if running {
            ep.pull(out);
        }
        true
    }
}

struct SpeakerStream {
    slot: SpeakerSlot,
    buffer: Option<u32>,
}

impl BackendStream for SpeakerStream {
    fn start(&mut self) -> Result<(), CeError> {
        lock(&self.slot.state).running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), CeError> {
        lock(&self.slot.state).running = false;
        Ok(())
    }

    fn buffer_frames(&self) -> Option<u32> {
        self.buffer
    }
}

impl Drop for SpeakerStream {
    fn drop(&mut self) {
        let mut s = lock(&self.slot.state);
        s.running = false;
        s.endpoint = None;
    }
}

/// The output device.
pub(crate) fn device() -> BackendDevice {
    BackendDevice {
        key: DEVICE_KEY.into(),
        name: "Talktual browser speaker (network)".into(),
        key_stability: IdStability::Stable,
        supports_input: false,
        supports_output: true,
        is_default_input: false,
        is_default_output: true,
        input_formats: Vec::new(),
        output_formats: vec![SupportedFormatRange {
            channels: 1,
            min_sample_rate: SAMPLE_RATE,
            max_sample_rate: SAMPLE_RATE,
            sample_format: SampleFormat::I16,
            buffer: BufferSizeRange::Range {
                min: 32,
                max: 8_192,
            },
        }],
        default_input_format: None,
        default_output_format: StreamFormat::new(SAMPLE_RATE, 1, SampleFormat::I16).ok(),
        skipped_formats: 0,
    }
}

/// Open the device: the backend's stream and the slot to play from.
pub(crate) fn open(
    spec: &OpenSpec,
    endpoint: PlaybackEndpoint,
) -> Result<(Box<dyn BackendStream>, SpeakerSlot), CeError> {
    let f = &spec.format;
    if (f.sample_rate, f.channels, f.sample_format) != (SAMPLE_RATE, 1, SampleFormat::I16) {
        return Err(CeError::new(
            ErrorCategory::Device,
            "bridge.format_unsupported",
            "the network speaker takes mono 16-bit audio at 24 kHz only",
        ));
    }
    let slot = SpeakerSlot::default();
    lock(&slot.state).endpoint = Some(endpoint);
    let stream = SpeakerStream {
        slot: slot.clone(),
        buffer: spec.buffer_frames,
    };
    Ok((Box::new(stream), slot))
}

/// One binary frame: the position of the first sample (frames since the
/// device started, little-endian u64), then the samples (little-endian i16).
fn encode(position: u64, samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + samples.len() * 2);
    out.extend_from_slice(&position.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Play a stream to `out` in real time. `pull` fills a block and says
/// whether the stream is still open; playing ends when it is not, or when
/// nobody reads `out` any more.
pub(crate) async fn play(mut pull: impl FnMut(&mut [i16]) -> bool, out: mpsc::Sender<Vec<u8>>) {
    let block = BLOCK_FRAMES as u64;
    let rate = f64::from(SAMPLE_RATE);
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // When frame 0 was due; moved on when the device falls too far behind.
    let mut origin = Instant::now();
    let mut position = 0u64;
    loop {
        tick.tick().await;
        let mut due = (origin.elapsed().as_secs_f64() * rate) as u64;
        let late = due.saturating_sub(position);
        if late > CATCH_UP_FRAMES {
            let lost = late - CATCH_UP_FRAMES;
            origin += Duration::from_secs_f64(lost as f64 / rate);
            due -= lost;
        }
        while position + block <= due {
            let Ok(room) = out.reserve().await else {
                return; // nobody listens any more
            };
            let mut samples = [0i16; BLOCK_FRAMES];
            if !pull(&mut samples) {
                return;
            }
            if samples.iter().any(|s| *s != 0) {
                room.send(encode(position, &samples));
            }
            position += block;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(frame: &[u8]) -> u64 {
        u64::from_le_bytes(frame[..8].try_into().unwrap())
    }

    #[test]
    fn a_frame_is_its_position_and_its_samples() {
        let f = encode(480, &[1, -2]);
        assert_eq!(f, [0xe0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0xfe, 0xff]);
    }

    #[tokio::test]
    async fn sound_is_played_in_real_time_and_silence_is_skipped() {
        let (tx, mut rx) = mpsc::channel(QUEUE_BLOCKS);
        let mut pulled = 0u64;
        let started = Instant::now();
        // 200 ms of sound with silence in the middle, then the end.
        let task = tokio::spawn(play(
            move |out| {
                let sound = !(4..8).contains(&pulled);
                out.fill(i16::from(sound));
                pulled += 1;
                pulled <= 10
            },
            tx,
        ));
        let mut at = Vec::new();
        while let Some(f) = rx.recv().await {
            at.push(position(&f) / BLOCK_FRAMES as u64);
        }
        task.await.unwrap();
        assert_eq!(at, [0, 1, 2, 3, 8, 9]);
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(200),
            "not faster than real time: {took:?}"
        );
    }

    #[tokio::test]
    async fn a_client_that_does_not_read_stalls_the_device() {
        let (tx, mut rx) = mpsc::channel(QUEUE_BLOCKS);
        let pulled = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let count = pulled.clone();
        tokio::spawn(play(
            move |out| {
                out.fill(1);
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                true
            },
            tx,
        ));
        tokio::time::sleep(Duration::from_millis(800)).await;
        let queue = QUEUE_BLOCKS as u64;
        assert_eq!(pulled.load(std::sync::atomic::Ordering::SeqCst), queue);
        // It reads again: the queue, then at most 100 ms made up for (a
        // block or two may fall due meanwhile), not the 600 ms it missed.
        let read = async {
            let mut n = 0;
            while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(12), rx.recv()).await
            {
                n += 1;
            }
            n
        };
        let burst = tokio::time::timeout(Duration::from_millis(500), read)
            .await
            .expect("the burst ends");
        assert!(
            (queue..=queue + 8).contains(&burst),
            "{burst} blocks at once"
        );
    }
}
