mod equalizer;
mod harmonics;
pub(super) mod timer;
use crate::{
    App,
    project::{Live, Track},
    session::{BIN_FRAMES, RATE, Status, VISIBLE_BINS},
    theme::{Action, Theme},
};
use eframe::egui::{
    self, Align, Button, Color32, Layout, Rect, RichText, Sense, Ui, ViewportCommand, vec2,
};
use harmonics::waveform;
use std::sync::atomic::Ordering::Relaxed;

const VISIBLE_SOURCES: usize = 4;
const PANEL: f32 = 296.;

fn fit_height(outer: Rect, delta: f32, work: std::ops::Range<f32>) -> Option<(f32, f32)> {
    let growth = delta.min(work.end - work.start - outer.height());
    if growth.abs() < 1. {
        return None;
    }
    let top = outer.top().clamp(
        work.start,
        (work.end - outer.height() - growth).max(work.start),
    );
    Some((growth, top))
}

impl App {
    pub(super) fn source_list(&mut self, ui: &mut Ui, switching: bool) {
        let count = self.settings.tracks.len();
        let visible = count.min(VISIBLE_SOURCES);
        let available = ui.available_height();
        let mut scroll = egui::ScrollArea::vertical();
        if count > VISIBLE_SOURCES
            && let Some((VISIBLE_SOURCES, height)) = self.source_fit
        {
            scroll = scroll.max_height(height);
        }
        let sources = scroll.show(ui, |ui| {
            if !self.compact {
                ui.add_enabled_ui(self.job.is_none(), |ui| self.session_warnings(ui));
            }
            self.tracks(ui)
        });
        // Wait for the new layout width or the removal to be reflected in the rows.
        if switching || self.settings.tracks.len() != count {
            ui.ctx().request_repaint();
            return;
        }
        let height = (sources.content_size.y - sources.inner).ceil();
        let previous = self.source_fit.replace((visible, height));
        if previous.is_some_and(|(rows, _)| rows == visible) {
            return;
        }
        let ctx = ui.ctx();
        let Some((inner, outer)) = ctx.input(|i| {
            let v = i.viewport();
            if v.maximized == Some(true) || v.fullscreen == Some(true) || v.minimized == Some(true)
            {
                return None;
            }
            Some((v.inner_rect?, v.outer_rect?))
        }) else {
            return;
        };
        let Some(work) = crate::windows::work_area(outer, ctx.pixels_per_point()) else {
            return;
        };
        let target = (inner.height() - available + height + 2.)
            .ceil()
            .max(self.min_size().y);
        if let Some((growth, top)) = fit_height(outer, target - inner.height(), work) {
            if top != outer.top() {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(
                    outer.left(),
                    top,
                )));
            }
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(
                inner.width(),
                inner.height() + growth,
            )));
        }
    }

    pub(super) fn switch_layout(&mut self, ctx: &egui::Context, compact: bool) {
        if self.compact == compact {
            return;
        }
        if compact {
            if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
                self.timeline_size = rect.size();
            }
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        self.compact = compact;
        self.source_fit = None;
        let size = if compact {
            vec2(480., self.timeline_size.y)
        } else {
            self.timeline_size
        };
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(self.min_size()));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }

    fn min_size(&self) -> egui::Vec2 {
        vec2(420., if self.compact { 195. } else { 350. })
    }

    pub(super) fn chrome(&mut self, ui: &mut Ui) {
        egui::Panel::top("recorder header")
            .resizable(false)
            .show(ui, |ui| self.theme_bar(ui));
        if self.welcome_open() {
            return;
        }
        let mut footer = egui::Frame::side_top_panel(ui.style());
        footer.inner_margin.bottom = footer.inner_margin.right;
        egui::Panel::bottom("recorder controls")
            .frame(footer)
            .resizable(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let height = if self.compact { 26. } else { 30. };
                    let narrow = ui.available_width() < if self.compact { 480. } else { 610. };
                    ui.spacing_mut().interact_size.y = height;
                    if narrow {
                        ui.spacing_mut().item_spacing.x = 4.;
                        ui.spacing_mut().button_padding.x = 3.;
                        ui.style_mut()
                            .text_styles
                            .get_mut(&egui::TextStyle::Button)
                            .unwrap()
                            .size = 12.;
                    }
                    let tight = !self.compact && ui.available_width() < 500.;
                    if tight {
                        ui.spacing_mut().item_spacing.x = 2.;
                        ui.spacing_mut().button_padding.x = 2.;
                        ui.style_mut()
                            .text_styles
                            .get_mut(&egui::TextStyle::Button)
                            .unwrap()
                            .size = 11.;
                    }
                    self.transport(ui, narrow);
                    if !self.compact {
                        if !narrow {
                            ui.separator();
                        }
                        self.source_controls(ui);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let side = if narrow { 26. } else { 30. };
                        let size = vec2(side, height);
                        let gear =
                            ui.add_sized(size, Button::new(RichText::new("\u{2699}").size(18.)));
                        gear.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, "Settings")
                        });
                        if gear.on_hover_text("Settings").clicked() {
                            self.settings_open = true;
                        }
                        self.about(ui, size);
                        if ui
                            .button(RichText::new("RECORDINGS").strong().size(if tight {
                                10.
                            } else {
                                12.
                            }))
                            .clicked()
                        {
                            self.recordings.show(ui.ctx());
                            self.scan_sessions();
                        }
                        self.update_indicator(ui);
                    });
                });
            });
    }

    pub(super) fn transport_state(&self) -> &'static str {
        let live = self.live.as_deref();
        let paused = live.is_some_and(|l| l.clock.paused());
        let stopping = live.is_some_and(|l| l.stop.load(Relaxed));
        let recording =
            live.is_some_and(|l| l.statuses().iter().any(|s| s.connected.load(Relaxed)));
        match live {
            None if self.job.is_some() => "Recovering…",
            None => "Ready",
            _ if stopping => "Stopping…",
            _ if paused => "Paused",
            _ if !recording => "Waiting for audio",
            _ => "Recording",
        }
    }
    fn transport(&mut self, ui: &mut Ui, narrow: bool) {
        let theme = self.settings.theme;
        let live = self.live.as_deref();
        let paused = live.is_some_and(|l| l.clock.paused());
        let stopping = live.is_some_and(|l| l.stop.load(Relaxed));
        let height = ui.spacing().interact_size.y;
        let active = live.is_some() && !stopping;
        let can_start = !self.close
            && !self.updates.restarting
            && self.job.is_none()
            && !self.settings.tracks.is_empty();
        let action = if live.is_some() {
            "■  Stop"
        } else {
            "●  Record"
        };
        let pressed = theme
            .action(
                ui,
                if live.is_some() {
                    Action::Danger
                } else {
                    Action::Record
                },
                action,
                if live.is_some() { active } else { can_start },
                if narrow { 70. } else { 90. },
            )
            .clicked();
        let pause = theme
            .action(
                ui,
                Action::Pause,
                if paused { "Resume" } else { "Pause" },
                active,
                if narrow { 56. } else { 72. },
            )
            .clicked();
        let count = live.map_or(0, |l| l.markers.load(Relaxed));
        let mark = self.settings.show_mark
            && ui
                .add_sized([if narrow { 66. } else { 90. }, height], |ui: &mut Ui| {
                    theme.action(ui, Action::Mark, &format!("Mark ({count})"), active, 0.)
                })
                .clicked();

        if let Some(l) = live {
            if pressed {
                l.stop.store(true, Relaxed);
            } else if pause && let Err(e) = l.pause() {
                self.notice = e;
            } else if mark && let Err(e) = l.mark() {
                self.notice = e;
            }
        } else if pressed {
            self.launch(None);
            ui.ctx().request_repaint();
        }
    }

    // Return the height beyond the first four sources, including inter-row spacing.
    fn tracks(&mut self, ui: &mut Ui) -> f32 {
        let mut fourth_bottom = None;
        let mut remove = None;
        let compact = self.compact;
        let busy = self.job.is_some();
        let editable = !busy || self.live.as_ref().is_some_and(|l| l.editable());
        let live = self.live.as_deref();
        let mix = self.mix_preview.as_ref().map(|m| m.0.as_ref());
        let statuses = live.or(mix).map(|l| l.statuses_for(&self.settings.tracks));
        let reorder = self.settings.tracks.len() > 1 && self.change.is_none();
        let mut rows = Vec::with_capacity(self.settings.tracks.len());
        let now = live.or(mix).map_or(0, |l| l.clock.frames());
        if self.settings.tracks.is_empty() {
            ui.label(if live.is_some() {
                "No active sources · The mix is silent."
            } else if compact {
                "Switch to Timeline to add a source."
            } else {
                "Choose + Add source to get started."
            });
        }
        for (i, t) in self.settings.tracks.iter_mut().enumerate() {
            let mic = matches!(t.source, crate::Source::Input(_));
            let active = self.activity.mics.contains_key(&t.source);
            let mut toggle = false;

            let status = statuses.as_ref().and_then(|list| list[i].as_deref());
            let preview = self.activity.previews.get(&t.source);
            let peak = if let Some(s) = status {
                let peak = s.peak.swap(0, Relaxed) as f32 / 32768.;
                self.meters[i] = (self.meters[i] * 0.8).max(peak);
                self.meters[i]
            } else {
                preview.and_then(|h| h.back()).map_or(0., |&(_, peak)| peak)
            };

            let palette = self.settings.theme.palette();
            let color = if i % 2 == 0 {
                palette.nominal
            } else {
                palette.secondary
            };
            let caption = self.media.label(&t.source);
            let message = status.and_then(|s| {
                let lost = s.overruns.load(Relaxed);
                let warning = !s.connected.load(Relaxed) || lost > 0;
                if compact && !warning {
                    return None;
                }
                let mut text = s.message.lock().unwrap().clone();
                if lost > 0 {
                    text = format!("{lost} overruns · {text}");
                }
                Some((text, warning))
            });
            let mut builder = egui::UiBuilder::new().id_salt(egui::IdSalt::new(&t.source));
            if reorder {
                builder = builder.sense(Sense::click_and_drag());
            }
            let row = ui.scope_builder(builder, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.separator();
                let mut preview_button = |ui: &mut Ui| {
                    if mic && status.is_none() && !busy {
                        toggle = ui
                            .add(
                                Button::selectable(
                                    active,
                                    if active {
                                        "Stop preview"
                                    } else {
                                        "Preview mic"
                                    },
                                )
                                .min_size(vec2(94., 24.)),
                            )
                            .on_hover_text(
                                "Open this microphone for live levels only. No audio is saved.",
                            )
                            .clicked();
                    }
                };
                if compact {
                    ui.horizontal(|ui| {
                        self.dirty |= mute_button(ui, self.settings.theme, t);
                        preview_button(ui);
                        let width = ui.available_width() - 140. - ui.spacing().item_spacing.x;
                        meter(ui, width, peak, color);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            source_name(ui, t)
                        });
                    });
                    if let Some(text) = caption {
                        crate::media_label(ui, text);
                    }
                    if let Some((text, _)) = &message {
                        ui.colored_label(ui.visuals().warn_fg_color, text);
                    }
                } else {
                    let wide = ui.available_width() >= 540.;
                    let mut controls = |ui: &mut Ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(24.);
                            self.dirty |= mute_button(ui, self.settings.theme, t);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if self
                                    .settings
                                    .theme
                                    .action(ui, Action::Danger, "REMOVE", editable, 62.)
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                                source_name(ui, t);
                            });
                        });
                        ui.add_space(6.);
                        self.dirty |= gain(ui, t, palette.accent);
                        ui.horizontal(|ui| {
                            ui.set_min_height(24.);
                            preview_button(ui);
                            meter(
                                ui,
                                ui.available_width() - ui.spacing().item_spacing.x - 50.,
                                peak,
                                color,
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if peak >= 0.9999 {
                                    ui.colored_label(ui.visuals().error_fg_color, "CLIP");
                                } else if peak > 0.0001 {
                                    ui.small(format!("{:.1} dB", 20. * peak.log10()));
                                } else {
                                    ui.small("−∞ dB");
                                }
                            });
                        });
                        // Reuse the fixed status line so metadata never moves the controls.
                        let (status_text, warning) = message
                            .as_ref()
                            .map_or(("", false), |(s, warn)| (s.as_str(), *warn));
                        let text = if warning {
                            status_text
                        } else {
                            caption.unwrap_or(status_text)
                        };
                        let mut label = RichText::new(text).small();
                        if warning {
                            label = label.color(ui.visuals().warn_fg_color);
                        }
                        let line = ui
                            .add_sized(
                                [ui.available_width(), 19.],
                                egui::Label::new(label).truncate(),
                            )
                            .on_hover_text(text);
                        if let Some(title) = caption
                            && !status_text.is_empty()
                        {
                            line.on_hover_text(if warning { title } else { status_text });
                        }
                    };
                    if wide {
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                vec2(PANEL, 86.),
                                Layout::top_down(Align::Min),
                                |ui| controls(ui),
                            );
                            waveform(ui, status, live, now, self.settings.theme, preview);
                        });
                    } else {
                        controls(ui);
                        waveform(ui, status, live, now, self.settings.theme, preview);
                    }
                }
            });
            if i + 1 == VISIBLE_SOURCES {
                fourth_bottom = Some(row.response.rect.bottom());
            }
            rows.push(row.response);
            if let Some(s) = status {
                s.controls.muted.store(t.muted, Relaxed);
                s.controls.gain.store(t.gain, Relaxed);
            }
            if toggle {
                self.activity.toggle_mic(&t.source);
                ui.ctx().request_repaint();
            }
        }
        let extra = fourth_bottom.map_or(0., |bottom| ui.min_rect().bottom() - bottom);
        if let Some(i) = remove {
            if live.is_some() {
                self.change = Some(crate::SourceChange::Remove(i));
                return extra;
            }
            self.mix_preview = None;
            let removed = self.settings.tracks.remove(i);
            self.activity.mics.remove(&removed.source);
            self.activity.previews.remove(&removed.source);
            self.dirty = true;
        } else if reorder
            && let Some((from, to)) = source_drop(ui, &rows, self.settings.theme.palette().accent)
        {
            let track = self.settings.tracks.remove(from);
            self.settings.tracks.insert(to, track);
            if statuses.is_some() {
                let peak = self.meters.remove(from);
                self.meters.insert(to, peak);
            }
            self.dirty = true;
            ui.ctx().request_repaint();
        }
        extra
    }
}

