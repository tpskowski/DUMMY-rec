// Native adaptation of EVA-UI waveform.tsx and HARMONICS_SKIN (assets/EVA-UI-MIT.txt).
use super::{BIN_FRAMES, Live, RATE, Status, VISIBLE_BINS};
use crate::{
    activity::Preview,
    braid::{Levels, MARGIN, wave_scale},
    theme::Theme,
};
use eframe::egui::{
    Align2, Color32, FontId, Painter, Rect, Sense, Shape, StrokeKind, Ui, pos2, vec2,
};

const SECONDS: f32 = (VISIBLE_BINS as u64 * BIN_FRAMES) as f32 / RATE as f32;

struct Skin {
    cross: Color32,
    signal: [Color32; 3],
    rail: Color32,
    scale: Color32,
}

fn skin(theme: Theme) -> Skin {
    let rgba = Color32::from_rgba_unmultiplied;
    match theme {
        Theme::Original => Skin {
            cross: rgba(244, 232, 220, 184),
            signal: [
                Color32::from_rgb(0x49, 0x7e, 0xff),
                Color32::from_rgb(0xe8, 0x55, 0xc1),
                Color32::from_rgb(0xff, 0x67, 0x2c),
            ],
            rail: Color32::from_rgb(244, 232, 220),
            scale: Color32::from_rgb(244, 232, 220),
        },
        Theme::Modern => Skin {
            cross: rgba(159, 159, 169, 128),
            signal: [
                Color32::from_rgb(0x8f, 0x9b, 0xdc),
                Color32::from_rgb(0xe8, 0x44, 0x1f),
                Color32::from_rgb(0xd5, 0xb4, 0x65),
            ],
            rail: Color32::from_rgb(140, 40, 16),
            scale: Color32::from_rgb(159, 159, 169),
        },
        Theme::Mono => Skin {
            cross: rgba(156, 156, 156, 128),
            signal: [
                Color32::from_rgb(0x88, 0x88, 0x88),
                Color32::from_rgb(0xbb, 0xbb, 0xbb),
                Color32::from_rgb(0xff, 0xff, 0xff),
            ],
            rail: Color32::from_gray(106),
            scale: Color32::from_gray(156),
        },
    }
}

#[derive(Clone, Copy)]
struct Point {
    position: f32,
    seconds: f64,
    levels: Levels,
}

fn recorded_points(status: &Status, end: u64, preview: bool) -> Vec<Point> {
    let start = end.saturating_sub(VISIBLE_BINS as u64);
    let offset = if preview {
        VISIBLE_BINS as u64 - (end - start)
    } else {
        0
    };
    (start.saturating_sub(MARGIN as u64)..=end)
        .map(|i| Point {
            position: ((i + offset) as i64 - start as i64) as f32 / VISIBLE_BINS as f32,
            seconds: i as f64 * BIN_FRAMES as f64 / RATE as f64,
            levels: status.bands.at(i),
        })
        .collect()
}

fn preview_points(history: &Preview, now: f64) -> Vec<Point> {
    history
        .iter()
        .filter_map(|&(stamp, peak)| {
            let age = now - stamp;
            (0.0..=f64::from(SECONDS)).contains(&age).then(|| Point {
                position: 1. - age as f32 / SECONDS,
                seconds: stamp,
                // Windows peak meters have no frequency information.
                levels: [wave_scale(peak); 3],
            })
        })
        .collect()
}

// Match the lab's 68% Gaussian smoothing. Never smooth across silence.
// Keep extra samples off the left edge so scrolling doesn't change old curves.
fn smooth(points: &[Point]) -> Vec<Levels> {
    let sigma = (0.3 + 0.68 * 6.) * BIN_FRAMES as f64 / RATE as f64;
    let weights: [f32; MARGIN + 1] =
        std::array::from_fn(|j| (-0.5 * (j as f64 / 4.38).powi(2)).exp() as f32);
    points
        .iter()
        .enumerate()
        .map(|(i, point)| {
            if point.levels == [0.; 3] {
                return [0.; 3];
            }
            let mut sum = point.levels;
            let mut total = 1.;
            for step in [-1isize, 1] {
                for j in 1..=MARGIN {
                    let Some(other) = points.get(i.wrapping_add_signed(step * j as isize)) else {
                        break;
                    };
                    let distance = (other.seconds - point.seconds).abs();
                    if distance > sigma * 2.75 {
                        break;
                    }
                    if other.levels == [0.; 3] {
                        total += weights[j..].iter().sum::<f32>();
                        break;
                    }
                    let weight = if (distance - j as f64 * 0.05).abs() < 0.00001 {
                        weights[j]
                    } else {
                        (-0.5 * (distance / sigma).powi(2)).exp() as f32
                    };
                    total += weight;
                    for (v, band) in sum.iter_mut().zip(other.levels) {
                        *v += band * weight;
                    }
                }
            }
            sum.map(|v| v / total)
        })
        .collect()
}

