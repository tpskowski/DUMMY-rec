//! Read-only discovery. Only explicit user actions take a session lock for changes.
use super::*;
use ::windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
};
use std::os::windows::fs::MetadataExt;

const NAME: &str = "DUMMY-rec.name.json";
fn marker_name(name: &str) -> String {
    format!("DUMMY-rec.cleaned-{}", name.split_once('-').unwrap().0)
}

#[derive(Default)]
pub struct Catalog {
    pub rows: Vec<Entry>,
    pub unreadable: usize,
    pub total: u64,
    pub premix: u64,
    pub unmixed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Audio {
    pub path: PathBuf,
    pub bytes: Option<u64>,
    pub mix: bool,
    pub transcript: bool,
    modified: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub dir: PathBuf,
    pub date: String,
    pub title: String,
    pub sources: Vec<String>,
    pub frames: u64,
    pub complete: bool,
    pub mix_error: Option<String>,
    pub audio: Vec<Audio>,
    pub cleaned_transcripts: Vec<PathBuf>,
    // A complete inventory is required before offering to recycle a folder.
    pub inventory: Option<Vec<(String, u64, u64)>>,
    pub bytes: u64,
    stamp: u64,
    premix: u64,
    unmixed: usize,
}

fn local_date(stamp: u64) -> String {
    let ft = FILETIME {
        dwLowDateTime: stamp as u32,
        dwHighDateTime: (stamp >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Both output structures are valid for the duration of the conversions.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local).is_err()
        {
            return "Unknown date".into();
        }
    }
    format!(
        "{:04}-{:02}-{:02}  {:02}:{:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
    )
}

fn plain(path: &Path, directory: bool) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_attributes()
        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
        != 0
        || meta.is_dir() != directory
    {
        return Err(io::Error::other("Unexpected file type or link"));
    }
    Ok(meta)
}

fn timestamp(dir: &Path) -> Option<u64> {
    let name = dir.file_name()?.to_str()?;
    let (stamp, suffix) = PREFIXES
        .iter()
        .find_map(|p| name.strip_prefix(p))?
        .split_once('-')?;
    suffix.parse::<u64>().ok()?;
    (stamp.len() == 13)
        .then(|| stamp.parse::<u64>().ok())
        .flatten()
        .map(|ms| (ms + 11644473600000) * 10000)
}

pub fn scan(root: &Path) -> io::Result<Catalog> {
    let mut catalog = Catalog::default();
    let dirs = match fs::read_dir(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(catalog),
        result => result?,
    };
    for item in dirs {
        let Ok(item) = item else {
            catalog.unreadable += 1;
            continue;
        };
        let name = item.file_name();
        if !PREFIXES
            .iter()
            .any(|p| name.to_string_lossy().starts_with(p))
        {
            continue;
        }
        match inspect(&item.path()) {
            Ok(row) => {
                catalog.total += row.bytes;
                catalog.premix += row.premix;
                catalog.unmixed += row.unmixed;
                catalog.rows.push(row);
            }
            Err(_) => catalog.unreadable += 1,
        }
    }
    catalog
        .rows
        .sort_unstable_by(|a, b| b.stamp.cmp(&a.stamp).then_with(|| b.dir.cmp(&a.dir)));
    Ok(catalog)
}

fn validate_outputs(m: &Manifest, published: &Published) -> io::Result<()> {
    let expected_tracks = if m.options.keep {
        m.options.tracks.len()
    } else {
        0
    };
    let ext = m.options.mix_format.ext();
    let valid = published.tracks.len() == expected_tracks
        && published.tracks.iter().enumerate().all(|(i, output)| {
            output.name
                == format!(
                    "{}.{}",
                    track_stem(i, &m.options.tracks[i]),
                    m.options.track_format.ext()
                )
        })
        && !published.mixes.is_empty()
        && published.mixes.iter().enumerate().all(|(i, output)| {
            let Some(stem) = output.name.strip_suffix(&format!(".{ext}")) else {
                return false;
            };
            (published.mixes.len() == 1 && stem == "mix")
                || stem == split_stem(i, "")
                || stem
                    .strip_prefix(&format!("{:03} - ", i + 1))
                    .is_some_and(|title| !title.is_empty() && title == safe_title(title))
        })
        && published.child.as_ref().is_none_or(|name| {
            name.starts_with("DUMMY-rec-")
                && !name.contains(['/', '\\', ':'])
                && timestamp(Path::new(name)).is_some()
        });
    if !valid {
        return Err(io::Error::other("Invalid published recording paths"));
    }
    Ok(())
}

