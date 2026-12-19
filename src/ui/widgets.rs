//! Custom-painted controls. Everything is drawn with egui's painter so the
//! look is fully ours and nothing animates unless the user is interacting.

use super::semibold;
use crate::params::{Knob, Params, Preset};
use crate::theme::{self, Rgb};
use eframe::egui::{Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, epaint};
use std::f32::consts::PI;

pub fn c(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}
pub fn ca(rgb: Rgb, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn section_label(p: &Painter, at: Pos2, text: &str) {
    p.text(at, Align2::LEFT_TOP, text, FontId::new(11.0, semibold()), c(theme::FAINT));
}

// ─────────────────────────────── header ───────────────────────────────────

pub fn play_button(p: &Painter, r: Rect, playing: bool, accent: Rgb, hover: bool) {
    let ctr = r.center();
    let rad = r.width() / 2.0;
    if hover {
        p.circle_filled(ctr, rad + 4.0, ca(accent, 0.16));
    }
    p.circle_filled(ctr, rad, c(accent));
    let ink = c([0x15, 0x14, 0x19]);
    if playing {
        for dx in [-5.5, 2.0] {
            p.rect_filled(Rect::from_min_size(ctr + Vec2::new(dx, -8.0), Vec2::new(3.6, 16.0)), 1.4, ink);
        }
    } else {
        p.add(Shape::convex_polygon(
            vec![ctr + Vec2::new(-5.0, -9.0), ctr + Vec2::new(9.0, 0.0), ctr + Vec2::new(-5.0, 9.0)],
            ink,
            Stroke::NONE,
        ));
    }
}

pub fn hslider(p: &Painter, r: Rect, v: f32, accent: Rgb, hover: bool) {
    let y = r.center().y;
    let track = Rect::from_min_max(Pos2::new(r.left(), y - 2.5), Pos2::new(r.right(), y + 2.5));
    p.rect_filled(track, 2.5, c(theme::LINE));
    let xv = r.left() + r.width() * v.clamp(0.0, 1.0);
    if v > 0.0 {
        p.rect_filled(
            Rect::from_min_max(track.min, Pos2::new(xv.max(track.left() + 5.0), track.bottom())),
            2.5,
            c(accent),
        );
    }
    let rad = if hover { 9.0 } else { 8.0 };
    p.circle_filled(Pos2::new(xv, y + 1.0), rad + 1.0, ca([0, 0, 0], 0.3));
    p.circle_filled(Pos2::new(xv, y), rad, c([0xf4, 0xf2, 0xf8]));
    p.circle_filled(Pos2::new(xv, y), rad * 0.42, c(accent));
}

pub fn speaker_glyph(p: &Painter, at: Pos2, v: f32) {
    let col = c(theme::DIM);
    p.add(Shape::convex_polygon(
        vec![
            at + Vec2::new(-7.0, -3.0),
            at + Vec2::new(-3.0, -3.0),
            at + Vec2::new(2.0, -7.0),
            at + Vec2::new(2.0, 7.0),
            at + Vec2::new(-3.0, 3.0),
            at + Vec2::new(-7.0, 3.0),
        ],
        col,
        Stroke::NONE,
    ));
    let waves = if v <= 0.0 {
        0
    } else if v < 0.33 {
        1
    } else if v < 0.66 {
        2
    } else {
        3
    };
    for i in 0..waves {
        let rad = 5.0 + i as f32 * 3.5;
        arc(p, at + Vec2::new(1.0, 0.0), rad, -0.9, 0.9, Stroke::new(1.4, col));
    }
}

fn arc(p: &Painter, ctr: Pos2, rad: f32, a0: f32, a1: f32, stroke: Stroke) {
    let n = ((a1 - a0).abs() * rad / 2.0).ceil().max(6.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            ctr + Vec2::new(a.cos(), a.sin()) * rad
        })
        .collect();
    p.add(Shape::line(pts, stroke));
}

// ─────────────────────────────── spectrum ─────────────────────────────────

