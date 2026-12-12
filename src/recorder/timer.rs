// Beveled segments adapted from EVA-UI seven-seg.tsx (assets/EVA-UI-MIT.txt).
use crate::{
    project::Settings,
    theme::{Theme, TimerPalette},
};
use eframe::egui::{
    Align2, Color32, FontId, Painter, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

const MASKS: [u8; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];
const SEGMENTS: [&[(u8, u8)]; 7] = [
    &[(8, 2), (48, 2), (40, 14), (16, 14)],
    &[(51, 5), (54, 10), (54, 46), (47, 49), (41, 42), (42, 16)],
    &[(47, 51), (54, 54), (54, 90), (51, 95), (42, 84), (41, 58)],
    &[(16, 86), (40, 86), (48, 98), (8, 98)],
    &[(9, 51), (15, 58), (14, 84), (5, 95), (2, 90), (2, 54)],
    &[(5, 5), (14, 16), (15, 42), (9, 49), (2, 46), (2, 10)],
    &[(11, 50), (18, 43), (38, 43), (45, 50), (38, 57), (18, 57)],
];

fn timestamp(frames: u64) -> String {
    use crate::session::RATE;
    let seconds = frames / RATE;
    let centis = (frames % RATE) * 100 / RATE;
    format!(
        "{:02}:{:02}:{:02}:{centis:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn digits(p: &Painter, rect: Rect, time: &str, palette: &TimerPalette) {
    // Keep centiseconds smaller and baseline-aligned. Hours can grow beyond 99.
    let advance = |i: usize, ch: u8| {
        let scale = if i >= time.len() - 3 {
            if rect.width() < 230. { 0.84 } else { 0.70 }
        } else {
            1.
        };
        (scale, scale * if ch == b':' { 22. } else { 63. })
    };
    let width = time
        .bytes()
        .enumerate()
        .map(|(i, c)| advance(i, c).1)
        .sum::<f32>()
        + 6.;
    let unit = (rect.width() / width).min(rect.height() / 100.);
    let vertical = (rect.height() / 100.).min(unit * 1.25);
    let mut left = rect.center().x - width * unit / 2. + 8. * unit;
    for (i, ch) in time.bytes().enumerate() {
        let (scale, step) = advance(i, ch);
        let lit = palette.lit;
        let point = |x: u8, y: u8| {
            let up = (100. - y as f32) * scale;
            pos2(
                left + (x as f32 * scale - (100. - up) * 0.0875) * unit,
                rect.center().y + (50. - up) * vertical,
            )
        };
        if ch == b':' {
            for y in [31, 69] {
                p.circle_filled(point(8, y), 5.2 * unit * scale, lit);
            }
        } else {
            let mask = MASKS[(ch - b'0') as usize];
            for (bit, poly) in SEGMENTS.iter().enumerate() {
                let color = if mask & (1 << bit) != 0 {
                    lit
                } else {
                    palette.off
                };
                p.add(Shape::convex_polygon(
                    poly.iter().map(|&(x, y)| point(x, y)).collect(),
                    color,
                    Stroke::NONE,
                ));
            }
        }
        left += step * unit;
    }
}

pub(super) fn height(width: f32, compact: bool) -> f32 {
    if compact {
        54.
    } else {
        (width * 0.36).clamp(140., 214.)
    }
}

// EVA-UI external power beam, shared by the header and lamp surrounds.
fn beam(p: &Painter, rect: Rect, colors: [Color32; 3]) {
    let mut mesh = eframe::egui::Mesh::default();
    for (x, color) in [rect.left(), rect.center().x, rect.right()]
        .into_iter()
        .zip(colors)
    {
        mesh.colored_vertex(pos2(x, rect.top()), color);
        mesh.colored_vertex(pos2(x, rect.bottom()), color);
    }
    for i in [0, 2] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 2, i + 1, i + 3);
    }
    p.add(mesh);
}

