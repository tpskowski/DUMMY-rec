// Spectral Braid (docs/archive/waveform-lab design 02). Store only three display levels per
// 50 ms interval, independently of the raw stereo ring for the mix equalizer.
use crate::session::{BIN_FRAMES, RATE, VISIBLE_BINS};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const MARGIN: usize = 12;
pub type Levels = [f32; 3];

// A shared display scale for Windows meter readings and post-gain PCM.
// Keep low-volume playback visible, with a soft knee at -60 dBFS and
// a linear tail to avoid expanding quantization noise into a full braid.
pub fn wave_scale(peak: f32) -> f32 {
    let peak = peak.clamp(0., 1.);
    if peak < 0.001 {
        peak * 550.
    } else {
        1. + 0.15 * peak.log10()
    }
}
pub struct Bands([AtomicU64; VISIBLE_BINS + MARGIN + 1]);
impl Default for Bands {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU64::new(0)))
    }
}
impl Bands {
    fn put(&self, bin: u64, levels: Levels) {
        let [low, mid, high] = levels.map(|v| (v * 1023.).round() as u64);
        self.0[bin as usize % self.0.len()]
            .store((bin << 30) | (low << 20) | (mid << 10) | high, Relaxed);
    }
    pub fn at(&self, bin: u64) -> Levels {
        let word = self.0[bin as usize % self.0.len()].load(Relaxed);
        if word >> 30 != bin {
            return [0.; 3];
        }
        [20, 10, 0].map(|shift| ((word >> shift) & 1023u64) as f32 / 1023.)
    }
}

#[derive(Default)]
pub struct Analyzer {
    next: u64,
    low: [f32; 2],
    wide: [f32; 2],
    power: Levels,
    count: usize,
    peak: f32,
}

impl Analyzer {
    pub fn push(&mut self, bands: &Bands, start: u64, mut bytes: &[u8], channels: usize) {
        if self.next != start {
            *self = Self {
                next: start,
                ..Self::default()
            };
        }
        let stride = channels * 2;
        let coefficient = |hz: f32| 1. - (-std::f32::consts::TAU * hz / RATE as f32).exp();
        let (bass, treble) = (coefficient(180.), coefficient(2400.));
        while !bytes.is_empty() {
            let bin = self.next / BIN_FRAMES;
            let remaining = BIN_FRAMES - self.next % BIN_FRAMES;
            let (part, rest) = bytes.split_at(bytes.len().min(remaining as usize * stride));
            bytes = rest;
            // Filter channels independently before summing power, including
            // inverted stereo. A gap resets filter state instead of carrying a tail.
            for frame in part.chunks_exact(stride) {
                for (ch, sample) in frame.as_chunks::<2>().0.iter().enumerate() {
                    let y = i16::from_le_bytes(*sample) as f32 / 32768.;
                    self.peak = self.peak.max(y.abs());
                    let l = &mut self.low[ch];
                    let w = &mut self.wide[ch];
                    *l += bass * (y - *l);
                    *w += treble * (y - *w);
                    for (sum, value) in self.power.iter_mut().zip([*l, *w - *l, y - *w]) {
                        *sum += value * value;
                    }
                }
            }
            self.next += (part.len() / stride) as u64;
            self.count += part.len() / 2;
            // Match the peak-only preview's overall height. Relative band
            // energy can narrow individual strands by up to 25%.
            let height = wave_scale(self.peak);
            let bands_rms: Levels = std::array::from_fn(|i| {
                (self.power[i] / self.count as f32).sqrt() * [3.6, 4., 9.][i]
            });
            let strongest = bands_rms.into_iter().fold(f32::EPSILON, f32::max);
            let levels = bands_rms.map(|value| height * (0.75 + 0.25 * (value / strongest).sqrt()));
            bands.put(bin, levels);
            if self.next.is_multiple_of(BIN_FRAMES) {
                self.count = 0;
                self.power = [0.; 3];
                self.peak = 0.;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bands_follow_stereo_tones_across_packet_boundaries_and_gaps() {
        let mut analyzer = Analyzer::default();
        let history = Bands::default();
        for (i, hz) in [40., 720., 10000.].into_iter().enumerate() {
            let bytes: Vec<_> = (0..BIN_FRAMES)
                .flat_map(|n| {
                    let y = ((n as f32 * std::f32::consts::TAU * hz / RATE as f32).sin() * 3200.)
                        as i16;
                    [y, -y].into_iter().flat_map(i16::to_le_bytes)
                })
                .collect();
            let start = i as u64 * BIN_FRAMES * 3;
            for (j, chunk) in bytes.chunks(397 * 4).enumerate() {
                analyzer.push(&history, start + j as u64 * 397, chunk, 2);
            }
            let levels = history.at(start / BIN_FRAMES);
            for j in 0..3 {
                if i != j {
                    assert!(levels[i] > levels[j], "{hz}: {levels:?}");
                }
            }
            analyzer.push(
                &history,
                start + BIN_FRAMES,
                &[0; BIN_FRAMES as usize * 4],
                2,
            );
            assert_eq!(history.at(start / BIN_FRAMES + 1), [0.; 3]);
            assert_eq!(history.at(start / BIN_FRAMES + 2), [0.; 3]);
        }
    }
}