fn source_drop(ui: &Ui, rows: &[egui::Response], accent: Color32) -> Option<(usize, usize)> {
    let key = ui.scope_id().with("source drag");
    let ctx = ui.ctx();
    let (pressed, escape, pointer) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.key_pressed(egui::Key::Escape),
            i.pointer.interact_pos(),
        )
    });
    if pressed || escape {
        ctx.data_mut(|d| d.remove::<(egui::Id, f32)>(key));
    }
    let pointer = pointer?;
    if let Some(row) = rows.iter().find(|row| row.hovered()) {
        // egui can give the click to a button and the drag to its parent.
        // Only arm the row when no child control also owns the press.
        let hovered = ctx.interaction_snapshot(|s| s.hovered.clone());
        let control = hovered.iter().any(|&id| {
            id != row.id && ctx.read_response(id).is_some_and(|r| r.sense.interactive())
        });
        if !control {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
            if pressed {
                ctx.data_mut(|d| d.insert_temp(key, (row.id, row.rect.center().y - pointer.y)));
            }
        }
    }
    let (id, offset) = ctx.data(|d| d.get_temp::<(egui::Id, f32)>(key))?;
    let from = rows.iter().position(|r| r.id == id)?;
    let row = &rows[from];
    let released = row.drag_stopped_by(egui::PointerButton::Primary);
    if !released && !row.dragged_by(egui::PointerButton::Primary) {
        return None;
    }
    let clip = ui.clip_rect();
    if !clip.contains(pointer) {
        return None;
    }
    let center = pointer.y + offset;
    let to = rows
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (a.rect.center().y - center)
                .abs()
                .total_cmp(&(b.rect.center().y - center).abs())
        })?
        .0;
    if released {
        return (from != to).then_some((from, to));
    }
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let edge = 28.;
    let scroll =
        (clip.top() + edge - pointer.y).max(0.) - (pointer.y - clip.bottom() + edge).max(0.);
    if scroll != 0. {
        let step = scroll * 16. * ui.input(|i| i.stable_dt.min(0.05));
        ui.scroll_with_delta_animation(vec2(0., step), egui::style::ScrollAnimation::none());
        ctx.request_repaint();
    }
    let painter = ui.painter();
    painter.rect_filled(row.rect, 0., accent.gamma_multiply(0.10));
    painter.rect_stroke(row.rect, 0., (1., accent), egui::StrokeKind::Inside);
    if from != to {
        let target = rows[to].rect;
        let y = if from < to {
            target.bottom()
        } else {
            target.top()
        };
        painter.hline(target.x_range(), y, (3., accent));
    }
    None
}

fn source_name(ui: &mut Ui, track: &Track) {
    let name = track.display_name();
    ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
        .on_hover_text(name);
}

fn mute_button(ui: &mut Ui, theme: Theme, track: &mut Track) -> bool {
    let (kind, label, hint) = if track.muted {
        (Action::Danger, "MUTED", "Unmute source")
    } else {
        (Action::Nominal, "UNMUTED", "Mute source")
    };
    let clicked = theme
        .action(ui, kind, label, true, 84.)
        .on_hover_text(hint)
        .clicked();
    if clicked {
        track.muted = !track.muted;
    }
    clicked
}

fn gain(ui: &mut Ui, t: &mut Track, accent: Color32) -> bool {
    ui.horizontal(|ui| {
        // Keep the rail stable as the percentage changes from one to three digits.
        let font = egui::TextStyle::Body.resolve(ui.style());
        let label_width = ui
            .painter()
            .layout_no_wrap("Gain".into(), font, accent)
            .size()
            .x
            .ceil();
        let available = ui.available_width();
        let spacing = ui.spacing_mut();
        spacing.interact_size.x = 52.;
        spacing.slider_width =
            (available - label_width - spacing.interact_size.x - 2. * spacing.item_spacing.x)
                .max(20.);
        spacing.slider_rail_height = 9.;
        let visuals = ui.visuals_mut();
        visuals.selection.bg_fill = accent;
        visuals.widgets.inactive.bg_fill = visuals.faint_bg_color;

        ui.add(
            egui::Slider::new(&mut t.gain, 0..=200)
                .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.1 })
                .trailing_fill(true)
                .suffix("%")
                .text("Gain"),
        )
        .changed()
    })
    .inner
}

