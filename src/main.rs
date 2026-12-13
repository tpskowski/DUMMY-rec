#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod activity;
mod braid;
mod discord;
mod export;
#[cfg(test)]
mod highlights;
mod onboarding;
mod project;
mod recorder;
mod recordings;
mod session;
mod spectrum;
mod storage;
mod theme;
mod transcription;
mod update;
mod windows;

use eframe::egui;
use project::{Live, MediaAction, Settings, Source, Track};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};

fn main() -> eframe::Result {
    if update::install::dispatch() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/dummy-rec.png"))
                    .expect("embedded application icon"),
            )
            .with_decorations(false)
            .with_inner_size([820., 590.])
            .with_min_inner_size([420., 350.]),
        ..Default::default()
    };
    eframe::run_native(
        "DUMMY:rec",
        options,
        Box::new(|cc| {
            let app = App::new();
            app.settings.theme.apply(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

enum SourceChange {
    Add(Track),
    Remove(usize),
}

struct ExportJob {
    dir: PathBuf,
    worker: thread::JoinHandle<Result<project::Saved, String>>,
}

#[derive(Default)]
struct Scans {
    root: Option<PathBuf>,
    devices: Option<thread::JoinHandle<Result<windows::Choices, String>>>,
    sessions: Option<thread::JoinHandle<project::RecoveryList>>,
    rescan: bool,
    retry: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq)]
enum SettingsTab {
    #[default]
    Ui,
    Output,
    Transcription,
}

struct App {
    updates: update::Updates,
    settings_open: bool,
    settings_tab: SettingsTab,
    change: Option<SourceChange>,
    media: windows::media::Media,
    activity: activity::Activity,
    compact: bool,
    timeline_size: egui::Vec2,
    source_fit: Option<(usize, f32)>,
    wizard: Option<onboarding::Wizard>,
    default_input: Option<String>,
    storage: Result<storage::Storage, String>,
    settings: Settings,
    source_filter: String,
    choices: Vec<Track>,
    recordings: recordings::Browser,
    pending: project::RecoveryList,
    partial_recovery: Option<project::Recovery>,
    scans: Scans,
    close_error: Option<String>,
    spectrum: spectrum::Spectrum,
    mix_preview: Option<spectrum::Preview>,
    #[cfg(test)]
    test_backend: Option<project::Backend>,
    live: Option<Arc<Live>>,
    job: Option<thread::JoinHandle<Result<Option<project::Recording>, String>>>,
    exports: VecDeque<project::Recording>,
    saving: Option<ExportJob>,
    failures: VecDeque<String>,
    saved: VecDeque<PathBuf>,
    saved_until: Option<f64>,
    close: bool,
    confirm_exit: bool,
    meters: Vec<f32>,
    notice: String,
    folder: String,
    dirty: bool,
}
impl App {
    fn new() -> Self {
        let (storage, settings) = match storage::Storage::open() {
            Ok((store, cfg)) => (Ok(store), cfg),
            Err(e) => (Err(e), Settings::default()),
        };
        let notice = storage.as_ref().err().cloned().unwrap_or_default();
        let mut app = Self {
            updates: Default::default(),
            settings_open: false,
            settings_tab: Default::default(),
            change: None,
            media: Default::default(),
            activity: Default::default(),
            compact: false,
            source_fit: None,
            timeline_size: egui::vec2(820., 590.),
            wizard: (!settings.onboarding_done && storage.is_ok())
                .then(|| onboarding::Wizard::new(&settings)),
            default_input: None,
            storage,
            folder: settings.folder.display().to_string(),
            settings,
            source_filter: String::new(),
            choices: vec![],
            recordings: Default::default(),
            pending: Default::default(),
            partial_recovery: None,
            scans: Default::default(),
            close_error: None,
            spectrum: Default::default(),
            mix_preview: None,
            #[cfg(test)]
            test_backend: None,
            live: None,
            job: None,
            exports: Default::default(),
            saving: None,
            failures: Default::default(),
            saved: Default::default(),
            saved_until: None,
            close: false,
            confirm_exit: false,
            meters: vec![],
            notice,
            dirty: false,
        };
        let upgraded = std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--updated" || arg == "--upgraded");
        app.init_release_notes(upgraded);
        app.recordings.startup = app.settings.cleanup_reminders && app.storage.is_ok();
        app.scan();
        if std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--update-failed")
        {
            app.notice="Update failed. The previous version was kept. Retry from About or download the EXE from GitHub.".into();
        }
        if std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--setup-failed")
        {
            app.notice="Setup could not finish. The previous version reopened. Close other copies and retry from About.".into();
        } else {
            app.check_updates(false);
        }
        app
    }
    fn scan(&mut self) {
        self.scan_sessions();
        if self.scans.devices.is_none() {
            match thread::Builder::new()
                .name("source discovery".into())
                .spawn(windows::choices)
            {
                Ok(worker) => self.scans.devices = Some(worker),
                Err(e) => self.notice = e.to_string(),
            }
        }
    }

    fn scan_sessions(&mut self) {
        let Ok(store) = &self.storage else { return };
        let root = store.folder(&self.settings);
        if self.scans.root.as_ref() != Some(&root) {
            self.scans.root = Some(root.clone());
            self.pending = Default::default();
            self.partial_recovery = None;
        }
        if self.scans.sessions.is_some() {
            self.scans.rescan = true;
            return;
        }
        let retry = self.scans.retry.clone();
        match thread::Builder::new()
            .name("recovery scan".into())
            .spawn(move || project::scan_recovery(&root, retry))
        {
            Ok(worker) => self.scans.sessions = Some(worker),
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn poll_scans(&mut self, ctx: &egui::Context) {
        // Folder edits also take effect when Settings closes without Save.
        if let Ok(store) = &self.storage
            && self.scans.root.as_ref() != Some(&store.folder(&self.settings))
        {
            self.scan_sessions();
        }
        if self.scans.devices.as_ref().is_some_and(|w| w.is_finished()) {
            match self
                .scans
                .devices
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err("Device discovery failed".into()))
            {
                Ok((list, default_input)) => {
                    self.choices = list;
                    self.default_input = default_input;
                }
                Err(e) => self.notice = e,
            }
        }
        if self
            .scans
            .sessions
            .as_ref()
            .is_some_and(|w| w.is_finished())
        {
            let result = self.scans.sessions.take().unwrap().join();
            if std::mem::take(&mut self.scans.rescan) {
                self.scan_sessions();
            } else {
                match result {
                    Ok(list) => self.pending = list,
                    Err(_) => self.notice = "Recovery scan failed".into(),
                }
            }
        }
        if self.scans.devices.is_some() || self.scans.sessions.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
    fn save(&mut self) -> Result<(), String> {
        self.storage
            .as_ref()
            .map_err(Clone::clone)?
            .save(&self.settings)?;
        self.dirty = false;
        Ok(())
    }
    fn launch(&mut self, recovery: Option<project::Recovery>) {
        self.notice.clear();
        if self.close || self.updates.restarting || self.job.is_some() {
            return;
        }
        let settings = match &self.storage {
            Ok(store) => store.session(&self.settings),
            Err(e) => {
                self.notice = e.clone();
                return;
            }
        };
        self.activity = Default::default();
        self.mix_preview = None;
        self.spectrum = Default::default();
        self.meters = vec![0.; settings.tracks.len()];
        let (live, events) = Live::new(&settings);
        self.live = if recovery.is_none() {
            if let Err(e) = self.save() {
                self.notice = e;
                return;
            }
            Some(live.clone())
        } else {
            None
        };
        #[cfg(test)]
        let backend = self.test_backend;
        match thread::Builder::new()
            .name("session".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || match recovery {
                Some(plan) => project::prepare_recovery(plan).map(Some),
                #[cfg(test)]
                None if backend.is_some() => {
                    live.clock.fixed_ticks.set(2_500_000).unwrap();
                    project::capture(settings, live, events, backend.unwrap(), |_| Ok(u64::MAX))
                }
                None => project::record(settings, live, events),
            }) {
            Ok(job) => self.job = Some(job),
            Err(e) => {
                self.live = None;
                self.notice = e.to_string();
            }
        }
    }
    fn source_picker(&mut self, ui: &mut egui::Ui, width: f32, height: f32, opening: bool) {
        self.media.update(ui.ctx());
        self.activity.poll(ui, &self.settings.tracks);
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 6.;
        if opening {
            self.source_filter.clear();
        }
        let mut reset = opening;
        ui.horizontal(|ui| {
            let clear_size = egui::vec2(54., 28.);
            let refresh_size = egui::vec2(76., 28.);
            let field_width =
                width - clear_size.x - refresh_size.x - 2. * ui.spacing().item_spacing.x;
            let field = ui.add_sized(
                [field_width, 28.],
                egui::TextEdit::singleline(&mut self.source_filter)
                    .hint_text("Filter sources or now playing…"),
            );
            reset |= field.changed();
            if opening {
                field.request_focus();
            }
            if ui
                .add_enabled(
                    !self.source_filter.is_empty(),
                    egui::Button::new("Clear").min_size(clear_size),
                )
                .clicked()
            {
                self.source_filter.clear();
                field.request_focus();
                reset = true;
            }
            if ui
                .add_sized(refresh_size, egui::Button::new("Refresh"))
                .clicked()
            {
                self.scan();
                field.request_focus();
            }
        });
        ui.separator();
        let query = self.source_filter.trim().to_lowercase();
        let mut scroll = egui::ScrollArea::vertical()
            .min_scrolled_height(height)
            .max_height(height)
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            let mut previous = "";
            for (group, choice) in self.activity.rows(&self.settings, &self.choices) {
                let caption = self.media.label(&choice.source);
                if !query.is_empty()
                    && !choice.label.to_lowercase().contains(&query)
                    && !caption.is_some_and(|s| s.to_lowercase().contains(&query))
                {
                    continue;
                }
                if group != previous {
                    if !previous.is_empty() {
                        ui.add_space(4.);
                    }
                    ui.colored_label(
                        self.settings.theme.palette().accent,
                        egui::RichText::new(group).strong(),
                    );
                    previous = group;
                }
                ui.push_id(egui::IdSalt::new(&choice.source), |ui| {
                    let label_offset = ui
                        .horizontal(|ui| {
                            let start = ui.cursor().left();
                            self.activity.indicator(ui, &choice.source);
                            let offset = ui.cursor().left() - start + ui.spacing().button_padding.x;
                            let width =
                                ui.available_width() - BADGE_WIDTH - ui.spacing().item_spacing.x;
                            let mut button = ui.add_sized(
                                [width.max(0.), 26.],
                                egui::Button::selectable(false, ())
                                    .left_text(choice.display_name())
                                    .truncate(),
                            );
                            if let Source::App(path) = &choice.source {
                                button = button.on_hover_text(path);
                            } else {
                                button = button.on_hover_text(choice.display_name());
                            }
                            self.dirty |= favorite_button(
                                ui,
                                self.settings.theme,
                                &mut self.settings.favorites,
                                &choice,
                            );
                            if button.clicked() {
                                if self.settings.tracks.len() >= project::MAX_TRACKS {
                                    self.notice =
                                        format!("Choose up to {} sources", project::MAX_TRACKS);
                                } else if self.live.is_some() {
                                    self.change = Some(SourceChange::Add(choice));
                                } else {
                                    self.mix_preview = None;
                                    self.settings.tracks.push(choice);
                                    self.dirty = true;
                                }
                                ui.close();
                            }
                            offset
                        })
                        .inner;
                    if let Some(text) = caption {
                        ui.horizontal(|ui| {
                            ui.add_space(label_offset);
                            media_label(ui, text);
                        });
                    }
                });
            }
            if previous.is_empty() {
                ui.weak(if query.is_empty() {
                    "No more sources available"
                } else {
                    "No matching sources"
                });
            }
        });
    }

    fn source_controls(&mut self, ui: &mut egui::Ui) {
        let idle = self.job.is_none();
        let editable = idle || self.live.as_ref().is_some_and(|l| l.editable());
        let add =
            self.settings
                .theme
                .action(ui, theme::Action::Nominal, "+ Add source", editable, 0.);
        if editable {
            let viewport = ui.ctx().content_rect();
            let width = (viewport.width() - 40.).min(560.);
            let height = ((add.rect.top() - viewport.top())
                .max(viewport.bottom() - add.rect.bottom())
                - 72.)
                .clamp(110., 500.);
            let menu = egui::Popup::from_toggle_button_response(&add)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .width(width + 16.)
                .show(|ui| self.source_picker(ui, width, height, add.clicked()));
            if menu.is_none()
                && (self.live.is_some() || (!self.has_playback() && self.activity.mics.is_empty()))
            {
                self.activity = Default::default();
            }
            if menu.is_none() && !self.has_media_app() {
                self.media = Default::default();
            }
        }
    }

    fn welcome_open(&self) -> bool {
        self.wizard.is_some() && !self.settings_open
    }

    fn settings_popup(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let editing = self.wizard.is_some();
        let modal = egui::Modal::new(egui::Id::unique("recorder settings")).show(ctx, |ui| {
            let viewport = ctx.content_rect();
            ui.set_width((viewport.width() - 48.).min(510.));
            let height = (viewport.height() - 44.).min(490.);
            ui.set_max_height(height);
            ui.spacing_mut().item_spacing.y = 7.;
            if editing {
                self.onboarding(ui);
                return;
            }
            ui.horizontal(|ui| {
                ui.colored_label(
                    self.settings.theme.palette().accent,
                    egui::RichText::new("Settings").strong().size(20.),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized([68., 26.], egui::Button::new("Done"))
                        .clicked()
                    {
                        ui.close();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                for (tab, label) in [
                    (SettingsTab::Ui, "UI"),
                    (SettingsTab::Output, "Output settings"),
                    (SettingsTab::Transcription, "Transcription"),
                ] {
                    ui.selectable_value(&mut self.settings_tab, tab, label);
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("settings contents", self.settings_tab))
                .auto_shrink([false, false])
                .max_height(ui.available_height())
                .show(ui, |ui| match self.settings_tab {
                    SettingsTab::Ui => self.ui_settings(ui),
                    SettingsTab::Output => {
                        let idle = self.job.is_none();
                        if !idle {
                            ui.weak("Output settings are locked until the session ends.");
                        }
                        ui.add_enabled_ui(idle, |ui| self.output_settings(ui));
                    }
                    SettingsTab::Transcription => self.transcription_settings(ui),
                });
        });
        if modal.should_close() {
            self.wizard = None;
            self.settings_open = false;
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        self.theme_picker(ui);
        self.dirty |= ui
            .checkbox(
                &mut self.settings.auto_updates,
                "Automatically check GitHub for updates daily",
            )
            .changed();
        self.dirty |= ui
            .checkbox(
                &mut self.settings.cleanup_reminders,
                "Offer premix cleanup at startup",
            )
            .changed();
        self.dirty |= ui
            .checkbox(&mut self.settings.show_mark, "Show Mark button")
            .changed();
        let idle = self.job.is_none();
        if ui
            .add_enabled(idle, egui::Button::new("Edit favorites"))
            .on_disabled_hover_text("Favorites are locked until the session ends.")
            .clicked()
        {
            self.scan();
            self.mix_preview = None;
            self.wizard = Some(onboarding::Wizard::new(&self.settings));
        }
    }

    fn output_settings(&mut self, ui: &mut egui::Ui) {
        if let Ok(store) = &self.storage {
            ui.small(format!("Settings · {}", store.path.display()));
        }
        ui.horizontal(|ui| {
            ui.label("Folder");
            if ui.text_edit_singleline(&mut self.folder).changed() {
                self.settings.folder = PathBuf::from(&self.folder);
                self.dirty = true;
            }
        });
        if let Ok(store) = &self.storage {
            ui.small(format!(
                "Recordings · {}",
                store.folder(&self.settings).display()
            ));
        }
        self.dirty |= ui
            .checkbox(&mut self.settings.keep, "Keep separate tracks")
            .changed();
        let eligible = self.settings.media_source().is_some();
        let labels = ["Do nothing", "Add marker", "Split into separate files"];
        ui.add_enabled_ui(eligible, |ui| {
            egui::ComboBox::from_label("When media changes")
                .selected_text(labels[self.settings.media_action as usize])
                .show_ui(ui, |ui| {
                    for (action, label) in [MediaAction::Off, MediaAction::Mark, MediaAction::Split]
                        .into_iter()
                        .zip(labels)
                    {
                        self.dirty |= ui
                            .selectable_value(&mut self.settings.media_action, action, label)
                            .changed();
                    }
                });
        });
        if !eligible {
            ui.small("Media changes apply only when one app is selected.");
        } else if self.settings.media_action == MediaAction::Split {
            ui.small("Saves titles in mix filenames and the session log. Separate tracks stay continuous. Windows may report changes late.");
        }
        ui.horizontal_wrapped(|ui| {
            if self.settings.keep {
                self.dirty |= formats(ui, "Tracks", &mut self.settings.track_format);
            }
            self.dirty |= formats(ui, "Mix", &mut self.settings.mix_format);
            egui::ComboBox::from_label("kbps")
                .selected_text(self.settings.kbps.to_string())
                .show_ui(ui, |ui| {
                    for n in [64, 96, 128, 160, 192, 224, 256, 320] {
                        self.dirty |= ui
                            .selectable_value(&mut self.settings.kbps, n, n.to_string())
                            .changed();
                    }
                });
        });
        if ui.button("Save settings and scan folder").clicked() {
            match self.save() {
                Ok(()) => {
                    self.notice.clear();
                    self.scan();
                }
                Err(e) => self.notice = e,
            }
        }
    }

    fn session_warnings(&mut self, ui: &mut egui::Ui) {
        if self
            .settings
            .tracks
            .iter()
            .any(|t| matches!(t.source, Source::Output(_)))
        {
            ui.colored_label(ui.visuals().warn_fg_color,"Full output captures everything played on the selected device. App tracks may overlap.");
        }
        for message in &self.pending.blocked {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        if !self.pending.ready.is_empty() {
            ui.label("Interrupted sessions · recovery keeps original PCM");
            let mut chosen = None;
            for plan in &self.pending.ready {
                let path = &plan.dir;
                let action = if plan.missing.is_empty() {
                    "Recover"
                } else {
                    "Partial recovery…"
                };
                if ui
                    .add_enabled(
                        self.scans.sessions.is_none(),
                        egui::Button::new(format!(
                            "{action} {}",
                            path.file_name().unwrap().to_string_lossy()
                        )),
                    )
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    if plan.missing.is_empty() {
                        chosen = Some(plan.clone());
                    } else {
                        self.partial_recovery = Some(plan.clone());
                    }
                }
            }
            if chosen.is_some() {
                self.launch(chosen);
            }
        }
    }
}
fn formats(ui: &mut egui::Ui, label: &str, format: &mut export::Format) -> bool {
    let before = *format;
    egui::ComboBox::from_label(label)
        .selected_text(format.ext())
        .width(62.)
        .show_ui(ui, |ui| {
            for f in export::Format::ALL {
                ui.selectable_value(format, f, f.ext());
            }
        });
    before != *format
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        // Keep media markers independent of painting when minimized.
        if self.wizard.is_none() && self.has_media_app() {
            self.media.update(ctx);
            if self.settings.media_action != MediaAction::Off
                && let Some(live) = &self.live
                && let Some(source) = self.settings.media_source()
                && let Some(identity) = self.media.playing_identity(source)
                && let Err(error) = live.observe_media(identity)
            {
                self.notice = error;
            }
        } else if self.compact || self.job.is_some() || self.wizard.is_some() {
            self.media = Default::default();
        }
        self.poll_jobs(ctx);
        self.poll_updates(ctx);
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if self.updates.restarting {
            ui.centered_and_justified(|ui| {
                ui.label("Preparing update…");
            });
        } else {
            self.recorder_ui(ui);
            self.recordings_window(ui.ctx());
            theme::resize_edges(ui.ctx());
            // Wait for one complete native frame before releasing the rollback copy.
            if ui.ctx().cumulative_frame_nr() > 0 {
                update::install::startup_complete();
            } else {
                ui.ctx().request_repaint();
            }
        }
    }
}

impl App {
    fn save_count(&self) -> usize {
        self.exports.len() + usize::from(self.saving.is_some())
    }

    fn failed(&mut self, error: String) {
        self.close = false;
        self.failures.push_back(error);
        self.scan_sessions();
    }

    fn export_failed(&mut self, dir: PathBuf, error: String) {
        if !self.scans.retry.contains(&dir) {
            self.scans.retry.push(dir);
        }
        self.failed(error);
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        self.poll_scans(ctx);
        if let Some(error) = self.recordings.poll_task(ctx) {
            self.failed(error);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.live.as_ref().is_some_and(|live| live.editable()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm_exit = true;
                ctx.request_repaint();
            } else if !self.failures.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close = false;
                ctx.request_repaint();
            } else if self.dirty
                && let Err(e) = self.save()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_error = Some(e);
                self.close = false;
            } else if self.job.is_some() || self.save_count() > 0 || self.recordings.busy() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close = true;
            }
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            self.recordings.refresh = true;
            let result = self.job.take().unwrap().join().unwrap_or_else(|_| {
                Err("Session worker failed. Check the recording folder for recovery.".into())
            });
            self.change = None;
            self.confirm_exit = false;
            if let Some(live) = self.live.take() {
                let tracks = live.session_tracks();
                if result.is_ok() {
                    for (track, status) in tracks.iter().rev() {
                        if status.connections.load(Relaxed) > 0 {
                            self.settings.remember(track);
                        }
                    }
                    if let Err(e) = self.save() {
                        self.dirty = true;
                        if self.close {
                            self.close = false;
                            self.close_error = Some(e);
                        } else {
                            self.notice = e;
                        }
                    }
                }
                let missing: Vec<_> = tracks
                    .iter()
                    .filter(|(_, s)| s.connections.load(Relaxed) == 0)
                    .map(|(t, _)| t.display_name().to_owned())
                    .collect();
                if !missing.is_empty() {
                    self.notice = format!("Never connected · {}", missing.join(", "));
                }
            }

            match result {
                Ok(None) => {}
                Ok(Some(recording)) => {
                    self.pending.ready.retain(|plan| plan.dir != recording.dir);
                    if self.scans.sessions.is_some() {
                        self.scans.rescan = true;
                    }
                    self.exports.push_back(recording);
                }
                Err(error) => self.failed(error),
            }
        }

        // Export completion must never reset a subsequent session's controls or clock.
        if self
            .saving
            .as_ref()
            .is_some_and(|job| job.worker.is_finished())
        {
            self.recordings.refresh = true;
            let ExportJob { dir, worker } = self.saving.take().unwrap();
            match worker.join().unwrap_or_else(|_| {
                Err("Export worker failed. Check the recording folder for recovery.".into())
            }) {
                Ok(saved) => {
                    self.scans.retry.retain(|p| p != &dir);
                    if let Some(warning) = saved.warning {
                        self.notice = warning;
                    }
                    self.saved.push_back(saved.path);
                }
                Err(error) => self.export_failed(dir, error),
            }
        }
        if self.saving.is_none()
            && let Some(recording) = self.exports.pop_front()
        {
            let dir = recording.dir.clone();
            match thread::Builder::new()
                .name("export".into())
                .stack_size(8 * 1024 * 1024)
                .spawn(move || recording.export())
            {
                Ok(worker) => self.saving = Some(ExportJob { dir, worker }),
                Err(error) => self.export_failed(
                    dir.clone(),
                    format!("Cannot start export for {} ({error})", dir.display()),
                ),
            }
        }
        if self.job.is_some() || self.save_count() > 0 || self.recordings.busy() {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if self.close {
            self.close = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn has_media_app(&self) -> bool {
        self.settings
            .tracks
            .iter()
            .any(|t| !matches!(t.source, Source::Input(_) | Source::Output(_)))
    }

    fn has_playback(&self) -> bool {
        self.settings
            .tracks
            .iter()
            .any(|t| !matches!(t.source, Source::Input(_)))
    }

    fn poll_previews(&mut self, ui: &egui::Ui) {
        if self.job.is_some() || self.wizard.is_some() || self.mix_preview.is_some() {
            self.activity = Default::default();
        } else if self.has_playback() || !self.activity.mics.is_empty() {
            self.activity.poll(ui, &self.settings.tracks);
            if let Some(error) = self.activity.error.take() {
                self.notice = format!("Mic preview stopped: {error}");
            }
        } else if self.compact {
            self.activity = Default::default();
        }
    }
    fn recorder_ui(&mut self, ui: &mut egui::Ui) {
        if self.live.is_none() {
            self.poll_previews(ui);
        }
        let was_compact = self.compact;
        self.chrome(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.;
            if self.welcome_open() {
                self.onboarding(ui);
                return;
            }
            let small = self.compact || ui.available_width() < 710.;
            let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
            ui.horizontal_top(|ui| {
                let elapsed = self.live.as_ref().map_or(0, |l| l.clock.frames());
                recorder::timer::show(
                    ui,
                    &self.settings,
                    elapsed,
                    self.transport_state(),
                    width,
                    small,
                );
                self.equalizer(ui, width, small);
            });
            if self.storage.as_ref().is_ok_and(|s| s.fallback) {
                ui.small(
                    "Read-only app folder · settings and relative recordings use Local AppData.",
                );
            }
            if let Some(live) = &self.live
                && live.clock.sleeps() > 0
            {
                ui.label("Sleep or interruption detected. Long inactive intervals were excluded.");
            }
            if !self.notice.is_empty() {
                ui.colored_label(ui.visuals().warn_fg_color, &self.notice);
            }
            self.session_feedback(ui);
            self.source_list(ui, was_compact != self.compact);
        });
        if self.confirm_exit {
            self.recording_exit_popup(ui.ctx());
            return;
        }
        if self.close
            && let Some(progress) = &self.recordings.progress
        {
            self.close = progress.wait_to_exit(ui.ctx());
            return;
        }
        if self.live.is_none()
            && let Some(error) = self.failures.front()
        {
            let ctx = ui.ctx();
            let dismiss = egui::Modal::new(egui::Id::unique("session failure"))
                .show(ctx, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.).min(480.));
                    ui.colored_label(self.settings.theme.palette().alarm, "Task failed");
                    egui::ScrollArea::vertical()
                        .max_height(ctx.content_rect().height() * 0.42)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(error).wrap());
                        });
                    ui.button("Dismiss").clicked()
                })
                .inner;
            if dismiss {
                self.failures.pop_front();
            }
            return;
        }
        self.settings_popup(ui.ctx());
        self.confirm_source_change(ui.ctx());
        self.confirm_partial_recovery(ui.ctx());
        self.update_popup(ui.ctx());
        if let Some(error) = &self.close_error {
            let mut discard = false;
            let modal =
                egui::Modal::new(egui::Id::unique("unsaved settings")).show(ui.ctx(), |ui| {
                    ui.set_max_width(420.);
                    ui.heading("Settings could not be saved");
                    ui.label(error);
                    ui.horizontal(|ui| {
                        if ui.button("Keep editing").clicked() {
                            ui.close();
                        }
                        discard = ui.button("Discard changes and exit").clicked();
                    });
                });
            if discard {
                self.dirty = false;
                self.close_error = None;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            } else if modal.should_close() {
                self.close_error = None;
            }
        }
    }

    fn recording_exit_popup(&mut self, ctx: &egui::Context) {
        let Some(live) = self.live.as_ref().filter(|l| l.editable()) else {
            self.confirm_exit = false;
            return;
        };
        let theme = self.settings.theme;
        let modal = egui::Modal::new(egui::Id::unique("exit recording")).show(ctx, |ui| {
            let width = (ctx.content_rect().width() - 56.).min(500.);
            ui.set_width(width);
            let short = ctx.content_rect().height() < 240.;
            ui.spacing_mut().item_spacing.y = if short { 4. } else { 10. };
            ui.colored_label(
                theme.palette().accent,
                egui::RichText::new("Recording in process. Are you sure you want to exit?")
                    .strong()
                    .size(17.),
            );
            ui.separator();
            ui.spacing_mut().interact_size.y = if short { 26. } else { 32. };
            let mut decision = None;
            let buttons = |ui: &mut egui::Ui| {
                let min_width = if width < 480. { width } else { 0. };
                if theme
                    .action(
                        ui,
                        theme::Action::Danger,
                        "DISCARD RECORDING",
                        true,
                        min_width,
                    )
                    .clicked()
                {
                    decision = Some(true);
                }
                if theme
                    .action(
                        ui,
                        theme::Action::Nominal,
                        "SAVE RECORDING",
                        true,
                        min_width,
                    )
                    .clicked()
                {
                    decision = Some(false);
                }
                if theme
                    .action(ui, theme::Action::Nominal, "CANCEL", true, min_width)
                    .clicked()
                {
                    ui.close();
                }
            };
            if width < 480. {
                ui.vertical(buttons);
            } else {
                ui.horizontal(buttons);
            }
            decision
        });
        if let Some(discard) = modal.inner {
            self.confirm_exit = false;
            // An older export can fail while this dialog is open.
            self.close = self.failures.is_empty();
            if discard {
                live.discard();
            } else {
                live.stop.store(true, Relaxed);
            }
            ctx.request_repaint();
        } else if modal.should_close() {
            self.confirm_exit = false;
        }
    }

    fn confirm_partial_recovery(&mut self, ctx: &egui::Context) {
        let Some(plan) = &self.partial_recovery else {
            return;
        };
        let theme = self.settings.theme;
        let modal=egui::Modal::new(egui::Id::unique("partial recovery")).show(ctx, |ui|{
            ui.set_width((ctx.content_rect().width()-64.).min(410.));
            ui.spacing_mut().item_spacing.y=8.;
            ui.colored_label(theme.palette().accent, egui::RichText::new("PARTIAL RECOVERY").strong());
            ui.label("These source files are missing.");
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height()*0.3).min(170.)).show(ui,|ui|{
                for (i,name) in &plan.missing {
                    ui.add(egui::Label::new(format!("source-{:02}.pcm · {name}",i+1)).truncate()).on_hover_text(name);
                }
            });
            ui.separator();
            ui.label("Recover the available audio with silence in place of the missing tracks? Timing and mix levels will stay the same. Original audio files will be kept.");
            ui.horizontal(|ui|{
                if ui.button("Cancel").clicked(){ui.close();}
                theme.action(ui,theme::Action::Record,"Recover with silence",true,150.).clicked()
            }).inner
        });
        if modal.inner {
            let plan = self.partial_recovery.take();
            self.launch(plan);
        } else if modal.should_close() {
            self.partial_recovery = None;
        }
    }

    fn confirm_source_change(&mut self, ctx: &egui::Context) {
        let Some(change) = &self.change else { return };
        let Some(live) = self.live.as_ref().filter(|l| l.editable()) else {
            self.change = None;
            return;
        };
        let palette = self.settings.theme.palette();
        let (name, action, color, explanation) = match change {
            SourceChange::Add(track) => (
                track.display_name(),
                "Add source",
                palette.nominal,
                "Add this source to the current mix? Audio recorded so far will stay unchanged.",
            ),
            SourceChange::Remove(i) => (
                self.settings.tracks[*i].display_name(),
                "Remove source",
                palette.alarm,
                if self.settings.tracks.len() == 1 {
                    "Audio already recorded stays in the mix. This is the last source. The session will record silence until you add another source."
                } else {
                    "Stop capturing this source? Its earlier audio stays in the mix. Other sources continue uninterrupted."
                },
            ),
        };
        let modal = egui::Modal::new(egui::Id::unique("live source change")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).min(360.));
            ui.spacing_mut().item_spacing.y = 10.;
            ui.colored_label(
                palette.accent,
                egui::RichText::new(format!(
                    "{}  /  {}",
                    self.transport_state().to_uppercase(),
                    action.to_uppercase()
                ))
                .strong(),
            );
            ui.separator();
            ui.add(egui::Label::new(egui::RichText::new(name).strong().size(18.)).truncate())
                .on_hover_text(name);
            ui.label(explanation);
            if live.clock.paused() {
                ui.weak("Recording will stay paused.");
            }
            let mut confirm = false;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ink = if color == palette.alarm && color != egui::Color32::WHITE {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::BLACK
                };
                confirm = ui
                    .add_sized(
                        [132., 32.],
                        egui::Button::new(egui::RichText::new(action).color(ink).strong())
                            .fill(color),
                    )
                    .clicked();
                if ui
                    .add_sized([86., 32.], egui::Button::new("Cancel"))
                    .clicked()
                {
                    ui.close();
                }
            });
            confirm
        });
        if modal.inner {
            let result = match self.change.take().unwrap() {
                SourceChange::Add(track) => live.add(&track).map(|_| {
                    self.settings.tracks.push(track);
                    self.meters.push(0.);
                }),
                SourceChange::Remove(i) => live.remove(&self.settings.tracks[i].source).map(|_| {
                    self.settings.tracks.remove(i);
                    self.meters.remove(i);
                }),
            };
            match result {
                Ok(()) => {
                    self.dirty = true;
                    self.spectrum = Default::default();
                }
                Err(e) => self.notice = e,
            }
            ctx.request_repaint();
        } else if modal.should_close() {
            self.change = None;
        }
    }

    fn session_feedback(&mut self, ui: &mut egui::Ui) {
        if self.live.is_some()
            && let Some(error) = self.failures.front()
        {
            ui.colored_label(ui.visuals().error_fg_color, error);
            if ui.button("Dismiss").clicked() {
                self.failures.pop_front();
            }
        }
        let now = ui.input(|i| i.time);
        if self.saved_until.is_some_and(|until| now >= until) {
            self.saved.pop_front();
            self.saved_until = None;
        }
        let Some(path) = self.saved.front() else {
            return;
        };
        let until = *self.saved_until.get_or_insert(now + 5.);
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(until - now));
        let bounds = ui.max_rect().shrink(8.);
        let color = self.settings.theme.palette().nominal;
        egui::Area::new(egui::Id::unique("saved recording"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(bounds.center_bottom())
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .stroke((1., color))
                    .inner_margin(10.)
                    .show(ui, |ui| {
                        ui.set_max_width((bounds.width() - 24.).min(600.));
                        ui.colored_label(color, "Saved");
                        ui.add(egui::Label::new(path.display().to_string()).wrap());
                    });
            });
    }
}

