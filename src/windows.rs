use crate::session::{Capture, RATE};
use std::{
    sync::atomic::Ordering::Relaxed,
    thread,
    time::{Duration, Instant},
};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
pub mod activity;
mod discovery;
mod recordings;
pub use recordings::{open_path, recycle_folder};

pub struct NvidiaAdapter {
    pub name: String,
    pub vram: usize,
}

pub fn nvidia_adapter() -> Option<&'static NvidiaAdapter> {
    use ::windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use std::sync::OnceLock;
    static ADAPTER: OnceLock<Option<NvidiaAdapter>> = OnceLock::new();
    ADAPTER
        .get_or_init(|| {
            // DXGI also enumerates GPUs without an attached monitor on hybrid laptops.
            // SAFETY: the factory and adapters own their COM handles throughout enumeration.
            unsafe {
                let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
                for index in 0.. {
                    let adapter = factory.EnumAdapters1(index).ok()?;
                    if let Ok(desc) = adapter.GetDesc1()
                        && desc.VendorId == 0x10de
                    {
                        let name = desc
                            .Description
                            .split(|&c| c == 0)
                            .next()
                            .unwrap_or_default();
                        return Some(NvidiaAdapter {
                            name: String::from_utf16_lossy(name),
                            vram: desc.DedicatedVideoMemory,
                        });
                    }
                }
                None
            }
        })
        .as_ref()
}

/// Work area excludes the taskbar. Windows uses physical pixels, egui uses points.
pub fn work_area(outer: eframe::egui::Rect, scale: f32) -> Option<std::ops::Range<f32>> {
    use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};
    let rect = RECT {
        left: (outer.left() * scale).round() as i32,
        top: (outer.top() * scale).round() as i32,
        right: (outer.right() * scale).round() as i32,
        bottom: (outer.bottom() * scale).round() as i32,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: both structures live through these synchronous Win32 calls.
    unsafe {
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
    }
    Some(info.rcWork.top as f32 / scale..info.rcWork.bottom as f32 / scale)
}

pub fn browse_program() -> Result<Option<PathBuf>, String> {
    pick_executable(
        "Find a program on this computer",
        "Programs (*.exe)\0*.exe\0\0",
    )
}

pub fn browse_whisper() -> Result<Option<PathBuf>, String> {
    pick_executable(
        "Select Faster Whisper XXL",
        "Faster Whisper XXL\0faster-whisper-xxl.exe\0\0",
    )
}

fn pick_executable(title: &str, filter: &str) -> Result<Option<PathBuf>, String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow};
    let mut path = vec![0u16; 32768];
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: the dialog is synchronous, owned by the active UI thread, and
    // the buffers and terminated strings live across the entire call.
    unsafe {
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: GetActiveWindow(),
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            Flags: OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_EXPLORER
                | OFN_DONTADDTORECENT,
            ..Default::default()
        };
        if GetOpenFileNameW(&mut dialog) == 0 {
            let code = CommDlgExtendedError();
            return if code == 0 {
                Ok(None)
            } else {
                Err(format!("Cannot open program picker ({code:#x})"))
            };
        }
    }
    let end = path.iter().position(|c| *c == 0).unwrap_or(path.len());
    Ok(Some(PathBuf::from(OsString::from_wide(&path[..end]))))
}

pub fn recordings_dir() -> Result<std::path::PathBuf, String> {
    let root = std::env::var_os("USERPROFILE").ok_or("Cannot locate user profile")?;
    Ok(std::path::PathBuf::from(root).join("Music/AbNaW"))
}

use crate::project::{Source, Track};
use std::{
    io,
    path::{Path, PathBuf},
};

pub fn settings_path() -> Result<PathBuf, String> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Cannot find local app data")?)
            .join("AbNaW/rust-settings.json"),
    )
}

