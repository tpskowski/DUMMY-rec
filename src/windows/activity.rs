use super::{DeviceEnumerator, Direction, Source, discovery, with_com};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use wasapi::AudioMeterInformation;

type Peaks = Vec<(Source, f32)>;
pub type Monitor = Arc<Mutex<Peaks>>;

// Read scalar render peaks only. No capture client or microphone is opened.
pub fn monitor() -> Monitor {
    let latest = Monitor::default();
    let weak = Arc::downgrade(&latest);
    let _ = thread::Builder::new()
        .name("playback meters".into())
        .spawn(move || {
            let _ = with_com(|| {
                while weak.strong_count() > 0 {
                    let meters = enumerate();
                    for _ in 0..15 {
                        if weak.strong_count() == 0 {
                            return Ok(());
                        }
                        let mut peaks = Peaks::new();
                        for (source, default, meter) in &meters {
                            let peak = meter.get_peak_value().unwrap_or_default();
                            if peak > 0.0001 {
                                peaks.push((source.clone(), peak));
                                if *default {
                                    peaks.push((Source::Output(None), peak));
                                }
                            }
                        }
                        if let Some(slot) = weak.upgrade() {
                            *slot.lock().unwrap() = peaks;
                        }
                        thread::sleep(Duration::from_millis(80));
                    }
                }
                Ok(())
            });
        });
    latest
}

fn enumerate() -> Vec<(Source, bool, AudioMeterInformation)> {
    let mut meters = vec![];
    let Ok(devices) = DeviceEnumerator::new() else {
        return meters;
    };
    let default = devices
        .get_default_device(Direction::Render)
        .and_then(|d| d.get_id())
        .ok();
    let Ok(outputs) = devices.get_device_collection(Direction::Render) else {
        return meters;
    };
    for output in (&outputs).into_iter().flatten() {
        if let (Ok(id), Ok(meter)) = (output.get_id(), output.get_audiometerinformation()) {
            let is_default = default.as_ref() == Some(&id);
            meters.push((Source::Output(Some(id)), is_default, meter));
        }
        let Ok(manager) = output.get_iaudiosessionmanager() else {
            continue;
        };
        let Ok(sessions) = manager.get_audiosessionenumerator() else {
            continue;
        };
        for session in (&sessions).into_iter().flatten() {
            if let Ok(pid) = session.get_process_id()
                && let Some(path) = discovery::session_path(pid)
                && let Ok(meter) = session.get_audiometerinformation()
            {
                meters.push((Source::App(path), false, meter));
            }
        }
    }
    meters
}

use super::{AudioResult, Instant, RATE, SampleType, StreamMode, WaveFormat, endpoint};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

#[derive(Default)]
pub struct Mic {
    peak: AtomicU32,
    error: Mutex<Option<String>>,
}

impl Mic {
    pub fn start(source: Source) -> Result<Arc<Self>, String> {
        let state = Arc::new(Self::default());
        if !cfg!(test) {
            let weak = Arc::downgrade(&state);
            thread::Builder::new()
                .name("Microphone preview".into())
                .spawn(move || {
                    let result = with_com(|| preview(&source, &weak).map_err(|e| e.to_string()));
                    if let Err(error) = result
                        && let Some(state) = weak.upgrade()
                    {
                        *state.error.lock().unwrap() = Some(error);
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(state)
    }

    pub fn read(&self) -> Result<f32, String> {
        if let Some(error) = self.error.lock().unwrap().take() {
            return Err(error);
        }
        Ok(self.peak.swap(0, Relaxed) as f32 / 32768.)
    }

    fn observe(&self, data: &[u8]) {
        let peak = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| i16::from_le_bytes(b).unsigned_abs())
            .max()
            .unwrap_or(0);
        self.peak.fetch_max(peak.into(), Relaxed);
    }
}

// Only the UI owns a strong reference between packets. Never queue or save PCM.
fn preview(key: &Source, weak: &std::sync::Weak<Mic>) -> AudioResult<()> {
    let device = endpoint(key)?;
    let id = device.get_id()?;
    let mut client = device.get_iaudioclient()?;
    let format = WaveFormat::new(16, 16, SampleType::Int, RATE as usize, 2, None);
    client.initialize_client(
        &format,
        Direction::Capture,
        StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: 1_000_000,
        },
        None,
    )?;
    let mut data = vec![0; client.get_buffer_size()? as usize * 4];
    let reader = client.get_audiocaptureclient()?;
    if weak.strong_count() == 0 {
        return Ok(());
    }
    client.start_stream()?;
    let mut check = Instant::now();
    let mut last = check;
    while weak.strong_count() > 0 {
        if check.elapsed() >= Duration::from_secs(1) {
            if endpoint(key)?.get_id()? != id {
                return Err("Microphone changed. Restart preview.".into());
            }
            if last.elapsed() > Duration::from_secs(3) {
                return Err("Microphone stopped sending audio".into());
            }
            check = Instant::now();
        }
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            let Some(state) = weak.upgrade() else { break };
            let (frames, info) = reader.read_from_device(&mut data)?;
            if frames == 0 {
                break;
            }
            last = Instant::now();
            if !info.flags.silent {
                state.observe(&data[..frames as usize * 4]);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    client.stop_stream()?;
    Ok(())
}

#[test]
fn synthetic_mic_peaks_reset_after_read() {
    let mic = Mic::default();
    mic.observe(&[0, 64, 0, 128]);
    mic.observe(&[0, 32]);
    assert_eq!(mic.read().unwrap(), 1.);
    assert_eq!(mic.read().unwrap(), 0.);
}
