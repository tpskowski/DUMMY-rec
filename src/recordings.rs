use crate::{
    App,
    project::{
        self,
        library::{self, Catalog, Entry},
    },
    theme::Action,
    transcription::{self, Progress},
    windows,
};
use eframe::egui::{
    self, Align, Button, Color32, Context, Label, Layout, RichText, ScrollArea, Ui,
    ViewportCommand, ViewportId, vec2,
};
use std::{
    io,
    path::PathBuf,
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct Browser {
    open: bool,
    pub startup: bool,
    offer: Option<library::Cleanup>,
    pub refresh: bool,
    root: PathBuf,
    active: Option<PathBuf>,
    catalog: Catalog,
    scan: Option<JoinHandle<io::Result<Catalog>>>,
    task: Option<JoinHandle<io::Result<()>>>,
    pub(super) progress: Option<Progress>,
    query: String,
    visible: Vec<usize>,
    selected: Option<usize>,
    dialog: Option<Dialog>,
    error: String,
}

enum Dialog {
    Cleanup(Option<library::Cleanup>),
    Name(Entry, String),
    Delete(Entry),
}

enum Request {
    Cleanup(library::Cleanup),
    Open(PathBuf, bool),
    Rename(Entry, String),
    Delete(Entry),
    Recover(project::Recovery),
    Transcribe(Entry, PathBuf, transcription::Config),
    Refresh,
}

fn id() -> ViewportId {
    ViewportId::from_hash_of("recordings browser")
}

fn duration(frames: u64) -> String {
    let s = frames / crate::session::RATE;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn rounded_size(bytes: u64) -> String {
    let (unit, label) = if bytes >= 1 << 30 {
        (1 << 30, "GB")
    } else if bytes >= 1 << 20 {
        (1 << 20, "MB")
    } else {
        (1024, "KB")
    };
    let rounded = bytes.saturating_add(unit / 2) / unit;
    format!("{} {label}", rounded.max(u64::from(bytes > 0)))
}

fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.2} GB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

impl Entry {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.date.contains(query)
            || self.title.to_lowercase().contains(query)
            || self
                .sources
                .iter()
                .any(|s| s.to_lowercase().contains(query))
    }
    fn failed_mix(&self, app: &App) -> Option<&str> {
        if self.complete
            || app.saving.as_ref().is_some_and(|s| s.dir == self.dir)
            || app.exports.iter().any(|r| r.dir == self.dir)
            || app
                .live
                .as_ref()
                .is_some_and(|l| l.directory.get() == Some(&self.dir))
        {
            return None;
        }
        self.mix_error.as_deref().or_else(|| {
            app.scans
                .retry
                .contains(&self.dir)
                .then_some("Mix export failed.")
        })
    }

    fn state(&self, app: &App) -> (&'static str, Color32, u64) {
        let p = app.settings.theme.palette();
        if let Some(live) = &app.live
            && live.directory.get() == Some(&self.dir)
        {
            return (
                if live.clock.paused() {
                    "Paused"
                } else {
                    "Recording"
                },
                p.alarm,
                live.clock.frames(),
            );
        }
        if app.saving.as_ref().is_some_and(|s| s.dir == self.dir) {
            return ("Saving", p.accent, self.frames);
        }
        if app.exports.iter().any(|r| r.dir == self.dir) {
            return ("Queued", p.accent, self.frames);
        }
        if self.complete {
            if self.audio.iter().any(|a| a.bytes.is_none()) {
                return ("Missing files", p.alarm, self.frames);
            }
            return ("Completed", p.nominal, self.frames);
        }
        if app.pending.ready.iter().any(|r| r.dir == self.dir) {
            ("Recoverable", p.accent, self.frames)
        } else {
            ("In use or unavailable", p.secondary, self.frames)
        }
    }
}