fn meter(ui: &mut Ui, width: f32, peak: f32, color: Color32) {
    let (area, _) = ui.allocate_exact_size(vec2(width.max(20.), 9.), Sense::hover());
    let count = (area.width() / 6.).round() as usize;
    let step = (area.width() + 2.) / count as f32;
    let level = (1. + peak.log10() / 3.).clamp(0., 1.); // -60 to 0 dBFS
    for j in 0..count {
        let fraction = (j + 1) as f32 / count as f32;
        let fill = if fraction > level {
            ui.visuals().faint_bg_color
        } else if fraction > 0.96 {
            ui.visuals().error_fg_color
        } else if fraction > 0.83 {
            ui.visuals().warn_fg_color
        } else {
            color
        };
        ui.painter().rect_filled(
            Rect::from_min_size(
                area.min + vec2(j as f32 * step, 0.),
                vec2(step - 2., area.height()),
            ),
            1.,
            fill,
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        project::{Settings, Source},
        session::History,
    };
    use egui::{Context, Event, Pos2, RawInput, Vec2};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    pub(crate) fn fixture() -> App {
        App {
            updates: Default::default(),
            settings_open: false,
            settings_tab: Default::default(),
            change: None,
            media: Default::default(),
            activity: Default::default(),
            compact: false,
            source_fit: None,
            timeline_size: vec2(820., 590.),
            wizard: None,
            default_input: None,
            storage: Err("test".into()),
            settings: Settings::default(),
            source_filter: String::new(),
            choices: vec![Track::new(Source::Discord, "Discord")],
            recordings: Default::default(),
            pending: Default::default(),
            partial_recovery: None,
            scans: Default::default(),
            close_error: None,
            spectrum: Default::default(),
            mix_preview: None,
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
            notice: String::new(),
            folder: "Recordings".into(),
            dirty: false,
        }
    }

    fn frame(app: &mut App, ctx: &Context, size: Vec2, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.recorder_ui(ui));
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let center = t.visual_bounding_rect().center();
                shape
                    .clip_rect
                    .contains(center)
                    .then(|| (t.galley.text().to_owned(), center))
            })
            .collect()
    }

    fn click(app: &mut App, ctx: &Context, size: Vec2, label: &str) {
        frame(app, ctx, size, vec![]);
        let rows = frame(app, ctx, size, vec![]);
        let point = rows
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("missing {label} in {rows:?}"))
            .1;
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                size,
                vec![
                    Event::PointerMoved(point),
                    Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    }

    #[test]
    fn source_resize_stays_inside_work_area() {
        let outer = Rect::from_min_size(egui::pos2(100., 300.), vec2(820., 600.));
        assert_eq!(fit_height(outer, 0., 0.0..1000.), None);
        assert_eq!(fit_height(outer, 60., 0.0..1000.), Some((60., 300.)));
        assert_eq!(fit_height(outer, 120., 0.0..1000.), Some((120., 280.)));
        assert_eq!(fit_height(outer, 800., 40.0..1000.), Some((360., 40.)));
        assert_eq!(fit_height(outer, -80., 0.0..1000.), Some((-80., 300.)));
    }

    #[test]
    fn both_layouts_fit_additions_and_removals_up_to_four_sources() {
        for compact in [false, true] {
            let ctx = Context::default();
            let mut app = fixture();
            app.compact = compact;
            app.settings.theme.apply(&ctx);
            let width = if compact { 480. } else { 820. };
            let render = |app: &mut App, height| {
                let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
                let mut input = RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let v = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
                v.inner_rect = Some(screen);
                v.outer_rect = Some(screen.expand(8.));
                let mut out = ctx.run_ui(input, |ui| app.recorder_ui(ui));
                out.textures_delta.clear();
                out.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .iter()
                    .find_map(|cmd| match cmd {
                        ViewportCommand::InnerSize(size) => Some(*size),
                        _ => None,
                    })
            };
            let one = render(&mut app, 590.).unwrap();
            assert_eq!(one.x, width);
            assert!(one.y < 590.);
            assert_eq!(render(&mut app, one.y), None);
            let mut size = one;
            for source in [Source::Spotify, Source::Chrome, Source::Firefox] {
                app.settings.tracks.push(Track::new(source, "Source"));
                let next = render(&mut app, size.y).unwrap();
                assert!(next.y > size.y, "{next:?} after {size:?}");
                size = next;
            }
            app.settings
                .tracks
                .push(Track::new(Source::Discord, "Fifth"));
            assert_eq!(render(&mut app, size.y), None);
            let rows = frame(&mut app, &ctx, vec2(width, 950.), vec![]);
            assert!(!rows.iter().any(|(name, _)| name == "Fifth"));
            let positions: Vec<_> = rows.iter().filter(|(name, _)| name == "Source").collect();
            assert_eq!(positions.len(), 3);
            frame(
                &mut app,
                &ctx,
                size,
                vec![
                    Event::PointerMoved(positions[1].1),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        delta: vec2(0., -1000.),
                        modifiers: Default::default(),
                    },
                ],
            );
            let scrolled = frame(&mut app, &ctx, size, vec![]);
            assert!(scrolled.iter().any(|(name, _)| name == "Fifth"));
            app.settings.tracks.pop();
            assert_eq!(render(&mut app, size.y), None);
            app.settings.tracks.pop();
            assert!(render(&mut app, size.y).unwrap().y < size.y);
        }
    }

    fn poll_until(app: &mut App, ctx: &Context, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(app) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "state={}, saves={}, saved={:?}, failures={:?}, notice={}",
                app.transport_state(),
                app.save_count(),
                app.saved,
                app.failures,
                app.notice
            );
            std::thread::sleep(Duration::from_millis(5));
            app.poll_jobs(ctx);
        }
    }

    #[test]
    fn queued_exports_leave_record_available_and_keep_their_own_audio() {
        use crate::{
            project,
            session::tests::{Temp, decode, signal},
        };
        let temp = Temp::new();
        let mut app = fixture();
        let ctx = Context::default();
        let size = app.timeline_size;
        app.settings.folder = temp.0.clone();
        app.settings.mix_format = crate::export::Format::Wav;
        app.storage = Ok(crate::storage::Storage {
            path: temp.0.join("settings.json"),
            fallback: false,
            installed: false,
        });
        app.test_backend = Some(|s, _| {
            s.started(2);
            s.status.connections.store(1, Relaxed);
            s.packet(Some(0), false, &signal(12000, 2));
            crate::session::tests::wait_for_stop(&s.status);
            Ok(())
        });
        let (tx, rx) = std::sync::mpsc::channel();
        app.saving = Some(crate::ExportJob {
            dir: temp.0.join("older"),
            worker: std::thread::spawn(move || rx.recv_timeout(Duration::from_secs(30)).unwrap()),
        });
        for gain in [100, 50] {
            assert_eq!(app.transport_state(), "Ready");
            if gain == 50 {
                app.settings.tracks = vec![Track::new(Source::Discord, "Discord")];
                app.settings.mix_format = crate::export::Format::Flac;
                app.settings.keep = false;
            }
            app.settings.tracks[0].gain = gain;
            click(&mut app, &ctx, size, "●  Record");
            poll_until(&mut app, &ctx, |a| {
                a.live.as_ref().unwrap().statuses()[0].frames.load(Relaxed) == 12000
            });
            click(&mut app, &ctx, size, "■  Stop");
            poll_until(&mut app, &ctx, |a| a.job.is_none());
            assert!(app.live.is_none());
            assert!(project::pending(&temp.0).is_empty());
        }
        assert_eq!(app.save_count(), 3);
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(rows.iter().any(|(name, _)| name.contains("Saving")));
        assert!(rows.iter().any(|(name, _)| name.ends_with("Record")));
        app.settings.tracks = vec![Track::new(Source::Firefox, "Firefox")];
        app.settings.keep = true;
        app.settings.mix_format = crate::export::Format::Wav;
        click(&mut app, &ctx, size, "●  Record");
        let current = app.live.clone().unwrap();
        poll_until(&mut app, &ctx, |_| {
            current.statuses()[0].frames.load(Relaxed) == 12000
        });
        tx.send(Err("older save failed".into())).unwrap();
        // Both successful queued exports and the older failure arrive during capture.
        poll_until(&mut app, &ctx, |a| a.save_count() == 0);
        assert!(Arc::ptr_eq(&current, app.live.as_ref().unwrap()));
        assert!(!current.stop.load(Relaxed));
        assert_eq!(app.failures[0], "older save failed");
        assert_eq!(app.scans.retry, vec![temp.0.join("older")]);
        poll_until(&mut app, &ctx, |a| a.scans.sessions.is_none());
        assert_eq!(app.saved.len(), 2);
        assert_ne!(app.saved[0].parent(), app.saved[1].parent());
        assert!(app.saved[0].ends_with("mix.wav"));
        assert!(
            app.saved[0]
                .with_file_name("01-Default microphone.flac")
                .is_file()
        );
        assert!(app.saved[1].ends_with("mix.flac"));
        assert!(!app.saved[1].with_file_name("01-Discord.flac").exists());
        let a = decode(&app.saved[0], 2);
        let b = decode(&app.saved[1], 2);
        assert!(a.iter().any(|s| s.abs() > 0.2));
        assert_eq!((a.len(), b.len()), (12000, 12000));
        assert!(a.iter().zip(&b).all(|(a, b)| (a * 0.5 - b).abs() < 0.0001));
        click(&mut app, &ctx, size, "■  Stop");
        poll_until(&mut app, &ctx, |a| a.job.is_none() && a.save_count() == 0);
        assert_eq!(app.saved.len(), 3);
        assert!(app.saved[2].with_file_name("01-Firefox.flac").is_file());
        assert_eq!(decode(&app.saved[2], 2), a);
    }

    #[test]
    fn partial_recovery_requires_confirmation_in_each_theme() {
        for theme in [
            crate::theme::Theme::Original,
            crate::theme::Theme::Modern,
            crate::theme::Theme::Mono,
        ] {
            let temp = crate::session::tests::Temp::new();
            let mut app = fixture();
            let ctx = Context::default();
            app.settings.theme = theme;
            theme.apply(&ctx);
            app.storage = Ok(crate::storage::Storage {
                path: temp.0.join("settings.json"),
                fallback: false,
                installed: false,
            });
            app.pending.ready.push(crate::project::Recovery {
                dir: temp.0.join("example"),
                missing: [(1, "Discord".to_string())].into(),
            });
            let size = app.timeline_size;
            click(&mut app, &ctx, size, "Partial recovery… example");
            let rows = frame(&mut app, &ctx, size, vec![]);
            assert!(rows.iter().any(|(s, _)| s == "source-02.pcm · Discord"));
            assert!(app.job.is_none());
            click(&mut app, &ctx, size, "Cancel");
            assert!(app.partial_recovery.is_none() && app.job.is_none());
            click(&mut app, &ctx, size, "Partial recovery… example");
            click(&mut app, &ctx, size, "Recover with silence");
            assert!(app.partial_recovery.is_none());
            // This fixture deliberately has no on-disk session.
            assert!(app.job.take().unwrap().join().unwrap().is_err());
        }
    }

    #[test]
    fn close_during_capture_waits_for_explicit_choice() {
        use crate::{
            project,
            session::tests::{Temp, signal},
        };
        for (theme, discard) in [
            (crate::theme::Theme::Original, true),
            (crate::theme::Theme::Modern, false),
            (crate::theme::Theme::Mono, true),
        ] {
            let temp = Temp::new();
            let mut app = fixture();
            let ctx = Context::default();
            theme.apply(&ctx);
            let size = if discard {
                vec2(420., 350.)
            } else {
                app.timeline_size
            };
            app.settings.theme = theme;
            app.settings.folder = temp.0.clone();
            app.settings.mix_format = crate::export::Format::Wav;
            app.storage = Ok(crate::storage::Storage {
                path: temp.0.join("settings.json"),
                fallback: false,
                installed: false,
            });
            let settings = app.settings.clone();
            let (live, events) = Live::new(&settings);
            live.clock.fixed_ticks.set(2_500_000).unwrap();
            app.live = Some(live.clone());
            app.meters = vec![0.];
            app.job = Some(std::thread::spawn(move || {
                project::capture(
                    settings,
                    live,
                    events,
                    |s, _| {
                        s.started(2);
                        s.status.connections.store(1, Relaxed);
                        s.packet(Some(0), false, &signal(12000, 2));
                        crate::session::tests::wait_for_stop(&s.status);
                        Ok(())
                    },
                    |_| Ok(u64::MAX),
                )
            }));
            poll_until(&mut app, &ctx, |a| {
                a.live.as_ref().unwrap().statuses()[0].frames.load(Relaxed) > 0
            });
            if discard {
                app.live.as_ref().unwrap().pause().unwrap();
            }
            let request_close = |app: &mut App| {
                let mut input = RawInput::default();
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .events
                    .push(egui::ViewportEvent::Close);
                let mut out = ctx.run_ui(input, |ui| app.poll_jobs(ui.ctx()));
                out.textures_delta.clear();
                assert!(
                    out.viewport_output[&egui::ViewportId::ROOT]
                        .commands
                        .contains(&ViewportCommand::CancelClose)
                );
                assert!(app.confirm_exit && !app.close);
                assert!(app.live.as_ref().unwrap().editable());
            };
            request_close(&mut app);
            click(&mut app, &ctx, size, "CANCEL");
            assert!(!app.confirm_exit && !app.close);
            assert!(app.live.as_ref().unwrap().editable());
            assert_eq!(app.live.as_ref().unwrap().clock.paused(), discard);
            request_close(&mut app);
            click(
                &mut app,
                &ctx,
                size,
                if discard {
                    "DISCARD RECORDING"
                } else {
                    "SAVE RECORDING"
                },
            );
            assert!(app.close && !app.confirm_exit);
            poll_until(&mut app, &ctx, |a| a.job.is_none() && a.save_count() == 0);
            assert!(app.failures.is_empty(), "{:?}", app.failures);
            assert!(!app.close);
            assert!(temp.0.join("settings.json").exists());
            if discard {
                assert!(app.saved.is_empty());
                assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 1);
            } else {
                assert!(app.saved[0].is_file());
            }
        }
    }

    #[test]
    fn compact_exit_dialog_keeps_all_choices_visible() {
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            let mut app = fixture();
            app.compact = true;
            app.settings.theme = theme;
            app.live = Some(Live::new(&app.settings).0);
            app.meters = vec![0.];
            app.confirm_exit = true;
            let ctx = Context::default();
            theme.apply(&ctx);
            let size = vec2(420., 195.);
            frame(&mut app, &ctx, size, vec![]);
            let rows = frame(&mut app, &ctx, size, vec![]);
            for label in ["DISCARD RECORDING", "SAVE RECORDING", "CANCEL"] {
                let center = rows.iter().find(|(text, _)| text == label).unwrap().1;
                assert!(
                    (13.0..=size.y - 13.).contains(&center.y),
                    "{theme:?} {rows:?}"
                );
            }
            click(&mut app, &ctx, size, "CANCEL");
            assert!(!app.confirm_exit && app.live.as_ref().unwrap().editable());
        }
    }

    #[test]
    fn failure_while_exit_prompt_is_open_requires_acknowledgement() {
        for choice in ["SAVE RECORDING", "DISCARD RECORDING"] {
            let mut app = fixture();
            let ctx = Context::default();
            let size = app.timeline_size;
            app.live = Some(Live::new(&app.settings).0);
            app.meters = vec![0.];
            app.confirm_exit = true;
            app.saving = Some(crate::ExportJob {
                dir: "earlier".into(),
                worker: std::thread::spawn(|| Err("earlier export failed".into())),
            });
            poll_until(&mut app, &ctx, |a| a.saving.is_none());
            click(&mut app, &ctx, size, choice);
            assert!(!app.close && !app.confirm_exit);
            assert!(!app.live.take().unwrap().editable());
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
            let mut out = ctx.run_ui(input, |ui| app.poll_jobs(ui.ctx()));
            out.textures_delta.clear();
            assert!(
                out.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::CancelClose)
            );
            assert_eq!(app.failures[0], "earlier export failed");
            click(&mut app, &ctx, size, "Dismiss");
            assert!(app.failures.is_empty() && !app.close);
        }
    }

    #[test]
    fn unsaved_settings_cancel_close_and_keep_changes() {
        let ctx = Context::default();
        let mut app = fixture();
        app.dirty = true;
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let mut out = ctx.run_ui(input, |ui| app.poll_jobs(ui.ctx()));
        out.textures_delta.clear();
        assert!(
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::CancelClose)
        );
        assert!(app.dirty && !app.close);
        assert_eq!(app.close_error.as_deref(), Some("test"));
        let size = app.timeline_size;
        click(&mut app, &ctx, size, "Keep editing");
        assert!(app.close_error.is_none() && app.dirty);
    }

    #[test]
    fn transcription_exit_can_be_aborted_or_cancel_the_job() {
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = vec2(420., 195.);
        app.compact = true;
        let progress = crate::transcription::Progress::new(std::path::Path::new("mix.mp3"));
        let cancel = progress.cancel.clone();
        app.recordings.progress = Some(progress);
        app.close = true;
        click(&mut app, &ctx, size, "Keep app open");
        assert!(!app.close && !cancel.load(Relaxed));
        app.close = true;
        click(&mut app, &ctx, size, "Cancel transcription and exit");
        assert!(app.close && cancel.load(Relaxed));
    }

    #[test]
    fn closing_waits_for_export_and_failure_cancels_close() {
        for failed in [false, true] {
            let ctx = Context::default();
            let mut app = fixture();
            let (tx, rx) = std::sync::mpsc::channel();
            app.saving = Some(crate::ExportJob {
                dir: "older".into(),
                worker: std::thread::spawn(move || {
                    rx.recv_timeout(Duration::from_secs(30)).unwrap()
                }),
            });
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
            let mut out = ctx.run_ui(input, |ui| app.poll_jobs(ui.ctx()));
            out.textures_delta.clear();
            assert!(
                out.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::CancelClose)
            );
            assert!(app.close);
            tx.send(if failed {
                Err("disk full".into())
            } else {
                Ok(crate::project::Saved {
                    path: "mix.wav".into(),
                    warning: None,
                })
            })
            .unwrap();
            let start = Instant::now();
            while !app.saving.as_ref().unwrap().worker.is_finished() {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "export still running, failed={failed}"
                );
                std::thread::yield_now();
            }
            let mut out = ctx.run_ui(RawInput::default(), |ui| app.poll_jobs(ui.ctx()));
            out.textures_delta.clear();
            assert_eq!(
                out.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::Close),
                !failed
            );
            assert!(!app.close);
            assert_eq!(!app.failures.is_empty(), failed);
        }
    }

    #[test]
    fn each_queued_save_gets_five_seconds() {
        let mut app = fixture();
        let ctx = Context::default();
        app.saved.extend(["first.wav".into(), "second.wav".into()]);
        for (time, expected) in [
            (10., Some("first.wav")),
            (14.999, Some("first.wav")),
            (15., Some("second.wav")),
            (19.999, Some("second.wav")),
            (20., None),
        ] {
            ctx.run_ui(
                RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| app.session_feedback(ui),
            )
            .textures_delta
            .clear();
            assert_eq!(app.saved.front().and_then(|p| p.to_str()), expected);
        }
        assert!(app.saved_until.is_none());
    }

    #[test]
    fn timer_segments_and_equalizer_render_in_both_layouts() {
        use crate::theme::Theme;
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            let ctx = Context::default();
            theme.apply(&ctx);
            let mut app = fixture();
            app.settings.theme = theme;
            app.live = Some(Live::new(&app.settings).0);
            for compact in [false, true] {
                let width = if compact { 200. } else { 400. };
                for frames in [0, 3600 * crate::session::RATE] {
                    app.spectrum.levels[3] = 0.75;
                    let mut output = ctx.run_ui(RawInput::default(), |ui| {
                        timer::show(ui, &app.settings, frames, "Recording", width, compact);
                        app.equalizer(ui, width, compact);
                    });
                    output.textures_delta.clear();
                    let palette = theme.timer_palette(frames);
                    let segments = output
                        .shapes
                        .iter()
                        .filter_map(|s| match &s.shape {
                            egui::Shape::Path(p) if p.fill == palette.lit => Some(p),
                            _ => None,
                        })
                        .count();
                    // Eight zeroes, or seven zeroes and a one at the hour boundary.
                    assert_eq!(segments, if frames == 0 { 48 } else { 44 });
                    assert!(output.shapes.iter().any(|s| matches!(&s.shape,
                        egui::Shape::Mesh(m) if m.vertices.len()==4 && m.indices.len()==6
                        && m.vertices[0].pos.y < m.vertices[2].pos.y
                        && m.vertices[0].color == if theme == Theme::Mono {egui::Color32::WHITE} else {egui::Color32::from_rgb(178,245,46)}
                        && m.vertices.iter().all(|v| s.clip_rect.contains(v.pos)))));
                }
            }
        }
    }

    #[test]
    fn tab_and_enter_operate_transport_in_both_layouts() {
        use crate::theme::Theme;
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            for narrow in [false, true] {
                let ctx = Context::default();
                theme.apply(&ctx);
                let mut app = fixture();
                app.settings.theme = theme;
                app.settings.show_mark = true;
                let (live, events) = Live::new(&app.settings);
                app.live = Some(live.clone());
                let mut draw = |key: Option<egui::Key>| {
                    let events = key
                        .into_iter()
                        .map(|key| Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: Default::default(),
                        })
                        .collect();
                    ctx.run_ui(
                        RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            ui.horizontal(|ui| app.transport(ui, narrow));
                        },
                    )
                    .textures_delta
                    .clear();
                    ctx.memory(|m| m.focused())
                };
                draw(None);
                let stop = draw(Some(egui::Key::Tab)).unwrap();
                let pause = draw(Some(egui::Key::Tab)).unwrap();
                assert_ne!(stop, pause);
                draw(Some(egui::Key::Enter));
                assert!(live.clock.paused());
                assert_eq!(events.try_recv().unwrap().1, "pause");
                assert!(!live.stop.load(Relaxed));
            }
        }
    }

    #[test]
    fn timeline_stays_fixed_through_recording_and_save_notification() {
        for theme in [
            crate::theme::Theme::Original,
            crate::theme::Theme::Modern,
            crate::theme::Theme::Mono,
        ] {
            let ctx = Context::default();
            let mut app = fixture();
            app.settings.theme = theme;
            theme.apply(&ctx);
            app.settings
                .tracks
                .push(Track::new(Source::Spotify, "Spotify"));
            let size = app.timeline_size;
            let snapshot = |app: &mut App| {
                frame(app, &ctx, size, vec![]);
                let rows = frame(app, &ctx, size, vec![]);
                assert_eq!(
                    rows.iter().any(|(text, _)| text == "Preview mic"),
                    app.live.is_none() && app.mix_preview.is_none()
                );
                let positions = ["Default microphone", "−∞ dB", "Spotify"]
                    .map(|name| rows.iter().find(|(s, _)| s == name).unwrap().1);
                (positions, rows.iter().any(|(s, _)| s == "Saved"))
            };
            let idle = snapshot(&mut app);
            let (live, _rx) = Live::new(&app.settings);
            for status in &live.statuses() {
                status.connected.store(true, Relaxed);
                *status.message.lock().unwrap() = "Connected".into();
            }
            app.meters = vec![0.; 2];
            let (preview, _events) = Live::new(&app.settings);
            app.mix_preview = Some(crate::spectrum::Preview(preview));
            assert_eq!(snapshot(&mut app), idle);
            app.mix_preview = None;
            app.live = Some(live);
            app.job = Some(std::thread::spawn(|| Err("simulation".into())));
            assert_eq!(snapshot(&mut app), idle);
            app.job = None;
            app.live = None;
            app.saved.push_back("Recordings/mix.mp3".into());
            assert_eq!(snapshot(&mut app), (idle.0, true));
            let deadline = app.saved_until.unwrap();
            ctx.run_ui(
                RawInput {
                    time: Some(deadline),
                    ..Default::default()
                },
                |ui| app.session_feedback(ui),
            )
            .textures_delta
            .clear();
            assert_eq!(snapshot(&mut app), idle);
            assert!(app.saved.is_empty());
        }
    }

    #[test]
    fn idle_overlay_disappears_when_recording_starts() {
        let mut app = fixture();
        let ctx = Context::default();
        let size = app.timeline_size;
        let overlay = |app: &mut App| {
            frame(app, &ctx, size, vec![])
                .iter()
                .any(|(text, _)| text == "NOT RECORDING")
        };
        assert!(overlay(&mut app));
        let (live, _rx) = Live::new(&app.settings);
        app.live = Some(live);
        app.meters = vec![0.];
        assert!(!overlay(&mut app));
        app.live = None;
        assert!(overlay(&mut app));
    }

    #[test]
    fn media_title_stays_below_the_meter_without_shifting_other_rows() {
        let mut app = fixture();
        app.settings.tracks = vec![
            Track::new(Source::Spotify, "Spotify"),
            Track::new(Source::Discord, "Discord"),
        ];
        let ctx = Context::default();
        let size = app.timeline_size;
        let positions = |app: &mut App| {
            let rows = frame(app, &ctx, size, vec![]);
            let controls = rows
                .iter()
                .filter(|(s, _)| matches!(s.as_str(), "Gain" | "−∞ dB"))
                .map(|(_, p)| *p)
                .collect::<Vec<_>>();
            assert_eq!(controls.len(), 4);
            let title = rows
                .iter()
                .find(|(s, _)| s == "Example — Guest")
                .map(|(_, p)| p.y);
            (controls, title)
        };
        frame(&mut app, &ctx, size, vec![]);
        let before = positions(&mut app);
        app.media = crate::windows::media::Media::fixture();
        let (controls, title) = positions(&mut app);
        assert_eq!(controls, before.0);
        let y = title.unwrap();
        assert!(controls[1].y < y && y < controls[2].y);
        app.media = Default::default();
        assert_eq!(positions(&mut app), before);
    }

    #[test]
    fn metadata_follows_an_app_from_picker_to_both_layouts() {
        let mut app = fixture();
        app.media = crate::windows::media::Media::fixture();
        app.choices = vec![Track::new(Source::Spotify, "Spotify")];
        let ctx = Context::default();
        let size = app.timeline_size;
        let check = |app: &mut App, size| {
            let rows = frame(app, &ctx, size, vec![]);
            assert!(
                rows.iter().any(|(text, _)| text == "Example — Guest"),
                "{rows:?}"
            );
        };
        // A selected app keeps metadata available before opening the picker.
        app.settings.tracks = vec![Track::new(Source::Firefox, "Firefox")];
        click(&mut app, &ctx, size, "+ Add source");
        frame(&mut app, &ctx, size, vec![]);
        check(&mut app, size);
        click(&mut app, &ctx, size, "Spotify");
        check(&mut app, size);
        click(&mut app, &ctx, size, "Compact");
        check(&mut app, vec2(480., 280.));
    }

    #[test]
    fn microphone_preview_is_opt_in_and_clears_on_stop_or_removal() {
        let mut app = fixture();
        let ctx = Context::default();
        let size = app.timeline_size;
        let key = Source::Input(None);
        assert!(app.activity.mics.is_empty());
        click(&mut app, &ctx, size, "Preview mic");
        assert!(app.activity.mics.contains_key(&key));
        click(&mut app, &ctx, size, "Stop preview");
        assert!(app.activity.mics.is_empty());
        assert!(!app.activity.previews.contains_key(&key));
        click(&mut app, &ctx, size, "Preview mic");
        click(&mut app, &ctx, size, "REMOVE");
        assert!(app.activity.mics.is_empty());
    }

    #[test]
    fn source_filter_stays_in_place_as_results_shrink() {
        let mut app = fixture();
        app.settings.tracks.clear();
        app.choices.push(Track::new(Source::Spotify, "Spotify"));
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        click(&mut app, &ctx, size, "+ Add source");
        let mut filter = |text: &str| {
            let events = if text.is_empty() {
                vec![]
            } else {
                vec![Event::Text(text.into())]
            };
            frame(&mut app, &ctx, size, events);
            let rows = frame(&mut app, &ctx, size, vec![]);
            let clear = rows.iter().find(|(s, _)| s == "Clear").unwrap().1;
            (clear, rows)
        };
        let (initial, _) = filter("");
        let (one, rows) = filter("Spot");
        assert!(rows.iter().any(|(s, _)| s == "Spotify"));
        assert_eq!(initial, one);
        let (empty, rows) = filter("zzz");
        assert!(rows.iter().any(|(s, _)| s == "No matching sources"));
        assert_eq!(initial, empty);
        let refresh = rows.iter().find(|(s, _)| s == "Refresh").unwrap().1;
        assert!(refresh.x > empty.x && (refresh.y - empty.y).abs() < 1.);
        click(&mut app, &ctx, size, "Refresh");
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert_eq!(app.source_filter, "Spotzzz");
        assert!(rows.iter().any(|(s, _)| s == "Clear"));
    }

    #[test]
    fn filter_and_toggle_favorites_without_closing_picker() {
        for theme in [
            crate::theme::Theme::Original,
            crate::theme::Theme::Modern,
            crate::theme::Theme::Mono,
        ] {
            let mut app = fixture();
            app.settings.tracks.clear();
            app.settings.theme = theme;
            app.choices.push(Track::new(Source::Spotify, "Spotify"));
            let ctx = Context::default();
            theme.apply(&ctx);
            let size = vec2(420., 350.);
            click(&mut app, &ctx, size, "+ Add source");
            frame(&mut app, &ctx, size, vec![Event::Text("SpOt".into())]);
            let rows = frame(&mut app, &ctx, size, vec![]);
            assert!(rows.iter().any(|(s, _)| s == "Spotify"), "{rows:?}");
            assert!(!rows.iter().any(|(s, _)| s == "Discord"), "{rows:?}");
            let badge_x = rows.iter().find(|(s, _)| s == "DEFAULT").unwrap().1.x;
            let refresh_x = rows.iter().find(|(s, _)| s == "Refresh").unwrap().1.x;
            assert!((badge_x - refresh_x).abs() < 20., "{rows:?}");
            click(&mut app, &ctx, size, "DEFAULT");
            assert_eq!(app.settings.favorites[0].source, Source::Spotify);
            assert!(app.settings.tracks.is_empty());
            let rows = frame(&mut app, &ctx, size, vec![]);
            let favorite_x = rows.iter().find(|(s, _)| s == "FAVORITE").unwrap().1.x;
            assert!((favorite_x - badge_x).abs() < 3., "{rows:?}");
            click(&mut app, &ctx, size, "FAVORITE");
            assert!(app.settings.favorites.is_empty());
            click(&mut app, &ctx, size, "Clear");
            click(&mut app, &ctx, size, "Discord");
            assert_eq!(app.settings.tracks[0].source, Source::Discord);
        }
    }

    #[test]
    fn picker_cannot_add_a_33rd_source_while_idle() {
        let mut app = fixture();
        let ctx = Context::default();
        let size = app.timeline_size;
        app.settings.tracks = (0..crate::project::MAX_TRACKS)
            .map(|i| Track::new(Source::Input(Some(i.to_string())), "Input"))
            .collect();
        click(&mut app, &ctx, size, "+ Add source");
        click(&mut app, &ctx, size, "Discord");
        assert_eq!(app.settings.tracks.len(), crate::project::MAX_TRACKS);
        assert!(app.settings.validate().is_ok());
        assert!(app.notice.contains("32"));
    }

    #[test]
    fn recording_source_changes_require_confirmation() {
        for theme in [
            crate::theme::Theme::Original,
            crate::theme::Theme::Modern,
            crate::theme::Theme::Mono,
        ] {
            let mut app = fixture();
            let ctx = Context::default();
            app.settings.theme = theme;
            theme.apply(&ctx);
            let size = app.timeline_size;
            let (live, _rx) = Live::new(&app.settings);
            app.live = Some(live.clone());
            app.job = Some(std::thread::spawn(|| Err("simulation".into())));
            app.meters = vec![0.];
            let press = |app: &mut App, label: &str| click(app, &ctx, size, label);
            press(&mut app, "+ Add source");
            press(&mut app, "Discord");
            assert_eq!(live.statuses().len(), 1);
            press(&mut app, "Cancel");
            assert!(app.change.is_none());
            assert_eq!(app.settings.tracks.len(), 1);
            press(&mut app, "+ Add source");
            press(&mut app, "Discord");
            press(&mut app, "Add source");
            assert_eq!(live.statuses().len(), 2);
            let second = live.statuses()[1].clone();
            press(&mut app, "REMOVE");
            press(&mut app, "Cancel");
            assert_eq!(live.statuses().len(), 2);
            press(&mut app, "REMOVE");
            press(&mut app, "Remove source");
            assert_eq!(app.settings.tracks[0].source, Source::Discord);
            assert!(Arc::ptr_eq(&live.statuses()[0], &second));
            assert_eq!(app.meters.len(), 1);
            assert!(live.editable());
        }
    }

    #[test]
    fn gain_and_meter_readouts_reach_the_right_edge() {
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            let ctx = Context::default();
            let mut app = fixture();
            app.settings.theme = theme;
            theme.apply(&ctx);
            for width in [420., 820.] {
                for gain in [0, 100, 200] {
                    app.settings.tracks[0].gain = gain;
                    let size = vec2(width, 590.);
                    frame(&mut app, &ctx, size, vec![]);
                    let rows = frame(&mut app, &ctx, size, vec![]);
                    let x = |name: &str| rows.iter().find(|(s, _)| s == name).unwrap().1.x;
                    for label in ["Gain", "−∞ dB"] {
                        assert!(
                            (x(label) - x("REMOVE")).abs() < 26.,
                            "{theme:?} {width} {rows:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn source_mute_toggles_without_moving_the_name() {
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            for compact in [false, true] {
                let mut app = fixture();
                app.settings.theme = theme;
                app.compact = compact;
                let ctx = Context::default();
                theme.apply(&ctx);
                let size = if compact {
                    vec2(420., 195.)
                } else {
                    app.timeline_size
                };
                let positions = |app: &mut App| {
                    let rows = frame(app, &ctx, size, vec![]);
                    assert!(
                        !rows
                            .iter()
                            .any(|(name, _)| matches!(name.as_str(), "FAVORITE" | "DEFAULT"))
                    );
                    let find = |name: &str| rows.iter().find(|(s, _)| s == name).unwrap().1;
                    let mic = find("Default microphone");
                    let button = find(if app.settings.tracks[0].muted {
                        "MUTED"
                    } else {
                        "UNMUTED"
                    });
                    assert!(mic.x > button.x && (button.y - mic.y).abs() < 4.);
                    mic
                };
                frame(&mut app, &ctx, size, vec![]);
                let before = positions(&mut app);
                click(&mut app, &ctx, size, "UNMUTED");
                assert!(app.settings.tracks[0].muted && app.dirty);
                assert_eq!(positions(&mut app), before);
                click(&mut app, &ctx, size, "MUTED");
                assert!(!app.settings.tracks[0].muted);
            }
        }
    }

    #[test]
    fn saved_source_labels_are_clean_in_both_layouts() {
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.tracks = vec![
            Track::new(Source::App("Spotify.exe".into()), "App — Spotify.EXE"),
            Track::new(Source::Input(Some("id".into())), "Input — Microphone"),
        ];
        for compact in [false, true] {
            app.compact = compact;
            let size = app.timeline_size;
            let rows = frame(&mut app, &ctx, size, vec![]);
            for name in ["Spotify", "Microphone"] {
                assert!(rows.iter().any(|(text, _)| text == name), "{rows:?}");
            }
        }
        assert_eq!(
            Track::new(Source::Discord, "Voice.chat.exe").display_name(),
            "Voice.chat"
        );
        assert_eq!(
            Track::new(Source::Output(None), "Full output").display_name(),
            "Full output"
        );
    }

    #[test]
    fn source_drag_reorders_rows_without_reassigning_audio() {
        for (theme, compact, preview) in [
            (Theme::Original, false, false),
            (Theme::Modern, false, true),
            (Theme::Mono, true, false),
        ] {
            let mut app = fixture();
            let ctx = Context::default();
            theme.apply(&ctx);
            app.compact = compact;
            app.settings.theme = theme;
            app.settings.tracks = vec![
                Track::new(Source::Spotify, "Spotify"),
                Track::new(Source::Discord, "Discord"),
                Track::new(Source::Firefox, "Firefox"),
            ];
            app.settings.tracks[0].gain = 45;
            let (live, _events) = Live::new(&app.settings);
            if preview {
                app.mix_preview = Some(crate::spectrum::Preview(live.clone()));
            } else {
                app.live = Some(live.clone());
            }
            app.meters = vec![0.9, 0., 0.];
            let size = vec2(820., 820.);
            let drag = |app: &mut App, from: Pos2, to: Pos2| {
                let button = |pos, pressed| Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                frame(
                    app,
                    &ctx,
                    size,
                    vec![Event::PointerMoved(from), button(from, true)],
                );
                frame(app, &ctx, size, vec![Event::PointerMoved(to)]);
                frame(app, &ctx, size, vec![button(to, false)]);
                frame(app, &ctx, size, vec![]);
            };
            frame(&mut app, &ctx, size, vec![]);
            let rows = frame(&mut app, &ctx, size, vec![]);
            let pos = |name: &str| rows.iter().find(|(s, _)| s == name).unwrap().1;
            let start = egui::pos2(120., pos("Spotify").y);
            let end = egui::pos2(120., pos("Firefox").y);
            drag(&mut app, pos("UNMUTED"), end);
            assert!(!app.dirty);
            drag(&mut app, start, end);
            assert_eq!(app.settings.tracks[2].source, Source::Spotify, "{theme:?}");
            assert_eq!(app.settings.tracks[0].source, Source::Discord);
            assert!(app.meters[2] > 0. && app.dirty);
            assert_eq!(live.statuses()[0].controls.gain.load(Relaxed), 45);
            click(&mut app, &ctx, size, "UNMUTED");
            assert!(live.statuses()[1].controls.muted.load(Relaxed));
            assert!(!live.statuses()[0].controls.muted.load(Relaxed));
            drag(&mut app, end, start);
            assert_eq!(app.settings.tracks[0].source, Source::Spotify);
            assert!(live.editable());
        }
    }

    #[test]
    fn timeline_add_and_remove() {
        let mut app = fixture();
        let ctx = Context::default();
        let size = app.timeline_size;
        click(&mut app, &ctx, size, "+ Add source");
        click(&mut app, &ctx, size, "Discord");
        assert_eq!(app.settings.tracks.len(), 2);
        click(&mut app, &ctx, size, "REMOVE");
        assert_eq!(app.settings.tracks[0].source, Source::Discord);
    }

    #[test]
    fn mark_visibility_follows_settings_after_reload() {
        let temp = crate::session::tests::Temp::new();
        let path = temp.0.join("settings.json");
        let ctx = Context::default();
        let mut app = fixture();
        app.storage = Ok(crate::storage::Storage {
            path: path.clone(),
            fallback: false,
            installed: false,
        });
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        let visible = |app: &mut App| {
            frame(app, &ctx, size, vec![])
                .iter()
                .any(|(name, _)| name.starts_with("Mark ("))
        };
        let mut legacy = serde_json::to_value(&app.settings).unwrap();
        legacy.as_object_mut().unwrap().remove("show_mark");
        app.settings = serde_json::from_value(legacy).unwrap();
        assert!(!visible(&mut app));
        for expected in [true, false] {
            click(&mut app, &ctx, size, "\u{2699}");
            click(&mut app, &ctx, size, "Show Mark button");
            click(&mut app, &ctx, size, "Done");
            assert!(app.dirty);
            assert_eq!(visible(&mut app), expected);
            app.save().unwrap();
            app.settings = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(visible(&mut app), expected);
        }
    }

    #[test]
    fn transcription_guidance_follows_model_and_device() {
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        click(&mut app, &ctx, size, "\u{2699}");
        click(&mut app, &ctx, size, "Transcription");
        let rows = frame(&mut app, &ctx, size, vec![]);
        for name in ["Installation guide", "Setup notes", "Downloads"] {
            assert!(rows.iter().any(|(s, _)| s == name), "{rows:?}");
        }
        app.settings.transcription = serde_json::from_value(serde_json::json!({
            "executable": r"C:\Tools\faster-whisper-xxl.exe"
        }))
        .unwrap();
        let rows = frame(&mut app, &ctx, size, vec![]);
        let auto = if let Some(gpu) = crate::windows::nvidia_adapter() {
            assert!(rows.iter().any(|(s, _)| s.contains(&gpu.name)));
            "Auto (CUDA)"
        } else {
            "Auto (CPU)"
        };
        assert!(rows.iter().any(|(s, _)| s == auto));
        click(&mut app, &ctx, size, "NVIDIA CUDA");
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(rows.iter().any(|(s, _)| s == "+ ~8 GB VRAM"));
        click(&mut app, &ctx, size, "Small");
        click(&mut app, &ctx, size, "CPU");
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(rows.iter().any(|(s, _)| s == "~4 GB RAM"));
        assert!(!rows.iter().any(|(s, _)| s.starts_with("+ ~")));
    }

    #[test]
    fn settings_groups_controls_and_returns_from_favorites() {
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(!rows.iter().any(|(name, _)| matches!(
            name.as_str(),
            "Original" | "Edit favorites" | "Output settings"
        )));
        click(&mut app, &ctx, size, "\u{2699}");
        click(&mut app, &ctx, size, "Output settings");
        click(&mut app, &ctx, size, "Keep separate tracks");
        assert!(!app.settings.keep);
        click(&mut app, &ctx, size, "Transcription");
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(rows.iter().any(|(label, _)| label == "Browse"));
        assert!(
            !rows.iter().any(|(label, _)| matches!(
                label.as_str(),
                "Keep separate tracks" | "Edit favorites"
            ))
        );
        click(&mut app, &ctx, size, "UI");
        click(&mut app, &ctx, size, "Edit favorites");
        assert!(app.wizard.is_some() && app.settings_open);
        click(&mut app, &ctx, size, "Cancel");
        assert!(app.wizard.is_none() && app.settings_open);
        click(&mut app, &ctx, size, "Done");
        assert!(!app.settings_open);
    }

    #[test]
    fn theme_switches_at_minimum_width_and_round_trips() {
        use crate::theme::Theme;
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = vec2(420., 350.);
        click(&mut app, &ctx, size, "\u{2699}");
        for (name, theme) in [
            ("Modern", Theme::Modern),
            ("Mono", Theme::Mono),
            ("Original", Theme::Original),
        ] {
            click(&mut app, &ctx, size, name);
            assert_eq!(app.settings.theme, theme);
            assert!(app.dirty);
            let rows = frame(&mut app, &ctx, size, vec![]);
            for label in [
                "Original",
                "Modern",
                "Mono",
                "Timeline",
                "Compact",
                "●  Record",
            ] {
                assert!(rows.iter().any(|(text, _)| text == label), "{rows:?}");
            }
            let mut value = serde_json::to_value(&app.settings).unwrap();
            assert_eq!(value["theme"], name.to_lowercase());
            assert_eq!(
                serde_json::from_value::<Settings>(value.clone())
                    .unwrap()
                    .theme,
                theme
            );
            value.as_object_mut().unwrap().remove("theme");
            assert_eq!(
                serde_json::from_value::<Settings>(value).unwrap().theme,
                Theme::Original
            );
        }
    }

    #[test]
    fn about_grows_to_fit_update_status() {
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        let height = || {
            ctx.memory(|m| {
                m.area_rect(egui::Id::unique(Some("About DUMMY:rec")))
                    .unwrap()
                    .height()
            })
        };
        click(&mut app, &ctx, size, "?");
        frame(&mut app, &ctx, size, vec![]);
        let initial = height();
        // The fixture has no storage, so this produces a local status without network access.
        click(&mut app, &ctx, size, "Check for updates");
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(height() > initial && height() < size.y);
        assert!(rows.iter().any(|(text, _)| text == "Third-party notices"));
    }

    #[test]
    fn about_is_at_the_bottom_right_in_both_layouts() {
        for compact in [true, false] {
            let mut app = fixture();
            app.compact = compact;
            let ctx = Context::default();
            app.settings.theme.apply(&ctx);
            let size = if compact {
                vec2(420., 195.)
            } else {
                app.timeline_size
            };
            frame(&mut app, &ctx, size, vec![]);
            let rows = frame(&mut app, &ctx, size, vec![]);
            let point = rows.iter().find(|(name, _)| name == "?").unwrap().1;
            let gear = rows.iter().find(|(name, _)| name == "\u{2699}").unwrap().1;
            assert!(
                gear.x > size.x - 36. && point.x < gear.x && point.y > size.y - 36.,
                "{rows:?}"
            );
            assert!((gear.y - point.y).abs() < 3.);
            // The square settings button should sit equally far from both window edges.
            assert!(
                ((size.y - gear.y) - (size.x - gear.x)).abs() < 2.,
                "{gear:?} in {size:?}"
            );
            assert!(
                !rows
                    .iter()
                    .any(|(name, _)| name == "Settings" || name == "1 source")
            );
            click(&mut app, &ctx, size, "?");
            frame(&mut app, &ctx, size, vec![]);
            let rows = frame(&mut app, &ctx, size, vec![]);
            for label in [
                "About DUMMY:rec",
                concat!("Version ", env!("CARGO_PKG_VERSION")),
                "https://github.com/tpskowski/DUMMY-rec",
                "Check for updates",
            ] {
                assert!(rows.iter().any(|(text, _)| text == label), "{rows:?}");
            }
        }
    }

    #[test]
    fn update_prompt_in_all_themes_and_restart_interlocks() {
        for theme in [
            crate::theme::Theme::Original,
            crate::theme::Theme::Modern,
            crate::theme::Theme::Mono,
        ] {
            let mut app = fixture();
            let temp = crate::session::tests::Temp::new();
            app.storage = Ok(crate::storage::Storage {
                path: temp.0.join("settings.json"),
                fallback: false,
                installed: false,
            });
            app.settings.theme = theme;
            app.settings.auto_updates = false;
            app.check_updates(false);
            assert!(!app.updates.checking());
            let ctx = Context::default();
            theme.apply(&ctx);
            let size = app.timeline_size;
            app.updates.fixture_release();
            frame(&mut app, &ctx, size, vec![]);
            let rows = frame(&mut app, &ctx, size, vec![]);
            for expected in [
                "UPDATE NOW",
                "REMIND ME LATER",
                "View on GitHub",
                "SKIP VERSION",
            ] {
                assert!(rows.iter().any(|(text, _)| text == expected), "{rows:?}");
            }
            app.storage.as_mut().unwrap().installed = true;
            let rows = frame(&mut app, &ctx, size, vec![]);
            assert!(rows.iter().any(|(text, _)| text == "UPDATE NOW"));
            assert!(
                !rows
                    .iter()
                    .any(|(text, _)| text.contains("Local release notes"))
            );
            app.storage.as_mut().unwrap().installed = false;
            app.live = Some(Live::new(&app.settings).0);
            app.updates.request_restart();
            app.poll_updates(&ctx);
            assert!(!app.updates.restart_requested());
            app.live = None;
            let (tx, rx) = std::sync::mpsc::channel();
            app.saving = Some(crate::ExportJob {
                dir: temp.0.clone(),
                worker: std::thread::spawn(move || {
                    rx.recv_timeout(Duration::from_secs(30)).unwrap()
                }),
            });
            app.updates.request_restart();
            app.poll_updates(&ctx);
            assert!(!app.updates.restart_requested());
            tx.send(Err("fixture".into())).unwrap();
            let _ = app.saving.take().unwrap().worker.join();
            click(&mut app, &ctx, size, "REMIND ME LATER");
            assert!(app.settings.skipped_version.is_none());
            app.updates.fixture_release();
            click(&mut app, &ctx, size, "SKIP VERSION");
            assert_eq!(app.settings.skipped_version.as_deref(), Some("v99.0.0"));
        }
    }
    #[test]
    fn startup_update_waits_for_idle_then_prompts_only_once() {
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.auto_updates = true;
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        app.live = Some(Live::new(&app.settings).0);
        app.updates.fixture_startup();
        let start = std::time::Instant::now();
        while app.updates.checking() {
            app.poll_updates(&ctx);
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::yield_now();
        }
        assert!(!app.updates.popup_open());
        app.live = None;
        app.poll_updates(&ctx);
        assert!(app.updates.popup_open());
        click(&mut app, &ctx, size, "REMIND ME LATER");
        app.poll_updates(&ctx);
        assert!(!app.updates.popup_open());
    }

    #[test]
    fn upgrade_highlights_once_per_profile_without_network() {
        const NOTES: &str = "New feature\nAnother improvement";
        let temp = crate::session::tests::Temp::new();
        let mut app = fixture();
        let path = temp.0.join("settings.json");
        app.storage = Ok(crate::storage::Storage {
            path: path.clone(),
            fallback: false,
            installed: true,
        });
        app.settings.auto_updates = false;
        app.settings.onboarding_done = false;
        app.init_release_notes_with(false, NOTES);
        assert!(!app.updates.popup_open());
        assert_eq!(
            app.settings.last_seen_version.as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        app.settings.onboarding_done = true;
        app.settings.last_seen_version = Some("1.0.0".into());
        app.init_release_notes_with(true, "");
        assert!(!app.updates.popup_open(), "upgrade without release notes");
        assert_eq!(app.settings.last_seen_version.as_deref(), Some("1.0.0"));
        app.init_release_notes_with(false, NOTES);
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = vec2(420., 350.);
        frame(&mut app, &ctx, size, vec![]);
        let rows = frame(&mut app, &ctx, size, vec![]);
        assert!(rows.iter().any(|(s, _)| s.contains("What's new")));
        for line in NOTES.lines() {
            assert!(rows.iter().any(|(s, _)| s == line), "{rows:?}");
        }
        assert_eq!(app.settings.last_seen_version.as_deref(), Some("1.0.0"));
        assert!(!path.exists(), "showing notes must not acknowledge them");
        click(&mut app, &ctx, size, "GOT IT");
        assert!(!app.updates.popup_open());
        app.settings = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        app.init_release_notes_with(true, NOTES);
        assert!(!app.updates.popup_open());
        app.settings.last_seen_version = None;
        app.init_release_notes_with(false, NOTES);
        assert!(app.updates.popup_open(), "legacy profile");
        app.settings.last_seen_version = Some("99.0.0".into());
        app.init_release_notes_with(true, NOTES);
        assert!(!app.updates.popup_open(), "downgrade");
        app.settings.last_seen_version = None;
        app.settings.onboarding_done = false;
        app.init_release_notes_with(true, NOTES);
        assert!(app.updates.popup_open(), "upgrade flag");
        assert!(!app.updates.checking());
    }

    #[test]
    fn header_dispatches_window_commands() {
        use egui::{ViewportCommand::*, pos2};
        let mut app = fixture();
        let ctx = Context::default();
        app.settings.theme.apply(&ctx);
        let size = app.timeline_size;
        frame(&mut app, &ctx, size, vec![]);
        let rows = frame(&mut app, &ctx, size, vec![]);
        let y = rows.iter().find(|(s, _)| s == "Compact").unwrap().1.y;
        let mut send = |events, full| {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .maximized = Some(full);
            let mut output = ctx.run_ui(input, |ui| {
                app.recorder_ui(ui);
                crate::theme::resize_edges(ui.ctx());
            });
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone()
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let pos = pos2(220., y);
        for click in 1..=2 {
            send(vec![Event::PointerMoved(pos), button(pos, true)], false);
            let cmds = send(vec![button(pos, false)], false);
            assert_eq!(cmds.contains(&Maximized(true)), click == 2);
        }
        for (x, full, expected) in [
            (795., false, Close),
            (757., false, Maximized(true)),
            (757., true, Maximized(false)),
            (719., false, Minimized(true)),
        ] {
            let pos = pos2(x, y);
            send(vec![Event::PointerMoved(pos), button(pos, true)], full);
            let cmds = send(vec![button(pos, false)], full);
            assert!(cmds.contains(&expected), "{expected:?} {cmds:?}");
        }
        send(vec![Event::PointerMoved(pos), button(pos, true)], false);
        assert!(send(vec![Event::PointerMoved(pos2(250., y))], false).contains(&StartDrag));
        send(vec![button(pos, false)], false);
        let corner = pos2(size.x - 1., size.y - 1.);
        assert!(
            send(
                vec![Event::PointerMoved(corner), button(corner, true)],
                false
            )
            .contains(&BeginResize(egui::ResizeDirection::SouthEast))
        );
    }

    #[test]
    fn bottom_controls_stay_in_place_across_session_states() {
        use crate::theme::Theme;
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            for size in [vec2(1150., 750.), vec2(420., 350.), vec2(420., 195.)] {
                let mut app = fixture();
                app.settings.show_mark = true;
                app.compact = size.y == 195.;
                app.updates.fixture_release();
                let ctx = Context::default();
                app.settings.theme = theme;
                theme.apply(&ctx);
                let positions = |app: &mut App| {
                    frame(app, &ctx, size, vec![]);
                    let rows = frame(app, &ctx, size, vec![]);
                    let mut names = vec![
                        "●  Record",
                        "Pause",
                        "Mark (",
                        "RECORDINGS",
                        "?",
                        "\u{2699}",
                    ];
                    if let Some(live) = &app.live {
                        names[0] = "■  Stop";
                        if live.clock.paused() {
                            names[1] = "Resume";
                        }
                    }
                    if !app.compact {
                        names.push("+ Add source");
                    }
                    names
                        .into_iter()
                        .map(|name| {
                            rows.iter()
                                .find(|(label, _)| label.starts_with(name))
                                .unwrap_or_else(|| panic!("missing {name} in {rows:?}"))
                                .1
                        })
                        .collect::<Vec<_>>()
                };
                let idle = positions(&mut app);
                assert!(idle[0].x < 65., "Record should start at the left edge");
                assert!(idle[3].x < idle[4].x && idle[4].x < idle[5].x);
                if !app.compact {
                    assert!(idle[6].x + 54. < idle[3].x, "{theme:?} {size:?}: {idle:?}");
                }
                let (live, _rx) = Live::new(&app.settings);
                app.live = Some(live.clone());
                app.job = Some(std::thread::spawn(|| Err("simulation".into())));
                app.meters = vec![0.];
                for state in 0..4 {
                    match state {
                        1 => live.statuses()[0].connected.store(true, Relaxed),
                        2 => {
                            live.markers.store(1234, Relaxed);
                            live.pause().unwrap();
                        }
                        3 => live.stop.store(true, Relaxed),
                        _ => {}
                    }
                    let current = positions(&mut app);
                    for (a, b) in idle.iter().zip(&current) {
                        assert!(
                            a.distance(*b) <= 2.,
                            "{theme:?} {size:?} {state} {idle:?} {current:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn compact_keeps_session_and_history() {
        let mut app = fixture();
        app.settings.show_mark = true;
        let ctx = Context::default();
        let (live, _rx) = Live::new(&app.settings);
        live.statuses()[0].history.push(0, 22000);
        live.statuses()[0].connected.store(true, Relaxed);
        app.live = Some(live.clone());
        app.job = Some(std::thread::spawn(|| Err("simulation".into())));
        app.meters = vec![0.];
        click(&mut app, &ctx, vec2(820., 590.), "Compact");
        assert!(app.compact);
        let size = vec2(420., 195.);
        click(&mut app, &ctx, size, "\u{2699}");
        click(&mut app, &ctx, size, "Mono");
        click(&mut app, &ctx, size, "Done");
        assert_eq!(app.settings.theme, crate::theme::Theme::Mono);
        click(&mut app, &ctx, size, "UNMUTED");
        assert!(live.statuses()[0].controls.muted.load(Relaxed));
        click(&mut app, &ctx, size, "Mark (0)");
        assert_eq!(live.flags.at(0), 1);
        click(&mut app, &ctx, size, "Pause");
        assert!(live.clock.paused());
        click(&mut app, &ctx, size, "Timeline");
        assert!(!app.compact);
        assert!(Arc::ptr_eq(&live, app.live.as_ref().unwrap()));
        assert_eq!(live.statuses()[0].history.at(0), 22000);
        click(&mut app, &ctx, vec2(420., 350.), "Resume");
        assert!(!live.clock.paused());
    }

    #[test]
    fn stopping_mix_preview_releases_sources_and_keeps_controls_at_bottom() {
        let mut app = fixture();
        let ctx = Context::default();
        let size = app.timeline_size;
        let live = Live::new(&app.settings).0;
        app.mix_preview = Some(crate::spectrum::Preview(live.clone()));
        app.meters = vec![0.];
        let rows = frame(&mut app, &ctx, size, vec![]);
        for name in ["+ Add source", "●  Record"] {
            assert!(
                rows.iter()
                    .any(|(label, point)| label == name && point.y > size.y * 0.75)
            );
        }
        assert!(rows.iter().any(|(label, _)| label == "NOT RECORDING"));
        click(&mut app, &ctx, size, "Stop mix preview");
        assert!(live.stop.load(Relaxed));
        assert!(app.mix_preview.is_none());
        assert!(app.live.is_none());
    }

    #[test]
    fn waveform_bins_preserve_peak_and_expire() {
        let history = History::default();
        history.push(0, 15);
        history.push(12, 25000);
        history.push(30, 10);
        assert_eq!(history.at(0), 25000);
        let next = VISIBLE_BINS as u64 + 1;
        assert_eq!(history.at(next), 0);
        history.push(next * BIN_FRAMES, 120);
        assert_eq!(history.at(next), 120);
        assert_eq!(history.at(0), 0);
    }
}
