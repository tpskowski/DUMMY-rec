use super::*;
use symphonia::core::{audio::SampleBuffer, errors::Error as DecodeError, io::MediaSourceStream};

pub(crate) struct Temp(pub PathBuf);
impl Temp {
    pub fn new() -> Self {
        Self(reserve(&std::env::temp_dir()).unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

pub fn decode(path: &Path, channels: u8) -> Vec<f32> {
    decode_interleaved(path, channels)
        .into_iter()
        .step_by(channels as usize)
        .collect()
}

pub fn decode_interleaved(path: &Path, channels: u8) -> Vec<f32> {
    let stream = MediaSourceStream::new(Box::new(File::open(path).unwrap()), Default::default());
    let mut reader = symphonia::default::get_probe()
        .format(
            &Default::default(),
            stream,
            &Default::default(),
            &Default::default(),
        )
        .unwrap()
        .format;
    let track = reader.default_track().unwrap();
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &Default::default())
        .unwrap();
    let mut out = Vec::new();
    loop {
        let packet = match reader.next_packet() {
            Ok(packet) => packet,
            Err(DecodeError::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => panic!("{e}"),
        };
        let audio = decoder.decode(&packet).unwrap();
        assert_eq!(audio.spec().rate, 48000);
        assert_eq!(audio.spec().channels.count(), channels as usize);
        let mut buf = SampleBuffer::<f32>::new(audio.capacity() as u64, *audio.spec());
        buf.copy_interleaved_ref(audio);
        out.extend_from_slice(buf.samples());
    }
    out
}

pub fn signal(frames: usize, channels: u8) -> Vec<u8> {
    (0..frames)
        .flat_map(|i| {
            let sample = ((i as f32 * std::f32::consts::TAU / 48.).sin() * 16000.) as i16;
            std::iter::repeat_n(sample.to_le_bytes(), channels as usize).flatten()
        })
        .collect()
}

pub fn stereo(frames: usize) -> Vec<u8> {
    (0..frames)
        .flat_map(|i| {
            [48., 24.].into_iter().flat_map(move |period| {
                (((i as f32 * std::f32::consts::TAU / period).sin() * 16000.) as i16).to_le_bytes()
            })
        })
        .collect()
}

// Measure 1 and 2 kHz independently of codec phase and encoder delay.
pub fn assert_stereo(samples: &[f32]) {
    let frames = samples.as_chunks::<2>().0;
    for channel in 0..2 {
        let amplitude = |period: f32| {
            let (mut x, mut y) = (0_f32, 0_f32);
            for (i, frame) in frames.iter().enumerate() {
                let (sin, cos) = (i as f32 * std::f32::consts::TAU / period).sin_cos();
                x += sin * frame[channel];
                y += cos * frame[channel];
            }
            2. * x.hypot(y) / frames.len() as f32
        };
        let tones = [amplitude(48.), amplitude(24.)];
        assert!(
            tones[channel] > 0.3 && tones[1 - channel] < 0.08,
            "channel {channel}: {tones:?}"
        );
    }
}

pub fn wait_for_stop(s: &Status) {
    let start = Instant::now();
    while !s.stopping() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "still active at {} frames, connections={}",
            s.frames.load(Relaxed),
            s.connections.load(Relaxed)
        );
        thread::sleep(Duration::from_millis(2));
    }
}

pub fn wait_frames(s: &Status, frames: u64) {
    let start = std::time::Instant::now();
    while s.frames.load(Relaxed) < frames {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "expected {frames} frames, observed {}, stopping={}",
            s.frames.load(Relaxed),
            s.stopping()
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn synthetic_roundtrip_and_final_drain() {
    let temp = Temp::new();
    for channels in [1, 2] {
        let status = Arc::<Status>::default();
        let path = temp.0.join(format!("capture-{channels}.pcm"));
        capture_file(
            File::create_new(&path).unwrap(),
            &path,
            status.clone(),
            move |source| {
                source.started(channels);
                source.packet(Some(0), false, &signal(24000, channels));
                wait_frames(&source.status, 24000);
                assert_eq!(source.status.peak.swap(0, Relaxed), 16000);
                source.packet(Some(5_000_000), false, &vec![0; 48000 * channels as usize]);
                wait_frames(&source.status, 48000);
                assert_eq!(source.status.peak.swap(0, Relaxed), 0);
                source.packet(Some(10_000_000), false, &signal(24137, channels));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(status.frames.load(Relaxed), 72137);
        assert_eq!(status.overruns.load(Relaxed), 0);
        assert_eq!(status.peak.load(Relaxed), 16000);
        let expected = [
            signal(24000, channels),
            vec![0; 48000 * channels as usize],
            signal(24137, channels),
        ]
        .concat();
        assert_eq!(fs::read(path).unwrap(), expected);
    }
}

#[test]
fn bounded_queue_drops_and_preserves_elapsed_time() {
    let temp = Temp::new();
    let (queue, mut reader) = RingBuffer::new(1);
    let mut source = Capture {
        status: Arc::default(),
        sink: Sink::Record(queue),
        end: 0,
    };
    source.started(1);
    source.packet(None, false, &[1; BLOCK * 4]);
    assert_eq!(source.status.overruns.load(Relaxed), 1);
    let path = temp.0.join("test.pcm");
    let mut writer = Writer {
        file: File::create_new(&path).unwrap(),
        status: &source.status,
    };
    writer.consume(&mut reader, || true).unwrap();
    writer.silence_to(source.end).unwrap();
    assert_eq!(
        fs::read(path).unwrap(),
        [[1; BLOCK * 2], [0; BLOCK * 2]].concat()
    );
}

#[test]
fn disconnect_retains_pcm_with_timestamp_gap() {
    let temp = Temp::new();
    let pcm = temp.0.join("input.pcm");
    let error = capture_file(File::create_new(&pcm).unwrap(), &pcm, Arc::default(), |s| {
        s.started(1);
        s.packet(Some(0), false, &[1; 960]);
        s.packet(Some(200000), true, &[2; 960]);
        Err("disconnected".into())
    })
    .unwrap_err();
    assert!(error.contains("disconnected"));
    let path = error.split_once("Scratch PCM: ").unwrap().1;
    assert_eq!(
        fs::read(path).unwrap(),
        [[1; 960], [0; 960], [2; 960]].concat()
    );
}

#[test]
fn failed_write_preserves_previous_bytes() {
    let temp = Temp::new();
    let path = temp.0.join("input.pcm");
    fs::write(&path, [42; 960]).unwrap();
    let (queue, mut reader) = RingBuffer::new(1);
    let mut source = Capture {
        status: Arc::default(),
        sink: Sink::Record(queue),
        end: 480,
    };
    source.started(1);
    source.status.frames.store(480, Relaxed);
    source.packet(None, false, &[1; 960]);
    let mut writer = Writer {
        file: File::open(&path).unwrap(),
        status: &source.status,
    };
    assert!(writer.consume(&mut reader, || true).is_err());
    assert_eq!(fs::read(path).unwrap(), [42; 960]);
}

#[test]
fn eight_hour_queue_memory_and_sync() {
    // PrivateUsage measures the whole process. Keep concurrent codec and
    // executable replacement fixtures out of the recorder's memory budget.
    const ISOLATED: &str = "DUMMY_REC_QUEUE_TEST_CHILD";
    if std::env::var_os(ISOLATED).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session::tests::eight_hour_queue_memory_and_sync",
                "--nocapture",
            ])
            .env(ISOLATED, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("Private bytes after warmup"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        println!("{stdout}");
        return;
    }
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    fn private_bytes() -> usize {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&counters) as u32;
        counters.cb = size;
        // SAFETY: the output points to the full extended counter structure of the specified size.
        unsafe {
            assert_ne!(
                K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size),
                0
            );
        }
        counters.PrivateUsage
    }
    let mut streams = [99990u64, 100010].map(|step| {
        let (queue, reader) = RingBuffer::new(CAPACITY);
        let source = Capture {
            status: Arc::default(),
            sink: Sink::Record(queue),
            end: 0,
        };
        source.started(2);
        (source, reader, step)
    });
    let mut baseline = 0;
    let mut peak = 0;
    for i in 0..2_880_000 {
        for (s, reader, step) in &mut streams {
            s.packet(Some(i * *step), false, &[0; BLOCK * 4]);
            let packet = reader.pop().unwrap();
            std::hint::black_box(&packet);
            if i % 10000 == 0 {
                assert_eq!(reader.buffer().capacity(), CAPACITY);
                assert_eq!(reader.slots(), 0);
                assert!(packet.start.abs_diff(i * *step * RATE / 10_000_000) <= 5);
            }
        }
        if i == 10000 {
            baseline = private_bytes();
        }
        if i >= 10000 && i % 10000 == 0 {
            peak = peak.max(private_bytes());
        }
    }
    for (s, _, step) in streams {
        assert!(s.end.abs_diff(2_880_000 * step * RATE / 10_000_000) <= 5);
        assert_eq!(s.status.overruns.load(Relaxed), 0);
    }
    println!("Private bytes after warmup {baseline}, sampled peak {peak}");
    assert!(peak - baseline < 4 * 1024 * 1024);
}

#[test]
fn drift_correction_tracks_both_clock_directions() {
    for step in [99980, 100020] {
        let (queue, mut reader) = RingBuffer::new(1);
        let mut source = Capture {
            status: Arc::default(),
            sink: Sink::Record(queue),
            end: 0,
        };
        source.started(2);
        for i in 0..10000 {
            source.packet(Some(step * i), false, &[0; 1920]);
            let packet = reader.pop().unwrap();
            let mut bytes = [0; (BLOCK + 1) * 4];
            let written = packet.render(2, &mut bytes);
            assert_eq!(packet.start + written as u64, source.end);
        }
        let target = step * 10000 * RATE / 10_000_000;
        assert!(target.abs_diff(source.end) <= 5);
        assert_eq!(source.status.overruns.load(Relaxed), 0);
    }
}

#[test]
fn quiet_and_loud_pcm_match_preview_height_without_changing_recorded_samples() {
    use crate::braid::wave_scale;
    let temp = Temp::new();
    let path = temp.0.join("braid.pcm");
    let recorded = Arc::new(Status::default());
    let mut preview = Capture::preview(Arc::default());
    preview.started(2);
    let amplitudes = [0i16, 1, 32, 328, 3277, 16384, 32767];
    let pcm: Vec<u8> = amplitudes
        .iter()
        .flat_map(|&amp| {
            (0..BIN_FRAMES).flat_map(move |i| {
                let y = if i % 48 < 24 { amp } else { -amp };
                [y, -y].into_iter().flat_map(i16::to_le_bytes)
            })
        })
        .collect();
    preview.packet(None, false, &pcm);
    let input = pcm.clone();
    capture_file(
        File::create_new(&path).unwrap(),
        &path,
        recorded.clone(),
        move |s| {
            s.started(2);
            s.packet(None, false, &input);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), pcm);
    let mut previous = 0.;
    for (i, amp) in amplitudes.into_iter().enumerate() {
        let levels = recorded.bands.at(i as u64);
        assert_eq!(levels, preview.status.bands.at(i as u64));
        let expected = wave_scale(amp as f32 / 32768.);
        assert!((levels.into_iter().fold(0., f32::max) - expected).abs() < 0.001);
        assert!(levels.iter().all(|&v| v >= expected * 0.75 - 0.001));
        if amp == 0 {
            assert_eq!(levels, [0.; 3]);
        } else {
            assert!(expected > previous);
        }
        if amp == 32 {
            assert!(expected > 0.5);
        }
        if amp == 1 {
            assert!(expected < 0.02);
        }
        previous = expected;
    }
}