fn media_label(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).small()).truncate())
        .on_hover_text(text);
}

const BADGE_WIDTH: f32 = 78.;
fn favorite_button(
    ui: &mut egui::Ui,
    theme: theme::Theme,
    favorites: &mut Vec<Track>,
    track: &Track,
) -> bool {
    let saved = favorites.iter().any(|t| t.source.overlaps(&track.source));
    let palette = theme.palette();
    let (label, action, color) = if saved {
        ("FAVORITE", "Remove from favorites", palette.nominal)
    } else {
        (
            "DEFAULT",
            "Add to favorites",
            if theme == theme::Theme::Mono {
                egui::Color32::from_gray(153)
            } else {
                palette.alarm
            },
        )
    };
    let original = theme == theme::Theme::Original;
    let ink = if !saved && theme != theme::Theme::Mono {
        color.lerp_to_gamma(egui::Color32::WHITE, 0.19)
    } else {
        color
    };
    let text = egui::RichText::new(label)
        .strong()
        .size(if original { 14. } else { 11. })
        .extra_letter_spacing(0.8)
        .color(ink);
    let button = egui::Button::new(text).stroke((1., color)).fill(
        ui.visuals()
            .panel_fill
            .lerp_to_gamma(color, if original { 0.09 } else { 0.14 }),
    );
    let badge = ui
        .add_sized([BADGE_WIDTH, 23.], button)
        .on_hover_text(action);
    if original || badge.hovered() || badge.has_focus() {
        let active = badge.hovered() || badge.has_focus();
        ui.painter().rect_stroke(
            badge.rect.expand(1.),
            0.,
            (
                if active { 2. } else { 1. },
                color.gamma_multiply(if active { 0.85 } else { 0.15 }),
            ),
            egui::StrokeKind::Outside,
        );
    }
    if badge.clicked() {
        storage::toggle(favorites, track);
        true
    } else {
        false
    }
}

#[test]
fn windows_font_fallback_resolves_multilingual_titles() {
    let ctx = egui::Context::default();
    ctx.add_font_provider(Arc::new(
        egui_system_font_provider::SystemFontProvider::new(),
    ));
    for theme in [
        theme::Theme::Original,
        theme::Theme::Modern,
        theme::Theme::Mono,
    ] {
        theme.apply(&ctx);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let id = egui::FontId::proportional(13.);
            ui.fonts_mut(|fonts| {
                for c in "한글かな東京中文Café".chars() {
                    assert!(fonts.has_glyph(&id, c), "No Windows fallback for {c}");
                }
            });
        });
        output.textures_delta.clear();
    }
}
