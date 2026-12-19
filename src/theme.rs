//! Colours shared by the window and the tray flyout. The accent colour
//! follows the noise colour: white-ish for white noise, pink for pink,
//! amber/brown for brown, violet for blue/violet noise.

pub type Rgb = [u8; 3];

pub const BG: Rgb = rgb(0x111014);
pub const PANEL: Rgb = rgb(0x1a1920);
pub const PANEL_HI: Rgb = rgb(0x23222b);
pub const LINE: Rgb = rgb(0x2e2c37);
pub const TEXT: Rgb = rgb(0xeceaf2);
pub const DIM: Rgb = rgb(0x8e8a9b);
pub const FAINT: Rgb = rgb(0x5d5968);

const fn rgb(hex: u32) -> Rgb {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

/// Colour stops: (slope dB/oct, colour).
const STOPS: [(f32, u32); 6] =
    [(-12.0, 0xb4553c), (-6.0, 0xe39a5f), (-3.0, 0xff7eb3), (-1.0, 0xf2b8d6), (0.0, 0xdfe2ee), (6.0, 0x8f7dff)];

pub fn accent(slope: f32) -> Rgb {
    let s = slope.clamp(STOPS[0].0, STOPS[STOPS.len() - 1].0);
    for w in STOPS.windows(2) {
        let ((s0, c0), (s1, c1)) = (w[0], w[1]);
        if s <= s1 {
            let t = (s - s0) / (s1 - s0);
            let (a, b) = (rgb(c0), rgb(c1));
            // mix in linear light so the in-between colours don't go muddy
            let lin = |c: u8| (c as f32 / 255.0).powf(2.2);
            let mut out = [0u8; 3];
            for i in 0..3 {
                let v = lin(a[i]) * (1.0 - t) + lin(b[i]) * t;
                out[i] = (v.powf(1.0 / 2.2) * 255.0).round() as u8;
            }
            return out;
        }
    }
    rgb(STOPS[STOPS.len() - 1].1)
}
