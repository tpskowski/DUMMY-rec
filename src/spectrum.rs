use crate::{
    Live, Settings,
    session::{Capture, RATE},
    windows,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

const N: usize = 4096;
const CAP: usize = 16384;
pub const BANDS: usize = 16;
pub const EDGES: [u32; BANDS + 1] = [
    25, 40, 63, 100, 160, 250, 400, 630, 1000, 1600, 2500, 4000, 6300, 9000, 12500, 16000, 20000,
];

// Stereo samples and ring generation share one atomic word. Missing frames,
// including disconnect gaps, read as zero. The writer never waits for the UI.
pub struct Samples(Box<[AtomicU64]>);
impl Default for Samples {
    fn default() -> Self {
        Self((0..CAP).map(|_| AtomicU64::new(0)).collect())
    }
}
impl Samples {
    pub fn write(&self, start: u64, bytes: &[u8], channels: usize) {
        for (i, frame) in bytes.chunks_exact(channels * 2).enumerate() {
            let pos = start + i as u64;
            let left = u16::from_le_bytes([frame[0], frame[1]]);
            let right = if channels == 1 {
                left
            } else {
                u16::from_le_bytes([frame[2], frame[3]])
            };
            let word = ((pos / CAP as u64) << 32) | ((right as u64) << 16) | left as u64;
            self.0[pos as usize % CAP].store(word, Relaxed);
        }
    }
    fn read(&self, pos: u64) -> [i32; 2] {
        let word = self.0[pos as usize % CAP].load(Relaxed);
        if word >> 32 != pos / CAP as u64 {
            return [0, 0];
        }
        [word as i16 as i32, (word >> 16) as i16 as i32]
    }
}

pub struct Preview(pub Arc<Live>);
impl Drop for Preview {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}
impl Preview {
    pub fn start(settings: &Settings) -> Result<Self, String> {
        let preview = Self(Live::new(settings).0);
        let start = Instant::now();
        preview.0.clock.start.set(start).unwrap();
        for (track, status) in settings.tracks.iter().zip(&preview.0.statuses()) {
            status.epoch.set(start).unwrap();
            let source = track.source.clone();
            let status = status.clone();
            std::thread::Builder::new()
                .name("Mix preview".into())
                .spawn(move || {
                    let mut capture = Capture::preview(status);
                    if let Err(e) = windows::capture_source(&mut capture, source) {
                        *capture.status.message.lock().unwrap() = e;
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(preview)
    }
}

// In-place radix-2 FFT of one Hann-windowed channel. Combine channel powers
// after the transform so opposite stereo channels remain visible.
fn accumulate(samples: &mut [[f32; 2]; N], power: &mut [f32; BANDS]) {
    use std::f32::consts::TAU;
    for i in 0..N {
        let j = i.reverse_bits() >> (usize::BITS - N.ilog2());
        if i < j {
            samples.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= N {
        let (sin, cos) = (-TAU / len as f32).sin_cos();
        for block in samples.chunks_exact_mut(len) {
            let (lo, hi) = block.split_at_mut(len / 2);
            let (mut re, mut im) = (1., 0.);
            for (a, b) in lo.iter_mut().zip(hi) {
                let x = b[0] * re - b[1] * im;
                let y = b[0] * im + b[1] * re;
                *b = [a[0] - x, a[1] - y];
                a[0] += x;
                a[1] += y;
                (re, im) = (re * cos - im * sin, re * sin + im * cos);
            }
        }
        len *= 2;
    }
    let mut band = 0;
    for (bin, [x, y]) in samples[..N / 2].iter().enumerate() {
        let hz = bin as u64 * RATE / N as u64;
        if hz < EDGES[0] as u64 {
            continue;
        }
        while hz >= EDGES[band + 1] as u64 {
            band += 1;
            if band == BANDS {
                return;
            }
        }
        power[band] += x * x + y * y;
    }
}

fn measure(live: &Live, end: u64) -> [f32; BANDS] {
    let mut mix = [[0i32; 2]; N];
    let statuses = live.statuses();
    let count = statuses.len().max(1) as i32;
    let start = end.saturating_sub(N as u64);
    let offset = N - (end - start) as usize;
    for s in &statuses {
        for (pos, sum) in (start..end).zip(&mut mix[offset..]) {
            let [l, r] = s.samples.read(pos);
            sum[0] += l;
            sum[1] += r;
        }
    }
    let mut power = [0.; BANDS];
    for ch in [0, 1] {
        let mut samples = std::array::from_fn(|i| {
            let hann = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos();
            // Same integer averaging as the exported mix.
            [(mix[i][ch] / count) as f32 / 32768. * hann, 0.]
        });
        accumulate(&mut samples, &mut power);
    }
    power.map(|v| {
        let db = 10. * (v * 16. / (3. * (N * N) as f32)).log10();
        ((db + 72.) / 72.).clamp(0., 1.)
    })
}

#[derive(Default)]
pub struct Spectrum {
    pub levels: [f32; BANDS],
    last: u64,
}
impl Spectrum {
    pub fn update(&mut self, live: &Live) {
        let now = live.clock.frames();
        if live.stop.load(Relaxed) {
            self.levels.fill(0.);
            return;
        }
        if live.clock.paused() || now.saturating_sub(self.last) < RATE / 40 {
            return;
        }
        // Allow device packet and disk writer jitter before sampling all tracks.
        let measured = measure(live, now.saturating_sub(RATE / 20));
        let decay = 2.4 * (now - self.last) as f32 / RATE as f32;
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = target.max(*level - decay);
        }
        self.last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Source, Track};
    fn pair() -> Arc<Live> {
        let mut settings = Settings::default();
        settings.tracks.push(Track::new(Source::Discord, "Discord"));
        Live::new(&settings).0
    }
    fn tone(bin: usize, polarity: i16) -> Vec<u8> {
        (0..N)
            .flat_map(|i| {
                let v = (16000. * (std::f32::consts::TAU * (i * bin) as f32 / N as f32).sin())
                    as i16
                    * polarity;
                // Out-of-phase stereo must remain visible.
                [v, -v].into_iter().flat_map(i16::to_le_bytes)
            })
            .collect()
    }
    #[test]
    fn mix_has_both_frequencies_and_honors_mute_and_gain() {
        let live = pair();
        let mut sources: Vec<_> = live
            .statuses()
            .iter()
            .map(|s| {
                let capture = Capture::preview(s.clone());
                capture.started("test".into(), 2);
                capture
            })
            .collect();
        let bass = tone(10, 1);
        let high = tone(440, 1);
        for n in 1..=3 {
            sources[0].packet(None, false, &bass);
            sources[1].packet(None, false, &high);
            let bands = measure(&live, (n * N) as u64);
            assert!(bands[3] > 0.8);
            match n {
                1 => {
                    assert!(bands[11] > 0.8);
                    sources[1].status.controls.gain.store(10, Relaxed);
                }
                2 => {
                    assert!((0.5..0.6).contains(&bands[11]));
                    sources[1].status.controls.muted.store(true, Relaxed);
                }
                _ => assert_eq!(bands[11], 0.),
            }
        }
    }
    #[test]
    fn opposite_sources_cancel_and_disconnected_samples_expire() {
        let live = pair();
        live.statuses()[0].samples.write(0, &tone(10, 1), 2);
        live.statuses()[1].samples.write(0, &tone(10, -1), 2);
        assert_eq!(measure(&live, N as u64), [0.; BANDS]);
        live.statuses()[0]
            .samples
            .write(CAP as u64, &tone(10, 1), 2);
        assert!(measure(&live, (CAP + N) as u64)[3] > 0.8);
        assert_eq!(measure(&live, (2 * CAP + N) as u64), [0.; BANDS]);
    }
}
