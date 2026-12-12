use crate::{
    App,
    spectrum::{BANDS, EDGES, Preview},
    theme::Theme,
};
use eframe::egui::{self, Align2, Color32, FontId, Mesh, Rect, Sense, StrokeKind, Ui, pos2, vec2};
use std::time::Duration;

impl App {
    pub(crate) fn equalizer(&mut self, ui: &mut Ui, width: f32, compact: bool) {
        let height = super::timer::height(width, compact);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let p = ui.painter_at(rect);
        let theme = self.settings.theme;
        let palette = theme.palette();
        let (low, high, accent) = match theme {
            Theme::Original | Theme::Modern => (
                Color32::from_rgb(0, 208, 171),
                Color32::from_rgb(178, 245, 46),
                if theme == Theme::Original {
                    Color32::from_rgb(255, 166, 17)
                } else {
                    palette.accent
                },
            ),

            Theme::Mono => (Color32::from_gray(120), Color32::WHITE, palette.accent),
        };
        p.rect_filled(rect, 0., Color32::BLACK);
        p.rect_stroke(
            rect,
            0.,
            (1., accent.gamma_multiply(0.47)),
            StrokeKind::Inside,
        );
        let pad = if compact { 5. } else { 12. };
        let header = rect.top() + if compact { 12. } else { 21. };
        let left = rect.left() + pad;
        let right = rect.right() - pad;
        let font = FontId::proportional(if compact {
            11.
        } else if theme == Theme::Original {
            17.
        } else {
            13.
        });
        let title = if compact {
            "MIX"
        } else if width > 420. {
            "CORE OUTPUT   出力観測"
        } else {
            "CORE OUTPUT"
        };
        let label = p.text(
            pos2(left + 5., header),
            Align2::LEFT_CENTER,
            title,
            font,
            accent,
        );
        p.rect_stroke(
            label.expand2(vec2(5., 2.)),
            3.,
            (1., accent),
            StrokeKind::Outside,
        );
        if self.job.is_none() && self.live.is_none() && !self.settings.tracks.is_empty() {
            let active = self.mix_preview.is_some();
            let button = egui::Button::new(
                egui::RichText::new(if active {
                    "Stop mix preview"
                } else {
                    "Preview mix"
                })
                .size(if compact { 11. } else { 13. })
                .color(if active { palette.nominal } else { accent }),
            );
            let size = vec2(
                if compact { 115. } else { 126. },
                if compact { 19. } else { 24. },
            );
            let button_rect = Rect::from_center_size(pos2(right - size.x / 2., header), size);
            let response = ui.put(button_rect, button).on_hover_text(
                "Monitor all selected sources, including microphones. No audio is saved or played.",
            );
            if response.clicked() {
                self.activity = Default::default();
                self.spectrum = Default::default();
                if active {
                    self.mix_preview = None;
                } else {
                    match Preview::start(&self.settings) {
                        Ok(mix) => {
                            self.meters = vec![0.; self.settings.tracks.len()];
                            self.mix_preview = Some(mix);
                        }
                        Err(e) => self.notice = e,
                    }
                }
            }
        } else {
            p.text(
                pos2(right, header),
                Align2::RIGHT_CENTER,
                self.transport_state().to_uppercase(),
                FontId::monospace(if compact { 10. } else { 12. }),
                accent,
            );
        }
        let active = self
            .live
            .as_deref()
            .or_else(|| self.mix_preview.as_ref().map(|m| m.0.as_ref()));
        if let Some(live) = active {
            self.spectrum.update(live);
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        } else {
            self.spectrum = Default::default();
        }
        let bottom = rect.bottom() - if compact { 4. } else { 24. };
        let top = rect.top() + if compact { 25. } else { 46. };
        let step = (right - left) / BANDS as f32;
        let grid = accent.gamma_multiply(0.32);
        let mut mesh = Mesh::default();
        for (i, &level) in self.spectrum.levels.iter().enumerate() {
            let x = left + i as f32 * step;
            if !compact {
                for k in 0..5 {
                    let tick = x + step * (k as f32 + 0.5) / 5.;
                    p.vline(tick, top - 7. ..=top - 2., (1., accent));
                }
                for k in 0..9 {
                    let y = top + (bottom - top) * k as f32 / 9.;
                    p.vline(x, y..=y + 1., (1., grid));
                }
                if i % 4 == 0 {
                    let text = if EDGES[i] >= 1000 {
                        format!("{:.1}k", EDGES[i] as f32 / 1000.)
                    } else {
                        EDGES[i].to_string()
                    };
                    p.text(
                        pos2(x, bottom + 6.),
                        Align2::LEFT_TOP,
                        text,
                        FontId::monospace(10.),
                        accent,
                    );
                }
                for k in 1..5 {
                    let tick = x + step * k as f32 / 5.;
                    p.vline(tick, bottom + 1. ..=bottom + 3., (1., low));
                }
            }
            let bar = Rect::from_min_max(
                pos2(x + 0.5, bottom - (bottom - top) * level),
                pos2(x + step - 0.5, bottom),
            );
            if level <= 0. {
                continue;
            }
            let base = mesh.vertices.len() as u32;
            for point in [bar.left_top(), bar.right_top()] {
                mesh.colored_vertex(point, high);
            }
            for point in [bar.left_bottom(), bar.right_bottom()] {
                mesh.colored_vertex(point, low);
            }
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
        if !mesh.vertices.is_empty() {
            p.add(mesh);
        }
        p.hline(left..=right, bottom, (1.5, low));
        if !compact {
            p.text(
                pos2(right, bottom + 6.),
                Align2::RIGHT_TOP,
                "20k Hz",
                FontId::monospace(10.),
                accent,
            );
            if active.is_none() {
                p.text(
                    pos2(rect.center().x, (top + bottom) / 2.),
                    Align2::CENTER_CENTER,
                    "MIX IDLE",
                    FontId::monospace(12.),
                    ui.visuals().weak_text_color(),
                );
            }
        }
        if let Some(mouse) = response.hover_pos().filter(|m| m.y >= top && m.y <= bottom) {
            let i = (((mouse.x - left) / step) as usize).min(BANDS - 1);
            response.on_hover_text(format!("Mix · {}–{} Hz", EDGES[i], EDGES[i + 1]));
        }
    }
}