const STRANDS: usize = 19;
// Phase follows the audio timestamp, never repaint time. Each family has
// its own amplitude and collapses to the center line when the band is silent.
fn braid(seconds: f64, [bass, body, treble]: Levels) -> [f32; STRANDS] {
    let beat = seconds * std::f64::consts::TAU * 20. / 125.;
    let wave = 0.86;
    let mut result = [0.; STRANDS];
    for k in 0..7 {
        let f = k as f64 / 6.;
        let bend =
            |angle: f64| (0.32 + 0.6 * f + 0.53 * wave * ((angle + f * 1.35).sin() - 0.85)) as f32;
        result[k] = bass * bend(beat * 0.84);
        result[7 + k] = -treble * bend(beat * 1.17 + 0.8);
    }
    for k in 0..5 {
        let f = k as f64 - 2.;
        result[14 + k] = body * (0.13 * f + wave * 0.52 * (beat + 0.37 * f).sin()) as f32;
    }
    result
}

fn envelope(p: &Painter, area: Rect, skin: &Skin, points: &[Point]) {
    let mid = area.center().y;
    p.hline(area.x_range(), mid, (1., skin.cross));
    let height = area.height() * 0.46;
    let curves: Vec<_> = points
        .iter()
        .zip(smooth(points))
        .map(|(point, bands)| {
            let x = area.left() + area.width() * point.position;
            (x, braid(point.seconds, bands), bands != [0.; 3])
        })
        .collect();
    let mut i = 0;
    while i < curves.len() {
        if !curves[i].2 {
            i += 1;
            continue;
        }
        let start = i.saturating_sub(1);
        while i < curves.len() && curves[i].2 {
            i += 1;
        }
        let run = &curves[start..(i + 1).min(curves.len())];
        for k in 0..STRANDS {
            let (color, alpha) = if k < 14 {
                (
                    skin.signal[if k < 7 { 0 } else { 2 }],
                    0.48 + (k % 7) as f32 * 0.5 / 6.,
                )
            } else {
                (skin.signal[1], 0.86)
            };
            let path = run
                .iter()
                .map(|(x, values, _)| pos2(*x, mid - height * values[k]))
                .collect();
            p.add(Shape::line(path, (1.1, color.gamma_multiply(alpha))));
        }
    }
}

