use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const RATE: u64 = 48000;
const BLOCK: usize = 480;
const CAPACITY: usize = 200;

pub const BIN_FRAMES: u64 = RATE / 20;
pub const VISIBLE_BINS: usize = 400;

// One writer publishes a timestamp and peak together. Old slots can never
// masquerade as signal after silence, a disconnect or a slow UI repaint.
pub struct History([AtomicU64; VISIBLE_BINS + 1]);

impl Default for History {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU64::new(0)))
    }
}

impl History {
    pub fn push(&self, frame: u64, peak: u16) {
        let bin = frame / BIN_FRAMES;
        self.0[bin as usize % self.0.len()].fetch_max((bin << 16) | u64::from(peak), Relaxed);
    }
    pub fn at(&self, bin: u64) -> u16 {
        let entry = self.0[bin as usize % self.0.len()].load(Relaxed);
        if entry >> 16 == bin { entry as u16 } else { 0 }
    }
}

#[derive(Default)]
pub struct Status {
    pub bands: crate::braid::Bands,
    pub samples: crate::spectrum::Samples,
    pub history: History,
    pub clock: Option<Arc<crate::project::Clock>>,
    pub message: std::sync::Mutex<String>,
    pub input: OnceLock<(String, u8)>,
    pub stop: Arc<AtomicBool>,
    pub added: u64,
    pub removed: OnceLock<u64>,
    pub epoch: OnceLock<Instant>,
    pub controls: Controls,
    pub connected: AtomicBool,
    pub connections: AtomicU32,
    pub frames: AtomicU64,
    pub peak: AtomicU32,
    pub overruns: AtomicU64,
}

pub struct Controls {
    pub muted: AtomicBool,
    pub gain: AtomicU32,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            muted: AtomicBool::new(false),
            gain: AtomicU32::new(100),
        }
    }
}

struct Block {
    gain: u32,
    adjustment: i8,
    start: u64,
    frames: usize,
    bytes: [u8; BLOCK * 4],
}

enum Sink {
    Record(Producer<Block>),
    Preview(crate::braid::Analyzer),
}
pub struct Capture {
    pub status: Arc<Status>,
    sink: Sink,
    end: u64,
}

impl Capture {
    // Preview uses the same timestamp correction and gain as recording, without a writer.
    pub fn preview(status: Arc<Status>) -> Self {
        Self {
            status,
            sink: Sink::Preview(Default::default()),
            end: 0,
        }
    }

    pub fn started(&self, name: String, channels: u8) {
        self.status.input.set((name, channels)).unwrap();
    }