pub const F_MIN: f64 = 10.0;
pub const F_MAX: f64 = 20000.0;
const N_POINTS: usize = 240;

#[derive(Default)]
pub struct CurveCache {
    key: Option<Params>,
    db: Vec<f64>,
}

impl CurveCache {
    /// dB values at `N_POINTS` log-spaced frequencies from 20 Hz to 20 kHz.
    pub fn get(&mut self, p: &Params) -> &[f64] {
        if self.key.as_ref() != Some(p) {
            let freqs: Vec<f64> =
                (0..N_POINTS).map(|i| F_MIN * (F_MAX / F_MIN).powf(i as f64 / (N_POINTS - 1) as f64)).collect();
            self.db = crate::dsp::response_db(p, 48000.0, &freqs);
            self.key = Some(*p);
        }
        &self.db
    }
}

pub struct PlotInfo {
    rect: Rect,
    top: f64,
    span: f64,
}

impl PlotInfo {
    fn x(&self, f: f64) -> f32 {
        let t = (f / F_MIN).ln() / (F_MAX / F_MIN).ln();
        self.rect.left() + self.rect.width() * t.clamp(0.0, 1.0) as f32
    }
    fn y(&self, db: f64) -> f32 {
        let t = ((self.top - db) / self.span).clamp(0.0, 1.0);
        self.rect.top() + self.rect.height() * t as f32
    }
    pub fn freq_at(&self, x: f32) -> f64 {
        let t = ((x - self.rect.left()) / self.rect.width()).clamp(0.0, 1.0) as f64;
        F_MIN * (F_MAX / F_MIN).powf(t)
    }
    pub fn point_at(&self, f: f64, curve: &[f64]) -> Pos2 {
        let t = ((f / F_MIN).ln() / (F_MAX / F_MIN).ln()).clamp(0.0, 1.0);
        let fi = t * (curve.len() - 1) as f64;
        let i = (fi.floor() as usize).min(curve.len() - 2);
        let db = curve[i] + (curve[i + 1] - curve[i]) * (fi - i as f64);
        Pos2::new(self.x(f), self.y(db))
    }
}

pub fn draw_plot(p: &Painter, r: Rect, curve: &[f64], accent: Rgb) -> PlotInfo {
    let max = curve.iter().cloned().fold(f64::MIN, f64::max);
    let span = 72.0;
    let top = ((max + 8.0) / 6.0).ceil() * 6.0;
    let info = PlotInfo { rect: r, top, span };

    // grid
    let grid = ca(theme::LINE, 0.7);
    for f in [20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
        let x = info.x(f);
        p.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], Stroke::new(1.0, grid));
        let label = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
        p.text(
            Pos2::new(x, r.bottom() + 8.0),
            Align2::CENTER_TOP,
            label,
            FontId::new(11.0, FontFamily::Proportional),
            c(theme::FAINT),
        );
    }
    for k in 1..6 {
        let y = r.top() + r.height() * k as f32 / 6.0;
        p.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], Stroke::new(1.0, ca(theme::LINE, 0.35)));
    }
    p.text(
        Pos2::new(r.left() + 2.0, r.bottom() + 8.0),
        Align2::LEFT_TOP,
        "Hz",
        FontId::new(11.0, FontFamily::Proportional),
        c(theme::FAINT),
    );

    // gradient fill under the curve
    let pts: Vec<Pos2> = curve
        .iter()
        .enumerate()
        .map(|(i, &db)| {
            let f = F_MIN * (F_MAX / F_MIN).powf(i as f64 / (curve.len() - 1) as f64);
            Pos2::new(info.x(f), info.y(db))
        })
        .collect();
    let mut mesh = epaint::Mesh::default();
    let (ctop, cbot) = (ca(accent, 0.30), ca(accent, 0.0));
    for (i, pt) in pts.iter().enumerate() {
        mesh.colored_vertex(*pt, ctop);
        mesh.colored_vertex(Pos2::new(pt.x, r.bottom()), cbot);
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b, b + 1);
        }
    }
    p.add(Shape::mesh(mesh));
    // Draw the line only where the curve is on the chart; below the floor it
    // just disappears instead of pretending to be a flat noise floor.
    let floor = r.bottom() - 0.5;
    let mut run: Vec<Pos2> = vec![];
    for (i, pt) in pts.iter().enumerate() {
        let above = |j: usize| pts.get(j).map(|q| q.y < floor).unwrap_or(false);
        let visible = pt.y < floor || (i > 0 && above(i - 1)) || above(i + 1);
        if visible {
            run.push(*pt);
        } else if !run.is_empty() {
            p.add(Shape::line(std::mem::take(&mut run), Stroke::new(2.0, c(accent))));
        }
    }
    if run.len() > 1 {
        p.add(Shape::line(run, Stroke::new(2.0, c(accent))));
    }
    info
}