pub fn free_space(dir: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // SAFETY: NUL-terminated path and one writable result, optional counters omitted.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

fn with_com<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    wasapi::initialize_mta()
        .ok()
        .map_err(|e| format!("Cannot initialize Windows audio ({e})"))?;
    let result = run();
    // SAFETY: all COM locals in the closure have dropped on this thread.
    unsafe { wasapi::deinitialize() };
    result
}

pub type Choices = (Vec<Track>, Option<String>);

pub fn choices() -> Result<Choices, String> {
    with_com(|| {
        let mut all = vec![
            Track::new(Source::Input(None), "Default microphone"),
            Track::new(Source::Discord, "Discord"),
            Track::new(Source::Output(None), "Full output — default speakers"),
        ];
        let devices = DeviceEnumerator::new().map_err(|e| e.to_string())?;
        let default_id = devices
            .get_default_device(Direction::Capture)
            .and_then(|d| d.get_id())
            .ok();
        for direction in [Direction::Capture, Direction::Render] {
            let collection = devices
                .get_device_collection(direction)
                .map_err(|e| e.to_string())?;
            for device in (&collection).into_iter().flatten() {
                if let (Ok(id), Ok(name)) = (device.get_id(), device.get_friendlyname()) {
                    all.push(if direction == Direction::Capture {
                        Track::new(Source::Input(Some(id)), format!("Input — {name}"))
                    } else {
                        Track::new(Source::Output(Some(id)), format!("Full output — {name}"))
                    });
                }
            }
        }
        let mut paths = std::collections::BTreeSet::new();
        for target in discovery::list(None)? {
            paths.insert(target.path);
        }
        for path in paths {
            let name = path.rsplit('\\').next().unwrap_or_default();
            // Keep real Discord paths for running-app search. The main picker
            // already merges them with the always-available Discord shortcut.
            all.push(Track::new(
                Source::App(path.clone()),
                format!("App — {name}"),
            ));
        }
        Ok((all, default_id))
    })
}

pub fn capture_source(source: &mut Capture, key: Source) -> Result<(), String> {
    source.started("Stereo".into(), 2);
    with_com(|| {
        retry(
            source,
            |s| connect(s, &key),
            || thread::sleep(Duration::from_millis(350)),
        )
    })
}

pub(crate) fn retry(
    source: &mut Capture,
    mut open: impl FnMut(&mut Capture) -> AudioResult<()>,
    mut wait: impl FnMut(),
) -> Result<(), String> {
    while !source.status.stopping() {
        let result = open(source);
        source.status.connected.store(false, Relaxed);
        if source.status.stopping() {
            break;
        }
        *source.status.message.lock().unwrap() = match result {
            Ok(()) => "Waiting for source · silence".into(),
            Err(e) => format!("Retrying · silence ({e})"),
        };
        wait();
    }
    Ok(())
}

type AudioResult<T> = Result<T, Box<dyn std::error::Error>>;
fn endpoint(key: &Source) -> AudioResult<wasapi::Device> {
    let (id, direction) = match key {
        Source::Input(id) => (id, Direction::Capture),
        Source::Output(id) => (id, Direction::Render),
        _ => return Err("Expected endpoint".into()),
    };
    let devices = DeviceEnumerator::new()?;
    let device = match id {
        Some(id) => devices.get_device(id)?,
        None => devices.get_default_device(direction)?,
    };
    if device.get_direction() != direction || device.get_state()? != wasapi::DeviceState::Active {
        return Err("Selected endpoint unavailable".into());
    }
    Ok(device)
}

