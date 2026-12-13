pub(crate) mod library;
use crate::{
    export::{ExportFile, Format},
    session::{self, RATE, Status},
    windows,
};
use serde::{Deserialize, Serialize};
#[cfg(test)]
mod tests;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Relaxed, Release},
        },
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    Input(Option<String>),
    Output(Option<String>),
    Discord,
    Firefox,
    Chrome,
    Spotify,
    App(String),
}

impl Source {
    pub fn featured(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "discord.exe" => Some(Self::Discord),
            "firefox.exe" => Some(Self::Firefox),
            "chrome.exe" => Some(Self::Chrome),
            "spotify.exe" => Some(Self::Spotify),
            _ => None,
        }
    }
    pub fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::App(a), Self::App(b)) => a.eq_ignore_ascii_case(b),
            (Self::App(path), key) | (key, Self::App(path)) => {
                Self::featured(path.rsplit('\\').next().unwrap_or_default()).as_ref() == Some(key)
            }
            _ => self == other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub source: Source,
    pub label: String,
    pub gain: u32,
    pub muted: bool,
}
impl Track {
    // Older settings and discovered sources include type prefixes in their labels.
    pub fn display_name(&self) -> &str {
        let label = self.label.as_str();
        match self.source {
            Source::Input(_) => label.strip_prefix("Input — ").unwrap_or(label),
            Source::Output(_) => label,
            _ => {
                let name = label.strip_prefix("App — ").unwrap_or(label);
                match name.rsplit_once('.') {
                    Some((stem, ext)) if !stem.is_empty() && ext.eq_ignore_ascii_case("exe") => {
                        stem
                    }
                    _ => name,
                }
            }
        }
    }

    pub fn new(source: Source, label: impl Into<String>) -> Self {
        Self {
            source,
            label: label.into(),
            gain: 100,
            muted: false,
        }
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaAction {
    #[default]
    Off,
    Mark,
    Split,
}

fn media_action<'de, D: serde::Deserializer<'de>>(d: D) -> Result<MediaAction, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Legacy(bool),
        Current(MediaAction),
    }
    Ok(match Saved::deserialize(d)? {
        Saved::Legacy(true) => MediaAction::Mark,
        Saved::Legacy(false) => MediaAction::Off,
        Saved::Current(action) => action,
    })
}

fn checks_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "checks_enabled")]
    pub auto_updates: bool,
    #[serde(default = "checks_enabled")]
    pub cleanup_reminders: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::transcription::Config::disabled"
    )]
    pub transcription: crate::transcription::Config,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_version: Option<String>,
    #[serde(default)]
    pub theme: crate::theme::Theme,
    #[serde(default)]
    pub show_mark: bool,
    #[serde(default, alias = "media_markers", deserialize_with = "media_action")]
    pub media_action: MediaAction,
    #[serde(default)]
    pub onboarding_done: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorites: Vec<Track>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<Track>,
    pub folder: PathBuf,
    pub tracks: Vec<Track>,
    pub keep: bool,
    pub track_format: Format,
    pub mix_format: Format,
    pub kbps: u16,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Default::default(),
            auto_updates: true,
            cleanup_reminders: true,
            transcription: Default::default(),
            skipped_version: None,
            last_seen_version: None,
            show_mark: false,
            folder: PathBuf::from("Recordings"),
            media_action: MediaAction::Off,
            onboarding_done: false,
            favorites: vec![],
            recent: vec![],
            tracks: vec![Track::new(Source::Input(None), "Default microphone")],
            keep: true,
            track_format: Format::Flac,
            mix_format: Format::Mp3,
            kbps: 192,
        }
    }
}
pub const MAX_TRACKS: usize = 32;

