use crate::{
    App,
    project::{Settings, Source, Track},
    storage, windows,
};
use eframe::egui;
use std::path::Path;

pub struct Wizard {
    favorites: Vec<Track>,
    query: String,
    error: String,
}

enum Action {
    Save,
    Skip,
    Refresh,
}

fn suggestions(choices: &[Track], default_id: Option<&str>) -> Vec<Track> {
    let mut rows = vec![Track::new(Source::Input(None), "Default microphone")];
    for t in choices {
        if let Source::Input(Some(id)) = &t.source
            && Some(id.as_str()) != default_id
            && !rows.iter().any(|row| row.source == t.source)
        {
            let label = t.display_name();
            rows.push(Track::new(t.source.clone(), label));
            if rows.len() == 5 {
                break;
            }
        }
    }
    rows.extend([
        Track::new(Source::Discord, "Discord"),
        Track::new(Source::Firefox, "Firefox"),
        Track::new(Source::Chrome, "Chrome"),
        Track::new(Source::Spotify, "Spotify"),
    ]);
    rows
}

fn running(choices: &[Track], query: &str) -> Vec<Track> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return vec![];
    }
    let mut matches = vec![];
    for t in choices {
        let Source::App(path) = &t.source else {
            continue;
        };
        let name = path.rsplit('\\').next().unwrap_or_default();
        if !name.to_lowercase().contains(&query) {
            continue;
        }
        if let Some(key) = Source::featured(name) {
            let label = match key {
                Source::Firefox => "Firefox",
                Source::Chrome => "Chrome",
                Source::Spotify => "Spotify",
                Source::Discord => "Discord",
                _ => name,
            };
            matches.push(Track::new(key, label));
        } else {
            matches.push(t.clone());
        }
    }
    matches.sort_by_cached_key(|t| t.display_name().to_lowercase());
    matches.dedup_by(|a, b| a.source.overlaps(&b.source));
    matches
}

impl Wizard {
    pub fn new(settings: &Settings) -> Self {
        Self {
            favorites: settings.favorites.clone(),
            query: String::new(),
            error: String::new(),
        }
    }
    fn select_file(&mut self, path: &Path) -> Result<(), String> {
        if !path.is_file()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err("Choose an existing Windows program (.exe).".into());
        }
        let full = path.to_str().ok_or("The program path cannot be saved.")?;
        let name = path.file_stem().unwrap().to_string_lossy();
        let source = Source::App(full.to_owned());
        if let Some(existing) = self
            .favorites
            .iter_mut()
            .find(|t| t.source.overlaps(&source))
        {
            existing.source = source;
        } else {
            self.favorites.push(Track::new(source, name));
        }
        self.query.clear();
        Ok(())
    }
    fn finish(&self, current: &Settings, save: bool) -> Settings {
        let mut next = current.clone();
        if save {
            next.favorites = self.favorites.clone();
        }
        next.onboarding_done = true;
        next
    }
    fn option(&mut self, ui: &mut egui::Ui, t: &Track) {
        let mut checked = self.favorites.iter().any(|f| f.source.overlaps(&t.source));
        let response = ui.checkbox(&mut checked, t.display_name());
        if response.changed() {
            storage::toggle(&mut self.favorites, t);
        }
        if let Source::App(path) = &t.source {
            response.on_hover_text(path);
        }
    }
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        choices: &[Track],
        default_id: Option<&str>,
        first: bool,
    ) -> Option<Action> {
        let mut action = None;
        let suggested = suggestions(choices, default_id);
        let short = ui.available_height() < 250.;
        if !short {
            ui.add_space(6.);
        }
        ui.heading(if first {
            "Welcome to DUMMY:rec"
        } else {
            "Edit favorites"
        });
        if !short {
            ui.label("Choose favorites for quick access in Add source. This won’t change your recording sources.");
        }
        ui.separator();
        let height = (ui.available_height() - 58.).max(36.);
        egui::ScrollArea::vertical()
            .id_salt("wizard")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Microphones");
                    let info = ui.add_sized(
                        [18., 18.],
                        egui::Button::new(egui::RichText::new("i").strong())
                            .corner_radius(9),
                    );
                    let help = "Default microphone follows your Windows input setting, even if you change it during recording.\n\nChoose a named microphone to always use that device. If it disconnects, DUMMY:rec records silence on that track until it reconnects.";
                    if egui::Popup::from_toggle_button_response(&info)
                        .width(270.)
                        .show(|ui| ui.label(help))
                        .is_none()
                    {
                        info.on_hover_text(help);
                    }
                });
                let split = suggested.len() - 4;
                for t in &suggested[..split] {
                    self.option(ui, t);
                }
                ui.add_space(5.);
                ui.strong("Popular apps");
                ui.horizontal_wrapped(|ui| {
                    for t in &suggested[split..] {
                        self.option(ui, t);
                    }
                });
                ui.add_space(5.);
                ui.strong("Running apps");
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 85.).max(120.);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text("Search by program name")
                            .desired_width(width),
                    );
                    if ui.button("Refresh").clicked() {
                        action = Some(Action::Refresh);
                    }
                });
                if !self.query.trim().is_empty() {
                    let results = running(choices, &self.query);
                    if results.is_empty() {
                        ui.weak("No matching running apps. Try Refresh or browse below.");
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("matches")
                        .max_height(105.)
                        .show(ui, |ui| {
                            for t in results {
                                self.option(ui, &t);
                            }
                        });
                }
                ui.add_space(5.);
                ui.strong("Program isn’t running?");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Find on computer…").clicked() {
                        self.error = windows::browse_program()
                            .and_then(|file| match file {
                                Some(path) => self.select_file(&path),
                                None => Ok(()),
                            })
                            .err()
                            .unwrap_or_default();
                    }
                    ui.weak("Choose an .exe without opening it.");
                });
                let extra: Vec<_> = self
                    .favorites
                    .iter()
                    .filter(|f| !suggested.iter().any(|t| t.source.overlaps(&f.source)))
                    .cloned()
                    .collect();
                if !extra.is_empty() {
                    ui.strong("Other favorites");
                    for t in extra {
                        self.option(ui, &t);
                    }
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
            });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save favorites").clicked() {
                action = Some(Action::Save);
            }
            if ui.button(if first { "Skip" } else { "Cancel" }).clicked() {
                action = Some(Action::Skip);
            }
            ui.weak(format!("{} selected", self.favorites.len()));
        });
        action
    }
}