pub(super) fn waveform(
    ui: &mut Ui,
    status: Option<&Status>,
    live: Option<&Live>,
    now: u64,
    theme: Theme,
    preview: Option<&Preview>,
) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 112.), Sense::hover());
    if rect.width() < 40. || !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter_at(rect);
    let area = Rect::from_min_max(rect.min + vec2(0., 3.), rect.max - vec2(0., 24.));
    let skin = skin(theme);
    let original = theme == Theme::Original;
    for col in 1..=4 {
        let x = area.left() + area.width() * col as f32 / 5.;
        for row in [0.18, 0.5, 0.82] {
            let y = area.top() + area.height() * row;
            let stroke = (if original { 1.2 } else { 1. }, skin.cross);
            p.hline(x - 4.5..=x + 4.5, y, stroke);
            p.vline(x, y - 4.5..=y + 4.5, stroke);
        }
    }
    for y in [area.top(), area.bottom()] {
        p.hline(
            area.x_range(),
            y,
            (if original { 3. } else { 1. }, skin.rail),
        );
    }
    let end = if live.is_some() { now / BIN_FRAMES } else { 0 };
    let start = end.saturating_sub(VISIBLE_BINS as u64);
    let fraction = |bin: u64| (bin - start) as f32 / VISIBLE_BINS as f32;
    let x = |bin: u64| area.left() + fraction(bin) * area.width();
    let per_second = RATE / BIN_FRAMES;
    for sec in start.div_ceil(per_second)..=(start + VISIBLE_BINS as u64) / per_second {
        let px = x(sec * per_second);
        let major = sec % 5 == 0;
        let y = area.bottom() + 2.;
        p.vline(px, y..=y + if major { 7. } else { 3. }, (1., skin.scale));
        if major {
            let label = if live.is_some() {
                format!("{:02}:{:02}", sec / 60, sec % 60)
            } else if sec == SECONDS as u64 {
                "Now".into()
            } else {
                format!("-{}s", SECONDS as u64 - sec)
            };
            p.text(
                pos2(px.clamp(area.left() + 19., area.right() - 19.), y + 8.),
                Align2::CENTER_TOP,
                label,
                FontId::monospace(11.),
                skin.scale,
            );
        }
    }
    if let (Some(s), Some(l)) = (status, live) {
        let points = recorded_points(s, end, false);
        let playhead = x(end).clamp(area.left() + 1., area.right() - 1.);
        let recorded = Rect::from_min_max(area.min, pos2(playhead, area.bottom()));
        envelope(&p.with_clip_rect(recorded), area, &skin, &points);
        for bin in start..=end {
            if l.flags.at(bin) != 0 {
                let px = x(bin).min(area.right() - 1.);
                let gold = ui.visuals().warn_fg_color;
                p.vline(px, area.y_range(), (1., gold));
                p.rect_filled(
                    Rect::from_min_size(pos2(px.min(area.right() - 7.), area.top()), vec2(6., 7.)),
                    0.,
                    gold,
                );
            }
        }
        p.vline(playhead, area.y_range(), (2., ui.visuals().error_fg_color));
        response.on_hover_text(
            "Spectral Braid · bass, mids and treble · last 20 seconds · flagged lines are markers",
        );
    } else {
        let points = if let Some(s) = status {
            response.on_hover_text("Spectral Braid · mix preview · no audio saved");
            recorded_points(s, now / BIN_FRAMES, true)
        } else if let Some(history) = preview {
            response.on_hover_text("Level only · use Preview mix for frequency bands");
            preview_points(history, ui.input(|i| i.time))
        } else {
            response.on_hover_text("Use Preview mic to check input levels before recording");
            Vec::new()
        };
        let mut faded = p.clone();
        faded.set_opacity(0.68);
        envelope(&faded, area, &skin, &points);
        let ink = ui.visuals().weak_text_color();
        let label = p.layout_no_wrap("NOT RECORDING".into(), FontId::monospace(13.), ink);
        let bounds = Rect::from_center_size(area.center(), label.size());
        p.rect(
            bounds.expand2(vec2(9., 5.)),
            0.,
            ui.visuals().panel_fill,
            ui.visuals().widgets.noninteractive.bg_stroke,
            StrokeKind::Inside,
        );
        p.galley(bounds.min, label, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrolling_preserves_the_braid_and_silence_separates_notes() {
        let status = Status::default();
        let mut analyzer = crate::braid::Analyzer::default();
        let audio = vec![32; 2 * BIN_FRAMES as usize * 30];
        analyzer.push(&status.bands, 0, &audio, 1);
        analyzer.push(&status.bands, 31 * BIN_FRAMES, &audio, 1);
        let before = recorded_points(&status, 400, false);
        let after = recorded_points(&status, 420, false);
        let a = smooth(&before);
        let b = smooth(&after);
        assert_eq!(a[30], [0.; 3]);
        assert_eq!(braid(before[30].seconds, a[30]), [0.; STRANDS]);
        assert!(a[20][0] > 0.);
        assert_eq!(after[MARGIN].position, 0.);
        assert_eq!(
            braid(before[20].seconds, a[20]),
            braid(after[MARGIN].seconds, b[MARGIN])
        );
    }

    #[test]
    fn scalar_preview_respects_timestamps_and_silent_readings() {
        let history = Preview::from([(0., 1.), (10., 0.), (10.08, 0.25), (10.17, 0.)]);
        let points = preview_points(&history, 21.);
        assert_eq!(points.len(), 3);
        assert!((points[1].position - 0.454).abs() < 0.0001);
        assert_eq!(points[1].levels, [wave_scale(0.25); 3]);
        assert_eq!(smooth(&points)[0], [0.; 3]);
    }

    #[test]
    fn all_themes_render_separate_families_for_an_isolated_hit() {
        let ctx = eframe::egui::Context::default();
        let history = Preview::from([(9.95, 0.), (10., 1.), (10.05, 0.)]);
        let points = preview_points(&history, 20.);
        let area = Rect::from_min_size(pos2(10., 10.), vec2(400., 100.));
        for theme in [Theme::Original, Theme::Modern, Theme::Mono] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                envelope(ui.painter(), area, &skin(theme), &points)
            });
            output.textures_delta.clear();
            let paths: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Path(path) => Some(&path.points),
                    _ => None,
                })
                .collect();
            assert_eq!(paths.len(), STRANDS);
            for path in paths {
                assert_eq!(path[0].y, 60.);
                assert_eq!(path[1].x, 210.);
                assert_eq!(path[2].y, 60.);
            }
        }
    }
}