pub fn filter_handle(p: &Painter, at: Pos2, label: &str, accent: Rgb, active: bool, off: bool) {
    let alpha = if off { 0.45 } else { 1.0 };
    if active {
        p.circle_filled(at, 12.0, ca(accent, 0.18));
        p.line_segment([Pos2::new(at.x, at.y + 8.0), Pos2::new(at.x, at.y + 60.0)], Stroke::new(1.0, ca(accent, 0.5)));
    }
    p.circle_filled(at, 6.0, ca(theme::PANEL, 1.0));
    p.circle_stroke(at, 6.0, Stroke::new(2.0, ca([0xf4, 0xf2, 0xf8], alpha)));
    if active || !off {
        p.text(
            at - Vec2::new(0.0, 12.0),
            Align2::CENTER_BOTTOM,
            label,
            FontId::new(10.0, semibold()),
            ca(theme::DIM, alpha),
        );
    }
}

// ─────────────────────────────── presets ──────────────────────────────────

pub fn preset_card(p: &Painter, r: Rect, pr: &Preset, selected: bool, hover: bool, over_x: bool) {
    let col = theme::accent(pr.params.slope);
    let fill = if selected {
        theme::PANEL_HI
    } else if hover {
        [0x1f, 0x1e, 0x26]
    } else {
        theme::PANEL
    };
    p.rect_filled(r, 12.0, c(fill));
    let stroke = if selected { Stroke::new(1.5, c(col)) } else { Stroke::new(1.0, c(theme::LINE)) };
    p.rect_stroke(r, 12.0, stroke, StrokeKind::Inside);
    // colour swatch: a tiny version of this preset's spectrum tilt
    let sw = Pos2::new(r.left() + 16.0, r.top() + 18.0);
    p.circle_filled(sw, 5.0, c(col));
    let name_font = FontId::new(13.5, semibold());
    p.text(Pos2::new(r.left() + 28.0, r.top() + 18.0), Align2::LEFT_CENTER, &pr.name, name_font, c(theme::TEXT));
    let galley =
        p.layout(pr.note.clone(), FontId::new(11.0, FontFamily::Proportional), c(theme::DIM), r.width() - 22.0);
    // single line, ellipsised
    let note = if galley.rows.len() > 1 { ellipsize(p, &pr.note, r.width() - 24.0) } else { pr.note.clone() };
    p.text(
        Pos2::new(r.left() + 12.0, r.top() + 37.0),
        Align2::LEFT_CENTER,
        note,
        FontId::new(11.0, FontFamily::Proportional),
        c(theme::DIM),
    );
    if !pr.builtin && hover {
        let xc = Pos2::new(r.right() - 12.0, r.top() + 12.0);
        p.circle_filled(xc, 8.0, c(if over_x { theme::LINE } else { fill }));
        let s = Stroke::new(1.4, c(if over_x { theme::TEXT } else { theme::DIM }));
        p.line_segment([xc + Vec2::new(-3.0, -3.0), xc + Vec2::new(3.0, 3.0)], s);
        p.line_segment([xc + Vec2::new(3.0, -3.0), xc + Vec2::new(-3.0, 3.0)], s);
    }
}

