use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, Stroke, Ui, ViewportCommand, vec2,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Modern,
    Mono,
    #[default]
    #[serde(other)]
    Original,
}

// Native subset of EVA-UI's evangelion.css and evangelion-themes.css.
// Translucent lines and muted text are composited over the base background.
#[derive(Clone, Copy)]
pub struct Palette {
    bg: Color32,
    surface: Color32,
    raised: Color32,
    ink: Color32,
    muted: Color32,
    line: Color32,
    edge: Color32,
    pub accent: Color32,
    pub nominal: Color32,
    pub secondary: Color32,
    pub alarm: Color32,
}

pub struct TimerPalette {
    pub lit: Color32,
    pub lamp_off: Color32,
    pub lamp_text: Color32,
    pub off: Color32,
    pub signal: Color32,
    pub beam: [Color32; 3],
}

#[cfg_attr(test, derive(Clone, Copy))]
pub enum Action {
    Record,
    Danger,
    Pause,
    Mark,
    Nominal,
}

impl Theme {
    pub fn timer_palette(self, elapsed_frames: u64) -> TimerPalette {
        let critical = elapsed_frames >= 3600 * crate::session::RATE;
        if self == Self::Original {
            let signal = Color32::from_rgb(255, 34, 24);
            let lit = if critical {
                signal
            } else {
                Color32::from_rgb(248, 238, 24)
            };
            return TimerPalette {
                lit,
                lamp_off: Color32::from_rgb(21, 9, 9),
                lamp_text: self.palette().muted,
                off: Color32::from_rgb(21, 9, 9),
                signal,
                beam: if critical {
                    [signal; 3]
                } else {
                    [
                        Color32::from_rgb(255, 122, 20),
                        lit,
                        Color32::from_rgb(56, 240, 120),
                    ]
                },
            };
        }
        let palette = self.palette();
        if self == Self::Modern {
            let lit = if critical {
                palette.alarm
            } else {
                palette.accent
            };
            return TimerPalette {
                lit,
                off: Color32::from_rgb(31, 31, 35),
                lamp_off: Color32::from_rgb(39, 39, 42),
                lamp_text: Color32::from_rgb(138, 115, 63),
                signal: lit,
                beam: [
                    lit.gamma_multiply(0.7),
                    lit.gamma_multiply(0.35),
                    Color32::TRANSPARENT,
                ],
            };
        }
        let lit = palette.accent;
        TimerPalette {
            lit,
            lamp_off: Color32::from_gray(26),
            lamp_text: palette.muted,
            off: Color32::from_gray(26),
            signal: lit,
            beam: [lit, lit.gamma_multiply(0.5), Color32::TRANSPARENT],
        }
    }