impl Settings {
    pub fn media_source(&self) -> Option<&Source> {
        let [track] = self.tracks.as_slice() else {
            return None;
        };
        match &track.source {
            Source::Input(_) | Source::Output(_) => None,
            source => Some(source),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_tracks(false)
    }
    fn validate_tracks(&self, session: bool) -> Result<(), String> {
        if self.folder.as_os_str().is_empty()
            || (!self.folder.is_absolute()
                && (self.folder.has_root()
                    || matches!(
                        self.folder.components().next(),
                        Some(std::path::Component::Prefix(_))
                    )))
        {
            return Err("Choose a relative folder or a complete absolute path".into());
        }
        if self.tracks.len() > MAX_TRACKS {
            return Err("Choose up to 32 sources".into());
        }
        if ![64, 96, 128, 160, 192, 224, 256, 320].contains(&self.kbps) {
            return Err("Invalid bitrate".into());
        }
        for (i, t) in self.tracks.iter().enumerate() {
            if !session
                && self.tracks[..i]
                    .iter()
                    .any(|other| other.source == t.source)
            {
                return Err("Duplicate source".into());
            }
        }
        Ok(())
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        atomic_json(path, self)
    }
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = File::create(&temp)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}

#[derive(Default, Clone)]
struct Position {
    last: u64,
    skipped: u64,
    boundary: u64,
    paused: bool,
    sleeps: u64,
}
impl Position {
    fn advance(&mut self, now: u64) -> u64 {
        let now = now.max(self.last);
        let delta = now - self.last;
        if delta > 20_000_000 {
            self.sleeps += 1;
            self.boundary = now;
        }
        if self.paused || delta > 20_000_000 {
            self.skipped += delta;
        }
        self.last = now;
        now - self.skipped
    }
    fn pause(&mut self, now: u64) -> u64 {
        let ticks = self.advance(now);
        self.paused = !self.paused;
        self.boundary = self.last;
        ticks
    }
}
#[derive(Default)]
pub struct Clock {
    #[cfg(test)]
    pub fixed_ticks: OnceLock<u64>,
    pub start: OnceLock<Instant>,
    state: Mutex<Position>,
}
impl Clock {
    fn ticks(&self) -> u64 {
        #[cfg(test)]
        if let Some(ticks) = self.fixed_ticks.get() {
            return *ticks;
        }
        self.start
            .get()
            .map_or(0, |t| t.elapsed().as_nanos() as u64 / 100)
    }
    pub fn frames(&self) -> u64 {
        self.state.lock().unwrap().advance(self.ticks()) * RATE / 10_000_000
    }
    pub fn packet(&self, ticks: u64) -> Option<u64> {
        let mut p = self.state.lock().unwrap();
        p.advance(self.ticks());
        if p.paused || ticks < p.boundary {
            None
        } else {
            Some(ticks.saturating_sub(p.skipped))
        }
    }
    pub fn paused(&self) -> bool {
        self.state.lock().unwrap().paused
    }
    pub fn sleeps(&self) -> u64 {
        self.state.lock().unwrap().sleeps
    }
}

pub struct Live {
    pub directory: OnceLock<PathBuf>,
    split: bool,
    media: Mutex<MediaBaseline>,
    pub flags: session::History,
    pub clock: Arc<Clock>,
    pub stop: Arc<AtomicBool>,
    discard: AtomicBool,
    // Stable, append-only file order. The UI only sees slots without a cutoff.
    slots: Mutex<Vec<(Track, Arc<Status>)>>,
    events: mpsc::SyncSender<Event>,
    pub markers: std::sync::atomic::AtomicU64,
}
#[derive(Default)]
struct MediaBaseline {
    identity: Option<String>,
    can_name_start: bool,
}

type Event = (u64, &'static str, Option<String>);
type Events = mpsc::Receiver<Event>;
impl Live {
    pub fn new(options: &Settings) -> (Arc<Self>, Events) {
        let stop = Arc::new(AtomicBool::new(false));
        let clock = Arc::<Clock>::default();
        let slots = options
            .tracks
            .iter()
            .map(|t| (t.clone(), Self::status(t, &stop, &clock, 0)))
            .collect();
        let (events, rx) = mpsc::sync_channel(256);
        (
            Arc::new(Self {
                directory: OnceLock::new(),
                media: Mutex::new(MediaBaseline {
                    identity: None,
                    can_name_start: options.media_source().is_some(),
                }),
                split: options.media_action == MediaAction::Split,
                flags: session::History::default(),
                clock,
                stop,
                discard: AtomicBool::new(false),
                slots: Mutex::new(slots),
                events,
                markers: Default::default(),
            }),
            rx,
        )
    }
    fn status(
        track: &Track,
        stop: &Arc<AtomicBool>,
        clock: &Arc<Clock>,
        added: u64,
    ) -> Arc<Status> {
        let s = Status {
            stop: stop.clone(),
            clock: Some(clock.clone()),
            added,
            ..Default::default()
        };
        s.controls.gain.store(track.gain, Relaxed);
        s.controls.muted.store(track.muted, Relaxed);
        Arc::new(s)
    }

    pub fn statuses(&self) -> Vec<Arc<Status>> {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| s.removed.get().is_none())
            .map(|(_, s)| s.clone())
            .collect()
    }

    // Display order can change while capture slots stay in session file order.
    pub fn statuses_for(&self, tracks: &[Track]) -> Vec<Option<Arc<Status>>> {
        let slots = self.slots.lock().unwrap();
        tracks
            .iter()
            .map(|track| {
                slots
                    .iter()
                    .find(|(t, s)| t.source == track.source && s.removed.get().is_none())
                    .map(|(_, s)| s.clone())
            })
            .collect()
    }

    pub fn session_tracks(&self) -> Vec<(Track, Arc<Status>)> {
        self.slots.lock().unwrap().clone()
    }

    pub fn discard(&self) {
        self.discard.store(true, Release);
        self.stop.store(true, Release);
    }

    pub fn editable(&self) -> bool {
        !self.stop.load(Relaxed)
    }

    pub fn add(&self, track: &Track) -> Result<(), String> {
        let mut slots = self.slots.lock().unwrap();
        if !self.editable() {
            return Err("Recording is ending".into());
        }
        if slots.len() >= MAX_TRACKS {
            return Err("This session has reached its 32-track limit.".into());
        }
        if slots
            .iter()
            .any(|(t, s)| s.removed.get().is_none() && t.source.overlaps(&track.source))
        {
            return Err("Source already active".into());
        }
        let status = Self::status(track, &self.stop, &self.clock, self.clock.frames());
        slots.push((track.clone(), status));
        *self.media.lock().unwrap() = MediaBaseline::default();
        Ok(())
    }

    pub fn remove(&self, source: &Source) -> Result<(), String> {
        let slots = self.slots.lock().unwrap();
        if !self.editable() {
            return Err("Recording is ending".into());
        }
        let (_, status) = slots
            .iter()
            .find(|(t, s)| &t.source == source && s.removed.get().is_none())
            .ok_or("Source is no longer active")?;
        status
            .removed
            .set(self.clock.frames())
            .map_err(|_| "Source already removed".to_string())?;
        *self.media.lock().unwrap() = MediaBaseline::default();
        Ok(())
    }

    pub fn mark(&self) -> Result<(), String> {
        self.marker("marker", None)
    }

    pub fn observe_media(&self, identity: &str) -> Result<(), String> {
        if self.stop.load(Relaxed) || self.clock.paused() {
            return Ok(());
        }
        let mut media = self.media.lock().unwrap();
        if media.identity.as_deref() == Some(identity) {
            return Ok(());
        }
        let title = self
            .split
            .then(|| safe_title(identity.split('\0').next().unwrap_or_default()));
        if media.identity.is_some() {
            self.marker("media_marker", title)?;
        } else if media.can_name_start && title.is_some() {
            self.events
                .try_send((0, "media_start", title))
                .map_err(|_| "Unable to queue media title")?;
        }
        media.identity = Some(identity.to_owned());
        Ok(())
    }

    fn marker(&self, kind: &'static str, title: Option<String>) -> Result<(), String> {
        let frame = self.clock.frames();
        self.events
            .try_send((frame, kind, title))
            .map_err(|_| "Unable to queue marker")?;
        self.flags.push(frame, 1);
        self.markers.fetch_add(1, Relaxed);
        Ok(())
    }
    pub fn pause(&self) -> Result<(), String> {
        let mut state = self.clock.state.lock().unwrap();
        let mut next = state.clone();
        let frame = next.pause(self.clock.ticks()) * RATE / 10_000_000;
        self.events
            .try_send((frame, if next.paused { "pause" } else { "resume" }, None))
            .map_err(|_| "Unable to log pause")?;
        *state = next;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Span {
    start: u64,
    end: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    #[serde(default)]
    spans: Vec<Span>,
    options: Settings,
    frames: u64,
    complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published: Option<Published>,
}

// Committed with the completion flag. The recovery journal can be truncated
// and is never authoritative for deleting exported files.
#[derive(Serialize, Deserialize)]
struct Published {
    child: Option<String>,
    tracks: Vec<Output>,
    mixes: Vec<Output>,
}

#[derive(Serialize, Deserialize)]
struct Output {
    name: String,
    bytes: u64,
    modified: u64,
}

impl Output {
    fn record(path: &Path) -> io::Result<Self> {
        use std::os::windows::fs::MetadataExt;
        let meta = fs::metadata(path)?;
        Ok(Self {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            bytes: meta.len(),
            modified: meta.last_write_time(),
        })
    }
}

fn lock(dir: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("session.lock"))?;
    file.try_lock()
        .map_err(|_| io::Error::other("Session is already recording or recovering"))?;
    Ok(file)
}
fn raw(dir: &Path, i: usize) -> PathBuf {
    dir.join(format!("source-{:02}.pcm", i + 1))
}
pub(crate) fn check_space(bytes: u64) -> io::Result<()> {
    if bytes < 256 * 1024 * 1024 {
        Err(io::Error::other(
            "Insufficient space to preserve 256 MiB of free disk space",
        ))
    } else {
        Ok(())
    }
}
// Keep the session locked from the first PCM write through final publication,
// including any time spent waiting behind another export.
pub struct Recording {
    pub dir: PathBuf,
    manifest: Manifest,
    _guard: File,
    recovery: Option<MissingTracks>,
}

#[derive(Debug)]
pub struct Saved {
    pub path: PathBuf,
    pub warning: Option<String>,
}

impl Recording {
    pub fn export(mut self) -> Result<Saved, String> {
        let result = windows::free_space(&self.dir)
            .and_then(check_space)
            .and_then(|_| finish(&self.dir, &mut self.manifest, self.recovery.as_ref()));
        result.map_err(|e| {
            if self.recovery.is_some() {
                format!("Recovery failed in {} ({e})", self.dir.display())
            } else {
                session_error(&self.dir, self.manifest.frames, "export", e)
            }
        })
    }
}

pub fn record(
    options: Settings,
    live: Arc<Live>,
    events: Events,
) -> Result<Option<Recording>, String> {
    capture(
        options,
        live,
        events,
        windows::capture_source,
        windows::free_space,
    )
}
pub(crate) type Backend = fn(&mut session::Capture, Source) -> Result<(), String>;
#[cfg(test)]
fn run(
    options: Settings,
    live: Arc<Live>,
    events: Events,
    backend: Backend,
    space: fn(&Path) -> io::Result<u64>,
) -> Result<PathBuf, String> {
    capture(options, live, events, backend, space)?
        .expect("test capture was discarded")
        .export()
        .map(|saved| saved.path)
}

pub(crate) fn capture(
    options: Settings,
    live: Arc<Live>,
    events: Events,
    backend: Backend,
    space: fn(&Path) -> io::Result<u64>,
) -> Result<Option<Recording>, String> {
    options.validate()?;
    if options.tracks.is_empty() || !options.folder.is_absolute() {
        return Err("Choose a source and a valid recording folder".into());
    }
    let dir = session::reserve(&options.folder).map_err(|e| e.to_string())?;
    let _guard = lock(&dir).map_err(|e| e.to_string())?;
    let mut manifest = Manifest {
        spans: Vec::new(),
        options,
        frames: 0,
        complete: false,
        published: None,
    };
    let mut journal_created = false;
    let result = (|| -> io::Result<()> {
        check_space(space(&dir)?)?;
        atomic_json(&dir.join("session.json"), &manifest)?;
        let _ = live.directory.set(dir.clone());
        let mut log = File::create_new(dir.join("events.jsonl"))?;
        journal_created = true;
        let epoch = Instant::now();
        live.clock.start.set(epoch).unwrap();
        thread::scope(|scope| -> io::Result<()> {
            let mut jobs = Vec::new();
            let mut failure = None;
            let mut statuses: Vec<Arc<Status>> = Vec::new();
            let mut previous = Vec::new();
            let mut sleeps = 0;
            let mut checkpoint = Instant::now();
            let monitor = (|| -> io::Result<()> {
                loop {
                    // Take only new slots under the lock. Disk I/O never blocks the UI.
                    let (added, stopping) = {
                        let slots = live.slots.lock().unwrap();
                        (slots[statuses.len()..].to_vec(), live.stop.load(Acquire))
                    };
                    manifest.frames = live.clock.frames();
                    let mut changed = !added.is_empty();
                    let mut pending_writers = Vec::new();
                    for (track, status) in added {
                        let i = statuses.len();
                        let path = raw(&dir, i);
                        let file = File::create_new(&path)?;
                        if i == manifest.options.tracks.len() {
                            manifest.options.tracks.push(track.clone());
                        }
                        manifest.spans.push(Span {
                            start: status.added,
                            end: None,
                        });
                        status.epoch.set(epoch).unwrap();
                        statuses.push(status.clone());
                        previous.push(String::new());
                        pending_writers.push((i, file, path, status, track.source));
                    }
                    for (span, status) in manifest.spans.iter_mut().zip(&statuses) {
                        if span.end.is_none()
                            && let Some(&end) = status.removed.get()
                        {
                            span.end = Some(end);
                            changed = true;
                        }
                    }
                    if changed {
                        manifest.frames = live.clock.frames();
                        atomic_json(&dir.join("session.json"), &manifest)?;
                    }
                    // Publish the file index and offset before the first sample can be written.
                    for (i, file, path, status, source) in pending_writers {
                        jobs.push(
                            thread::Builder::new()
                                .name(format!("writer-{i}"))
                                .spawn_scoped(scope, move || {
                                    if status.removed.get().is_some() {
                                        return Ok(());
                                    }
                                    session::capture_file(file, &path, status, move |capture| {
                                        backend(capture, source)
                                    })
                                })?,
                        );
                    }
                    while let Ok((frame, event, title)) = events.try_recv() {
                        let mut entry = serde_json::json!({"frame":frame,"event":event});
                        if let Some(title) = title {
                            entry["title"] = title.into();
                        }
                        writeln!(log, "{entry}")?;
                        log.sync_data()?;
                    }
                    let count = live.clock.sleeps();
                    if count != sleeps {
                        sleeps = count;
                        writeln!(
                            log,
                            "{}",
                            serde_json::json!({"frame":manifest.frames,"event":"sleep or scheduling gap excluded"})
                        )?;
                    }
                    for (i, prev) in previous.iter_mut().enumerate() {
                        let s = &statuses[i];
                        let detail = serde_json::json!({
                            "source":i+1,
                            "added":s.added, "removed":s.removed.get(),
                            "state":*s.message.lock().unwrap(),
                            "overruns":s.overruns.load(Relaxed),
                            "connections":s.connections.load(Relaxed),
                            "gain":s.controls.gain.load(Relaxed),
                            "mute":s.controls.muted.load(Relaxed)
                        });
                        let current = detail.to_string();
                        if current != *prev {
                            writeln!(
                                log,
                                "{}",
                                serde_json::json!({"frame":manifest.frames,"detail":detail})
                            )?;
                            *prev = current;
                        }
                    }
                    if stopping {
                        break;
                    }
                    if checkpoint.elapsed() >= Duration::from_secs(2) {
                        check_space(space(&dir)?)?;
                        log.sync_data()?;
                        atomic_json(&dir.join("session.json"), &manifest)?;
                        checkpoint = Instant::now();
                    }
                    thread::sleep(Duration::from_millis(40));
                }
                Ok(())
            })();
            live.stop.store(true, Relaxed);
            for job in jobs {
                if let Err(e) = job.join().unwrap_or_else(|_| Err("Writer panicked".into())) {
                    failure = Some(io::Error::other(e));
                }
            }
            // Keep the timeline accepting buffered packets until every backend drains.
            live.clock.state.lock().unwrap().paused = true;
            monitor?;
            if let Some(err) = failure {
                return Err(err);
            }
            log.sync_all()
        })?;
        if live.discard.load(Relaxed) {
            return Ok(());
        }
        if live
            .slots
            .lock()
            .unwrap()
            .iter()
            .all(|(_, s)| s.connections.load(Relaxed) == 0)
        {
            return Err(io::Error::other("No source connected"));
        }
        check_space(space(&dir)?)?;
        atomic_json(&dir.join("session.json"), &manifest)
    })();
    // Even on capture failure the scoped writers have joined. Explicit discard
    // takes precedence over retaining failed sessions for recovery.
    if live.discard.load(Acquire) {
        discard_session(&dir, _guard, manifest.spans.len(), journal_created)?;
        return Ok(None);
    }
    result.map_err(|e| session_error(&dir, manifest.frames, "capture", e))?;
    Ok(Some(Recording {
        dir,
        manifest,
        _guard,
        recovery: None,
    }))
}

fn discard_session(
    dir: &Path,
    guard: File,
    tracks: usize,
    journal_created: bool,
) -> Result<(), String> {
    // Only remove files owned by this capture. A locked file must not prevent
    // removal of the other audio or the media journal.
    let mut failures = Vec::new();
    let mut remove = |path: PathBuf| {
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != io::ErrorKind::NotFound
        {
            failures.push(format!("{} ({error})", path.display()));
        }
    };
    for i in 0..tracks {
        remove(raw(dir, i));
    }
    if journal_created {
        remove(dir.join("events.jsonl"));
    }
    remove(dir.join("session.json"));
    drop(guard);
    remove(dir.join("session.lock"));
    if let Err(error) = fs::remove_dir(dir)
        && !matches!(
            error.kind(),
            io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
        )
    {
        failures.push(format!("{} ({error})", dir.display()));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Recording discard incomplete. Could not remove {}",
            failures.join(", ")
        ))
    }
}