impl App {
    pub(crate) fn recordings_window(&mut self, ctx: &Context) {
        if !self.recordings.open && !self.recordings.startup && self.recordings.error.is_empty() {
            return;
        }
        let mut browser = std::mem::take(&mut self.recordings);
        if !browser.open {
            if !browser.error.is_empty() {
                self.notice = std::mem::take(&mut browser.error);
                ctx.request_repaint();
            }
            if browser.startup {
                browser.startup_prompt(self, ctx);
            }
            self.recordings = browser;
            return;
        }
        browser.poll(self, ctx);
        let mut request = None;
        ctx.show_viewport_immediate(
            id(),
            egui::ViewportBuilder::default()
                .with_title("DUMMY:rec  /  Recordings")
                .with_inner_size([900., 560.])
                .with_min_inner_size([620., 390.]),
            |ui, _| {
                if ui.input(|i| i.viewport().close_requested()) {
                    browser.open = false;
                    browser.dialog = None;
                    ctx.request_repaint_of(ViewportId::ROOT);
                    return;
                }
                browser.page(self, ui, &mut request);
            },
        );
        if let Some(action) = request {
            match action {
                Request::Refresh => {
                    browser.refresh = true;
                    self.scan_sessions();
                }
                Request::Recover(plan)
                    if self.job.is_none() && !self.close && !self.updates.restarting =>
                {
                    if plan.missing.is_empty() {
                        self.launch(Some(plan));
                    } else {
                        self.partial_recovery = Some(plan);
                    }
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                Request::Recover(_) => {}
                action => browser.run(action),
            }
            ctx.request_repaint();
        }
        self.recordings = browser;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    Clean,
    No,
    Never,
}

fn cleanup_summary(ui: &mut Ui, theme: crate::theme::Theme, summary: &library::Cleanup) {
    ui.colored_label(
        theme.palette().accent,
        RichText::new("CLEANUP").strong().size(20.),
    );
    ui.label(format!("This will recover {} by removing source files that have already been combined into output files. This is permanent.",rounded_size(summary.bytes)));
    if summary.unmixed > 0 {
        let tracks = if summary.unmixed == 1 {
            "track will not be cleaned up as it has"
        } else {
            "tracks will not be cleaned up as they have"
        };
        ui.label(format!(
            "{} {tracks} not been successfully mixed.",
            summary.unmixed
        ));
    }
}

fn startup_dialog(
    ctx: &Context,
    theme: crate::theme::Theme,
    plan: &library::Cleanup,
) -> Option<Choice> {
    let modal=egui::Modal::new(egui::Id::unique("startup cleanup")).show(ctx,|ui|{
        ui.set_width((ctx.content_rect().width()-52.).min(460.));
        ui.spacing_mut().item_spacing.y=7.;
        ScrollArea::vertical().max_height((ctx.content_rect().height()-90.).max(56.)).show(ui,|ui|{
            cleanup_summary(ui,theme,plan);
            ui.weak(if plan.age_only() {
                "Only source tracks older than 14 days will be removed. Newer tracks and finished mixes will stay."
            } else {
                "Premix files exceed 1 GB. This includes all eligible source tracks, even recent ones. Finished mixes will stay."
            });
        });
        ui.separator();
        ui.horizontal_wrapped(|ui|{
            if theme.action(ui,Action::Nominal,"No",true,54.).clicked(){return Some(Choice::No);}
            if theme.action(ui,Action::Mark,"Don't show again",true,124.).clicked(){return Some(Choice::Never);}
            if theme.action(ui,Action::Danger,"Clean up",true,94.).clicked(){return Some(Choice::Clean);}
            None
        }).inner
    });
    modal
        .inner
        .or_else(|| modal.should_close().then_some(Choice::No))
}

impl Browser {
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }

    fn startup_prompt(&mut self, app: &mut App, ctx: &Context) {
        if !app.settings.cleanup_reminders || app.storage.is_err() {
            self.startup = false;
            self.offer = None;
            return;
        }
        if self.task.is_some()
            || app.wizard.is_some()
            || app.settings_open
            || app.job.is_some()
            || app.live.is_some()
            || app.save_count() > 0
            || app.close
            || app.close_error.is_some()
            || app.partial_recovery.is_some()
            || app.change.is_some()
            || !app.failures.is_empty()
            || app.updates.restarting
            || app.updates.popup_open()
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|i| i.viewport().close_requested())
        {
            return;
        }
        self.poll(app, ctx);
        if self.scan.is_some() {
            return;
        }
        if !self.error.is_empty() {
            self.startup = false;
            app.notice = std::mem::take(&mut self.error);
            return;
        }
        if self.offer.is_none() {
            self.offer = self.catalog.startup_plan(std::time::SystemTime::now());
            // Don't retain the entire library while the Recordings window is closed.
            self.catalog = Catalog::default();
            self.visible.clear();
            self.selected = None;
        }
        let Some(plan) = self.offer.as_ref() else {
            self.startup = false;
            return;
        };
        let Some(choice) = startup_dialog(ctx, app.settings.theme, plan) else {
            return;
        };
        self.startup = false;
        let plan = self.offer.take().unwrap();
        match choice {
            Choice::Clean => {
                self.run(Request::Cleanup(plan));
                ctx.request_repaint();
            }
            Choice::No => {}
            Choice::Never => {
                app.settings.cleanup_reminders = false;
                if let Err(e) = app.save() {
                    app.dirty = true;
                    app.notice = e;
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if self.open {
            ctx.send_viewport_cmd_to(id(), ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
        }
        self.open = true;
        self.offer = None;
        self.refresh = true;
        ctx.request_repaint();
    }

    fn run(&mut self, action: Request) {
        if self.task.is_some() {
            return;
        }
        self.error.clear();
        let cancel = if let Request::Transcribe(_, path, _) = &action {
            let progress = Progress::new(path);
            let cancel = progress.cancel.clone();
            self.progress = Some(progress);
            Some(cancel)
        } else {
            None
        };
        match thread::Builder::new()
            .name("recording action".into())
            .spawn(move || match action {
                Request::Transcribe(entry, path, config) => {
                    let cancel = cancel.unwrap();
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(());
                    }
                    let _guard = library::verified(&entry)?;
                    config.run(&path, &cancel)
                }
                Request::Cleanup(plan) => plan.run(),
                Request::Open(path, folder) => library::open(&path, folder),
                Request::Rename(entry, name) => library::rename(&entry, &name),
                Request::Delete(entry) => library::recycle(&entry, windows::recycle_folder),
                _ => unreachable!(),
            }) {
            Ok(task) => self.task = Some(task),
            Err(e) => {
                self.progress = None;
                self.error = e.to_string();
            }
        }
    }

    fn filter(&mut self, selected: Option<PathBuf>) {
        let query = self.query.trim().to_lowercase();
        self.visible = self
            .catalog
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| row.matches(&query).then_some(index))
            .collect();
        self.selected = self
            .visible
            .iter()
            .copied()
            .find(|&index| Some(&self.catalog.rows[index].dir) == selected.as_ref())
            .or_else(|| self.visible.first().copied());
    }

    pub(super) fn poll_task(&mut self, ctx: &Context) -> Option<String> {
        if self.task.as_ref().is_some_and(|t| t.is_finished()) {
            let transcribing = self.progress.take().is_some();
            self.refresh = true;
            if let Err(e) = self
                .task
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Recording action failed")))
            {
                if transcribing {
                    return Some(format!("Transcription failed. {e}"));
                }
                self.error = e.to_string();
            }
        }
        if self.task.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        None
    }

    fn poll(&mut self, app: &App, ctx: &Context) {
        let Ok(store) = &app.storage else {
            self.error = "Recording folder unavailable".into();
            return;
        };
        let root = store.folder(&app.settings);
        if root != self.root {
            self.root = root;
            self.refresh = true;
            self.catalog = Catalog::default();
            self.visible.clear();
            self.selected = None;
            self.dialog = None;
            self.offer = None;
            self.query.clear();
            self.error.clear();
        }
        let active = app.live.as_ref().and_then(|l| l.directory.get()).cloned();
        if active != self.active {
            self.active = active;
            self.refresh = true;
        }
        if self.scan.as_ref().is_some_and(|t| t.is_finished()) {
            let result = self
                .scan
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Folder scan failed")));
            if !self.refresh {
                let selected = self
                    .selected
                    .map(|index| self.catalog.rows[index].dir.clone());
                match result {
                    Ok(catalog) => self.catalog = catalog,
                    Err(e) => {
                        self.catalog = Catalog::default();
                        self.error = format!("Cannot read recording folder ({e})");
                    }
                }
                self.filter(selected);
            }
        }
        if self.refresh && self.scan.is_none() && self.task.is_none() {
            self.refresh = false;
            self.offer = None;
            let root = self.root.clone();
            match thread::Builder::new()
                .name("recordings list".into())
                .spawn(move || library::scan(&root))
            {
                Ok(scan) => self.scan = Some(scan),
                Err(e) => self.error = e.to_string(),
            }
        }
        if self.scan.is_some() || self.task.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn page(&mut self, app: &App, ui: &mut Ui, request: &mut Option<Request>) {
        let palette = app.settings.theme.palette();
        let busy = self.task.is_some();
        let margin = egui::Frame::side_top_panel(ui.style()).inner_margin(14);
        egui::Panel::top("library heading")
            .frame(margin)
            .resizable(false)
            .show(ui, |ui| {
                let heading = |ui: &mut Ui| {
                    ui.label(
                        RichText::new("RECORDINGS")
                            .size(22.)
                            .strong()
                            .color(palette.accent),
                    );
                    ui.separator();
                    ui.monospace(self.catalog.rows.len().to_string());
                    if self.scan.is_some() || busy {
                        ui.spinner();
                    }
                };
                let narrow = ui.available_width() < 780.;
                if narrow {
                    ui.horizontal(heading);
                }
                ui.horizontal(|ui| {
                    if !narrow {
                        heading(ui);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!busy, Button::new("Open folder")).clicked() {
                            *request = Some(Request::Open(self.root.clone(), true));
                        }
                        if ui.button("Refresh").clicked() {
                            self.error.clear();
                            *request = Some(Request::Refresh);
                        }
                        if app
                            .settings
                            .theme
                            .action(
                                ui,
                                Action::Pause,
                                "CLEANUP",
                                !busy && self.scan.is_none(),
                                78.,
                            )
                            .on_hover_text(
                                "Review source tracks across all recordings in this folder",
                            )
                            .clicked()
                        {
                            self.startup = false;
                            self.dialog = Some(Dialog::Cleanup(Some(self.catalog.cleanup_plan())));
                        }
                        ui.separator();
                        for (label, bytes, color) in [
                            ("Premix Size:", self.catalog.premix, palette.accent),
                            ("Total Size:", self.catalog.total, palette.nominal),
                        ] {
                            ui.label(
                                RichText::new(rounded_size(bytes))
                                    .monospace()
                                    .strong()
                                    .color(color),
                            );
                            ui.label(RichText::new(label).strong());
                        }
                    });
                });
                let path = self.root.display().to_string();
                ui.add(Label::new(RichText::new(&path).weak()).truncate())
                    .on_hover_text(path);
                if let Some(progress) = &self.progress {
                    progress.show(ui);
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
                if self.catalog.unreadable > 0 {
                    ui.weak(format!(
                        "{} session folders could not be read.",
                        self.catalog.unreadable
                    ));
                }
            });
        let width = (ui.available_width() * 0.36).clamp(235., 360.);
        egui::Panel::left("library sessions")
            .resizable(false)
            .exact_size(width)
            .frame(margin)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                let previous = self.query.clone();
                ui.horizontal(|ui| {
                    let available =
                        ui.available_width() - if self.query.is_empty() { 0. } else { 52. };
                    ui.add_sized(
                        [available, 29.],
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text("Search name, source or date"),
                    );
                    if !self.query.is_empty() && ui.small_button("Clear").clicked() {
                        self.query.clear();
                    }
                });
                if self.query != previous {
                    self.filter(None);
                }
                let visible = &self.visible;
                ui.horizontal(|ui| {
                    ui.small("NEWEST FIRST");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.small(format!("{} sessions", visible.len()));
                    });
                });
                const ROW_HEIGHT: f32 = 46.;
                ui.spacing_mut().item_spacing.y = 4.;
                ScrollArea::vertical()
                    .id_salt("sessions")
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_HEIGHT, visible.len(), |ui, range| {
                        for &index in &visible[range] {
                            let row = &self.catalog.rows[index];
                            let selected = self.selected == Some(index);
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), ROW_HEIGHT),
                                egui::Sense::click(),
                            );
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Button, true, &row.title)
                            });
                            if response.clicked() {
                                self.selected = Some(index);
                            }
                            let v = ui.visuals();
                            let bg = if selected {
                                v.selection.bg_fill
                            } else if response.hovered() || response.has_focus() {
                                v.widgets.hovered.bg_fill
                            } else {
                                v.window_fill
                            };
                            let p = ui.painter_at(rect);
                            p.rect_filled(rect, 0., bg);
                            if selected || response.has_focus() {
                                p.rect_filled(
                                    egui::Rect::from_min_size(rect.min, vec2(3., ROW_HEIGHT)),
                                    0.,
                                    palette.accent,
                                );
                            }
                            let x = rect.left() + 11.;
                            let y = rect.top();
                            let mut title_x = x;
                            if let Some(error) = row.failed_mix(app) {
                                let mut button_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .id_salt(("mix failure", &row.dir))
                                        .max_rect(egui::Rect::from_min_size(
                                            egui::pos2(x, y + 3.),
                                            vec2(60., 20.),
                                        ))
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                button_ui.spacing_mut().interact_size.y = 20.;
                                let error_button = app.settings.theme.action(
                                    &mut button_ui,
                                    Action::Danger,
                                    "ERROR",
                                    true,
                                    52.,
                                );
                                title_x = error_button.rect.right() + 6.;
                                if error_button.on_hover_text(error).clicked() {
                                    self.selected = Some(index);
                                }
                            }
                            let title = egui::WidgetText::from(RichText::new(&row.title).strong())
                                .into_galley(
                                    ui,
                                    Some(egui::TextWrapMode::Truncate),
                                    rect.right() - title_x - 8.,
                                    egui::TextStyle::Body,
                                );
                            p.galley(
                                egui::pos2(title_x, y + 4.),
                                title,
                                ui.visuals().text_color(),
                            );
                            p.text(
                                egui::pos2(x, y + 34.),
                                egui::Align2::LEFT_CENTER,
                                &row.date,
                                egui::FontId::monospace(12.),
                                ui.visuals().weak_text_color(),
                            );
                            response.on_hover_text(&row.title);
                        }
                    });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(18))
            .show(ui, |ui| {
                let Some(index) = self.selected else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.32);
                        let empty = self.catalog.rows.is_empty();
                        ui.heading(if self.scan.is_some() {
                            "Reading recordings…"
                        } else if empty {
                            "No recordings yet"
                        } else {
                            "No matches"
                        });
                        ui.weak(if empty {
                            "Saved sessions will appear here."
                        } else {
                            "Try a source name or a date like 2026-12-12."
                        });
                    });
                    return;
                };
                let row = &self.catalog.rows[index];
                ScrollArea::vertical()
                    .id_salt(("details", &row.dir))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        details(app, ui, row, busy, &mut self.dialog, request);
                    });
            });
        if let Some(dialog) = &mut self.dialog
            && dialog.show(ui.ctx(), app, request)
        {
            self.dialog = None;
        }
    }
}