    pub fn action(
        self,
        ui: &mut Ui,
        kind: Action,
        label: &str,
        enabled: bool,
        width: f32,
    ) -> egui::Response {
        let palette = self.palette();
        let (color, filled) = match kind {
            Action::Record => (palette.accent, true),
            Action::Danger => (palette.alarm, true),
            Action::Pause => (palette.accent, false),
            Action::Mark => (palette.ink, false),
            Action::Nominal => (palette.nominal, false),
        };
        let glow = (self == Self::Original && enabled && filled)
            .then(|| ui.painter().add(egui::Shape::Noop));
        let text =
            egui::RichText::new(label)
                .strong()
                .color(if filled { Color32::BLACK } else { color });
        let mut button = egui::Button::new(text)
            .min_size(vec2(width, ui.spacing().interact_size.y))
            .stroke((1., color));
        if filled {
            button = button.fill(color);
        }
        if matches!(kind, Action::Mark) {
            button = button.truncate();
        }
        let response = ui.add_enabled(enabled, button);
        // Explicit button colors override egui's default interaction styling.
        if response.enabled() {
            let pressed = response.is_pointer_button_down_on() || response.clicked();
            if pressed || response.hovered() {
                let ink = if filled { Color32::BLACK } else { color };
                ui.painter().rect_stroke(
                    response.rect.shrink(2.),
                    0.,
                    (if pressed { 2. } else { 1. }, ink),
                    egui::StrokeKind::Inside,
                );
            }
            if response.has_focus() {
                ui.painter().rect_stroke(
                    response.rect.expand(2.),
                    0.,
                    (1., palette.ink),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if let Some(index) = glow {
            let shadow = egui::epaint::Shadow {
                offset: [0, 0],
                blur: 10,
                spread: 1,
                color: color.gamma_multiply(if response.hovered() { 0.65 } else { 0.35 }),
            };
            ui.painter().set(index, shadow.as_shape(response.rect, 0));
        }
        response
    }

    pub fn palette(self) -> Palette {
        match self {
            Self::Original => Palette {
                bg: Color32::from_rgb(0x06, 0x04, 0x05),
                surface: Color32::from_rgb(0x0b, 0x06, 0x07),
                raised: Color32::from_rgb(0x12, 0x09, 0x0a),
                ink: Color32::from_rgb(0xf4, 0xe8, 0xdc),
                muted: Color32::from_rgb(0x9a, 0x91, 0x8a),
                line: Color32::from_rgb(0x3e, 0x23, 0x0c),
                edge: Color32::from_rgb(0x7b, 0x46, 0x15),
                accent: Color32::from_rgb(0xf0, 0x87, 0x24),
                nominal: Color32::from_rgb(0x5e, 0xe3, 0x9b),
                secondary: Color32::from_rgb(0x4c, 0x96, 0xff),
                alarm: Color32::from_rgb(0xe3, 0x1c, 0x18),
            },
            Self::Modern => Palette {
                bg: Color32::from_rgb(0x09, 0x09, 0x0b),
                surface: Color32::from_rgb(0x0f, 0x0f, 0x12),
                raised: Color32::from_rgb(0x18, 0x18, 0x1b),
                ink: Color32::from_rgb(0xfa, 0xfa, 0xfa),
                muted: Color32::from_rgb(0x9f, 0x9f, 0xa9),
                line: Color32::from_rgb(0x22, 0x22, 0x24),
                edge: Color32::from_rgb(0x30, 0x30, 0x32),
                accent: Color32::from_rgb(0xd5, 0xb4, 0x65),
                nominal: Color32::from_rgb(0xd5, 0xb4, 0x65),
                secondary: Color32::from_rgb(0x8f, 0x9b, 0xdc),
                alarm: Color32::from_rgb(0xe0, 0x36, 0x1c),
            },
            Self::Mono => Palette {
                bg: Color32::from_rgb(0x0a, 0x0a, 0x0a),
                surface: Color32::from_rgb(0x0e, 0x0e, 0x0e),
                raised: Color32::from_rgb(0x17, 0x17, 0x17),
                ink: Color32::WHITE,
                muted: Color32::from_rgb(0xa1, 0xa1, 0xa1),
                line: Color32::from_rgb(0x23, 0x23, 0x23),
                edge: Color32::from_rgb(0x31, 0x31, 0x31),
                accent: Color32::from_rgb(0xe9, 0xe9, 0xe9),
                nominal: Color32::from_rgb(0xe9, 0xe9, 0xe9),
                secondary: Color32::from_rgb(0xb4, 0xb4, 0xb4),
                alarm: Color32::WHITE,
            },
        }
    }

    pub fn apply(self, ctx: &egui::Context) {
        let mut fonts = FontDefinitions::default();
        let (body, digits): (&[u8], &[u8]) = match self {
            Self::Original => (
                include_bytes!("../assets/fonts/BarlowCondensed.ttf"),
                include_bytes!("../assets/fonts/ShareTechMono.ttf"),
            ),
            _ => (
                include_bytes!("../assets/fonts/Geist.ttf"),
                include_bytes!("../assets/fonts/GeistMono.ttf"),
            ),
        };
        for (name, family, data) in [
            ("eva-body", FontFamily::Proportional, body),
            ("eva-digits", FontFamily::Monospace, digits),
        ] {
            fonts
                .font_data
                .insert(name.into(), FontData::from_static(data).into());
            fonts
                .families
                .get_mut(&family)
                .unwrap()
                .insert(0, name.into());
        }
        ctx.set_fonts(fonts);
        ctx.set_theme(egui::Theme::Dark);
        let p = self.palette();
        let mut v = egui::Visuals::dark();
        v.panel_fill = p.bg;
        v.window_fill = p.surface;
        v.window_stroke = Stroke::new(1., p.edge);
        v.window_corner_radius = 0.into();
        v.menu_corner_radius = 0.into();
        v.faint_bg_color = p.line;
        v.extreme_bg_color = p.bg;
        v.weak_text_color = Some(p.muted);
        v.warn_fg_color = p.accent;
        v.error_fg_color = p.alarm.lerp_to_gamma(p.ink, 0.28);
        v.hyperlink_color = p.secondary;
        v.selection.bg_fill = p.accent.lerp_to_gamma(p.bg, 0.76);
        v.selection.stroke = Stroke::new(1.5, p.accent);
        v.text_cursor.stroke.color = p.accent;
        let w = &mut v.widgets;
        for (widget, fill, edge, ink) in [
            (&mut w.noninteractive, p.surface, p.line, p.ink),
            (&mut w.inactive, p.raised, p.edge, p.ink),
            (&mut w.hovered, v.selection.bg_fill, p.accent, p.accent),
            (&mut w.active, v.selection.bg_fill, p.accent, p.ink),
            (&mut w.open, p.raised, p.accent, p.accent),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1., edge);
            widget.fg_stroke.color = ink;
            widget.corner_radius = 0.into();
            widget.expansion = 0.;
        }
        ctx.global_style_mut(|style| {
            style.visuals = v;
            let condensed = self == Self::Original;
            for key in [egui::TextStyle::Body, egui::TextStyle::Button] {
                style.text_styles.get_mut(&key).unwrap().size = if condensed { 16. } else { 13. };
            }
            style
                .text_styles
                .get_mut(&egui::TextStyle::Small)
                .unwrap()
                .size = if condensed { 14. } else { 11. };
        });
        ctx.request_repaint();
    }
}

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

pub fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon as C, ResizeDirection as D};
    if maximized(ctx) {
        return;
    }
    let Some(pos) = ctx.pointer_hover_pos() else {
        return;
    };
    let rect = ctx.content_rect();
    let edge = |from_start: f32, from_end: f32| {
        if from_start < 5. {
            -1
        } else if from_end < 5. {
            1
        } else {
            0
        }
    };
    let x = edge(pos.x - rect.left(), rect.right() - pos.x);
    let y = edge(pos.y - rect.top(), rect.bottom() - pos.y);
    let (direction, cursor) = match (x, y) {
        (-1, -1) => (D::NorthWest, C::ResizeNwSe),
        (1, 1) => (D::SouthEast, C::ResizeNwSe),
        (1, -1) => (D::NorthEast, C::ResizeNeSw),
        (-1, 1) => (D::SouthWest, C::ResizeNeSw),
        (-1, 0) => (D::West, C::ResizeHorizontal),
        (1, 0) => (D::East, C::ResizeHorizontal),
        (0, -1) => (D::North, C::ResizeVertical),
        (0, 1) => (D::South, C::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

fn window_buttons(ui: &mut Ui, palette: Palette, narrow: bool) {
    let full = maximized(ui.ctx());
    let width = if narrow { 24. } else { 34. };
    // The header lays out from the right edge inward.
    for (label, command) in [
        ("Close", ViewportCommand::Close),
        (
            if full { "Restore" } else { "Maximize" },
            ViewportCommand::Maximized(!full),
        ),
        ("Minimize", ViewportCommand::Minimized(true)),
    ] {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 24.), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        let hover = response.hovered() || response.has_focus();
        let close = matches!(command, ViewportCommand::Close);
        let painter = ui.painter();
        if hover {
            painter.rect_filled(
                rect,
                0.,
                if close {
                    palette.alarm
                } else {
                    ui.visuals().selection.bg_fill
                },
            );
        }
        let ink = if hover && close {
            if palette.alarm == Color32::WHITE {
                Color32::BLACK
            } else {
                Color32::WHITE
            }
        } else if hover {
            palette.accent
        } else {
            palette.ink
        };
        let stroke = Stroke::new(1.25, ink);
        let icon = egui::Rect::from_center_size(rect.center(), vec2(10., 10.));
        let square = |r| painter.rect_stroke(r, 0., stroke, egui::StrokeKind::Inside);
        match command {
            ViewportCommand::Close => {
                painter.line_segment([icon.left_top(), icon.right_bottom()], stroke);
                painter.line_segment([icon.left_bottom(), icon.right_top()], stroke);
            }
            ViewportCommand::Minimized(_) => {
                painter.hline(icon.x_range(), icon.center().y, stroke);
            }
            _ if full => {
                let front = icon.shrink(1.).translate(vec2(-1.5, 1.5));
                let back = front.translate(vec2(3., -3.));
                painter.line(
                    vec![
                        front.left_top() + vec2(3., 0.),
                        back.left_top(),
                        back.right_top(),
                        back.right_bottom(),
                        front.right_bottom() - vec2(0., 3.),
                    ],
                    stroke,
                );
                square(front);
            }
            _ => {
                square(icon);
            }
        }
        if response.clicked() {
            ui.ctx().send_viewport_cmd(command);
        }
        response.on_hover_text(label);
    }
}

impl crate::App {
    pub fn theme_bar(&mut self, ui: &mut Ui) {
        let p = self.settings.theme.palette();
        let wide = ui.available_width() > 590.;
        let narrow = ui.available_width() < 490.;
        ui.horizontal(|ui| {
            ui.set_min_height(if self.compact { 26. } else { 34. });
            ui.spacing_mut().item_spacing.x = if narrow { 1. } else { 4. };
            if narrow {
                ui.spacing_mut().button_padding.x = 3.;
                ui.style_mut()
                    .text_styles
                    .get_mut(&egui::TextStyle::Button)
                    .unwrap()
                    .size = 11.;
            }
            let mut title_rect = ui.max_rect().shrink2(vec2(0., 2.));
            ui.add(
                egui::Label::new(
                    egui::RichText::new("DUMMY:rec")
                        .size(if wide {
                            20.
                        } else if narrow {
                            12.
                        } else {
                            15.
                        })
                        .strong()
                        .color(p.accent),
                )
                .selectable(false),
            );
            let count = self.save_count();
            if count > 0 {
                let label = if self.close {
                    format!("Closing · {count} left")
                } else {
                    format!("Saving · {count}")
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(label).small().color(p.nominal))
                        .selectable(false),
                )
                .on_hover_text(
                    "Mixes and tracks are saved in the background. Closing waits for all saves.",
                );
            } else if wide {
                ui.add(
                    egui::Label::new(egui::RichText::new(" /  48 kHz").weak()).selectable(false),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                window_buttons(ui, p, narrow);
                ui.separator();
                if !self.welcome_open() {
                    for (mode, label) in [(true, "Compact"), (false, "Timeline")] {
                        if ui.selectable_label(self.compact == mode, label).clicked() {
                            self.switch_layout(ui.ctx(), mode);
                        }
                    }
                }
                title_rect.max.x = ui.available_rect_before_wrap().right();
            });
            let title = ui.interact(
                title_rect,
                ui.make_persistent_id("title drag"),
                egui::Sense::click_and_drag(),
            );
            if title.double_clicked() {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::Maximized(!maximized(ui.ctx())));
            } else if title.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
        });
    }

