use crate::{App, windows};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    executable: PathBuf,
    model: Model,
    // Missing means automatic. Older explicit true/false settings still work.
    #[serde(skip_serializing_if = "Option::is_none")]
    cuda: Option<bool>,
    #[serde(skip_serializing_if = "String::is_empty")]
    language: String,
}

// Faster Whisper XXL accepts Whisper codes, including "jw" for Javanese.
const LANGUAGES: &[(&str, &str)] = &[
    ("", "Auto-detect"),
    ("en", "English"),
    ("af", "Afrikaans"),
    ("sq", "Albanian"),
    ("am", "Amharic"),
    ("ar", "Arabic"),
    ("hy", "Armenian"),
    ("as", "Assamese"),
    ("az", "Azerbaijani"),
    ("ba", "Bashkir"),
    ("eu", "Basque"),
    ("be", "Belarusian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("br", "Breton"),
    ("bg", "Bulgarian"),
    ("my", "Burmese"),
    ("yue", "Cantonese"),
    ("ca", "Catalan"),
    ("zh", "Chinese"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("et", "Estonian"),
    ("fo", "Faroese"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("gl", "Galician"),
    ("ka", "Georgian"),
    ("de", "German"),
    ("el", "Greek"),
    ("gu", "Gujarati"),
    ("ht", "Haitian Creole"),
    ("ha", "Hausa"),
    ("haw", "Hawaiian"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("is", "Icelandic"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("jw", "Javanese"),
    ("kn", "Kannada"),
    ("kk", "Kazakh"),
    ("km", "Khmer"),
    ("ko", "Korean"),
    ("lo", "Lao"),
    ("la", "Latin"),
    ("lv", "Latvian"),
    ("ln", "Lingala"),
    ("lt", "Lithuanian"),
    ("lb", "Luxembourgish"),
    ("mk", "Macedonian"),
    ("mg", "Malagasy"),
    ("ms", "Malay"),
    ("ml", "Malayalam"),
    ("mt", "Maltese"),
    ("mi", "Maori"),
    ("mr", "Marathi"),
    ("mn", "Mongolian"),
    ("ne", "Nepali"),
    ("no", "Norwegian"),
    ("nn", "Nynorsk"),
    ("oc", "Occitan"),
    ("ps", "Pashto"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("pa", "Punjabi"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sa", "Sanskrit"),
    ("sr", "Serbian"),
    ("sn", "Shona"),
    ("sd", "Sindhi"),
    ("si", "Sinhala"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("so", "Somali"),
    ("es", "Spanish"),
    ("su", "Sundanese"),
    ("sw", "Swahili"),
    ("sv", "Swedish"),
    ("tl", "Tagalog"),
    ("tg", "Tajik"),
    ("ta", "Tamil"),
    ("tt", "Tatar"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("bo", "Tibetan"),
    ("tr", "Turkish"),
    ("tk", "Turkmen"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("uz", "Uzbek"),
    ("vi", "Vietnamese"),
    ("cy", "Welsh"),
    ("yi", "Yiddish"),
    ("yo", "Yoruba"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Model {
    Tiny,
    Base,
    Small,
    Medium,
    #[default]
    Turbo,
}

impl Model {
    // Planning estimates in GB, not hard requirements. See docs/transcription.md.
    fn guidance(self) -> (&'static str, usize, usize) {
        match self {
            Self::Tiny => ("Fastest for rough drafts. May miss quiet speech.", 2, 2),
            Self::Base => ("Quick drafts of clear speech on modest hardware.", 2, 2),
            Self::Small => ("A good starting point for CPU transcription.", 4, 4),
            Self::Medium => ("Try for difficult speech if speed is less important.", 6, 6),
            Self::Turbo => ("Good for long recordings on a fast NVIDIA GPU.", 6, 8),
        }
    }
}

impl App {
    pub fn transcription_settings(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Faster Whisper XXL");
            ui.hyperlink_to(
                "Setup notes",
                "https://github.com/Purfview/whisper-standalone-win#notes",
            );
            ui.hyperlink_to(
                "Downloads",
                "https://github.com/Purfview/whisper-standalone-win/releases",
            );
        });
        ui.collapsing("Installation guide", |ui| {
            ui.label("1. Download the Windows Faster Whisper XXL archive.");
            ui.label("2. Extract the entire archive to a writable folder. Keep the supporting files beside the program.");
            ui.label("3. Click Browse and select faster-whisper-xxl.exe. Try a short recording first.");
        });
        ui.small("Choose a trusted faster-whisper-xxl.exe. The first run may download the model.");
        let config = &mut self.settings.transcription;
        ui.horizontal(|ui| {
            if ui.button("Browse").clicked() {
                match windows::browse_whisper() {
                    Ok(Some(path)) => {
                        config.executable = path;
                        self.dirty = true;
                    }
                    Err(e) => self.notice = e,
                    _ => {}
                }
            }
            if !config.disabled() && ui.button("Clear").clicked() {
                config.executable.clear();
                config.cuda = None;
                self.dirty = true;
            }
            let path = config.executable.display().to_string();
            ui.add(egui::Label::new(if config.disabled() { "Off" } else { &path }).truncate())
                .on_hover_text(path);
        });
        if config.disabled() {
            return;
        }
        if !config.valid_name() {
            ui.colored_label(ui.visuals().error_fg_color, "Select faster-whisper-xxl.exe");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Model");
            for model in [
                Model::Tiny,
                Model::Base,
                Model::Small,
                Model::Medium,
                Model::Turbo,
            ] {
                self.dirty |= ui
                    .selectable_value(&mut config.model, model, format!("{model:?}"))
                    .changed();
            }
        });
        let gpu = windows::nvidia_adapter();
        let (advice, ram, vram) = config.model.guidance();
        ui.small(advice);
        ui.horizontal_wrapped(|ui| {
            ui.label("Device");
            self.dirty |= ui
                .selectable_value(
                    &mut config.cuda,
                    None,
                    if gpu.is_some() {
                        "Auto (CUDA)"
                    } else {
                        "Auto (CPU)"
                    },
                )
                .changed();
            self.dirty |= ui
                .selectable_value(&mut config.cuda, Some(false), "CPU")
                .changed();
            self.dirty |= ui
                .selectable_value(&mut config.cuda, Some(true), "NVIDIA CUDA")
                .changed();
        });
        let cuda = config.use_cuda(gpu.is_some());
        if let Some(gpu) = gpu {
            ui.small(format!(
                "{} · {:.1} GB total VRAM",
                gpu.name,
                gpu.vram as f64 / (1u64 << 30) as f64
            ));
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong("Suggested free memory");
            ui.label(format!("~{ram} GB RAM"));
            if cuda {
                ui.label(format!("+ ~{vram} GB VRAM"));
            }
        });
        if cuda && gpu.is_none() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "No NVIDIA GPU detected. Try Auto or CPU.",
            );
        } else if cuda && gpu.is_some_and(|g| g.vram < vram << 30) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Below the suggested VRAM. Try a smaller model or CPU.",
            );
        } else if cuda {
            ui.small(
                "CUDA uses your NVIDIA GPU. Switch to CPU if the driver or memory causes errors.",
            );
        } else {
            ui.small("CPU uses system memory and may take longer. Try a smaller model for speed.");
        }
        let selected = LANGUAGES
            .iter()
            .find(|(code, _)| *code == config.language)
            .map_or("Choose language", |(_, label)| *label);
        ui.horizontal_wrapped(|ui| {
            ui.label("Spoken language");
            egui::ComboBox::from_id_salt("transcription language")
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for &(code, label) in LANGUAGES {
                        if ui
                            .selectable_label(config.language == code, label)
                            .clicked()
                        {
                            config.language = code.to_owned();
                            self.dirty = true;
                        }
                    }
                });
        });
        if config.language.is_empty() {
            ui.small("Whisper detects the language from up to the first 30 seconds.");
        } else {
            ui.small("This language applies to every file and skips automatic detection.");
        }
        ui.small("Select Transcribe in Recordings to save a .txt file beside the audio.");
    }
}

pub struct Progress {
    name: String,
    start: Instant,
    pub cancel: Arc<AtomicBool>,
}

impl Progress {
    pub fn wait_to_exit(&self, ctx: &egui::Context) -> bool {
        let modal = egui::Modal::new(egui::Id::unique("transcription exit")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.).min(440.));
            ui.heading("Waiting for transcription");
            ui.add(egui::Label::new(&self.name).truncate())
                .on_hover_text(&self.name);
            if self.cancel.load(Relaxed) {
                ui.label("Cancelling transcription…");
            } else {
                ui.label("DUMMY:rec will exit when all tasks finish.");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Keep app open").clicked() {
                        ui.close();
                    }
                    if ui.button("Cancel transcription and exit").clicked() {
                        self.cancel.store(true, Relaxed);
                    }
                });
            }
        });
        !modal.should_close()
    }

    pub fn new(path: &Path) -> Self {
        Self {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            start: Instant::now(),
            cancel: Arc::default(),
        }
    }

    pub fn show(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.cancel.load(Relaxed), egui::Button::new("Cancel"))
                .clicked()
            {
                self.cancel.store(true, Relaxed);
            }
            let secs = self.start.elapsed().as_secs();
            ui.monospace(format!("{}:{:02}", secs / 60, secs % 60));
            ui.add(egui::Label::new(format!("Transcribing {}", self.name)).truncate());
        });
    }
}

