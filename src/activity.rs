use crate::{Settings, Source, Track, windows};
use eframe::egui;
use std::collections::{HashMap, VecDeque};

pub type Preview = VecDeque<(f64, f32)>;

#[derive(Default)]
pub struct Activity {
    pub mics: HashMap<Source, std::sync::Arc<windows::activity::Mic>>,
    pub error: Option<String>,
    pub previews: HashMap<Source, Preview>,
    monitor: Option<windows::activity::Monitor>,
    recent: Vec<(Source, f64, [f32; 4])>,
    last: Option<f64>,
}

impl Activity {
    pub fn toggle_mic(&mut self, key: &Source) {
        self.previews.remove(key);
        if self.mics.remove(key).is_none() && matches!(key, Source::Input(_)) {
            match windows::activity::Mic::start(key.clone()) {
                Ok(mic) => {
                    self.mics.insert(key.clone(), mic);
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    pub fn poll(&mut self, ui: &egui::Ui, tracks: &[Track]) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));
        let now = ui.input(|i| i.time);
        if self.last.is_some_and(|last| now - last < 0.075) {
            return;
        }
        self.last = Some(now);
        if !cfg!(test) {
            let monitor = self.monitor.get_or_insert_with(windows::activity::monitor);
            let peaks = monitor.lock().unwrap().clone();
            self.sample(now, &peaks);
        }
        self.update_previews(now, tracks);
    }

    fn update_previews(&mut self, now: f64, tracks: &[Track]) {
        self.previews
            .retain(|key, _| tracks.iter().any(|t| &t.source == key));
        for track in tracks {
            let raw = if matches!(track.source, Source::Input(_)) {
                let Some(mic) = self.mics.get(&track.source) else {
                    continue;
                };
                match mic.read() {
                    Ok(value) => value,
                    Err(error) => {
                        self.toggle_mic(&track.source);
                        self.error = Some(error);
                        continue;
                    }
                }
            } else {
                self.bars(&track.source).map_or(0., |bars| bars[3])
            };
            let peak = if track.muted {
                0.
            } else {
                raw * track.gain as f32 / 100.
            };
            let history = self.previews.entry(track.source.clone()).or_default();
            while history.front().is_some_and(|(time, _)| now - time >= 20.) {
                history.pop_front();
            }
            history.push_back((now, peak.min(1.)));
        }
    }

    fn sample(&mut self, now: f64, peaks: &[(Source, f32)]) {
        for (_, _, bars) in &mut self.recent {
            bars.rotate_left(1);
            bars[3] = 0.;
        }
        for (source, peak) in peaks {
            if let Some((_, seen, bars)) =
                self.recent.iter_mut().find(|(s, _, _)| s.overlaps(source))
            {
                *seen = now;
                bars[3] = bars[3].max(*peak);
            } else {
                self.recent.push((source.clone(), now, [0., 0., 0., *peak]));
            }
        }
        self.recent.retain(|(_, seen, _)| now - *seen < 1.5);
    }

    pub fn rows(&self, settings: &Settings, choices: &[Track]) -> Vec<(&'static str, Track)> {
        let mut rows = settings.picker(choices);
        // A player may have launched since the last manual refresh.
        for (source, _, _) in &self.recent {
            if let Source::App(path) = source
                && !settings.tracks.iter().any(|t| t.source.overlaps(source))
                && !rows.iter().any(|(_, t)| t.source.overlaps(source))
            {
                let name = path.rsplit('\\').next().unwrap_or(path);
                rows.push((
                    "Devices and apps",
                    Track::new(source.clone(), format!("App — {name}")),
                ));
            }
        }
        for (group, track) in &mut rows {
            if self.bars(&track.source).is_some() {
                *group = "Playing now";
            }
        }
        rows.sort_by_key(|(group, t)| match (*group, &t.source) {
            ("Playing now", Source::Output(_)) => 1,
            ("Playing now", _) => 0,
            _ => 2,
        });
        rows
    }

    fn bars(&self, source: &Source) -> Option<[f32; 4]> {
        self.recent
            .iter()
            .filter(|(s, _, _)| s.overlaps(source))
            .map(|(_, _, bars)| *bars)
            .reduce(|a, b| std::array::from_fn(|i| a[i].max(b[i])))
    }

    pub fn indicator(&self, ui: &mut egui::Ui, source: &Source) {
        if let Some(bars) = self.bars(source) {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(16., 16.), egui::Sense::hover());
            let color = ui.visuals().selection.stroke.color;
            for (i, level) in bars.into_iter().enumerate() {
                let x = rect.left() + 2. + 4. * i as f32;
                let h = 2. + 13. * level.clamp(0., 1.).sqrt().sqrt();
                ui.painter()
                    .vline(x, rect.bottom() - h..=rect.bottom(), (2.5, color));
            }
            response.on_hover_text("Recent playback level");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_follows_playback_gain_mute_and_silence_without_inputs() {
        let mut activity = Activity::default();
        let mut tracks = vec![
            Track::new(Source::Spotify, "Spotify"),
            Track::new(Source::Input(None), "Mic"),
        ];
        tracks[0].gain = 200;
        activity.sample(0., &[(Source::App(r"C:\Spotify.exe".into()), 0.03)]);
        activity.update_previews(0., &tracks);
        assert_eq!(activity.previews.len(), 1);
        assert_eq!(activity.previews[&Source::Spotify][0].1, 0.06);
        tracks[0].muted = true;
        activity.update_previews(0.08, &tracks);
        assert_eq!(activity.previews[&Source::Spotify][1].1, 0.);
        tracks[0].muted = false;
        activity.sample(21., &[]);
        activity.update_previews(21., &tracks);
        assert_eq!(activity.previews[&Source::Spotify], [(21., 0.)]);
    }

    #[test]
    fn playing_apps_precede_outputs_and_merge_presets() {
        let mut settings = Settings {
            favorites: vec![
                Track::new(Source::Discord, "Discord"),
                Track::new(Source::Firefox, "Firefox"),
            ],
            ..Default::default()
        };
        let firefox = Source::App(r"C:\browser\firefox.exe".into());
        let new_app = Source::App(r"C:\Voice.exe".into());
        let choices = [
            Track::new(Source::Output(None), "Speakers"),
            Track::new(firefox.clone(), "firefox.exe"),
        ];
        let mut activity = Activity::default();
        activity.sample(
            0.,
            &[
                (Source::Output(None), 0.3),
                (firefox.clone(), 0.2),
                (firefox, 0.6),
                (new_app.clone(), 0.4),
            ],
        );
        let rows = activity.rows(&settings, &choices);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].1.source, Source::Firefox);
        assert_eq!(rows[1].1.source, new_app);
        assert_eq!(rows[2].1.source, Source::Output(None));
        assert_eq!(rows[3].0, "Favorites");
        assert_eq!(activity.bars(&Source::Firefox), Some([0., 0., 0., 0.6]));
        settings.tracks.push(rows[1].1.clone());
        assert_eq!(activity.rows(&settings, &choices).len(), 3);
    }

    #[test]
    fn history_moves_then_returns_to_normal_group() {
        let mut activity = Activity::default();
        let cfg = Settings::default();
        let choices = [Track::new(Source::Discord, "Discord")];
        activity.sample(1., &[(Source::Discord, 0.4)]);
        activity.sample(1.08, &[]);
        assert_eq!(activity.bars(&Source::Discord), Some([0., 0., 0.4, 0.]));
        assert_eq!(activity.rows(&cfg, &choices)[0].0, "Playing now");
        activity.sample(2.51, &[]);
        assert!(activity.bars(&Source::Discord).is_none());
        assert_eq!(activity.rows(&cfg, &choices)[0].0, "Devices and apps");
    }
}