fn transcript_button(
    ui: &mut Ui,
    busy: bool,
    path: &std::path::Path,
    request: &mut Option<Request>,
) {
    if ui
        .add_enabled(!busy, Button::new("Transcript"))
        .on_hover_text("Open the existing .txt file")
        .clicked()
    {
        *request = Some(Request::Open(path.with_extension("txt"), false));
    }
}

fn details(
    app: &App,
    ui: &mut Ui,
    row: &Entry,
    busy: bool,
    dialog: &mut Option<Dialog>,
    request: &mut Option<Request>,
) {
    ui.spacing_mut().item_spacing.y = 9.;
    let theme = app.settings.theme;
    let (state, color, frames) = row.state(app);
    let editable = row.complete
        && app.saving.as_ref().is_none_or(|s| s.dir != row.dir)
        && !app.exports.iter().any(|r| r.dir == row.dir)
        && app
            .live
            .as_ref()
            .is_none_or(|l| l.directory.get() != Some(&row.dir));
    ui.horizontal_wrapped(|ui| {
        if state != "Completed" {
            ui.colored_label(color, RichText::new(state.to_uppercase()).strong());
            ui.separator();
        }
        ui.weak(&row.date);
    });
    ui.add(Label::new(RichText::new(&row.title).size(23.).strong()).wrap());
    let count = row.sources.len();
    ui.horizontal_wrapped(|ui| {
        ui.monospace(duration(frames));
        ui.separator();
        ui.label(format!(
            "{count} source{}",
            if count == 1 { "" } else { "s" }
        ));
        ui.separator();
        ui.label(size(row.bytes));
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!busy, Button::new("Show in Explorer"))
            .clicked()
        {
            *request = Some(Request::Open(row.dir.clone(), true));
        }
        if editable && ui.add_enabled(!busy, Button::new("Rename")).clicked() {
            *dialog = Some(Dialog::Name(row.clone(), row.title.clone()));
        }
    });
    ui.separator();
    if !editable {
        if let Some(error) = row.failed_mix(app) {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.label(row.sources.join("  /  "));
        if !row.complete
            && let Some(plan) = app.pending.ready.iter().find(|p| p.dir == row.dir)
        {
            ui.label("Recovery keeps the original audio and saves new files in a separate folder.");
            let enabled = app.job.is_none()
                && app.scans.sessions.is_none()
                && !busy
                && !app.close
                && !app.updates.restarting;
            if theme
                .action(
                    ui,
                    Action::Record,
                    if plan.missing.is_empty() {
                        "Recover"
                    } else {
                        "Partial recovery…"
                    },
                    enabled,
                    110.,
                )
                .clicked()
            {
                *request = Some(Request::Recover(plan.clone()));
            }
        } else {
            ui.weak("Audio files appear here when export finishes.");
        }
        return;
    }
    for mix in [true, false] {
        let files = row.audio.iter().filter(|a| a.mix == mix);
        let count = files.clone().count();
        if count == 0 {
            continue;
        }
        ui.add_space(3.);
        ui.colored_label(
            theme.palette().accent,
            RichText::new(if !mix {
                "SOURCE TRACKS"
            } else if count > 1 {
                "SPLIT MIX"
            } else {
                "MIX"
            })
            .strong(),
        );
        for audio in files {
            let name = audio.path.file_name().unwrap().to_string_lossy();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!busy && audio.bytes.is_some(), Button::new("Open"))
                    .on_hover_text("Open in the default audio player")
                    .clicked()
                {
                    *request = Some(Request::Open(audio.path.clone(), false));
                }
                let config = &app.settings.transcription;
                if audio.transcript {
                    transcript_button(ui, busy, &audio.path, request);
                } else {
                    let enabled = !busy
                        && config.valid_name()
                        && audio.bytes.is_some_and(|n| n > 0)
                        && !app.close
                        && !app.updates.restarting;
                    let hint = if !config.valid_name() {
                        "Choose Faster Whisper XXL in Settings → Transcription."
                    } else {
                        "Requires an available audio file and no other library task."
                    };
                    if ui
                        .add_enabled(enabled, Button::new("Transcribe"))
                        .on_disabled_hover_text(hint)
                        .on_hover_text("Save a .txt transcript beside this file")
                        .clicked()
                    {
                        *request = Some(Request::Transcribe(
                            row.clone(),
                            audio.path.clone(),
                            config.clone(),
                        ));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.weak(audio.bytes.map(size).unwrap_or_else(|| "Missing".into()));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(name.as_ref()).truncate())
                            .on_hover_text(audio.path.display().to_string());
                    });
                });
            });
        }
    }
    if !row.cleaned_transcripts.is_empty() {
        ui.add_space(3.);
        ui.colored_label(
            theme.palette().accent,
            RichText::new("TRANSCRIPTS FROM REMOVED TRACKS").strong(),
        );
        for path in &row.cleaned_transcripts {
            ui.horizontal(|ui| {
                transcript_button(ui, busy, path, request);
                ui.add(Label::new(path.file_name().unwrap().to_string_lossy().as_ref()).truncate())
                    .on_hover_text(path.display().to_string());
            });
        }
    }
    ui.add_space(10.);
    ui.separator();
    if row.inventory.is_some() {
        if ui
            .add_enabled(
                !busy,
                Button::new(RichText::new("Delete recording…").color(ui.visuals().error_fg_color)),
            )
            .clicked()
        {
            *dialog = Some(Dialog::Delete(row.clone()));
        }
    } else {
        ui.weak(
            "Deletion is disabled for sessions with extra files, missing files or recovery data.",
        );
    }
}

