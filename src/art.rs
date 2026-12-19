//! Procedural artwork (app icon, tray icon) and a tiny text renderer, all on
//! the CPU with tiny-skia. Nothing here touches the GPU.

use ab_glyph::{Font, FontRef, ScaleFont};
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode, Transform,
};

pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> tiny_skia::Path {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = 0.552_284_8 * r; // circle approximation constant
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish().unwrap()
}

pub fn circle(cx: f32, cy: f32, r: f32) -> tiny_skia::Path {
    PathBuilder::from_circle(cx, cy, r).unwrap()
}

pub fn solid(c: [u8; 3], a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8));
    p.anti_alias = true;
    p
}

/// The mark: four bars stepping down, i.e. a spectrum with a downward slope –
/// coloured noise. Reads clearly even at 16×16.
fn bars(pm: &mut Pixmap, x0: f32, y0: f32, size: f32, paint: &Paint) {
    let heights = [0.80, 0.62, 0.45, 0.30];
    let w = size * 0.155;
    let gap = (size - 4.0 * w) / 3.0;
    for (i, h) in heights.iter().enumerate() {
        let bh = size * h;
        let x = x0 + i as f32 * (w + gap);
        let y = y0 + size * 0.9 - bh;
        pm.fill_path(&rounded_rect(x, y, w, bh, w / 2.0), paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// Full-colour app icon (exe, window, installer).
pub fn app_icon(size: u32) -> Pixmap {
    let s = size as f32;
    let mut pm = Pixmap::new(size, size).unwrap();
    let bg = Paint {
        anti_alias: true,
        shader: LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(s, s),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(0xff, 0x8a, 0xb8, 255)),
                GradientStop::new(0.55, Color::from_rgba8(0xd9, 0x6c, 0xc4, 255)),
                GradientStop::new(1.0, Color::from_rgba8(0x7d, 0x5c, 0xf0, 255)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap(),
        ..Paint::default()
    };
    let m = s * 0.04;
    pm.fill_path(
        &rounded_rect(m, m, s - 2.0 * m, s - 2.0 * m, s * 0.24),
        &bg,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    let inner = s * 0.56;
    bars(&mut pm, (s - inner) / 2.0, (s - inner) / 2.0 - s * 0.02, inner, &solid([255, 255, 255], 0.96));
    pm
}

/// Monochrome tray glyph. Light bars on a dark taskbar and vice versa;
/// dimmed while paused.
pub fn tray_icon(size: u32, light_taskbar: bool, playing: bool) -> Pixmap {
    let s = size as f32;
    let mut pm = Pixmap::new(size, size).unwrap();
    let c = if light_taskbar { [0x1c, 0x1b, 0x22] } else { [0xff, 0xff, 0xff] };
    let a = if playing { 1.0 } else { 0.45 };
    let inner = s * 0.86;
    bars(&mut pm, (s - inner) / 2.0, (s - inner) / 2.0, inner, &solid(c, a));
    pm
}

/// Straight (non-premultiplied) RGBA, as icon APIs expect.
pub fn to_straight_rgba(pm: &Pixmap) -> Vec<u8> {
    pm.pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

// ─────────────────────────────── text ─────────────────────────────────────

pub fn measure(font: &FontRef, px: f32, text: &str) -> f32 {
    let f = font.as_scaled(px);
    let mut w = 0.0;
    let mut prev = None;
    for ch in text.chars() {
        let id = f.glyph_id(ch);
        if let Some(p) = prev {
            w += f.kern(p, id);
        }
        w += f.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Draw `text` with its baseline at `y`. Returns the advance width.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    pm: &mut Pixmap,
    font: &FontRef,
    px: f32,
    x: f32,
    y: f32,
    color: [u8; 3],
    alpha: f32,
    text: &str,
) -> f32 {
    let f = font.as_scaled(px);
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let mut caret = x;
    let mut prev = None;
    let data = pm.data_mut();
    for ch in text.chars() {
        let id = f.glyph_id(ch);
        if let Some(p) = prev {
            caret += f.kern(p, id);
        }
        let g = id.with_scale_and_position(px, ab_glyph::point(caret, y));
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cov| {
                let (px_, py_) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px_ < 0 || py_ < 0 || px_ >= w || py_ >= h {
                    return;
                }
                let a = (cov * alpha).clamp(0.0, 1.0);
                let i = ((py_ * w + px_) * 4) as usize;
                // premultiplied src-over
                for k in 0..3 {
                    let s = color[k] as f32 * a;
                    data[i + k] = (s + data[i + k] as f32 * (1.0 - a)).round() as u8;
                }
                data[i + 3] = (a * 255.0 + data[i + 3] as f32 * (1.0 - a)).round() as u8;
            });
        }
        caret += f.h_advance(id);
        prev = Some(id);
    }
    caret - x
}

/// Write a multi-resolution .ico (PNG-compressed entries).
pub fn write_ico(path: &std::path::Path, sizes: &[u32]) -> std::io::Result<()> {
    let pngs: Vec<Vec<u8>> = sizes.iter().map(|&s| app_icon(s).encode_png().expect("png")).collect();
    let mut out = vec![];
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, png) in sizes.iter().zip(&pngs) {
        let b = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[b, b, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for png in pngs {
        out.extend_from_slice(&png);
    }
    std::fs::write(path, out)
}