impl Config {
    fn use_cuda(&self, nvidia_detected: bool) -> bool {
        self.cuda.unwrap_or(nvidia_detected)
    }

    pub fn disabled(&self) -> bool {
        self.executable.as_os_str().is_empty()
    }

    pub fn valid_name(&self) -> bool {
        self.executable.is_absolute()
            && self
                .executable
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("faster-whisper-xxl.exe"))
    }

    fn command(&self, audio: &Path, folder: &Path) -> io::Result<Command> {
        if !self.valid_name() {
            return Err(io::Error::other(
                "Choose faster-whisper-xxl.exe in Settings → Transcription.",
            ));
        }
        let mut cmd = Command::new(&self.executable);
        cmd.current_dir(self.executable.parent().unwrap())
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .arg(audio)
            .arg("--model")
            .arg(format!("{:?}", self.model).to_lowercase())
            .arg("--output_dir")
            .arg(folder)
            .args(["--output_format", "txt", "--beep_off"]);
        if !self.language.is_empty() {
            if !LANGUAGES.iter().any(|(code, _)| *code == self.language) {
                return Err(io::Error::other(
                    "Choose a supported spoken language in Settings.",
                ));
            }
            cmd.arg("--language").arg(&self.language);
        }
        if self.use_cuda(windows::nvidia_adapter().is_some()) {
            cmd.args([
                "--device",
                "cuda",
                "--compute_type",
                "float16",
                "--batched",
                "--batch_size",
                "8",
            ]);
        } else {
            cmd.args(["--device", "cpu", "--compute_type", "int8"]);
        }
        Ok(cmd)
    }

    pub fn run(&self, audio: &Path, cancel: &AtomicBool) -> io::Result<()> {
        if cancel.load(Relaxed) {
            return Ok(());
        }
        let dest = audio.with_extension("txt");
        if dest.try_exists()? {
            return Err(io::Error::other(
                "Transcript already exists. Refresh Recordings.",
            ));
        }
        // Give Whisper a private output folder so it can never replace an edited transcript.
        let folder = reserve_folder(audio)?;
        let output = folder.join(dest.file_name().unwrap());
        let log = folder.join("stderr.log");
        let result = (|| {
            let mut cmd = self.command(audio, &folder)?;
            cmd.stderr(File::create_new(&log)?);
            if cancel.load(Relaxed) {
                return Ok(false);
            }
            let mut child = cmd.spawn().map_err(|e| {
                io::Error::other(format!(
                    "Cannot start Faster Whisper XXL. Check Settings ({e})"
                ))
            })?;
            drop(cmd);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if !status.success() {
                            return Err(io::Error::other(format!(
                                "Whisper returned {status}. Check model and device. {}",
                                diagnostic(&log)
                            )));
                        }
                        if !output.is_file() {
                            return Err(io::Error::other("Whisper finished without a transcript."));
                        }
                        return Ok(true);
                    }
                    Ok(None) if !cancel.load(Relaxed) => {
                        std::thread::sleep(Duration::from_millis(150))
                    }
                    other => {
                        let _ = child.kill();
                        let status = child.wait()?;
                        other?;
                        return Ok(status.success() && output.is_file());
                    }
                }
            }
        })();
        let _ = fs::remove_file(log);
        if matches!(result, Ok(true)) {
            // A finished transcript survives a failed move or a late cancellation.
            publish(&output, &dest)?;
        } else {
            let _ = fs::remove_file(output);
        }
        let _ = fs::remove_dir(folder);
        result.map(|_| ())
    }
}

