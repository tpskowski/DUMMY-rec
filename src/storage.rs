use crate::{
    project::{Settings, Source, Track},
    windows,
};
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

pub struct Storage {
    pub path: PathBuf,
    pub fallback: bool,
    pub installed: bool,
}

impl Storage {
    pub fn open() -> Result<(Self, Settings), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let home = exe
            .parent()
            .ok_or("Cannot locate the application directory")?;
        if home
            .join("DUMMY-rec.install")
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            let local = std::env::var_os("LOCALAPPDATA").ok_or("Cannot find local app data")?;
            return Self::installed_at(Path::new(&local), home);
        }
        Self::load(
            home,
            windows::settings_path().ok().as_deref(),
            windows::recordings_dir().ok().as_deref(),
        )
    }

    fn installed_at(local: &Path, home: &Path) -> Result<(Self, Settings), String> {
        let store = Self {
            path: local.join("DUMMY-rec/settings.json"),
            fallback: false,
            installed: true,
        };
        // The wizard supplies a first-run default only. Existing profiles always win.
        let mut defaults = Settings::default();
        if !store.path.try_exists().map_err(|e| e.to_string())? {
            let marker =
                fs::read_to_string(home.join("DUMMY-rec.install")).map_err(|e| e.to_string())?;
            if let Some(folder) = marker.trim().strip_prefix("Recordings=")
                && Path::new(folder).is_absolute()
            {
                defaults.folder = folder.into();
            }
        }
        store.read_settings(defaults, None, None, None)
    }

    fn load(
        home: &Path,
        legacy: Option<&Path>,
        old_default: Option<&Path>,
    ) -> Result<(Self, Settings), String> {
        let portable = home.join("settings.json");
        // Probe beside the executable without opening existing settings for writing.
        let probe = home.join(format!(".dummy-rec-write-{}.tmp", std::process::id()));
        let writable = File::create_new(&probe)
            .and_then(|f| {
                drop(f);
                fs::remove_file(&probe)
            })
            .is_ok()
            && !portable
                .metadata()
                .is_ok_and(|m| m.permissions().readonly());
        let path = if writable {
            portable.clone()
        } else {
            let root = legacy
                .and_then(Path::parent)
                .ok_or("Read-only installation and no local app data folder")?;
            let mut hash = DefaultHasher::new();
            home.hash(&mut hash);
            root.join("portable")
                .join(format!("{:016x}", hash.finish()))
                .join("settings.json")
        };
        let store = Self {
            path,
            fallback: !writable,
            installed: false,
        };
        store.read_settings(Settings::default(), Some(&portable), legacy, old_default)
    }

    fn read_settings(
        self,
        mut cfg: Settings,
        portable: Option<&Path>,
        legacy: Option<&Path>,
        old_default: Option<&Path>,
    ) -> Result<(Self, Settings), String> {
        let store = self;
        for candidate in [Some(store.path.as_path()), portable, legacy]
            .into_iter()
            .flatten()
        {
            let file = match File::open(candidate) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("Cannot read {} ({e})", candidate.display())),
            };
            cfg = serde_json::from_reader(file)
                .map_err(|e| format!("Invalid settings in {} ({e})", candidate.display()))?;
            if Some(candidate) == legacy && old_default == Some(cfg.folder.as_path()) {
                cfg.folder = "Recordings".into();
            }
            cfg.validate()?;
            break;
        }
        if !store.path.exists() {
            store.save(&cfg)?;
        }
        Ok((store, cfg))
    }

    pub fn save(&self, cfg: &Settings) -> Result<(), String> {
        cfg.validate()?;
        cfg.save(&self.path)
            .map_err(|e| format!("Cannot save {} ({e})", self.path.display()))
    }

    pub fn folder(&self, cfg: &Settings) -> PathBuf {
        self.path.parent().unwrap().join(&cfg.folder)
    }

    pub fn session(&self, cfg: &Settings) -> Settings {
        let mut runtime = cfg.clone();
        runtime.folder = self.folder(cfg);
        // Session manifests should contain only sources used in this recording.
        runtime.transcription = Default::default();
        runtime.favorites.clear();
        runtime.recent.clear();
        runtime
    }
}