fn legacy_outputs(
    m: &Manifest,
    points: &io::Result<std::collections::BTreeMap<u64, String>>,
) -> Vec<(String, bool)> {
    let mut names = Vec::new();
    let ext = m.options.mix_format.ext();
    if let Ok(points) = points
        && (points.len() > 2 || points.get(&0).is_some_and(|t| !t.is_empty()))
    {
        for (i, title) in points.values().take(points.len() - 1).enumerate() {
            names.push((format!("{}.{ext}", split_stem(i, title)), true));
        }
    } else {
        names.push((format!("mix.{ext}"), true));
    }
    if m.options.keep {
        for (i, t) in m.options.tracks.iter().enumerate() {
            names.push((
                format!("{}.{}", track_stem(i, t), m.options.track_format.ext()),
                false,
            ));
        }
    }
    names
}

fn title(dir: &Path) -> io::Result<Option<String>> {
    let path = dir.join(NAME);
    match plain(&path, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(_) => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Label {
                display_name: String,
            }
            let label: Label = serde_json::from_reader(File::open(path)?.take(2048))?;
            Ok(Some(label.display_name))
        }
    }
}

// Export failure is the last journal event. Older, unclassified failures
// can also be capture errors, so do not label them as failed mixes.
fn export_error(dir: &Path) -> Option<String> {
    let path = dir.join("events.jsonl");
    let len = plain(&path, false).ok()?.len();
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(len.saturating_sub(16384))).ok()?;
    let mut tail = Vec::new();
    file.take(16384).read_to_end(&mut tail).ok()?;
    let line = tail.rsplit(|b| *b == b'\n').find(|s| !s.is_empty())?;
    let event: serde_json::Value = serde_json::from_slice(line).ok()?;
    if event["event"] == "failure" && event["stage"] == "export" {
        Some(event["error"].as_str()?.to_owned())
    } else {
        None
    }
}