fn session_error(dir: &Path, frames: u64, stage: &str, e: io::Error) -> String {
    if let Ok(mut log) = File::options().append(true).open(dir.join("events.jsonl")) {
        let _ = writeln!(
            log,
            "{}",
            serde_json::json!({"event":"failure","stage":stage,"error":e.to_string(),"frame":frames})
        );
    }
    format!("{e}\nSession folder: {}", dir.display())
}

type MissingTracks = std::collections::BTreeMap<usize, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub dir: PathBuf,
    pub missing: MissingTracks,
}

#[derive(Default)]
pub struct RecoveryList {
    pub ready: Vec<Recovery>,
    pub blocked: Vec<String>,
}

#[cfg(test)]
pub fn pending(root: &Path) -> Vec<PathBuf> {
    scan_recovery(root, vec![])
        .ready
        .into_iter()
        .map(|r| r.dir)
        .collect()
}

const PREFIXES: [&str; 3] = ["DUMMY-rec-", "DUMMY-REC-", "AbNaW-"];

pub fn scan_recovery(root: &Path, mut candidates: Vec<PathBuf>) -> RecoveryList {
    if let Ok(entries) = fs::read_dir(root) {
        for item in entries.flatten() {
            let name = item.file_name();
            if PREFIXES
                .iter()
                .any(|prefix| name.to_string_lossy().starts_with(prefix))
            {
                candidates.push(item.path());
            }
        }
    }
    candidates.sort_by(|a, b| b.cmp(a));
    candidates.dedup();
    let mut list = RecoveryList::default();
    for path in candidates {
        let Ok(m) = load_manifest(&path) else {
            continue;
        };
        if m.complete {
            continue;
        }
        let Ok(_guard) = lock(&path) else { continue };
        let mut audio = false;
        let mut missing = MissingTracks::new();
        let mut unreadable = Vec::new();
        for (i, track) in m.options.tracks.iter().enumerate() {
            let file = raw(&path, i);
            match File::open(&file).and_then(|f| f.metadata()) {
                Ok(info) if info.is_file() => audio |= info.len() >= 4,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    missing.insert(i, track.display_name().to_owned());
                }
                _ => unreadable.push(file.file_name().unwrap().to_string_lossy().into_owned()),
            }
        }
        if audio {
            if unreadable.is_empty() {
                list.ready.push(Recovery { dir: path, missing });
            } else {
                list.blocked.push(format!(
                    "Recovery cannot read files in {} · {}",
                    path.display(),
                    unreadable.join(", ")
                ));
            }
        }
    }
    list
}