fn reserve_folder(audio: &Path) -> io::Result<PathBuf> {
    for index in 0u64.. {
        let dir = audio.with_file_name(format!(".transcribing-{}-{index}", std::process::id()));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn publish(output: &Path, dest: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let from = wide(output);
    let to = wide(dest);
    // SAFETY: both paths are NUL-terminated and live for the call. Unlike
    // fs::rename, MoveFileW never replaces an existing destination.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        let error = io::Error::last_os_error();
        return Err(io::Error::other(format!(
            "Could not save {} ({error}). Copy the completed transcript from {}",
            dest.display(),
            output.display()
        )));
    }
    Ok(())
}

fn diagnostic(path: &Path) -> String {
    let mut buf = [0; 2048];
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let _ = file.seek(SeekFrom::End(-2048));
    let n = file.read(&mut buf).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n])
        .lines()
        .rev()
        .find(|line| !line.is_empty() && !line.starts_with("[PYI-"))
        .unwrap_or_default()
        .chars()
        .take(240)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::Temp;

    #[test]
    fn cancelled_before_launch_skips_missing_whisper_and_leaves_no_files() {
        let tmp = Temp::new();
        let cfg = Config {
            executable: tmp.0.join("faster-whisper-xxl.exe"),
            ..Default::default()
        };
        let audio = tmp.0.join("mix.mp3");
        fs::write(&audio, "original").unwrap();
        cfg.run(&audio, &AtomicBool::new(true)).unwrap();
        assert_eq!(fs::read_to_string(audio).unwrap(), "original");
        assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
    }

    #[test]
    fn whisper_process_publishes_only_complete_transcripts() {
        let tmp = Temp::new();
        let executable = tmp.0.join("faster-whisper-xxl.exe");
        let build = Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/whisper.rs", "-o"])
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let cfg = Config {
            executable,
            cuda: Some(false),
            ..Default::default()
        };
        for mode in ["success", "failure", "missing", "cancel", "conflict"] {
            let dir = tmp.0.join(mode);
            fs::create_dir(&dir).unwrap();
            let audio = dir.join("mix & source.mp3");
            let dest = audio.with_extension("txt");
            fs::write(&audio, mode).unwrap();
            let cancel = AtomicBool::new(false);
            let result = std::thread::scope(|scope| {
                let worker = scope.spawn(|| cfg.run(&audio, &cancel));
                if mode == "cancel" {
                    let ready = audio.with_extension("ready");
                    let start = Instant::now();
                    while !ready.exists()
                        && !worker.is_finished()
                        && start.elapsed() < Duration::from_secs(10)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    cancel.store(true, Relaxed);
                    assert!(ready.exists());
                }
                worker.join().unwrap()
            });
            let folders: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.is_dir())
                .collect();
            assert_eq!(fs::read_to_string(&audio).unwrap(), mode);
            assert_eq!(folders.len(), usize::from(mode == "conflict"));
            match mode {
                "success" => {
                    result.unwrap();
                    assert_eq!(fs::read_to_string(dest).unwrap(), "finished transcript");
                }
                "conflict" => {
                    let saved = folders[0].join(dest.file_name().unwrap());
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains(&saved.display().to_string())
                    );
                    assert_eq!(fs::read_to_string(&dest).unwrap(), "user edits");
                    // Retry while the recovery folder from the previous job still exists.
                    fs::rename(&dest, dir.join("edited.txt")).unwrap();
                    fs::write(&audio, "success").unwrap();
                    cfg.run(&audio, &cancel).unwrap();
                    assert_eq!(fs::read_to_string(dest).unwrap(), "finished transcript");
                    assert_eq!(fs::read_to_string(saved).unwrap(), "completed");
                }
                "cancel" => {
                    result.unwrap();
                    assert!(!dest.exists());
                }
                _ => {
                    let message = if mode == "missing" {
                        "without a transcript"
                    } else {
                        "fixture transcription error"
                    };
                    let error = result.unwrap_err();
                    assert!(error.to_string().contains(message), "{error}");
                    assert!(!dest.exists());
                }
            }
        }
    }

    #[test]
    fn automatic_device_follows_hardware_and_respects_saved_choices() {
        assert_eq!(Config::default().cuda, None);
        let auto: Config = serde_json::from_str("{}").unwrap();
        assert!(auto.use_cuda(true));
        assert!(!auto.use_cuda(false));
        assert!(serde_json::to_value(auto).unwrap().get("cuda").is_none());
        for cuda in [true, false] {
            let cfg: Config = serde_json::from_value(serde_json::json!({"cuda":cuda})).unwrap();
            assert_eq!(cfg.use_cuda(!cuda), cuda);
            assert_eq!(serde_json::to_value(cfg).unwrap()["cuda"], cuda);
        }
    }

    #[test]
    fn command_keeps_paths_separate_and_selects_device() {
        let mut cfg = Config::default();
        let audio = Path::new(r"F:\Calls & music\01 two.wav");
        let dir = Path::new(r"F:\Calls & music\result");
        assert!(cfg.command(audio, dir).is_err());
        cfg.executable = r"C:\My apps\faster-whisper-xxl.exe".into();
        for cuda in [false, true] {
            cfg.cuda = Some(cuda);
            let cmd = cfg.command(audio, dir).unwrap();
            let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
            assert_eq!(args[0], audio.to_str().unwrap());
            assert_eq!(args[4], dir.to_str().unwrap());
            assert!(args.contains(&"turbo"));
            assert_eq!(args.contains(&"--batched"), cuda);
            assert!(args.contains(&if cuda { "float16" } else { "int8" }));
        }
    }

    #[test]
    fn spoken_language_defaults_to_detection_and_round_trips() {
        assert_eq!(LANGUAGES[..2], [("", "Auto-detect"), ("en", "English")]);
        assert!(!LANGUAGES[2..].iter().any(|(code, _)| *code == "en"));
        let audio = Path::new(r"F:\mix.mp3");
        let folder = Path::new(r"F:\result");
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "executable": r"C:\Tools\faster-whisper-xxl.exe"
        }))
        .unwrap();
        let auto = cfg.command(audio, folder).unwrap();
        assert!(!auto.get_args().any(|arg| arg == "--language"));
        for (cuda, language) in [(false, "en"), (true, "ko"), (true, "yue")] {
            cfg.cuda = Some(cuda);
            cfg.language = language.into();
            let saved: Config = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
            let cmd = saved.command(audio, folder).unwrap();
            let mut args = cmd.get_args().skip_while(|arg| *arg != "--language");
            assert_eq!(args.nth(1).unwrap(), language);
        }
        cfg.language = "unknown".into();
        assert!(cfg.command(audio, folder).is_err());
    }
}