impl App {
    pub(super) fn onboarding(&mut self, ui: &mut egui::Ui) {
        let first = !self.settings_open;
        let wizard = self.wizard.as_mut().unwrap();
        let Some(action) = wizard.show(ui, &self.choices, self.default_input.as_deref(), first)
        else {
            return;
        };
        match action {
            Action::Refresh => {
                self.scan();
                return;
            }
            Action::Skip if !first => {
                self.wizard = None;
                return;
            }
            Action::Skip | Action::Save => {}
        }
        let next = wizard.finish(&self.settings, matches!(action, Action::Save));
        match self
            .storage
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|store| store.save(&next))
        {
            Ok(()) => {
                self.settings = next;
                self.wizard = None;
                self.dirty = false;
            }
            Err(e) => wizard.error = e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::Temp;
    use std::fs;
    fn devices() -> Vec<Track> {
        (0..8)
            .map(|i| {
                Track::new(
                    Source::Input(Some(i.to_string())),
                    format!("Input — Mic {i}"),
                )
            })
            .collect()
    }
    #[test]
    fn suggested_sources_are_bounded_and_exclude_default_device() {
        let rows = suggestions(&devices(), Some("1"));
        assert_eq!(
            rows.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
            [
                "Default microphone",
                "Mic 0",
                "Mic 2",
                "Mic 3",
                "Mic 4",
                "Discord",
                "Firefox",
                "Chrome",
                "Spotify"
            ]
        );
        assert_eq!(suggestions(&[], None).len(), 5);
    }
    #[test]
    fn search_matches_running_app_names_including_presets() {
        let choices = [
            Track::new(Source::App(r"C:\Zoom\Test.exe".into()), "Test"),
            Track::new(Source::App(r"C:\Zoom\Zoom.exe".into()), "Zoom"),
            Track::new(Source::App(r"C:\Chrome.exe".into()), "Chrome"),
            Track::new(Source::Output(None), "Zoom"),
        ];
        let rows = running(&choices, " zoOm ");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "Zoom");
        assert_eq!(running(&choices, "chrome")[0].source, Source::Chrome);
        assert!(running(&choices, "").is_empty());
        assert!(Source::Chrome.overlaps(&choices[2].source));
    }
    #[test]
    fn running_presets_share_favorites_and_exclude_closed_shortcuts() {
        let mut choices = suggestions(&[], None);
        assert!(running(&choices, "disc").is_empty());
        for (exe, key) in [
            ("Firefox", Source::Firefox),
            ("Chrome", Source::Chrome),
            ("Spotify", Source::Spotify),
            ("Discord", Source::Discord),
        ] {
            let path = format!(r"C:\Apps\{exe}.exe");
            choices.push(Track::new(Source::App(path), exe));
            let results = running(&choices, &exe[..3]);
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].source, key);
            let mut favorites = vec![];
            storage::toggle(&mut favorites, &results[0]);
            storage::toggle(&mut favorites, &Track::new(key, exe));
            assert!(favorites.is_empty());
        }
    }
    #[test]
    fn save_or_skip_is_persistent_and_preserves_active_sources() {
        let temp = Temp::new();
        let file = temp.0.join("Example.EXE");
        fs::write(&file, b"fixture").unwrap();
        let mut settings = Settings::default();
        settings
            .favorites
            .push(Track::new(Source::Discord, "Discord"));
        let mut wizard = Wizard::new(&settings);
        assert!(wizard.select_file(&temp.0.join("missing.exe")).is_err());
        wizard.select_file(&file).unwrap();
        wizard.select_file(&file).unwrap();
        assert_eq!(wizard.favorites.len(), 2);
        let path = temp.0.join("settings.json");
        for save in [false, true] {
            wizard.finish(&settings, save).save(&path).unwrap();
            let loaded: Settings = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert!(loaded.onboarding_done);
            assert_eq!(loaded.favorites.len(), if save { 2 } else { 1 });
            assert_eq!(loaded.tracks.len(), 1);
            assert_eq!(loaded.tracks[0].source, Source::Input(None));
            assert!(wizard.select_file(&path).is_err());
        }
        let mut old = serde_json::to_value(&settings).unwrap();
        old.as_object_mut().unwrap().remove("onboarding_done");
        assert!(
            !serde_json::from_value::<Settings>(old)
                .unwrap()
                .onboarding_done
        );
    }
    #[test]
    fn wizard_fits_at_minimum_and_default_window_sizes() {
        let mut wizard = Wizard::new(&Settings::default());
        for size in [egui::vec2(420., 350.), egui::vec2(650., 620.)] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    let bottom = ui.max_rect().bottom();
                    assert!(wizard.show(ui, &devices(), Some("0"), true).is_none());
                    assert!(ui.min_rect().bottom() <= bottom + 1.);
                });
            });
            output.textures_delta.clear();
        }
    }
}