fn load_manifest(dir: &Path) -> io::Result<Manifest> {
    let file = File::open(dir.join("session.json"))?;
    let m: Manifest = serde_json::from_reader(file.take(16 * 1024 * 1024))?;
    if !m.spans.is_empty()
        && (m.spans.len() != m.options.tracks.len()
            || m.spans
                .iter()
                .any(|s| s.start > m.frames || s.end.is_some_and(|end| end < s.start)))
    {
        return Err(io::Error::other("Incomplete source timing data"));
    }
    m.options
        .validate_tracks(!m.spans.is_empty())
        .map_err(io::Error::other)?;
    if m.options.tracks.is_empty() {
        return Err(io::Error::other("Missing source list"));
    }
    Ok(m)
}

#[cfg(test)]
pub fn recover(dir: &Path) -> Result<PathBuf, String> {
    prepare_recovery(Recovery {
        dir: dir.to_owned(),
        missing: MissingTracks::new(),
    })?
    .export()
    .map(|saved| saved.path)
}

pub fn prepare_recovery(plan: Recovery) -> Result<Recording, String> {
    let dir = &plan.dir;
    recover_inner(dir, plan.missing)
        .map_err(|e| format!("Recovery failed in {} ({e})", dir.display()))
}
fn recover_inner(dir: &Path, missing: MissingTracks) -> io::Result<Recording> {
    let _guard = lock(dir)?;
    let manifest = load_manifest(dir)?;
    if manifest.complete {
        return Err(io::Error::other("Already exported"));
    }
    check_space(windows::free_space(dir)?)?;
    Ok(Recording {
        dir: dir.to_owned(),
        manifest,
        _guard,
        recovery: Some(missing),
    })
}