fn inspect(dir: &Path) -> io::Result<Entry> {
    let folder = plain(dir, true)?;
    let manifest = plain(&dir.join("session.json"), false)?;
    let m = load_manifest(dir)?;
    let stamp = timestamp(dir).unwrap_or_else(|| folder.creation_time());
    let date = local_date(stamp);
    let label = title(dir);
    let mut safe = m.complete && label.is_ok() && timestamp(dir).is_some();
    let mut files = Vec::new();
    let mut nested = Vec::new();
    let mut bytes = 0;
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        let Ok(meta) = plain(&path, false) else {
            safe = false;
            if timestamp(&path).is_some() && plain(&path, true).is_ok() {
                nested.push(path);
            }
            continue;
        };
        bytes += meta.len();
        files.push((
            item.file_name().to_string_lossy().into_owned(),
            meta.len(),
            meta.last_write_time(),
        ));
    }
    let mut audio = Vec::new();
    let mut cleaned_transcripts = Vec::new();
    let mut premix = 0;
    let mut unmixed = 0;
    if m.complete {
        let mut names = Vec::new();
        let target = if let Some(published) = &m.published {
            validate_outputs(&m, published)?;
            names.extend(
                published
                    .mixes
                    .iter()
                    .map(|o| (o.name.clone(), true, Some(o))),
            );
            names.extend(
                published
                    .tracks
                    .iter()
                    .map(|o| (o.name.clone(), false, Some(o))),
            );
            published
                .child
                .as_ref()
                .map_or_else(|| dir.to_owned(), |child| dir.join(child))
        } else {
            // Older exports have no ownership record. Guess only for playback.
            safe = false;
            names.extend(
                legacy_outputs(&m, &boundaries(dir, &m))
                    .into_iter()
                    .map(|(n, mix)| (n, mix, None)),
            );
            nested.sort_by_key(|path| timestamp(path));
            nested
                .into_iter()
                .rev()
                .find(|child| {
                    names
                        .iter()
                        .any(|(n, mix, _)| *mix && plain(&child.join(n), false).is_ok())
                })
                .unwrap_or_else(|| dir.to_owned())
        };
        let available = target == dir || plain(&target, true).is_ok();
        safe &= target == dir;
        let mut verified_outputs = m.published.is_some() && available;
        let mut expected = std::collections::HashSet::new();
        for (name, mix, record) in names {
            let path = target.join(&name);
            let result = if available {
                plain(&path, false)
            } else {
                Err(io::ErrorKind::NotFound.into())
            };
            if !mix && record.is_some() {
                let marker = marker_name(&name);
                let file = dir.join(&marker);
                match plain(&file, false) {
                    Ok(meta)
                        if available
                            && result
                                .as_ref()
                                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                            && meta.len() == name.len() as u64
                            && fs::read(&file).is_ok_and(|data| data == name.as_bytes()) =>
                    {
                        expected.insert(marker);
                        let transcript = path.with_extension("txt");
                        if plain(&transcript, false).is_ok() {
                            cleaned_transcripts.push(transcript);
                        }
                        continue;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    _ => verified_outputs = false,
                }
            }
            expected.insert(name);
            let metadata = result.ok();
            let size = metadata.as_ref().map(fs::Metadata::len);
            let modified = metadata.map(|meta| meta.last_write_time());
            verified_outputs &= record.is_some_and(|o| {
                o.bytes > 0 && size == Some(o.bytes) && modified == Some(o.modified)
            });
            if target != dir {
                bytes += size.unwrap_or(0);
            }
            audio.push(Audio {
                transcript: available && plain(&path.with_extension("txt"), false).is_ok(),
                path,
                bytes: size,
                mix,
                modified,
            });
        }
        safe &= verified_outputs
            && files.iter().all(|(name, _, _)| {
                matches!(
                    name.as_str(),
                    "session.json" | "session.lock" | "events.jsonl" | NAME
                ) || expected.contains(name)
            });
        safe &= files
            .iter()
            .any(|(n, size, _)| n == "session.lock" && *size == 0);
        let tracks = audio.iter().filter(|a| !a.mix && a.bytes.is_some());
        if m.frames == 0 || !verified_outputs {
            unmixed = tracks.count();
        } else if timestamp(dir).is_some()
            && plain(&dir.join("session.lock"), false).is_ok()
            && audio.iter().all(|a| {
                a.modified
                    .is_none_or(|time| time <= manifest.last_write_time())
            })
        {
            premix = tracks.filter_map(|a| a.bytes).sum();
        }
    } else {
        // An interrupted export may have both PCM and an encoded copy of a track.
        unmixed = m
            .options
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                let encoded = format!("{}.{}", track_stem(*i, t), m.options.track_format.ext());
                plain(&raw(dir, *i), false).is_ok()
                    || (m.options.keep && plain(&dir.join(encoded), false).is_ok())
            })
            .count();
    }
    files.sort();
    let sources: Vec<_> = m
        .options
        .tracks
        .iter()
        .map(|t| t.display_name().to_owned())
        .collect();
    let title = label
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| sources.join(" + "));
    Ok(Entry {
        dir: dir.to_owned(),
        stamp,
        premix,
        unmixed,
        date,
        title,
        sources,
        frames: m.frames,
        complete: m.complete,
        mix_error: if m.complete { None } else { export_error(dir) },
        audio,
        cleaned_transcripts,
        bytes,
        inventory: safe.then_some(files),
    })
}

pub(crate) fn verified(entry: &Entry) -> io::Result<File> {
    plain(&entry.dir, true)?;
    let path = entry.dir.join("session.lock");
    plain(&path, false)?;
    let guard = File::open(path)?;
    guard
        .try_lock()
        .map_err(|_| io::Error::other("Session is in use"))?;
    if !entry.complete || inspect(&entry.dir)? != *entry {
        return Err(io::Error::other(
            "Recording changed. Refresh and try again.",
        ));
    }
    Ok(guard)
}

pub struct Cleanup {
    entries: Vec<Entry>,
    // Windows file time, fixed when the offer is made.
    before: Option<u64>,
    pub bytes: u64,
    pub unmixed: usize,
}