pub fn toggle(favorites: &mut Vec<Track>, track: &Track) {
    if let Some(i) = favorites
        .iter()
        .position(|t| t.source.overlaps(&track.source))
    {
        favorites.remove(i);
    } else {
        favorites.push(track.clone());
    }
}

impl Settings {
    pub fn remember(&mut self, track: &Track) {
        if !matches!(track.source, Source::Input(_) | Source::Output(_)) {
            self.recent.retain(|t| !t.source.overlaps(&track.source));
            self.recent.insert(0, track.clone());
            self.recent.truncate(10);
        }
    }

    pub fn picker(&self, choices: &[Track]) -> Vec<(&'static str, Track)> {
        let mut rows = Vec::new();
        let mut seen: Vec<_> = self.tracks.iter().map(|t| &t.source).collect();
        for (group, list) in [
            ("Favorites", self.favorites.as_slice()),
            ("Recent apps", &self.recent),
            ("Devices and apps", choices),
        ] {
            for track in list {
                if !seen.iter().any(|s| s.overlaps(&track.source)) {
                    seen.push(&track.source);
                    rows.push((group, track.clone()));
                }
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::Temp;

    #[test]
    fn installed_data_survives_upgrades_and_is_private_to_each_profile() {
        let tmp = Temp::new();
        let profile = tmp.0.join("Alice");
        let marker = tmp.0.join("DUMMY-rec.install");
        fs::write(&marker, "DUMMY:rec managed installation").unwrap();
        let (store, mut cfg) = Storage::installed_at(&profile, &tmp.0).unwrap();
        assert!(store.installed && !store.fallback);
        assert_eq!(store.folder(&cfg), profile.join("DUMMY-rec/Recordings"));
        cfg.folder = tmp.0.join("Custom audio");
        store.save(&cfg).unwrap();
        let chosen = tmp.0.join("Studio 音声");
        fs::write(marker, format!("Recordings={}", chosen.display())).unwrap();
        assert_eq!(
            Storage::installed_at(&profile, &tmp.0).unwrap().1.folder,
            cfg.folder
        );
        let (other, defaults) = Storage::installed_at(&tmp.0.join("Bob"), &tmp.0).unwrap();
        assert_eq!(defaults.folder, chosen);
        assert_ne!(other.path, store.path);
        assert_ne!(defaults.folder, cfg.folder);
    }

    #[test]
    fn portable_folder_moves_with_settings_and_history() {
        let tmp = Temp::new();
        let first = tmp.0.join("a");
        let second = tmp.0.join("b");
        fs::create_dir(&first).unwrap();
        let (store, mut cfg) = Storage::load(&first, None, None).unwrap();
        assert_eq!(store.folder(&cfg), first.join("Recordings"));
        let discord = Track::new(Source::Discord, "Discord");
        toggle(&mut cfg.favorites, &discord);
        cfg.remember(&discord);
        cfg.remember(&Track::new(Source::App("offline.exe".into()), "Offline"));
        cfg.folder = "Clips".into();
        store.save(&cfg).unwrap();
        fs::rename(&first, &second).unwrap();
        let (store, mut loaded) = Storage::load(&second, None, None).unwrap();
        assert_eq!(store.folder(&loaded), second.join("Clips"));
        let rows = loaded.picker(std::slice::from_ref(&discord));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "Favorites");
        assert_eq!(rows[1].0, "Recent apps");
        assert!(store.session(&loaded).recent.is_empty());
        assert!(store.session(&loaded).favorites.is_empty());
        toggle(&mut loaded.favorites, &discord);
        assert!(loaded.favorites.is_empty());
        assert_eq!(loaded.picker(&[])[0].1.label, "Offline");
    }

    #[test]
    fn old_default_migrates_once_custom_folder_is_preserved() {
        let tmp = Temp::new();
        let old = tmp.0.join("rust-settings.json");
        let music = tmp.0.join("Music");
        let mut cfg = Settings {
            folder: music.clone(),
            kbps: 96,
            ..Default::default()
        };
        cfg.save(&old).unwrap();
        let original = fs::read(&old).unwrap();
        let (store, loaded) = Storage::load(&tmp.0, Some(&old), Some(&music)).unwrap();
        assert_eq!(loaded.kbps, 96);
        assert_eq!(store.folder(&loaded), tmp.0.join("Recordings"));
        assert_eq!(original, fs::read(&old).unwrap());
        cfg.folder = tmp.0.join("Custom");
        cfg.kbps = 128;
        cfg.save(&old).unwrap();
        assert_eq!(
            Storage::load(&tmp.0, Some(&old), Some(&music))
                .unwrap()
                .1
                .kbps,
            96
        );
        let next = tmp.0.join("new");
        fs::create_dir(&next).unwrap();
        let (store, loaded) = Storage::load(&next, Some(&old), Some(&music)).unwrap();
        assert_eq!(store.folder(&loaded), cfg.folder);
    }

    #[test]
    fn read_only_config_seeds_persistent_local_fallback() {
        let tmp = Temp::new();
        let file = tmp.0.join("settings.json");
        let legacy = tmp.0.join("LocalAppData/AbNaW/rust-settings.json");
        let cfg = Settings {
            kbps: 64,
            ..Default::default()
        };
        cfg.save(&file).unwrap();
        let original = fs::metadata(&file).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&file, readonly).unwrap();
        let (store, mut loaded) = Storage::load(&tmp.0, Some(&legacy), None).unwrap();
        assert!(store.fallback);
        assert_eq!(loaded.kbps, 64);
        assert!(
            store
                .folder(&loaded)
                .starts_with(tmp.0.join("LocalAppData"))
        );
        loaded.kbps = 160;
        store.save(&loaded).unwrap();
        assert_eq!(
            Storage::load(&tmp.0, Some(&legacy), None).unwrap().1.kbps,
            160
        );
        fs::set_permissions(&file, original).unwrap();
        assert_eq!(
            Storage::load(&tmp.0, Some(&legacy), None).unwrap().1.kbps,
            64
        );
    }

    #[test]
    fn legacy_settings_default_missing_fields_and_preserve_invalid_files() {
        let tmp = Temp::new();
        let path = tmp.0.join("settings.json");
        let mut legacy = serde_json::to_value(Settings::default()).unwrap();
        for key in [
            "auto_updates",
            "cleanup_reminders",
            "theme",
            "show_mark",
            "onboarding_done",
            "media_action",
        ] {
            legacy.as_object_mut().unwrap().remove(key);
        }
        legacy["media_markers"] = true.into();
        fs::write(&path, legacy.to_string()).unwrap();
        let (store, cfg) = Storage::load(&tmp.0, None, None).unwrap();
        assert!(
            cfg.auto_updates && cfg.cleanup_reminders && !cfg.show_mark && !cfg.onboarding_done
        );
        assert_eq!(cfg.theme, Settings::default().theme);
        assert_eq!(cfg.media_action, crate::project::MediaAction::Mark);
        store.save(&cfg).unwrap();
        let (_, migrated) = Storage::load(&tmp.0, None, None).unwrap();
        assert_eq!(migrated.media_action, cfg.media_action);
        let mut duplicate = legacy.clone();
        duplicate["tracks"]
            .as_array_mut()
            .unwrap()
            .push(legacy["tracks"][0].clone());
        let mut missing = legacy.clone();
        missing.as_object_mut().unwrap().remove("folder");
        legacy["kbps"] = 17.into();
        for invalid in [duplicate, missing, legacy] {
            let bytes = serde_json::to_vec(&invalid).unwrap();
            fs::write(&path, &bytes).unwrap();
            assert!(Storage::load(&tmp.0, None, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn invalid_portable_config_survives() {
        let tmp = Temp::new();
        let path = tmp.0.join("settings.json");
        fs::write(&path, "broken").unwrap();
        assert!(Storage::load(&tmp.0, None, None).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "broken");
    }
}