    // Device time is in 100 ns ticks. Follow sample counts through small clock jitter.
    pub fn packet(&mut self, ticks: Option<u64>, discontinuity: bool, data: &[u8]) {
        let ticks = match (&self.status.clock, ticks) {
            (Some(clock), Some(t)) => match clock.packet(t) {
                Some(t) => Some(t),
                None => return,
            },
            _ => ticks,
        };
        let stride = self.status.input.get().unwrap().1 as usize * 2;
        let stamp = ticks
            .map(|t| (t as u128 * RATE as u128 / 10_000_000) as u64)
            .unwrap_or(self.end.max(self.status.added));
        if stamp < self.status.added || self.status.removed.get().is_some_and(|&end| stamp >= end) {
            return;
        }
        if discontinuity && self.end != 0 {
            self.status.overruns.fetch_add(1, Relaxed);
        }
        let mut adjustment = 0;
        if self.end == 0 || stamp > self.end + if discontinuity { 0 } else { 240 } {
            self.end = stamp;
        } else if stamp.abs_diff(self.end) > 3 {
            // Slew by one frame per packet instead of accumulating clock error.
            adjustment = if stamp > self.end { 1 } else { -1 };
        }
        let controls = &self.status.controls;
        let gain = if controls.muted.load(Relaxed) {
            0
        } else {
            controls.gain.load(Relaxed).min(200)
        };
        for chunk in data.chunks(BLOCK * stride) {
            if chunk.len() <= stride {
                adjustment = 0;
            }
            let mut block = Block {
                gain,
                adjustment,
                start: self.end,
                frames: chunk.len() / stride,
                bytes: [0; BLOCK * 4],
            };
            block.bytes[..chunk.len()].copy_from_slice(chunk);
            self.end += (block.frames as i64 + i64::from(adjustment)) as u64;
            adjustment = 0;
            match &mut self.sink {
                Sink::Record(queue) => {
                    if queue.push(block).is_err() {
                        self.status.overruns.fetch_add(1, Relaxed);
                    }
                }
                Sink::Preview(analyzer) => {
                    let mut converted = [0; (BLOCK + 1) * 4];
                    let frames = block.render(stride / 2, &mut converted);
                    self.status.observe(
                        block.start,
                        &converted[..frames * stride],
                        stride / 2,
                        analyzer,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
pub type Outcome = Result<PathBuf, String>;

pub fn reserve(root: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for suffix in 0u64.. {
        let dir = root.join(format!("DUMMY-rec-{stamp}-{suffix}"));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

#[cfg(test)]
pub fn capture_track(
    pcm: &Path,
    status: Arc<Status>,
    backend: impl FnOnce(&mut Capture) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let file = File::create_new(pcm).map_err(|e| e.to_string())?;
    capture_file(file, pcm, status, backend)
}

pub fn capture_file(
    file: File,
    pcm: &Path,
    status: Arc<Status>,
    backend: impl FnOnce(&mut Capture) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    // Unexpected exits must release the other writers. A deliberate removal only drains this one.
    struct Stop(Arc<Status>);
    impl Drop for Stop {
        fn drop(&mut self) {
            if self.0.removed.get().is_none() || thread::panicking() {
                self.0.stop.store(true, Relaxed);
            }
        }
    }
    let _stop = Stop(status.clone());
    let (queue, mut reader) = RingBuffer::new(CAPACITY);
    let mut source = Capture {
        status: status.clone(),
        sink: Sink::Record(queue),
        end: 0,
    };
    let capture = thread::Builder::new()
        .name("capture".into())
        .spawn(move || {
            let result = backend(&mut source);
            (result, source.end)
        })
        .map_err(|e| format!("Cannot start capture ({e})"))?;

    let mut writer = Writer {
        file,
        status: &status,
    };
    let write_result = writer.consume(&mut reader, || capture.is_finished());
    if write_result.is_err() {
        status.stop.store(true, Relaxed);
    }
    let (input_result, end) = capture
        .join()
        .unwrap_or_else(|_| (Err("Capture thread failed".into()), 0));
    let saved = write_result
        .and_then(|_| writer.silence_to(end))
        .and_then(|_| writer.file.sync_all());
    drop(writer);
    let retained = |msg: String| format!("{msg}\nScratch PCM: {}", pcm.display());
    saved.map_err(|e| retained(format!("Writing audio failed ({e})")))?;
    input_result.map_err(retained)
}

struct Writer<'a> {
    file: File,
    status: &'a Status,
}

impl Writer<'_> {
    fn silence_to(&mut self, target: u64) -> io::Result<()> {
        // The scratch file begins at the join frame. Export adds leading silence.
        let mut pos = self.status.frames.load(Relaxed).max(self.status.added);
        while pos < target {
            let n = (target - pos).min(BLOCK as u64);
            let stride = self.status.input.get().unwrap().1 as usize * 2;
            self.file
                .write_all(&[0; BLOCK * 4][..n as usize * stride])?;
            pos += n;
            self.status.frames.store(pos, Relaxed);
        }
        Ok(())
    }

    fn consume(&mut self, reader: &mut Consumer<Block>, done: impl Fn() -> bool) -> io::Result<()> {
        let mut analyzer = crate::braid::Analyzer::default();
        let mut sync = Instant::now();
        loop {
            if sync.elapsed() >= Duration::from_secs(2) {
                self.file.sync_data()?;
                sync = Instant::now();
            }
            // Observe completion before polling, so the last push cannot be missed.
            let finished = done();
            if let Ok(block) = reader.pop() {
                self.silence_to(block.start)?;
                let channels = self.status.input.get().unwrap().1 as usize;
                let mut converted = [0; (BLOCK + 1) * 4];
                let frames = block.render(channels, &mut converted);
                let bytes = &converted[..frames * channels * 2];
                self.file.write_all(bytes)?;
                self.status
                    .observe(block.start, bytes, channels, &mut analyzer);
                self.status
                    .frames
                    .store(block.start + frames as u64, Relaxed);
            } else if finished {
                return Ok(());
            } else {
                thread::sleep(Duration::from_millis(3));
            }
        }
    }
}

impl Status {
    pub fn stopping(&self) -> bool {
        self.stop.load(Relaxed) || self.removed.get().is_some()
    }

    fn observe(
        &self,
        start: u64,
        bytes: &[u8],
        channels: usize,
        analyzer: &mut crate::braid::Analyzer,
    ) {
        analyzer.push(&self.bands, start, bytes, channels);
        let peak = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b).unsigned_abs())
            .max()
            .unwrap_or(0);
        self.peak.fetch_max(peak.into(), Relaxed);
        self.history.push(start, peak);
        self.samples.write(start, bytes, channels);
    }
}

impl Block {
    fn render(&self, channels: usize, output: &mut [u8]) -> usize {
        let count = (self.frames as i32 + self.adjustment as i32) as usize;
        let samples = self.bytes.as_chunks::<2>().0;
        for frame in 0..count {
            let position = frame as f32 * self.frames as f32 / count as f32;
            let left = position as usize;
            let right = (left + 1).min(self.frames - 1);
            for ch in 0..channels {
                let at = |i: usize| i16::from_le_bytes(samples[i * channels + ch]) as f32;
                let sample = at(left) + (at(right) - at(left)) * position.fract();
                let scaled = (sample * self.gain as f32 / 100.).round() as i16;
                let i = 2 * (frame * channels + ch);
                output[i..i + 2].copy_from_slice(&scaled.to_le_bytes());
            }
        }
        count
    }
}

#[cfg(test)]
pub(crate) mod tests;