    pub fn theme_picker(&mut self, ui: &mut Ui) {
        let mut theme = self.settings.theme;
        let p = theme.palette();
        ui.horizontal(|ui| {
            ui.strong("Theme");
            ui.spacing_mut().item_spacing.x = 0.;
            for (value, label) in [
                (Theme::Original, "Original"),
                (Theme::Modern, "Modern"),
                (Theme::Mono, "Mono"),
            ] {
                let mut button = egui::Button::new(label);
                if theme == value {
                    button =
                        egui::Button::new(egui::RichText::new(label).color(p.bg)).fill(p.accent);
                }
                if ui.add(button).clicked() {
                    theme = value;
                }
            }
        });
        if self.settings.theme != theme {
            self.settings.theme = theme;
            self.dirty = true;
            theme.apply(ui.ctx());
        }
    }
}

impl crate::App {
    pub(super) fn about(&mut self, ui: &mut Ui, size: egui::Vec2) {
        let id = ui.make_persistent_id("about recorder");
        let mut open = ui.data_mut(|d| d.get_temp::<bool>(id).unwrap_or_default());
        if ui
            .add_sized(
                size,
                egui::Button::new(egui::RichText::new("?").size(16.).strong()),
            )
            .on_hover_text("About DUMMY:rec")
            .clicked()
        {
            open = true;
        }
        egui::Window::new("About DUMMY:rec")
            .collapsible(false)
            .open(&mut open)
            .default_width(450.)
            .resizable([true, false])
            // Give the scroll area the full viewport budget, then shrink to its contents.
            .min_height(ui.ctx().content_rect().height())
            .show(ui.ctx(), |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .content_margin(0.)
                    .show(ui, |ui| self.about_contents(ui));
            });
        ui.data_mut(|d| d.insert_temp(id, open));
    }

    fn about_contents(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.;
        ui.horizontal(|ui| {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                egui::RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"))).strong(),
            );
            ui.separator();
            ui.hyperlink("https://github.com/tpskowski/DUMMY-rec");
        });
        ui.separator();
        self.update_controls(ui);
        ui.separator();
        ui.heading("Projects");
        for (category, projects) in [
            ("Interface", "EVA-UI by Soham Waychal, egui, eframe, Glow"),
            ("Audio capture", "wasapi, rtrb"),
            ("Encoding", "audio2mp3-core, rusty_flac, opus-pure"),
            ("Windows", "windows, windows-sys"),
            ("Settings", "serde, serde_json"),
            ("Updates", "semver, Windows WinHTTP and CNG"),
        ] {
            ui.horizontal_top(|ui| {
                ui.add_sized(
                    [100., 18.],
                    egui::Label::new(egui::RichText::new(category).weak()),
                );
                ui.add(egui::Label::new(projects).wrap());
            });
        }
        ui.separator();
        ui.collapsing("DUMMY:rec · MIT License", |ui| {
            ui.add(egui::Label::new(include_str!("../LICENSE")).wrap());
        });
        ui.collapsing("Third-party notices", third_party_notices);
    }
}

