use super::{CURRENT, Release, Result, check, download, install, latest, now};
use crate::{App, theme::Action};
use eframe::egui;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

enum Response {
    Checked(Option<Release>, bool),
    Prepared(install::Staged),
}

#[derive(Default)]
pub struct Updates {
    worker: Option<thread::JoinHandle<Result<Response>>>,
    available: Option<Release>,
    staged: Option<install::Staged>,
    progress: Option<Arc<AtomicUsize>>,
    status: String,
    popup: bool,
    restart_requested: bool,
    pub(crate) restarting: bool,
}

impl Updates {
    pub(crate) fn popup_open(&self) -> bool {
        self.popup && self.available.is_some()
    }

    fn run(&mut self, work: impl FnOnce() -> Result<Response> + Send + 'static) {
        match thread::Builder::new()
            .name("GitHub updates".into())
            .spawn(work)
        {
            Ok(job) => self.worker = Some(job),
            Err(e) => {
                self.status = format!("Could not start the update task: {e}");
                self.progress = None;
            }
        }
    }
}

// A close during network I/O cancels staging without waiting for the network.
// Once the short local staging phase starts, let its folder guard clean up.
impl Drop for Updates {
    fn drop(&mut self) {
        if let Some(progress) = &self.progress
            && progress.swap(super::CANCELLED, Relaxed) == super::STAGING
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

impl App {
    pub(crate) fn check_updates(&mut self, manual: bool) {
        if self.updates.worker.is_some()
            || self.updates.staged.is_some()
            || (!manual && !self.settings.auto_updates)
        {
            return;
        }
        let Ok(store) = &self.storage else {
            self.updates.status = "Updates unavailable until settings can be loaded.".into();
            return;
        };
        let folder = store.path.parent().unwrap().to_owned();
        let skip = self.settings.skipped_version.clone();
        self.updates.status = "Checking GitHub…".into();
        self.updates.run(move || {
            check(&folder, manual, skip.as_deref(), now(), latest)
                .map(|r| Response::Checked(r, manual))
        });
    }
    fn update_idle(&self) -> bool {
        !self.close
            && self.failures.is_empty()
            && !self.updates.restarting
            && self.job.is_none()
            && self.live.is_none()
            && self.save_count() == 0
            && !self.recordings.busy()
            && self.wizard.is_none()
            && !self.settings_open
            && self.close_error.is_none()
            && self.partial_recovery.is_none()
    }

    pub(crate) fn poll_updates(&mut self, ctx: &egui::Context) {
        let idle = self.update_idle() && !ctx.input(|i| i.viewport().close_requested());
        if !idle {
            self.updates.restart_requested = false;
        }
        let u = &mut self.updates;
        if u.worker.as_ref().is_some_and(|w| w.is_finished()) {
            let result = u
                .worker
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err("Update task stopped unexpectedly.".into()));
            u.progress = None;
            match result {
                Ok(Response::Checked(release, manual)) => {
                    u.available = release;
                    u.popup = manual && u.available.is_some();
                    u.status = if let Some(release) = &u.available {
                        format!("{} is available.", release.tag_name)
                    } else {
                        "No newer stable release available.".into()
                    };
                }
                Ok(Response::Prepared(staged)) => {
                    u.staged = Some(staged);
                    u.status = "Download verified. Ready to restart.".into();
                }
                Err(e) => {
                    u.status = e;
                    u.restart_requested = false;
                }
            }
        }
        if u.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if idle && u.restart_requested && u.staged.is_some() {
            u.restart_requested = false;
            if self.dirty
                && let Err(e) = self.save()
            {
                self.updates.status = format!("Cannot restart until settings are saved. {e}");
                return;
            }
            match self.updates.staged.take().unwrap().launch() {
                Ok(()) => {
                    self.updates.restarting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(e) => self.updates.status = format!("Could not start the updater. {e}"),
            }
        }
    }

    pub(crate) fn update_indicator(&mut self, ui: &mut egui::Ui) {
        if self.updates.available.is_some() {
            let (r, response) = ui.allocate_exact_size(egui::vec2(12., 22.), egui::Sense::click());
            ui.painter().circle_filled(
                r.center(),
                if response.hovered() { 5. } else { 3.5 },
                self.settings.theme.palette().nominal,
            );
            if response.on_hover_text("Update available").clicked() {
                self.updates.popup = true;
            }
        }
    }

    pub(crate) fn update_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.updates.worker.is_none() && self.updates.staged.is_none(),
                    egui::Button::new("Check for updates"),
                )
                .clicked()
            {
                self.check_updates(true);
            }
            if self.updates.available.is_some() && ui.button("View update").clicked() {
                self.updates.popup = true;
            }
        });
        if !self.updates.status.is_empty() {
            ui.label(&self.updates.status);
        }
    }

    pub(crate) fn update_popup(&mut self, ctx: &egui::Context) {
        if !self.updates.popup {
            return;
        }
        let idle = self.update_idle();
        let installed = self.storage.as_ref().is_ok_and(|s| s.installed);
        let read_only = !self.storage.as_ref().is_ok_and(|s| !s.fallback);
        let u = &mut self.updates;
        let Some(r) = u.available.as_ref() else {
            return;
        };
        let theme = self.settings.theme;
        let mut open = true;
        let mut skip = false;
        let mut install = false;
        let mut later = false;
        egui::Window::new("DUMMY:rec update")
            .open(&mut open)
            .collapsible(false)
            .default_width(440.)
            .max_width((ctx.content_rect().width() - 36.).min(500.))
            .max_height((ctx.content_rect().height() - 60.).max(160.))
            .vscroll(true)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Installed  v{CURRENT}"));
                    ui.separator();
                    let version = egui::RichText::new(format!("Available  {}", r.tag_name)).strong();
                    ui.colored_label(theme.palette().nominal, version);
                });
                ui.separator();
                ui.strong("Release notes");
                egui::ScrollArea::vertical().max_height(180.).show(ui, |ui| {
                    let notes = r.body.as_deref().filter(|s| !s.trim().is_empty())
                        .unwrap_or("No release notes provided.");
                    // Plain text only. Bound layout work on the recorder's UI thread.
                    let end = notes.floor_char_boundary(8192);
                    ui.add(egui::Label::new(&notes[..end]).wrap());
                    if end < notes.len() {
                        ui.weak("See GitHub for the full notes.");
                    }
                });
                ui.hyperlink_to("View on GitHub", &r.html_url);
                if let Some(p) = &u.progress {
                    let pct = p.load(Relaxed).min(100);
                    ui.add(egui::ProgressBar::new(pct as f32 / 100.).show_percentage());
                }
                ui.label(&u.status);
                if installed {
                    ui.label("Download DUMMY-rec-Setup.exe via View on GitHub. Finish exports and close DUMMY:rec before running setup.");
                } else if read_only {
                    ui.label("Read-only installation. Download the EXE from GitHub and replace it after closing the app.");
                } else if !idle {
                    ui.label("Finish recording and exporting, then close Settings to restart.");
                }
                ui.horizontal_wrapped(|ui| {
                    if !installed {
                        let label = if u.staged.is_some() { "Restart now" } else { "Download & Restart" };
                        let enabled = idle && !read_only && u.worker.is_none();
                        install = theme.action(ui, Action::Record, label, enabled, 140.).clicked();
                    }
                    later = ui.button("Remind me later").clicked();
                    skip = ui.add_enabled(u.worker.is_none(), egui::Button::new("Skip version")).clicked();
                });
            });
        if skip {
            self.settings.skipped_version = Some(r.tag_name.clone());
            self.dirty = true;
            u.status = format!("Skipped {}.", r.tag_name);
            u.available = None;
            u.staged = None;
            open = false;
        } else if install {
            u.restart_requested = true;
            if u.staged.is_none() {
                let shown = r.clone();
                let progress = Arc::new(AtomicUsize::new(0));
                u.progress = Some(progress.clone());
                u.status = "Downloading and verifying the release…".into();
                u.run(move || download(&shown, &progress).map(Response::Prepared));
            }
            ctx.request_repaint();
        }
        if later || !open {
            u.popup = false;
            u.restart_requested = false;
        }
    }
}

#[cfg(test)]
impl Updates {
    pub(crate) fn fixture_release(&mut self) {
        self.available = Some(super::tests::release("v99.0.0"));
        self.popup = true;
    }
    pub(crate) fn checking(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn request_restart(&mut self) {
        self.restart_requested = true;
    }
    pub(crate) fn restart_requested(&self) -> bool {
        self.restart_requested
    }
}