impl Catalog {
    pub fn startup_plan(&self, now: std::time::SystemTime) -> Option<Cleanup> {
        if self.premix > 1 << 30 {
            return Some(self.cleanup_plan());
        }
        let cutoff = now.checked_sub(Duration::from_secs(14 * 24 * 3600))?;
        let elapsed = cutoff.duration_since(std::time::UNIX_EPOCH).ok()?;
        // FILETIME counts 100 ns ticks since 1601.
        let before = (elapsed.as_nanos() / 100 + 116444736000000000)
            .try_into()
            .ok()?;
        let mut plan = Cleanup {
            entries: Vec::new(),
            bytes: 0,
            unmixed: self.unmixed,
            before: Some(before),
        };
        for entry in self.rows.iter().filter(|r| r.premix > 0) {
            let bytes = entry
                .audio
                .iter()
                .filter(|a| a.eligible(plan.before))
                .filter_map(|a| a.bytes)
                .sum::<u64>();
            if bytes > 0 {
                plan.entries.push(entry.clone());
                plan.bytes += bytes;
            }
        }
        (plan.bytes > 0).then_some(plan)
    }

    pub fn cleanup_plan(&self) -> Cleanup {
        Cleanup {
            before: None,
            entries: self.rows.iter().filter(|r| r.premix > 0).cloned().collect(),
            bytes: self.premix,
            unmixed: self.unmixed,
        }
    }
}

impl Audio {
    fn eligible(&self, before: Option<u64>) -> bool {
        !self.mix
            && self.bytes.is_some_and(|n| n > 0)
            && before.is_none_or(|limit| self.modified.is_some_and(|time| time < limit))
    }
}

impl Cleanup {
    pub fn age_only(&self) -> bool {
        self.before.is_some()
    }

    pub fn run(self) -> io::Result<()> {
        let mut failures = Vec::new();
        for entry in self.entries {
            if let Err(error) = clean_session(&entry, self.before) {
                failures.push(format!("{} ({error})", entry.title));
            }
        }
        if let Some(first) = failures.first() {
            return Err(io::Error::other(format!(
                "Cleanup incomplete for {} sessions. First error: {first}",
                failures.len()
            )));
        }
        Ok(())
    }
}

fn clean_session(entry: &Entry, before: Option<u64>) -> io::Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
    };
    let _lock = verified(entry)?;
    if entry.premix == 0 {
        return Err(io::Error::other("No eligible tracks"));
    }
    // Pin all outputs against writes and replacement before deleting any stems.
    // A path that changes after confirmation must never redirect a deletion.
    let mut mixes = Vec::new();
    let mut tracks = Vec::new();
    for audio in &entry.audio {
        if !audio.mix && !audio.eligible(before) {
            continue;
        }
        plain(audio.path.parent().unwrap(), true)?;
        let mut options = File::options();
        options
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        if !audio.mix {
            options.access_mode(DELETE | windows_sys::Win32::Foundation::GENERIC_READ);
        }
        let file = options.open(&audio.path)?;
        let meta = file.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || Some(meta.len()) != audio.bytes
            || Some(meta.last_write_time()) != audio.modified
        {
            return Err(io::Error::other("Output changed during cleanup"));
        }
        if audio.mix {
            mixes.push(file);
        } else {
            tracks.push((file, &audio.path));
        }
    }
    for (file, path) in tracks {
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: file remains open, and the buffer is a complete disposition structure.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        drop(file);
        if path.try_exists()? {
            return Err(io::Error::other("Source deletion still pending"));
        }
        // A crash or failed deletion must never hide another missing stem.
        let name = path.file_name().unwrap().to_str().unwrap();
        let mut marker = File::create_new(entry.dir.join(marker_name(name)))?;
        marker.write_all(name.as_bytes())?;
        marker.sync_all()?;
    }
    drop(mixes);
    Ok(())
}