fn connect(source: &mut Capture, key: &Source) -> AudioResult<()> {
    match key {
        Source::App(_) | Source::Discord | Source::Chrome | Source::Firefox | Source::Spotify => {
            let Some(target) = discovery::discover(key)? else {
                return Ok(());
            };
            if !target.alive() {
                return Ok(());
            }
            let client =
                wasapi::AudioClient::new_application_loopback_client(target.process.pid, true)?;
            if !target.alive() {
                return Ok(());
            }
            pump(source, client, key, None, Some(&target))
        }
        _ => {
            let device = endpoint(key)?;
            let id = device.get_id()?;
            let client = device.get_iaudioclient()?;
            pump(
                source,
                client,
                key,
                Some((id, device.get_friendlyname()?)),
                None,
            )
        }
    }
}
// WASAPI reports QPC in 100 ns units. Align both clients to the same session Instant.
fn clock_origin(epoch: Instant) -> Option<u64> {
    let (mut count, mut frequency) = (0, 0);
    // SAFETY: both functions receive valid writable 64-bit integers.
    unsafe {
        if QueryPerformanceFrequency(&mut frequency) == 0
            || QueryPerformanceCounter(&mut count) == 0
        {
            return None;
        }
    }
    let now = (count as u128 * 10_000_000 / frequency as u128) as u64;
    now.checked_sub(epoch.elapsed().as_nanos() as u64 / 100)
}

fn pump(
    source: &mut Capture,
    mut client: wasapi::AudioClient,
    key: &Source,
    device: Option<(String, String)>,
    target: Option<&discovery::Target>,
) -> Result<(), Box<dyn std::error::Error>> {
    let channels = 2;
    let format = WaveFormat::new(16, 16, SampleType::Int, RATE as usize, channels, None);
    client.initialize_client(
        &format,
        Direction::Capture,
        StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: if target.is_some() { 0 } else { 1_000_000 },
        },
        None,
    )?;
    // Process loopback does not implement GetBufferSize reliably.
    let capacity = if target.is_some() {
        RATE as usize
    } else {
        client.get_buffer_size()? as usize
    };
    let mut data = vec![0; capacity * channels * 2];
    let reader = client.get_audiocaptureclient()?;
    if source.status.stopping() {
        return Ok(());
    }
    client.start_stream()?;
    *source.status.message.lock().unwrap() = device
        .as_ref()
        .map_or_else(|| "Connected".to_owned(), |(_, name)| name.clone());
    source.status.connected.store(true, Relaxed);
    source.status.connections.fetch_add(1, Relaxed);
    let start = *source.status.epoch.get().unwrap();
    let mut last = Instant::now();
    let origin = clock_origin(start);
    let mut first = true;
    let mut check = Instant::now();
    let sleeps = source.status.clock.as_ref().unwrap().sleeps();
    loop {
        if target.is_some_and(|t| !t.alive()) {
            return Ok(());
        }
        if check.elapsed() >= Duration::from_secs(1) {
            if source.status.clock.as_ref().unwrap().sleeps() != sleeps {
                return Ok(());
            }
            if let Some((id, _)) = &device
                && endpoint(key)?.get_id()? != *id
            {
                return Ok(());
            }
            check = Instant::now();
        }
        let stopping = source.status.stopping();
        if stopping {
            client.stop_stream()?;
        }
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            let (frames, info) = reader.read_from_device(&mut data)?;
            if frames == 0 {
                break;
            }
            last = Instant::now();
            let elapsed = start.elapsed().as_nanos() as u64 / 100;
            let fallback = elapsed.saturating_sub(frames as u64 * 10_000_000 / RATE);
            let stamp = origin
                .and_then(|base| info.timestamp.checked_sub(base))
                .filter(|t| !info.flags.timestamp_error && *t <= elapsed + 1_000_000)
                .unwrap_or(fallback);
            source.packet(
                Some(stamp),
                info.flags.data_discontinuity && !first,
                &data[..frames as usize * channels * 2],
            );
            first = false;
            if !stopping && source.status.stopping() {
                break;
            }
        }
        if stopping {
            return Ok(());
        }
        if matches!(key, Source::Input(_)) && last.elapsed() > Duration::from_secs(3) {
            return Err("No audio packets for three seconds".into());
        }
        thread::sleep(Duration::from_millis(4));
    }
}
pub mod media;
