//! Sound of any rate as the speech models take it.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// The rate the speech models take, Hz.
pub const RATE: usize = 16_000;

/// Makes one channel of any rate 16 kHz, a sample at a time.
pub struct To16k {
    /// `None` when the sound is 16 kHz already.
    resampler: Option<Fft<f32>>,
    /// Less than the resampler takes at once.
    waiting: Vec<f32>,
    /// What the resampler gave last.
    resampled: Vec<f32>,
    /// The resampler's delay: so many more of its first samples are not sound.
    skip: usize,
}

impl To16k {
    /// `None` for a rate it cannot take.
    pub fn new(rate: usize) -> Option<To16k> {
        let resampler = (rate != RATE)
            .then(|| Fft::new(rate, RATE, 1024, 1, FixedSync::Both))
            .transpose()
            .ok()?;
        let (chunk, given, skip) = resampler.as_ref().map_or((0, 0, 0), |r| {
            (
                r.input_frames_max(),
                r.output_frames_max(),
                r.output_delay(),
            )
        });
        Some(To16k {
            resampler,
            waiting: Vec::with_capacity(chunk),
            resampled: vec![0.0; given],
            skip,
        })
    }

    /// The most one `push` adds.
    pub fn most_given(&self) -> usize {
        self.resampled.len().max(1)
    }

    /// Adds to `sound` what is ready. `None` is a mistake of ours in the sizes.
    pub fn push(&mut self, x: f32, sound: &mut Vec<f32>) -> Option<()> {
        let Some(resampler) = &mut self.resampler else {
            sound.push(x);
            return Some(());
        };
        self.waiting.push(x);
        if self.waiting.len() < resampler.input_frames_next() {
            return Some(());
        }
        let given = resample(resampler, &self.waiting, &mut self.resampled);
        self.waiting.clear();
        let given = given?;
        let skipped = self.skip.min(given);
        self.skip -= skipped;
        sound.extend(&self.resampled[skipped..given]);
        Some(())
    }

    /// Makes `sound` exactly `whole` long: its end is still in the resampler, and silence pushes
    /// it out. Two chunks are more than it holds.
    pub fn finish(&mut self, whole: usize, sound: &mut Vec<f32>) {
        for _ in 0..2 * self.waiting.capacity() {
            if sound.len() >= whole || self.push(0.0, sound).is_none() {
                break;
            }
        }
        sound.truncate(whole);
    }
}

/// How many samples it gave.
fn resample(resampler: &mut Fft<f32>, from: &[f32], to: &mut [f32]) -> Option<usize> {
    let from = InterleavedSlice::new(from, 1, from.len()).ok()?;
    let room = to.len();
    let mut to = InterleavedSlice::new_mut(to, 1, room).ok()?;
    let (_, given) = resampler.process_into_buffer(&from, &mut to, None).ok()?;
    Some(given)
}