fn safe_title(title: &str) -> String {
    title
        .chars()
        .take(100)
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches([' ', '.'])
        .to_owned()
}

fn boundaries(dir: &Path, m: &Manifest) -> io::Result<std::collections::BTreeMap<u64, String>> {
    use std::io::BufRead;
    let mut points =
        std::collections::BTreeMap::from([(0, String::new()), (m.frames, String::new())]);
    if m.options.media_action == MediaAction::Split
        && (m.options.media_source().is_some() || !m.spans.is_empty())
    {
        let mut log = io::BufReader::new(File::open(dir.join("events.jsonl"))?);
        let mut line = Vec::new();
        loop {
            line.clear();
            if log.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            // A crash can split a UTF-8 character. Ignore malformed records,
            // while still propagating actual read failures from read_until.
            let Ok(event) = serde_json::from_slice::<serde_json::Value>(&line) else {
                continue;
            };
            if let Some(frame) = event["frame"].as_u64()
                && ((event["event"] == "media_marker" && frame > 0)
                    || (event["event"] == "media_start" && frame == 0))
                && frame < m.frames
            {
                points.insert(
                    frame,
                    safe_title(event["title"].as_str().unwrap_or_default()),
                );
            }
        }
    }
    Ok(points)
}

// Only arm the guard after create_new succeeds. A pre-existing file never
// belongs to this export and must survive every error path.
struct Scratch(PathBuf);
impl Scratch {
    fn create(path: PathBuf) -> io::Result<(Self, File)> {
        let file = File::create_new(&path)?;
        Ok((Self(path), file))
    }
    fn remove(mut self) -> io::Result<()> {
        fs::remove_file(&self.0)?;
        self.0.clear();
        Ok(())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

fn track_stem(i: usize, track: &Track) -> String {
    let label: String = track
        .label
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == ' ')
        .take(48)
        .collect();
    format!("{:02}-{}", i + 1, label.trim())
}

fn split_stem(index: usize, title: &str) -> String {
    if title.is_empty() {
        format!("mix-{:03}", index + 1)
    } else {
        format!("{:03} - {title}", index + 1)
    }
}

fn finish(dir: &Path, m: &mut Manifest, approved: Option<&MissingTracks>) -> io::Result<Saved> {
    let recovery = approved.is_some();
    let mut silent = vec![false; m.options.tracks.len()];
    let mut readers = Vec::new();
    let mut longest = 0;
    for (i, track) in m.options.tracks.iter().enumerate() {
        let source = raw(dir, i);
        // Recheck under the session lock. Use any restored audio, and never
        // silence a different track that disappeared after confirmation.
        let file = match File::open(&source) {
            Ok(file) => file,
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && approved
                        .and_then(|tracks| tracks.get(&i))
                        .map(String::as_str)
                        == Some(track.display_name()) =>
            {
                silent[i] = true;
                continue;
            }
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("Cannot open {} ({e})", source.display()),
                ));
            }
        };
        let span = m.spans.get(i);
        let start = span.map_or(0, |s| s.start);
        let available = span
            .and_then(|s| s.end)
            .unwrap_or(u64::MAX)
            .saturating_sub(start);
        let n = (file.metadata()?.len() / 4).min(available);
        if n > 0 {
            longest = longest.max(start + n);
        }
        readers.push((io::BufReader::new(file), start, n));
    }
    if longest == 0 && (recovery || m.frames == 0) {
        return Err(io::Error::other("No complete PCM frames"));
    }
    m.frames = m.frames.max(longest);
    let points = boundaries(dir, m)?;
    // Reserve space for the mix scratch before starting any long export.
    let scratch = m
        .frames
        .checked_mul(4)
        .ok_or_else(|| io::Error::other("Invalid frame count"))?;
    check_space(windows::free_space(dir)?.saturating_sub(scratch))?;
    atomic_json(&dir.join("session.json"), m)?;
    let dest = if recovery {
        session::reserve(dir)?
    } else {
        dir.to_owned()
    };
    let (mix, file) = Scratch::create(dest.join("mix.pcm"))?;
    let mut output = io::BufWriter::new(ExportFile::new(file, &dest));
    let mut buf = [0; 16384];
    let mut sums = [0i32; 8192];
    // Change the averaging divisor only at membership boundaries. Silent and
    // muted tracks still count while selected, exactly as in the live meter.
    let mut changes = std::collections::BTreeMap::<u64, i32>::new();
    for span in &m.spans {
        *changes.entry(span.start).or_default() += 1;
        if let Some(end) = span.end {
            *changes.entry(end).or_default() -= 1;
        }
    }
    let mut count = if m.spans.is_empty() {
        m.options.tracks.len() as i32
    } else {
        0
    };
    let mut left = m.frames;
    while left > 0 {
        let frame = m.frames - left;
        count += changes.remove(&frame).unwrap_or_default();
        let next = changes.first_key_value().map_or(m.frames, |(&t, _)| t);
        let n = left.min(4096).min(next - frame);
        sums.fill(0);
        for (input, start, remaining) in &mut readers {
            if frame < *start || *remaining == 0 {
                continue;
            }
            let frames = n.min(*remaining);
            *remaining -= frames;
            let samples = &mut buf[..frames as usize * 4];
            input.read_exact(samples)?;
            for (sum, b) in sums.iter_mut().zip(samples.as_chunks::<2>().0) {
                *sum += i16::from_le_bytes(*b) as i32;
            }
        }
        for (sum, b) in sums.iter().zip(buf.as_chunks_mut::<2>().0) {
            *b = ((*sum / count.max(1)) as i16).to_le_bytes();
        }
        output.write_all(&buf[..n as usize * 4])?;
        left -= n;
    }
    output.flush()?;
    output.get_ref().file.sync_all()?;
    drop(output);
    drop(readers);
    let mut published = Published {
        child: recovery.then(|| dest.file_name().unwrap().to_string_lossy().into_owned()),
        tracks: Vec::new(),
        mixes: Vec::new(),
    };
    let encode = |input: &Path, stem: &str, format: Format| -> io::Result<PathBuf> {
        check_space(windows::free_space(&dest)?)?;
        let path = dest.join(format!("{stem}.{}", format.ext()));
        crate::export::publish(input, &path, |pcm, file| {
            format.write(pcm, ExportFile::new(file, &dest), m.options.kbps)
        })?;
        #[cfg(test)]
        if tests::EXIT_AFTER_TRACK.get() {
            // Simulate process loss without running any file or lock destructors.
            std::process::exit(73);
        }
        Ok(path)
    };
    if m.options.keep {
        for (i, track) in m.options.tracks.iter().enumerate() {
            let original = raw(dir, i);
            let stem = track_stem(i, track);
            let start = m.spans.get(i).map_or(0, |span| span.start).min(m.frames);
            let cutoff = m
                .spans
                .get(i)
                .and_then(|span| span.end)
                .unwrap_or(m.frames)
                .min(m.frames);
            if !silent[i]
                && start == 0
                && cutoff == m.frames
                && fs::metadata(&original)?.len() == m.frames * 4
            {
                let path = encode(&original, &stem, m.options.track_format)?;
                published.tracks.push(Output::record(&path)?);
            } else {
                check_space(windows::free_space(&dest)?.saturating_sub(m.frames * 4))?;
                let (scratch, file) = Scratch::create(dest.join("aligned.pcm"))?;
                let mut copy = ExportFile::new(file, &dest);
                if !silent[i] {
                    let mut src = File::open(&original)?;
                    copy.seek(SeekFrom::Start(start * 4))?;
                    let len = (src.metadata()?.len() / 4).min(cutoff.saturating_sub(start)) * 4;
                    if io::copy(&mut (&mut src).take(len), &mut copy)? != len {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "Truncated source audio",
                        ));
                    }
                }
                let end = copy.file.metadata()?.len();
                check_space(windows::free_space(&dest)?.saturating_sub(m.frames * 4 - end))?;
                copy.file.set_len(m.frames * 4)?;
                drop(copy);
                let path = encode(&scratch.0, &stem, m.options.track_format)?;
                published.tracks.push(Output::record(&path)?);
                scratch.remove()?;
            }
        }
    }
    let path = if points.len() == 2 && points[&0].is_empty() {
        let path = encode(&mix.0, "mix", m.options.mix_format)?;
        published.mixes.push(Output::record(&path)?);
        path
    } else {
        let format = m.options.mix_format;
        let mut saved = dest.clone();
        for (index, ((&start, title), &end)) in points.iter().zip(points.keys().skip(1)).enumerate()
        {
            check_space(windows::free_space(&dest)?)?;
            let stem = split_stem(index, title);
            let path = dest.join(format!("{stem}.{}", format.ext()));
            crate::export::publish(&mix.0, &path, |pcm, file| {
                format.write_frames(
                    pcm,
                    ExportFile::new(file, &dest),
                    m.options.kbps,
                    start..end,
                )
            })?;
            published.mixes.push(Output::record(&path)?);
            if points.len() == 2 {
                saved = path;
            }
        }
        saved
    };
    m.published = Some(published);
    m.complete = true;
    atomic_json(&dir.join("session.json"), m)?;
    // Once committed, a cleanup issue is a warning, not a failed export.
    let mut cleanup = mix.remove().err();
    if !recovery {
        for i in 0..m.options.tracks.len() {
            if let Err(e) = fs::remove_file(raw(dir, i)) {
                cleanup.get_or_insert(e);
            }
        }
    }
    Ok(Saved {
        path,
        warning: cleanup.map(|e| {
            format!(
                "Saved, but some PCM files remain in {} ({e})",
                dir.display()
            )
        }),
    })
}