impl Dialog {
    fn show(&mut self, ctx: &Context, app: &App, request: &mut Option<Request>) -> bool {
        let modal = egui::Modal::new(egui::Id::unique("recording action")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.).min(460.));
            ui.spacing_mut().item_spacing.y = 10.;
            match self {
                Self::Cleanup(plan) => {
                    if let Some(summary) = plan.as_ref() {
                        let theme = app.settings.theme;
                        cleanup_summary(ui, theme, summary);
                        ui.separator();
                        let enabled = summary.bytes > 0;
                        ui.horizontal(|ui| {
                            if theme
                                .action(ui, Action::Nominal, "CANCEL", true, 96.)
                                .clicked()
                            {
                                ui.close();
                            }
                            if theme
                                .action(ui, Action::Danger, "DELETE", enabled, 96.)
                                .clicked()
                            {
                                *request = Some(Request::Cleanup(plan.take().unwrap()));
                            }
                        });
                    }
                }
                Self::Name(row, text) => {
                    ui.heading("Rename recording");
                    ui.label("Only the display name changes. Files keep their original names.");
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .desired_width(f32::INFINITY)
                            .char_limit(100),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            ui.close();
                        }
                        if ui
                            .add_enabled(!text.trim().is_empty(), Button::new("Save name"))
                            .clicked()
                        {
                            *request = Some(Request::Rename(row.clone(), text.clone()));
                        }
                    });
                }
                Self::Delete(row) => {
                    ui.heading("Move recording to the Recycle Bin?");
                    ui.add(Label::new(row.dir.display().to_string()).wrap());
                    ui.label(format!(
                        "The folder and these files will be removed ({})",
                        size(row.bytes)
                    ));
                    ScrollArea::vertical()
                        .max_height(ctx.content_rect().height() * 0.35)
                        .show(ui, |ui| {
                            for (name, _, _) in row.inventory.as_ref().unwrap() {
                                ui.add(Label::new(name).wrap());
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            ui.close();
                        }
                        if app
                            .settings
                            .theme
                            .action(ui, Action::Danger, "Move to Recycle Bin", true, 145.)
                            .clicked()
                        {
                            *request = Some(Request::Delete(row.clone()));
                        }
                    });
                }
            }
        });
        modal.should_close() || request.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{recorder::tests::fixture, session::tests::Temp, theme::Theme};
    use std::{fs, time::Instant};

    #[test]
    fn failed_cleanup_reaches_recorder_after_startup_prompt_closes() {
        let mut app = fixture();
        let ctx = Context::default();
        app.recordings.task = Some(thread::spawn(|| {
            Err(io::Error::other("Cleanup incomplete"))
        }));
        let start = Instant::now();
        while app.recordings.busy() {
            assert!(start.elapsed() < Duration::from_secs(5));
            let mut out = ctx.run_ui(Default::default(), |ui| {
                app.poll_jobs(ui.ctx());
                app.recordings_window(ui.ctx());
            });
            out.textures_delta.clear();
        }
        assert_eq!(app.notice, "Cleanup incomplete");
        assert!(app.recordings.error.is_empty());
    }

    #[test]
    fn transcription_failure_stops_exit_even_with_library_closed() {
        let mut app = fixture();
        let ctx = Context::default();
        app.recordings.progress = Some(Progress::new(std::path::Path::new("mix.mp3")));
        let (tx, rx) = std::sync::mpsc::channel();
        app.recordings.task = Some(thread::spawn(move || {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Err(io::Error::other(
                "Copy the completed transcript from backup.txt",
            ))
        }));
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let mut out = ctx.run_ui(input, |ui| app.poll_jobs(ui.ctx()));
        out.textures_delta.clear();
        assert!(
            out.viewport_output[&ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::CancelClose)
        );
        assert!(app.close);
        tx.send(()).unwrap();
        let start = Instant::now();
        while app.recordings.busy() {
            assert!(start.elapsed() < Duration::from_secs(5));
            let mut out = ctx.run_ui(Default::default(), |ui| app.poll_jobs(ui.ctx()));
            out.textures_delta.clear();
            assert!(
                !out.viewport_output[&ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::Close)
            );
        }
        assert!(!app.close && app.recordings.progress.is_none());
        assert!(app.failures[0].contains("backup.txt"));
    }

    #[test]
    fn startup_choices_are_explicit_and_opt_out_persists() {
        for (button, theme) in [
            ("No", Theme::Original),
            ("Don't show again", Theme::Modern),
            ("Clean up", Theme::Mono),
        ] {
            let temp = Temp::new();
            let path = temp.0.join("settings.json");
            let mut app = fixture();
            app.storage = Ok(crate::storage::Storage {
                path: path.clone(),
                installed: false,
                fallback: false,
            });
            app.settings.theme = theme;
            let ctx = Context::default();
            theme.apply(&ctx);
            let mut browser = Browser {
                startup: true,
                root: temp.0.join(&app.settings.folder),
                catalog: Catalog {
                    premix: (1 << 30) + 1,
                    ..Default::default()
                },
                ..Default::default()
            };
            let draw = |browser: &mut Browser, app: &mut App, events| {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        events,
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(420., 350.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        if browser.startup {
                            browser.startup_prompt(app, ui.ctx());
                        }
                    },
                );
                out.textures_delta.clear();
                out.shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t)
                            if s.clip_rect.contains(t.visual_bounding_rect().center()) =>
                        {
                            Some((
                                t.galley.text().to_owned(),
                                t.visual_bounding_rect().center(),
                            ))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            app.live = Some(project::Live::new(&app.settings).0);
            assert!(draw(&mut browser, &mut app, vec![]).is_empty());
            assert!(browser.startup && browser.offer.is_none());
            app.live = None;
            draw(&mut browser, &mut app, vec![]);
            let items = draw(&mut browser, &mut app, vec![]);
            assert!(items.iter().any(|(s, _)| s.contains("This is permanent.")));
            let pos = items.iter().find(|(s, _)| s == button).unwrap().1;
            assert!(!browser.busy());
            for pressed in [true, false] {
                draw(
                    &mut browser,
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            assert!(!browser.startup && browser.offer.is_none());
            assert_eq!(browser.busy(), button == "Clean up");
            assert_eq!(app.settings.cleanup_reminders, button != "Don't show again");
            if button == "Don't show again" {
                let saved: project::Settings =
                    serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                assert!(!saved.cleanup_reminders);
                browser.startup = true;
                draw(&mut browser, &mut app, vec![]);
                assert!(!browser.startup && browser.scan.is_none());
            } else {
                assert!(!path.exists());
            }
        }
    }

    #[test]
    fn rounded_storage_uses_largest_unit() {
        for (bytes, expected) in [
            (0, "0 KB"),
            (1, "1 KB"),
            (1536, "2 KB"),
            (2_700_000, "3 MB"),
            (1 << 30, "1 GB"),
            (5 << 29, "3 GB"),
        ] {
            assert_eq!(rounded_size(bytes), expected);
        }
    }

    #[test]
    fn cleanup_dialog_needs_confirmation_and_disables_empty_deletion() {
        let app = fixture();
        for (bytes, unmixed, button) in [
            (0, 2, "DELETE"),
            (1 << 20, 0, "CANCEL"),
            (1 << 20, 1, "DELETE"),
        ] {
            let ctx = Context::default();
            app.settings.theme.apply(&ctx);
            let catalog = Catalog {
                premix: bytes,
                unmixed,
                ..Default::default()
            };
            let mut dialog = Dialog::Cleanup(Some(catalog.cleanup_plan()));
            let mut request = None;
            let mut draw = |events| {
                let mut closed = false;
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        events,
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(620., 390.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        closed = dialog.show(ui.ctx(), &app, &mut request);
                    },
                );
                out.textures_delta.clear();
                let labels = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some((
                            t.galley.text().to_owned(),
                            t.visual_bounding_rect().center(),
                        )),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                (closed, labels)
            };
            draw(vec![]);
            let (closed, labels) = draw(vec![]);
            assert!(!closed);
            assert!(labels.iter().any(|(label, _)| {
                label.contains(&format!("This will recover {}", rounded_size(bytes)))
                    && label.ends_with("This is permanent.")
            }));
            assert_eq!(
                labels
                    .iter()
                    .any(|(l, _)| l.contains("not been successfully mixed")),
                unmixed > 0
            );
            let pos = labels.iter().find(|(l, _)| l == button).unwrap().1;
            for pressed in [true, false] {
                let (closed, _) = draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]);
                assert_eq!(closed, !pressed && bytes > 0);
            }
            assert_eq!(
                matches!(request, Some(Request::Cleanup(_))),
                bytes > 0 && button == "DELETE"
            );
        }
    }

    #[test]
    fn folder_edit_replaces_pending_recovery_even_during_scan() {
        let temp = Temp::new();
        let mut app = fixture();
        app.storage = Ok(crate::storage::Storage {
            path: temp.0.join("settings.json"),
            installed: false,
            fallback: false,
        });
        let ctx = Context::default();
        let make_session = |folder: &str| {
            let dir = temp.0.join(folder).join("DUMMY-rec-1797000000000-0");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("session.json"),
                serde_json::to_vec(&serde_json::json!({
                    "options":app.settings,"frames":1,"complete":false
                }))
                .unwrap(),
            )
            .unwrap();
            fs::write(dir.join("source-01.pcm"), [0; 4]).unwrap();
            dir
        };
        let old = make_session("old");
        let new = make_session("new");
        let wait = |app: &mut crate::App| {
            let start = Instant::now();
            while app.scans.sessions.is_some() {
                app.poll_scans(&ctx);
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(1));
            }
        };
        app.settings.folder = "old".into();
        app.scan_sessions();
        wait(&mut app);
        assert_eq!(app.pending.ready[0].dir, old);
        app.partial_recovery = Some(app.pending.ready[0].clone());
        app.scan_sessions();
        app.settings.folder = "new".into();
        app.poll_scans(&ctx);
        assert!(app.partial_recovery.is_none());
        assert!(app.pending.ready.is_empty());
        wait(&mut app);
        assert_eq!(app.pending.ready.len(), 1);
        assert_eq!(app.pending.ready[0].dir, new);
    }

    #[test]
    fn folder_switch_during_scan_and_minimum_window_across_themes() {
        let temp = Temp::new();
        let mut app = fixture();
        app.storage = Ok(crate::storage::Storage {
            path: temp.0.join("settings.json"),
            installed: false,
            fallback: false,
        });
        let mut browser = Browser::default();
        let ctx = Context::default();
        browser.poll(&app, &ctx);
        app.settings.folder = "new library".into();
        let root = temp.0.join("new library");
        let dir = root.join("DUMMY-rec-1797000000000-0");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&serde_json::json!({
                "options":app.settings, "frames":48000, "complete":true
            }))
            .unwrap(),
        )
        .unwrap();
        for name in ["session.lock", "mix.mp3", "01-Default microphone.flac"] {
            fs::write(dir.join(name), []).unwrap();
        }
        browser.poll(&app, &ctx);
        let start = Instant::now();
        while browser.scan.is_some() {
            browser.poll(&app, &ctx);
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "scan stalled at {:?}",
                browser.root
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(browser.root, root);
        assert_eq!(browser.catalog.rows.len(), 1);
        let row = &browser.catalog.rows[0];
        assert!(row.matches("microphone"));
        assert!(row.matches(&row.date[..10]));
        assert!(!row.matches("discord"));
        assert_eq!(row.state(&app).0, "Completed");
        let (live, _) = project::Live::new(&app.settings);
        live.directory.set(dir).unwrap();
        app.live = Some(live);
        assert_eq!(row.state(&app).0, "Recording");
        app.live = None;
        let mut interrupted = row.clone();
        interrupted.dir = root.join("interrupted");
        interrupted.complete = false;
        interrupted.title = "Interrupted".into();
        let mut failed = interrupted.clone();
        failed.dir = root.join("failed");
        failed.title = "Failed".into();
        failed.mix_error = Some("Mix failed".into());
        browser.catalog.rows.extend([failed, interrupted]);
        browser.filter(None);
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            app.settings.theme = theme;
            theme.apply(&ctx);
            let mut draw = || {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(620., 390.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        browser.page(&app, ui, &mut None);
                    },
                )
            };
            draw().textures_delta.clear();
            let mut out = draw();
            out.textures_delta.clear();
            let labels: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if s.clip_rect.contains(t.visual_bounding_rect().center()) =>
                    {
                        Some(t.galley.text())
                    }
                    _ => None,
                })
                .collect();
            assert!(!labels.iter().any(|s| s.eq_ignore_ascii_case("completed")));
            assert_eq!(labels.iter().filter(|&&s| s == "00:00:01").count(), 1);
            assert_eq!(labels.iter().filter(|&&s| s == "ERROR").count(), 1);
            let position = |label: &str| {
                out.shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == label => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            let badge = position("ERROR");
            assert!(badge.right() < position("Failed").left());
            assert!((badge.center().y - position("Failed").center().y).abs() < 5.);
            for name in [
                "RECORDINGS",
                "Total Size:",
                "Premix Size:",
                "CLEANUP",
                "Refresh",
                "Default microphone",
                "Rename",
                "Open",
                "mix.mp3",
                "SOURCE TRACKS",
            ] {
                assert!(
                    labels.contains(&name),
                    "{theme:?} missing {name}: {labels:?}"
                );
            }
        }
    }
}