fn ellipsize(p: &Painter, text: &str, max_w: f32) -> String {
    let font = FontId::new(11.0, FontFamily::Proportional);
    let mut s: String = text.into();
    while !s.is_empty() {
        let g = p.layout_no_wrap(format!("{s}…"), font.clone(), Color32::WHITE);
        if g.size().x <= max_w {
            break;
        }
        s.pop();
    }
    format!("{}…", s.trim_end())
}

pub fn save_card(p: &Painter, r: Rect, hover: bool) {
    let col = if hover { theme::DIM } else { theme::LINE };
    p.rect_stroke(r, 12.0, Stroke::new(1.0, c(col)), StrokeKind::Inside);
    let t = if hover { theme::TEXT } else { theme::DIM };
    p.text(r.center(), Align2::CENTER_CENTER, "+  Save current", FontId::new(13.0, semibold()), c(t));
}

// ─────────────────────────────── knob ─────────────────────────────────────

const A0: f32 = PI * 0.75; // 7:30 o'clock
const A1: f32 = PI * 2.25; // 4:30 o'clock

pub fn knob(p: &Painter, r: Rect, k: Knob, t: f32, accent: Rgb, hover: bool, dim: bool) {
    let ctr = r.center();
    let rad = r.width() / 2.0;
    let acc = if dim { theme::FAINT } else { accent };
    // body
    p.circle_filled(ctr, rad - 7.0, c(if hover { [0x2a, 0x29, 0x33] } else { theme::PANEL_HI }));
    p.circle_stroke(ctr, rad - 7.0, Stroke::new(1.0, c(theme::LINE)));
    // track + value arc
    let ar = rad - 2.0;
    arc(p, ctr, ar, A0, A1, Stroke::new(3.5, c(theme::LINE)));
    let a = A0 + (A1 - A0) * t;
    // the Slope knob is bipolar around 0 dB/oct (white); others fill from the left
    let origin = if k == Knob::Slope { A0 + (A1 - A0) * k.spec().normalise(0.0) } else { A0 };
    if (a - origin).abs() > 0.01 {
        arc(p, ctr, ar, origin.min(a), origin.max(a), Stroke::new(3.5, c(acc)));
    }
    // pointer
    let dir = Vec2::new(a.cos(), a.sin());
    p.line_segment(
        [ctr + dir * (rad * 0.18), ctr + dir * (rad - 12.0)],
        Stroke::new(2.5, c(if dim { theme::DIM } else { theme::TEXT })),
    );
    // Slope gets reference ticks at white / pink / brown
    if k == Knob::Slope {
        for s in [0.0, -3.0, -6.0] {
            let ta = A0 + (A1 - A0) * k.spec().normalise(s);
            let d = Vec2::new(ta.cos(), ta.sin());
            p.line_segment([ctr + d * (rad + 2.0), ctr + d * (rad + 5.0)], Stroke::new(1.5, c(theme::accent(s))));
        }
    }
}

// ─────────────────────────────── toggle ───────────────────────────────────

pub fn toggle(p: &Painter, r: Rect, label: &str, on: bool, hover: bool) {
    let sw = Rect::from_min_size(Pos2::new(r.right() - 36.0, r.center().y - 10.0), Vec2::new(36.0, 20.0));
    let fill = if on {
        theme::TEXT
    } else if hover {
        theme::LINE
    } else {
        theme::PANEL_HI
    };
    p.rect_filled(sw, 10.0, c(fill));
    if !on {
        p.rect_stroke(sw, 10.0, Stroke::new(1.0, c(theme::FAINT)), StrokeKind::Inside);
    }
    let kx = if on { sw.right() - 10.0 } else { sw.left() + 10.0 };
    p.circle_filled(Pos2::new(kx, sw.center().y), 6.0, c(if on { theme::BG } else { theme::DIM }));
    p.text(
        Pos2::new(sw.left() - 10.0, r.center().y),
        Align2::RIGHT_CENTER,
        label,
        FontId::new(12.5, FontFamily::Proportional),
        c(if hover { theme::TEXT } else { theme::DIM }),
    );
}