pub fn rename(entry: &Entry, name: &str) -> io::Result<()> {
    let _guard = verified(entry)?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(io::Error::other("Use a name between 1 and 100 characters"));
    }
    title(&entry.dir)?;
    let temp = entry.dir.join(format!("{NAME}.{}.tmp", std::process::id()));
    let mut file = File::create_new(&temp)?;
    let result = (|| {
        serde_json::to_writer(&mut file, &serde_json::json!({"display_name": name}))?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, entry.dir.join(NAME))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn recycle(entry: &Entry, send: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    if entry.inventory.is_none() {
        return Err(io::Error::other("This session is protected"));
    }
    let _guard = verified(entry)?;
    send(&entry.dir)
}

pub fn open(path: &Path, folder: bool) -> io::Result<()> {
    plain(path, folder)?;
    if !folder
        && path.extension().is_none_or(|ext| ext != "txt")
        && !Format::ALL
            .iter()
            .any(|f| path.extension().is_some_and(|ext| ext == f.ext()))
    {
        return Err(io::Error::other("Unsupported recording file"));
    }
    crate::windows::open_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{Temp, signal};

    fn session(root: &Temp, stamp: u64) -> PathBuf {
        let dir = root.0.join(format!("DUMMY-rec-{stamp}-0"));
        fs::create_dir(&dir).unwrap();
        let mut manifest = Manifest {
            options: Settings {
                folder: root.0.clone(),
                tracks: vec![Track::new(Source::Firefox, "Browser")],
                mix_format: Format::Wav,
                track_format: Format::Wav,
                media_action: MediaAction::Split,
                ..Default::default()
            },
            frames: 4800,
            spans: vec![],
            complete: false,
            published: None,
        };
        fs::write(
            dir.join("events.jsonl"),
            r#"{"event":"media_marker","frame":2400,"title":"Second"}"#,
        )
        .unwrap();
        fs::write(raw(&dir, 0), signal(4800, 2)).unwrap();
        let _guard = lock(&dir).unwrap();
        finish(&dir, &mut manifest, None).unwrap();
        dir
    }

    #[test]
    fn failed_mix_is_distinct_from_interruption_and_clears_after_recovery() {
        let root = Temp::new();
        let dir = session::reserve(&root.0).unwrap();
        let manifest = Manifest {
            options: Settings {
                folder: root.0.clone(),
                mix_format: Format::Wav,
                keep: false,
                ..Default::default()
            },
            frames: 4800,
            complete: false,
            published: None,
            spans: vec![],
        };
        atomic_json(&dir.join("session.json"), &manifest).unwrap();
        fs::write(raw(&dir, 0), signal(4800, 2)).unwrap();
        fs::write(dir.join("events.jsonl"), b"").unwrap();
        session_error(&dir, 4800, "capture", io::Error::other("device lost"));
        assert!(inspect(&dir).unwrap().mix_error.is_none());
        fs::write(dir.join("mix.wav"), b"existing output").unwrap();
        let recording = Recording {
            dir: dir.clone(),
            manifest,
            _guard: lock(&dir).unwrap(),
            recovery: None,
        };
        assert!(recording.export().is_err());
        assert!(inspect(&dir).unwrap().mix_error.is_some());
        recover(&dir).unwrap();
        assert!(inspect(&dir).unwrap().mix_error.is_none());
    }

    #[test]
    fn startup_age_check_uses_file_time_and_only_removes_old_stems() {
        let root = Temp::new();
        let old = session(&root, 1797000000000);
        let recent = session(&root, 1697000000000);
        let stem = "01-Browser.wav";
        backdate(&old, &old.join(stem));
        let boundary = fs::metadata(old.join(stem)).unwrap().modified().unwrap()
            + Duration::from_secs(14 * 86400);
        let catalog = scan(&root.0).unwrap();
        assert!(catalog.startup_plan(boundary).is_none());
        let plan = catalog
            .startup_plan(boundary + Duration::from_secs(1))
            .unwrap();
        assert!(plan.age_only());
        assert_eq!(plan.bytes, fs::metadata(old.join(stem)).unwrap().len());
        plan.run().unwrap();
        assert!(!old.join(stem).exists());
        assert!(old.join("mix-001.wav").is_file());
        assert!(recent.join(stem).is_file());
        assert!(
            scan(&root.0)
                .unwrap()
                .startup_plan(std::time::SystemTime::now())
                .is_none()
        );
    }

    #[test]
    fn startup_size_requires_strictly_more_than_one_gb() {
        let root = Temp::new();
        session(&root, 1797000000000);
        let mut catalog = scan(&root.0).unwrap();
        let now = std::time::SystemTime::now();
        catalog.premix = 1 << 30;
        assert!(catalog.startup_plan(now).is_none());
        catalog.premix += 1;
        let plan = catalog.startup_plan(now).unwrap();
        assert!(!plan.age_only());
        assert_eq!(plan.bytes, catalog.premix);
        assert_eq!(plan.entries.len(), 1);
    }

    #[test]
    fn cleanup_only_removes_confirmed_stems_with_every_mix_present() {
        let root = Temp::new();
        let ready = session(&root, 1797000000000);
        let broken = session(&root, 1797000000001);
        let pending = session(&root, 1797000000002);
        fs::remove_file(broken.join("002 - Second.wav")).unwrap();
        let mut m = load_manifest(&pending).unwrap();
        m.complete = false;
        atomic_json(&pending.join("session.json"), &m).unwrap();
        fs::write(raw(&pending, 0), b"preserve").unwrap();
        fs::write(ready.join("notes.txt"), b"keep").unwrap();
        let original = fs::read(ready.join("session.json")).unwrap();
        let mix = fs::read(ready.join("002 - Second.wav")).unwrap();
        let stem = "01-Browser.wav";
        let catalog = scan(&root.0).unwrap();
        assert_eq!(catalog.unmixed, 2);
        assert_eq!(
            catalog.premix,
            fs::metadata(ready.join(stem)).unwrap().len()
        );
        assert_eq!(
            catalog.total,
            catalog.rows.iter().map(|r| r.bytes).sum::<u64>()
        );
        let plan = catalog.cleanup_plan();
        let later = session(&root, 1797000000003);
        plan.run().unwrap();
        assert!(!ready.join(stem).exists());
        for dir in [&broken, &pending, &later] {
            assert!(dir.join(stem).exists());
        }
        assert_eq!(fs::read(raw(&pending, 0)).unwrap(), b"preserve");
        assert_eq!(fs::read(ready.join("notes.txt")).unwrap(), b"keep");
        assert_eq!(fs::read(ready.join("session.json")).unwrap(), original);
        assert_eq!(fs::read(ready.join("002 - Second.wav")).unwrap(), mix);
        let updated = inspect(&ready).unwrap();
        assert_eq!(updated.premix, 0);
        assert_eq!(updated.audio.len(), 2);
        assert!(updated.audio.iter().all(|a| a.mix && a.bytes.is_some()));
    }

    #[test]
    fn cleanup_rechecks_session_lock_and_outputs_after_confirmation() {
        let root = Temp::new();
        let dir = session(&root, 1797000000000);
        let list = scan(&root.0).unwrap();
        assert!(list.premix > 0);
        let guard = lock(&dir).unwrap();
        assert!(list.cleanup_plan().run().is_err());
        drop(guard);
        fs::write(dir.join("mix-001.wav"), []).unwrap();
        assert!(list.cleanup_plan().run().is_err());
        let rescanned = scan(&root.0).unwrap();
        assert_eq!(rescanned.premix, 0);
        assert_eq!(rescanned.unmixed, 1);
        assert!(dir.join("01-Browser.wav").exists());
        assert!(!dir.join(marker_name("01-Browser.wav")).exists());
    }

    #[test]
    fn transcripts_belong_to_individual_files_and_protect_edits() {
        let root = Temp::new();
        let dir = session(&root, 1797000000000);
        let before = inspect(&dir).unwrap();
        assert!(before.audio.iter().all(|a| !a.transcript));
        let text = dir.join("002 - Second.txt");
        fs::write(&text, "edited").unwrap();
        let source = dir.join("01-Browser.txt");
        fs::write(&source, "source edits").unwrap();
        assert!(verified(&before).is_err());
        let after = inspect(&dir).unwrap();
        assert!(after.audio[1].transcript);
        assert!(!after.audio[0].transcript);
        assert!(after.inventory.is_none());
        scan(&root.0).unwrap().cleanup_plan().run().unwrap();
        let cleaned = inspect(&dir).unwrap();
        assert!(cleaned.audio.iter().all(|a| a.mix && a.bytes.is_some()));
        assert!(cleaned.audio[1].transcript);
        assert!(cleaned.inventory.is_none());
        assert_eq!(fs::read_to_string(text).unwrap(), "edited");
        assert_eq!(fs::read_to_string(&source).unwrap(), "source edits");
        assert_eq!(cleaned.cleaned_transcripts, [source]);
    }

    #[test]
    fn newest_first_split_files_and_rename_preserve_metadata() {
        let root = Temp::new();
        let new = session(&root, 1797000000000);
        let old = session(&root, 1697000000000);
        fs::create_dir(root.0.join("DUMMY-rec-invalid")).unwrap();
        fs::create_dir(root.0.join("unrelated")).unwrap();
        let before = fs::read(new.join("session.json")).unwrap();
        let list = scan(&root.0).unwrap();
        assert_eq!(list.unreadable, 1);
        assert_eq!(list.rows.len(), 2);
        let row = &list.rows[0];
        assert_eq!(row.dir, new);
        assert_eq!(list.rows[1].dir, old);
        assert_eq!(row.frames, 4800);
        assert_eq!(row.audio.len(), 3);
        assert!(row.audio[0].path.ends_with("mix-001.wav"));
        assert!(row.audio[1].path.ends_with("002 - Second.wav"));
        assert!(row.audio[2].path.ends_with("01-Browser.wav"));
        assert!(row.audio.iter().all(|a| a.bytes.is_some()));
        assert!(row.inventory.is_some());
        assert!(rename(row, "  ").is_err());
        rename(row, "Interview 01").unwrap();
        let updated = inspect(&new).unwrap();
        assert_eq!(updated.title, "Interview 01");
        assert_eq!(updated.audio, row.audio);
        assert_eq!(fs::read(new.join("session.json")).unwrap(), before);
        assert!(recycle(row, |_| panic!("stale inventory")).is_err());
        rename(&updated, "Interview 02").unwrap();
        let current = inspect(&new).unwrap();
        assert_eq!(current.title, "Interview 02");
        let mut sent = None;
        recycle(&current, |path| {
            sent = Some(path.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, Some(new));
    }

    #[test]
    fn deletion_rechecks_locks_files_and_completion() {
        let root = Temp::new();
        let dir = session(&root, 1797000000000);
        let row = inspect(&dir).unwrap();
        let guard = lock(&dir).unwrap();
        let refuse = |e: &Entry| assert!(recycle(e, |_| panic!("protected folder")).is_err());
        refuse(&row);
        assert!(rename(&row, "Busy").is_err());
        drop(guard);
        fs::write(dir.join("private.wav"), b"untouched").unwrap();
        refuse(&row);
        refuse(&inspect(&dir).unwrap());
        assert_eq!(fs::read(dir.join("private.wav")).unwrap(), b"untouched");
        let another = session(&root, 1797000000100);
        let prior = inspect(&another).unwrap();
        fs::remove_file(&prior.audio[0].path).unwrap();
        refuse(&prior);
        let missing = inspect(&another).unwrap();
        assert_eq!(missing.audio[0].bytes, None);
        refuse(&missing);
        let mut m = load_manifest(&dir).unwrap();
        m.complete = false;
        atomic_json(&dir.join("session.json"), &m).unwrap();
        let pending = inspect(&dir).unwrap();
        assert!(pending.audio.is_empty());
        refuse(&pending);
        assert!(rename(&pending, "Interrupted").is_err());
    }

    #[test]
    fn recovered_session_groups_new_files_and_protects_originals() {
        let root = Temp::new();
        let dir = session::reserve(&root.0).unwrap();
        let m = Manifest {
            options: Settings {
                mix_format: Format::Wav,
                ..Default::default()
            },
            frames: 4800,
            spans: vec![],
            complete: false,
            published: None,
        };
        atomic_json(&dir.join("session.json"), &m).unwrap();
        fs::write(raw(&dir, 0), signal(4800, 2)).unwrap();
        fs::write(dir.join("mix.wav"), b"original").unwrap();
        let mix = recover(&dir).unwrap();
        let row = inspect(&dir).unwrap();
        assert_eq!(row.audio[0].path, mix);
        assert_eq!(row.audio[1].path.parent(), mix.parent());
        assert!(row.inventory.is_none());
        assert_eq!(fs::read(dir.join("mix.wav")).unwrap(), b"original");
    }

    fn backdate(dir: &Path, path: &Path) {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(15 * 86400))
            .unwrap();
        drop(file);
        let mut m = load_manifest(dir).unwrap();
        m.published.as_mut().unwrap().tracks[0] = Output::record(path).unwrap();
        atomic_json(&dir.join("session.json"), &m).unwrap();
    }
    fn setup(t: &Temp) -> (PathBuf, Manifest) {
        let dir = session::reserve(&t.0).unwrap();
        let mut options = Settings {
            folder: t.0.clone(),
            mix_format: Format::Wav,
            track_format: Format::Wav,
            ..Default::default()
        };
        options.tracks.push(Track::new(Source::Discord, "Discord"));
        let m = Manifest {
            options,
            spans: vec![],
            frames: 4800,
            complete: false,
            published: None,
        };
        atomic_json(&dir.join("session.json"), &m).unwrap();
        fs::write(raw(&dir, 0), signal(4800, 2)).unwrap();
        fs::write(raw(&dir, 1), signal(4800, 2)).unwrap();
        fs::write(dir.join("events.jsonl"), []).unwrap();
        drop(lock(&dir).unwrap());
        (dir, m)
    }
    #[test]
    fn moved_recovery_outputs_should_not_expose_unrelated_originals() {
        let t = Temp::new();
        let (dir, _) = setup(&t);
        fs::write(dir.join("mix.wav"), b"existing output").unwrap();
        let other = dir.join("02-Discord.wav");
        fs::write(&other, b"unrelated source").unwrap();
        let mix = recover(&dir).unwrap();
        fs::rename(mix.parent().unwrap(), t.0.join("archived")).unwrap();
        let cat = scan(&t.0).unwrap();
        assert_eq!(cat.premix, 0);
        cat.cleanup_plan().run().unwrap();
        assert!(other.exists(), "unrelated source removed");
    }
    #[test]
    fn selective_cleanup_should_not_hide_later_missing_tracks() {
        let t = Temp::new();
        let (dir, mut m) = setup(&t);
        finish(&dir, &mut m, None).unwrap();
        let old = dir.join("01-Default microphone.wav");
        backdate(&dir, &old);
        scan(&t.0)
            .unwrap()
            .startup_plan(std::time::SystemTime::now())
            .unwrap()
            .run()
            .unwrap();
        assert!(!old.exists());
        fs::rename(dir.join("02-Discord.wav"), t.0.join("moved.wav")).unwrap();
        let row = inspect(&dir).unwrap();
        assert!(row.inventory.is_none());
        assert!(
            row.audio.iter().any(|a| a.bytes.is_none()),
            "missing track hidden, recyclable={}",
            row.inventory.is_some()
        );
    }
    #[test]
    fn borrowed_child_folder_should_never_be_cleaned() {
        let t = Temp::new();
        let (dir, mut m) = setup(&t);
        let nested = session::reserve(&dir).unwrap();
        fs::write(nested.join("mix.wav"), b"other audio").unwrap();
        let unrelated = nested.join("02-Discord.wav");
        fs::write(&unrelated, b"unrelated source").unwrap();
        finish(&dir, &mut m, None).unwrap();
        scan(&t.0).unwrap().cleanup_plan().run().unwrap();
        assert!(!dir.join("02-Discord.wav").exists());
        assert!(unrelated.exists(), "unrelated nested source removed");
    }

    #[test]
    fn truncated_journal_cannot_hide_missing_split_output() {
        let t = Temp::new();
        let (dir, mut m) = setup(&t);
        m.options.tracks.truncate(1);
        fs::remove_file(raw(&dir, 1)).unwrap();
        m.options.tracks[0] = Track::new(Source::Firefox, "Browser");
        m.options.media_action = MediaAction::Split;
        let first = r#"{"frame":2400,"event":"media_marker","title":"B"}"#;
        let last = r#"{"frame":3600,"event":"media_marker","title":"C"}"#;
        fs::write(dir.join("events.jsonl"), format!("{first}\n{last}\n")).unwrap();
        finish(&dir, &mut m, None).unwrap();
        assert!(scan(&t.0).unwrap().premix > 0);
        fs::rename(dir.join("003 - C.wav"), t.0.join("missing.wav")).unwrap();
        fs::write(dir.join("events.jsonl"), format!("{first}\n{{")).unwrap();
        let cat = scan(&t.0).unwrap();
        assert_eq!(cat.premix, 0);
        cat.cleanup_plan().run().unwrap();
        assert!(dir.join("01-Browser.wav").exists());
    }

    #[test]
    fn legacy_or_invalid_inventory_cannot_authorize_deletion() {
        let t = Temp::new();
        let dir = session(&t, 1797000000000);
        let mut m = load_manifest(&dir).unwrap();
        m.published.as_mut().unwrap().child = Some("../DUMMY-rec-1797000000000-0".into());
        atomic_json(&dir.join("session.json"), &m).unwrap();
        assert!(inspect(&dir).is_err());
        m.published = None;
        atomic_json(&dir.join("session.json"), &m).unwrap();
        let row = inspect(&dir).unwrap();
        assert_eq!(row.audio.len(), 3);
        assert_eq!(row.premix, 0);
        assert!(row.inventory.is_none());
    }
}