pub(crate) fn show(
    ui: &mut Ui,
    cfg: &Settings,
    frames: u64,
    state: &str,
    width: f32,
    compact: bool,
) {
    let original = cfg.theme == Theme::Original;
    let modern = cfg.theme == Theme::Modern;
    let palette = cfg.theme.timer_palette(frames);
    let TimerPalette {
        lit,
        lamp_off,
        signal,
        beam: colors,
        ..
    } = palette;
    let time = timestamp(frames);
    let height = height(width, compact);
    let (r, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    response.widget_info(|| {
        eframe::egui::WidgetInfo::labeled(
            eframe::egui::Role::Label,
            true,
            format!("Elapsed time {time}"),
        )
    });
    response.on_hover_text(format!("Elapsed time · {time} · {state}"));
    let p = ui.painter_at(r);
    let border = if original {
        lit
    } else {
        ui.visuals().widgets.inactive.bg_stroke.color
    };
    let frame = |rect: Rect, color: Color32| {
        p.rect_stroke(rect, 0., (1., color), StrokeKind::Inside);
    };
    p.rect_filled(r, 0., Color32::BLACK);
    frame(r, border);
    beam(
        &p,
        Rect::from_min_size(
            r.min,
            vec2(
                width,
                if original && !compact {
                    6.
                } else if modern {
                    1.
                } else {
                    2.
                },
            ),
        ),
        colors,
    );
    if compact {
        digits(&p, r.shrink(5.), &time, &palette);
        return;
    }
    let x = r.left() + 9.;
    let right = r.right() - 9.;
    let divider = right - width * 0.23;
    let top = r.top() + height * 0.19;
    let bottom = r.bottom() - 9.;
    let lamp_y = bottom - 24.;
    let font = |size: f32| FontId::proportional(if original { size } else { size * 0.83 });
    p.text(
        pos2(x, r.top() + height * 0.115),
        Align2::LEFT_CENTER,
        "録音時間    ELAPSED TIME",
        font(14.),
        lit,
    );
    digits(
        &p,
        Rect::from_min_max(pos2(x, top), pos2(divider - 8., lamp_y - 6.)),
        &time,
        &palette,
    );
    let labels = ["READY", "WAIT", "REC", "PAUSE", "SAVE"];
    let selected = match state {
        "Ready" => 0,
        "Waiting for audio" => 1,
        "Recording" => 2,
        "Paused" => 3,
        _ => 4,
    };
    let step = (divider - 8. - x) / 5.;
    if original {
        beam(
            &p,
            Rect::from_min_size(pos2(x, lamp_y), vec2(step * 5., 24.)),
            colors,
        );
    }
    for (i, label) in labels.iter().enumerate() {
        let active = i == selected;
        let cell = Rect::from_min_size(pos2(x + step * i as f32, lamp_y), vec2(step, 24.));
        if original {
            p.rect_filled(cell.shrink(1.5), 0., Color32::BLACK);
        }
        p.text(
            cell.center() - vec2(0., 3.),
            Align2::CENTER_CENTER,
            label,
            font(12.),
            if active { signal } else { palette.lamp_text },
        );
        p.rect_filled(
            Rect::from_min_size(
                cell.left_bottom() + vec2(3., -7.),
                vec2(step - 6., if modern { 2. } else { 4. }),
            ),
            0.,
            if active { signal } else { lamp_off },
        );
    }
    let plate = Rect::from_min_max(pos2(divider, top), pos2(right, bottom));
    let row = (plate.height() - 8.) / 3.;
    let mix = format!("{} MIX", cfg.mix_format.ext().to_uppercase());
    for (i, text) in [format!("{:02}", cfg.tracks.len()), "48 kHz".into(), mix]
        .iter()
        .enumerate()
    {
        let cell = Rect::from_min_size(
            plate.min + vec2(0., i as f32 * (row + 4.)),
            vec2(plate.width(), row),
        );
        frame(cell, if i == 0 { lit } else { border });
        if i == 0 {
            let stripe = Rect::from_min_max(
                pos2(cell.right() - cell.width() * 0.32, cell.top()),
                cell.max,
            );
            let clip = p.with_clip_rect(stripe);
            let stripe_stroke = if modern {
                (1., signal.gamma_multiply(0.6))
            } else {
                (4., signal)
            };
            for k in 0..9 {
                let start = stripe.left_bottom() + vec2(k as f32 * 10. - row, 0.);
                clip.line_segment([start, start + vec2(row, -row)], stripe_stroke);
            }
            p.text(
                cell.left_center() + vec2(6., 0.),
                Align2::LEFT_CENTER,
                text,
                font(21.),
                lit,
            );
        } else {
            p.text(cell.center(), Align2::CENTER_CENTER, text, font(15.), lit);
        }
    }
    p.text(
        pos2(divider, r.top() + height * 0.115),
        Align2::LEFT_CENTER,
        "SOURCES",
        font(13.),
        lit,
    );
}

#[test]
fn elapsed_time_carries_and_does_not_wrap_hours() {
    use crate::session::RATE;
    for (frames, expected) in [
        (0, "00:00:00:00"),
        (RATE / 100 - 1, "00:00:00:00"),
        (RATE / 100, "00:00:00:01"),
        (RATE / 8, "00:00:00:12"),
        (RATE - 1, "00:00:00:99"),
        (RATE, "00:00:01:00"),
        (60 * RATE - 1, "00:00:59:99"),
        (60 * RATE, "00:01:00:00"),
        (3600 * RATE, "01:00:00:00"),
        (360001 * RATE + RATE / 2, "100:00:01:50"),
    ] {
        assert_eq!(timestamp(frames), expected);
    }
}