const NOTICES: &str = include_str!("../THIRD-PARTY-NOTICES.txt");
const SEPARATOR: &str = "\n\n========\n\n";

fn third_party_notices(ui: &mut Ui) {
    let mut sections = NOTICES.split(SEPARATOR);
    ui.add(egui::Label::new(sections.next().unwrap_or_default()).wrap());
    let id = ui.make_persistent_id("notice filter");
    let mut query = ui.data_mut(|d| d.get_temp::<String>(id).unwrap_or_default());
    ui.add(egui::TextEdit::singleline(&mut query).hint_text("Filter by component or license"));
    let filter = query.trim().to_lowercase();
    ui.data_mut(|d| d.insert_temp(id, query));
    let mut found = false;
    for (i, section) in sections.enumerate() {
        let Some((heading, body)) = section.split_once("\n\n") else {
            continue;
        };
        let matches = |s: &&str| filter.is_empty() || s.to_lowercase().contains(&filter);
        let title = if heading == "Rust packages" {
            if !body.lines().any(|line| matches(&line)) {
                continue;
            }
            heading.to_owned()
        } else {
            let Some(first) = heading.lines().find(matches) else {
                continue;
            };
            let title = first
                .replace("https://github.com/", "")
                .split("/blob/")
                .next()
                .unwrap_or(first)
                .to_owned();
            let others = heading.lines().count() - 1;
            if others == 0 {
                title
            } else {
                format!("{title} (+{others})")
            }
        };
        found = true;
        ui.push_id(i, |ui| {
            ui.collapsing(title, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(section).small()).wrap());
            });
        });
    }
    if !found {
        ui.weak("No matching notices.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_notices_cover_the_package_inventory_and_bundled_fonts() {
        let mut sections = NOTICES.split(SEPARATOR);
        let inventory = sections
            .nth(1)
            .unwrap()
            .strip_prefix("Rust packages\n\n")
            .unwrap();
        assert_eq!(
            inventory.trim(),
            include_str!("../assets/rust-dependencies.txt")
                .replace("\r\n", "\n")
                .trim()
        );
        let mut headings = std::collections::HashSet::new();
        for section in sections {
            let (labels, text) = section.split_once("\n\n").unwrap();
            assert!(!text.is_empty());
            for line in labels.lines() {
                headings.insert(line.split(" — ").next().unwrap());
            }
        }
        for package in inventory.lines() {
            let name = package.split_once(" [").unwrap().0;
            assert!(headings.contains(name), "{name}");
        }
        for notice in [
            "EVA-UI-MIT.txt",
            "BarlowCondensed-OFL.txt",
            "Geist-OFL.txt",
            "GeistMono-OFL.txt",
            "ShareTechMono-OFL.txt",
        ] {
            assert!(headings.contains(notice), "{notice}");
        }
        assert!(NOTICES.contains("Copyright 2026 Stephen Berry"));
        assert!(NOTICES.contains("Bitstream Vera License"));
        assert!(NOTICES.contains("UBUNTU FONT LICENCE"));
    }

    #[test]
    fn timer_switches_from_pattern_blue_to_critical_at_one_hour() {
        let hour = 3600 * crate::session::RATE;
        for (theme, normal, critical) in [
            (
                Theme::Original,
                Color32::from_rgb(248, 238, 24),
                Color32::from_rgb(255, 34, 24),
            ),
            (
                Theme::Modern,
                Color32::from_rgb(0xd5, 0xb4, 0x65),
                Color32::from_rgb(0xe0, 0x36, 0x1c),
            ),
        ] {
            assert_eq!(theme.timer_palette(0).lit, normal);
            assert_eq!(theme.timer_palette(hour - 1).lit, normal);
            assert_eq!(theme.timer_palette(hour).lit, critical);
            assert_eq!(theme.timer_palette(hour * 2).lit, critical);
        }
        assert_eq!(
            Theme::Original.timer_palette(hour).beam,
            [Color32::from_rgb(255, 34, 24); 3]
        );
        assert_eq!(
            Theme::Mono.timer_palette(0).lit,
            Theme::Mono.timer_palette(hour).lit
        );
    }

    #[test]
    fn filled_actions_show_hover_press_and_keyboard_focus() {
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            for (kind, label) in [
                (Action::Danger, "REMOVE"),
                (Action::Record, "●  Record"),
                (Action::Danger, "■  Stop"),
            ] {
                let mut rect = egui::Rect::NOTHING;
                let mut draw = |events, focus| {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            let response = theme.action(ui, kind, label, true, 90.);
                            rect = response.rect;
                            if focus {
                                response.request_focus();
                            }
                        },
                    );
                    output.textures_delta.clear();
                    let outlines = output
                        .shapes
                        .into_iter()
                        .filter_map(|shape| {
                            if let egui::Shape::Rect(r) = shape.shape {
                                Some((r.rect, r.stroke.width))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>();
                    (rect, outlines)
                };
                let (bounds, idle) = draw(vec![], false);
                let point = bounds.center();
                let inner = bounds.shrink(2.);
                assert!(!idle.contains(&(inner, 1.)));
                let (_, hover) = draw(vec![egui::Event::PointerMoved(point)], false);
                assert!(hover.contains(&(inner, 1.)));
                let button = |pressed| egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                let (_, down) = draw(vec![button(true)], false);
                assert!(down.contains(&(inner, 2.)));
                draw(vec![button(false), egui::Event::PointerGone], true);
                let (_, focus) = draw(vec![], false);
                assert!(focus.contains(&(bounds.expand(2.), 1.)));
            }
        }
    }
}
