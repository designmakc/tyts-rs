//! Sound of one rate made another.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// The rate the speech models take, Hz.
pub const RATE: usize = 16_000;

/// Changes the rate of one channel, a sample at a time.
pub struct ToRate {
    /// `None` when the rate is right already.
    resampler: Option<Fft<f32>>,
    /// Less than the resampler takes at once.
    waiting: Vec<f32>,
    /// What the resampler gave last.
    resampled: Vec<f32>,
    /// The resampler's delay, in samples it takes.
    delay: usize,
    /// The same in those it gives: so many more of its first samples are not sound.
    skip: usize,
}

impl ToRate {
    /// `None` for a rate it cannot take or give.
    pub fn new(from: usize, to: usize) -> Option<ToRate> {
        let resampler = (from != to)
            .then(|| Fft::new(from, to, 1024, 1, FixedSync::Both))
            .transpose()
            .ok()?;
        let (chunk, given, skip) = resampler.as_ref().map_or((0, 0, 0), |r| {
            (
                r.input_frames_max(),
                r.output_frames_max(),
                r.output_delay(),
            )
        });
        Some(ToRate {
            resampler,
            waiting: Vec::with_capacity(chunk),
            resampled: vec![0.0; given],
            delay: (skip * from).div_ceil(to),
            skip,
        })
    }

    /// So many samples may be inside and not given yet, at the most.
    pub fn most_held(&self) -> usize {
        self.waiting.capacity() + self.delay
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
