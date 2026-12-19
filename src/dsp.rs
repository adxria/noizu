//! The noise synthesiser.
//!
//! Signal chain, per channel (see `docs/synthesis.md` for the long version):
//!
//! ```text
//!  white noise ──► width mix ──► Slope ──► Warmth ──► High cut ──► Low cut ──► gain ──► soft clip
//!  (uniform RNG)   (L/R corr.)   (tilt     (1-pole    (Butterworth (2nd-order   (loudness
//!                                 bank)     6 dB/oct)  6–48 dB/oct)  high-pass)   matched)
//!                                              ▲            ▲
//!                                              └── Motion ──┘  (slow random swell, also ±gain)
//! ```
//!
//! Everything runs in `f64`: a −12 dB/oct slope spans >130 dB across the
//! audio band and `f32` would start to lose the quiet top end. On x86-64 the
//! cost is the same as `f32` for this kind of scalar code.

use crate::params::Params;
use std::f64::consts::PI;

/// First pole of the tilt bank. Below this the spectrum is flat (and the
/// low-cut filter removes it anyway).
const TILT_F0: f64 = 10.0;
/// Spacing between successive poles: one octave. Gives < ±0.2 dB ripple.
const TILT_RATIO: f64 = 2.0;
/// 10 Hz · 2^11 ≈ 20.5 kHz – covers the whole audible band.
const TILT_SECTIONS: usize = 12;
/// Max Butterworth order for the high cut (8 → 48 dB/oct).
const MAX_ORDER: usize = 8;
/// Parameters are re-evaluated every this many frames.
const BLOCK: usize = 32;

/// Loudness target at volume 100 %, as K-weighted RMS (≈ LUFS) in dBFS.
const TARGET_LOUDNESS_DB: f64 = -20.0;
/// Never let the unweighted RMS exceed this, whatever the loudness says
/// (protects against deep presets whose energy sits below the K-weighting).
const MAX_RAW_RMS_DB: f64 = -13.0;

// ───────────────────────────── filter primitives ──────────────────────────

/// First-order IIR section, transposed direct form II.
#[derive(Clone, Copy, Debug)]
struct FirstOrder {
    b0: f64,
    b1: f64,
    a1: f64,
}

impl FirstOrder {
    const IDENTITY: Self = Self { b0: 1.0, b1: 0.0, a1: 0.0 };

    /// `k = 1 / tan(π f / sr)` – the bilinear-transform constant with
    /// pre-warping, so the analog corner lands exactly on `f`.
    fn k(f: f64, sr: f64) -> f64 {
        let f = f.clamp(0.1, 0.4999 * sr);
        1.0 / (PI * f / sr).tan()
    }

    /// Analog `(1 + s/ωz) / (1 + s/ωp)`: unity at DC, −6 dB/oct between the
    /// pole and the zero (or +6 dB/oct when the zero is below the pole).
    fn pole_zero(fp: f64, fz: f64, sr: f64) -> Self {
        let kp = Self::k(fp, sr);
        // A zero at/above Nyquist degenerates gracefully to a plain low-pass.
        let kz = if fz >= 0.4999 * sr { 0.0 } else { Self::k(fz, sr) };
        let n = 1.0 + kp;
        Self { b0: (1.0 + kz) / n, b1: (1.0 - kz) / n, a1: (1.0 - kp) / n }
    }

    /// Analog `1 / (1 + s/ωp)`: one-pole low-pass.
    fn lowpass(fc: f64, sr: f64) -> Self {
        let kp = Self::k(fc, sr);
        let n = 1.0 + kp;
        Self { b0: 1.0 / n, b1: 1.0 / n, a1: (1.0 - kp) / n }
    }

    #[inline(always)]
    fn tick(&self, x: f64, s: &mut f64) -> f64 {
        let y = self.b0 * x + *s;
        *s = self.b1 * x - self.a1 * y;
        y
    }

    fn mag2(&self, w: f64) -> f64 {
        let z1 = C::expj(-w);
        let num = C::re(self.b0) + z1 * self.b1;
        let den = C::re(1.0) + z1 * self.a1;
        num.norm2() / den.norm2()
    }
}

/// Second-order IIR section (RBJ cookbook), transposed direct form II.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    const IDENTITY: Self = Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    fn lowpass(fc: f64, q: f64, sr: f64) -> Self {
        let w = 2.0 * PI * fc.clamp(1.0, 0.49 * sr) / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - c) / 2.0 / a0,
            b1: (1.0 - c) / a0,
            b2: (1.0 - c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn highpass(fc: f64, q: f64, sr: f64) -> Self {
        let w = 2.0 * PI * fc.clamp(1.0, 0.49 * sr) / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 + c) / 2.0 / a0,
            b1: -(1.0 + c) / a0,
            b2: (1.0 + c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn highshelf(fc: f64, gain_db: f64, q: f64, sr: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * fc / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
        let sa = 2.0 * a.sqrt() * alpha;
        let a0 = (a + 1.0) - (a - 1.0) * c + sa;
        Self {
            b0: a * ((a + 1.0) + (a - 1.0) * c + sa) / a0,
            b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * c) / a0,
            b2: a * ((a + 1.0) + (a - 1.0) * c - sa) / a0,
            a1: 2.0 * ((a - 1.0) - (a + 1.0) * c) / a0,
            a2: ((a + 1.0) - (a - 1.0) * c - sa) / a0,
        }
    }

    #[inline(always)]
    fn tick(&self, x: f64, s: &mut [f64; 2]) -> f64 {
        let y = self.b0 * x + s[0];
        s[0] = self.b1 * x - self.a1 * y + s[1];
        s[1] = self.b2 * x - self.a2 * y;
        y
    }

    fn mag2(&self, w: f64) -> f64 {
        let z1 = C::expj(-w);
        let z2 = z1 * z1;
        let num = C::re(self.b0) + z1 * self.b1 + z2 * self.b2;
        let den = C::re(1.0) + z1 * self.a1 + z2 * self.a2;
        num.norm2() / den.norm2()
    }
}

/// Minimal complex number for frequency-response evaluation.
#[derive(Clone, Copy)]
struct C(f64, f64);
impl C {
    fn re(x: f64) -> Self {
        C(x, 0.0)
    }
    fn expj(w: f64) -> Self {
        C(w.cos(), w.sin())
    }
    fn norm2(self) -> f64 {
        self.0 * self.0 + self.1 * self.1
    }
}
impl std::ops::Add for C {
    type Output = C;
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
}
impl std::ops::Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
}
impl std::ops::Mul<f64> for C {
    type Output = C;
    fn mul(self, k: f64) -> C {
        C(self.0 * k, self.1 * k)
    }
}

// ─────────────────────────────── the chain ────────────────────────────────

/// All filter coefficients for one parameter set.
#[derive(Clone, Debug)]
struct Coefs {
    tilt: [FirstOrder; TILT_SECTIONS],
    warmth: FirstOrder,
    lp: [Biquad; MAX_ORDER / 2],
    lp_n2: usize,       // number of active biquads in `lp`
    lp_odd: FirstOrder, // extra 1st-order section for odd orders
    hp: Biquad,
}

impl Coefs {
    fn identity() -> Self {
        Self {
            tilt: [FirstOrder::IDENTITY; TILT_SECTIONS],
            warmth: FirstOrder::IDENTITY,
            lp: [Biquad::IDENTITY; MAX_ORDER / 2],
            lp_n2: 0,
            lp_odd: FirstOrder::IDENTITY,
            hp: Biquad::IDENTITY,
        }
    }

    /// The tilt bank: first-order shelves with poles one octave apart and
    /// each zero placed `β` octaves above its pole. Each section contributes
    /// −6 dB/oct over the `β` octaves between its pole and zero, so averaged
    /// over the band the slope is −6·β dB/oct. β = 0.5 → pink, 1 → brown,
    /// negative β puts the zero *below* the pole → rising (blue/violet).
    fn set_tilt(&mut self, slope_db_oct: f64, sr: f64) {
        let beta = -slope_db_oct / (20.0 * 2f64.log10()); // dB/oct → octaves of −6.02 dB/oct
        let zr = TILT_RATIO.powf(beta);
        for (i, s) in self.tilt.iter_mut().enumerate() {
            let fp = TILT_F0 * TILT_RATIO.powi(i as i32);
            *s = FirstOrder::pole_zero(fp, fp * zr, sr);
        }
    }

    fn set_warmth(&mut self, hz: f64, sr: f64) {
        self.warmth =
            if hz >= Params::OFF_HZ as f64 - 1.0 { FirstOrder::IDENTITY } else { FirstOrder::lowpass(hz, sr) };
    }

    /// Butterworth low-pass of order `n`: n/2 biquads with the classic Q
    /// spread, plus a first-order section when n is odd.
    fn set_high_cut(&mut self, hz: f64, order: usize, sr: f64) {
        let order = order.clamp(1, MAX_ORDER);
        if hz >= Params::OFF_HZ as f64 - 1.0 {
            self.lp_n2 = 0;
            self.lp_odd = FirstOrder::IDENTITY;
            return;
        }
        let n = order as f64;
        self.lp_n2 = order / 2;
        for k in 0..self.lp_n2 {
            // Pole angles from the negative real axis: (2k+1)π/2n for even n,
            // (k+1)π/n for odd n (the remaining real pole is `lp_odd`).
            let theta = if order.is_multiple_of(2) {
                PI * (2.0 * k as f64 + 1.0) / (2.0 * n)
            } else {
                PI * (k as f64 + 1.0) / n
            };
            let q = 1.0 / (2.0 * theta.cos());
            self.lp[k] = Biquad::lowpass(hz, q, sr);
        }
        self.lp_odd = if order % 2 == 1 { FirstOrder::lowpass(hz, sr) } else { FirstOrder::IDENTITY };
    }

    fn set_low_cut(&mut self, hz: f64, sr: f64) {
        self.hp = Biquad::highpass(hz, std::f64::consts::FRAC_1_SQRT_2, sr);
    }

    fn design(p: &Params, sr: f64) -> Self {
        let mut c = Self::identity();
        c.set_tilt(p.slope as f64, sr);
        c.set_warmth(p.warmth as f64, sr);
        c.set_high_cut(p.high_cut as f64, p.order(), sr);
        c.set_low_cut(p.low_cut as f64, sr);
        c
    }

    /// |H(e^jω)|² of the whole chain.
    fn mag2(&self, w: f64) -> f64 {
        let mut m = self.warmth.mag2(w) * self.lp_odd.mag2(w) * self.hp.mag2(w);
        for s in &self.tilt {
            m *= s.mag2(w);
        }
        for s in &self.lp[..self.lp_n2] {
            m *= s.mag2(w);
        }
        m
    }
}

/// Output gain that makes every setting land at the same perceived loudness
/// (K-weighting, as used by LUFS meters), capped so the raw level can't get
/// dangerous. White noise in has variance 1 spread evenly over 0…sr/2, so the
/// output variance is the mean of |H|² over that band.
fn normalisation_gain(c: &Coefs, sr: f64) -> f64 {
    const N: usize = 320;
    let k1 = Biquad::highshelf(1681.97, 4.0, 0.7072, sr);
    let k2 = Biquad::highpass(38.13, 0.5003, sr);
    let f_lo: f64 = 5.0;
    let f_hi = 0.499 * sr;
    let (mut raw, mut kw) = (0.0, 0.0);
    let mut prev: Option<(f64, f64, f64)> = None;
    for i in 0..N {
        let f = f_lo * (f_hi / f_lo).powf(i as f64 / (N - 1) as f64);
        let w = 2.0 * PI * f / sr;
        let h = c.mag2(w);
        let hk = h * k1.mag2(w) * k2.mag2(w);
        if let Some((pf, ph, phk)) = prev {
            let df = f - pf;
            raw += 0.5 * (h + ph) * df;
            kw += 0.5 * (hk + phk) * df;
        }
        prev = Some((f, h, hk));
    }
    let var_raw = raw / (sr / 2.0);
    let var_k = kw / (sr / 2.0);
    let g_loud = (db_to_pow(TARGET_LOUDNESS_DB) / var_k.max(1e-30)).sqrt();
    let g_cap = (db_to_pow(MAX_RAW_RMS_DB) / var_raw.max(1e-30)).sqrt();
    g_loud.min(g_cap)
}

fn db_to_pow(db: f64) -> f64 {
    10f64.powf(db / 10.0)
}

/// Frequency response of `p`, in dB, *including* the loudness normalisation –
/// i.e. the actual output spectrum shape (relative to white noise at 0 dBFS
/// per band). Used by the UI to draw the curve.
pub fn response_db(p: &Params, sr: f64, freqs: &[f64]) -> Vec<f64> {
    let c = Coefs::design(p, sr);
    let g2 = normalisation_gain(&c, sr).powi(2);
    freqs.iter().map(|&f| 10.0 * (c.mag2(2.0 * PI * f / sr) * g2).max(1e-20).log10()).collect()
}

// ─────────────────────────────── random ───────────────────────────────────

/// xoshiro256+ – fast, good enough for audio by a wide margin.
#[derive(Clone)]
struct Rng([u64; 4]);
impl Rng {
    fn new(seed: u64) -> Self {
        // splitmix64 to fill the state
        let mut z = seed;
        let mut next = || {
            z = z.wrapping_add(0x9E3779B97F4A7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
            x ^ (x >> 31)
        };
        Self([next(), next(), next(), next()])
    }
    #[inline(always)]
    fn next_u64(&mut self) -> u64 {
        let s = &mut self.0;
        let r = s[0].wrapping_add(s[3]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        r
    }
    /// Uniform in [-√3, √3): zero mean, unit variance. After filtering it is
    /// indistinguishable from Gaussian noise (central limit theorem).
    #[inline(always)]
    fn white(&mut self) -> f64 {
        const SCALE: f64 = 3.464_101_615_137_754_6 / (1u64 << 53) as f64; // 2√3 / 2^53
        (self.next_u64() >> 11) as f64 * SCALE - 1.732_050_807_568_877_2
    }
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

// ─────────────────────────────── synth ────────────────────────────────────

#[derive(Clone, Default)]
struct ChannelState {
    tilt: [f64; TILT_SECTIONS],
    warmth: f64,
    lp: [[f64; 2]; MAX_ORDER / 2],
    lp_odd: f64,
    hp: [f64; 2],
}

/// Smoothed copy of the parameters, frequencies kept in log2 so sweeps
/// sound even.
#[derive(Clone, Copy)]
struct Smooth {
    slope: f64,
    warmth: f64, // log2 Hz
    high_cut: f64,
    low_cut: f64,
    width: f64,
    motion: f64,
}

impl Smooth {
    fn from(p: &Params) -> Self {
        Self {
            slope: p.slope as f64,
            warmth: (p.warmth as f64).log2(),
            high_cut: (p.high_cut as f64).log2(),
            low_cut: (p.low_cut as f64).log2(),
            width: p.width as f64,
            motion: p.motion as f64,
        }
    }
    fn approach(&mut self, t: &Smooth, a: f64) -> bool {
        let mut moving = false;
        for (c, t, eps) in [
            (&mut self.slope, t.slope, 1e-3),
            (&mut self.warmth, t.warmth, 1e-4),
            (&mut self.high_cut, t.high_cut, 1e-4),
            (&mut self.low_cut, t.low_cut, 1e-4),
            (&mut self.width, t.width, 1e-4),
            (&mut self.motion, t.motion, 1e-4),
        ] {
            let d = t - *c;
            if d.abs() > eps {
                *c += d * a;
                moving = true;
            } else {
                *c = t;
            }
        }
        moving
    }
    fn to_params(self, base: &Params) -> Params {
        Params {
            slope: self.slope as f32,
            warmth: self.warmth.exp2() as f32,
            high_cut: self.high_cut.exp2() as f32,
            low_cut: self.low_cut.exp2() as f32,
            width: self.width as f32,
            motion: self.motion as f32,
            ..*base
        }
    }
}

/// Very slow random swell: cosine interpolation between random points.
struct Motion {
    from: f64,
    to: f64,
    phase: f64,
    rng: Rng,
}
impl Motion {
    fn next(&mut self, dt_cycles: f64) -> f64 {
        self.phase += dt_cycles;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.from = self.to;
            self.to = self.rng.unit() * 2.0 - 1.0;
        }
        let t = 0.5 - 0.5 * (PI * self.phase).cos();
        self.from + (self.to - self.from) * t
    }
}

pub struct Synth {
    sr: f64,
    target: Params,
    smooth: Smooth,
    coefs: Coefs,
    norm: f64,
    ch: [ChannelState; 2],
    rng: [Rng; 3],
    motion: Motion,
    motion_val: f64,
    /// Linear output gain: volume² × play/pause fade. Smoothed per sample.
    gain: f64,
    gain_target: f64,
    gain_a: f64,
    param_a: f64,
    first: bool,
    designed_order: usize,
}

impl Synth {
    pub fn new(sr: f64, p: &Params) -> Self {
        let mut s = Self {
            sr,
            target: *p,
            smooth: Smooth::from(p),
            coefs: Coefs::identity(),
            norm: 0.0,
            ch: [ChannelState::default(), ChannelState::default()],
            rng: [Rng::new(0x6e6f697a75), Rng::new(0x31415926), Rng::new(0x2718281828)],
            motion: Motion { from: 0.0, to: 0.0, phase: 0.0, rng: Rng::new(7) },
            motion_val: 0.0,
            gain: 0.0,
            gain_target: 0.0,
            // ~60 ms gain glide (soft fades, no zipper noise on the volume slider),
            // ~60 ms parameter glide per block.
            gain_a: 1.0 - (-1.0 / (0.06 * sr)).exp(),
            param_a: 1.0 - (-(BLOCK as f64) / (0.06 * sr)).exp(),
            first: true,
            designed_order: 0,
        };
        s.redesign(true);
        s
    }

    pub fn set_params(&mut self, p: &Params) {
        self.target = *p;
    }

    /// Output gain, linear (already including the volume curve).
    pub fn set_gain(&mut self, g: f64) {
        self.gain_target = g;
    }

    /// True once the output has faded to silence (safe to stop the stream).
    pub fn is_silent(&self) -> bool {
        self.gain_target == 0.0 && self.gain < 1e-5
    }

    /// Jump straight to the target gain (used for offline rendering).
    pub fn snap_gain(&mut self) {
        self.gain = self.gain_target;
    }

    fn redesign(&mut self, full: bool) {
        let p = self.smooth.to_params(&self.target);
        if full {
            self.designed_order = p.order();
            self.coefs = Coefs::design(&p, self.sr);
            self.norm = normalisation_gain(&self.coefs, self.sr);
        }
        // Motion modulates warmth + high cut by up to ±1.25 octaves.
        let m = self.motion_val * self.smooth.motion;
        if full || self.smooth.motion > 0.0 {
            let oct = 1.25 * m;
            let scale = oct.exp2();
            let warm = if p.warmth >= Params::OFF_HZ - 1.0 {
                p.warmth as f64
            } else {
                (p.warmth as f64 * scale).min(Params::OFF_HZ as f64 - 2.0)
            };
            let hc = if p.high_cut >= Params::OFF_HZ - 1.0 {
                p.high_cut as f64
            } else {
                (p.high_cut as f64 * scale).min(Params::OFF_HZ as f64 - 2.0)
            };
            self.coefs.set_warmth(warm, self.sr);
            self.coefs.set_high_cut(hc, p.order(), self.sr);
        }
    }

    fn update_block(&mut self) {
        let t = Smooth::from(&self.target);
        let order_changed = self.designed_order != self.target.order();
        let moving = self.smooth.approach(&t, if self.first { 1.0 } else { self.param_a });
        self.first = false;
        if self.smooth.motion > 0.0 {
            let rate = self.target.rate as f64;
            self.motion_val = self.motion.next(rate * BLOCK as f64 / self.sr);
        }
        if moving || order_changed {
            self.redesign(true);
        } else if self.smooth.motion > 0.0 {
            self.redesign(false);
        }
    }

    /// Fill an interleaved buffer with `channels` channels. Channel 0 = left,
    /// 1 = right, any further channels (5.1 etc.) are left silent. Mono
    /// devices get the average of L and R.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let frames = out.len() / channels;
        let mut i = 0;
        while i < frames {
            self.update_block();
            let n = BLOCK.min(frames - i);
            // Width: L and R share a common noise component; correlation = 1 − width.
            let rho = (1.0 - self.smooth.width).clamp(0.0, 1.0);
            let (gc, gi) = (rho.sqrt(), (1.0 - rho).sqrt());
            let motion_gain = (self.motion_val * self.smooth.motion * 4.0 / 20.0 * std::f64::consts::LN_10).exp();
            let post = self.norm * motion_gain;
            for f in 0..n {
                self.gain += (self.gain_target - self.gain) * self.gain_a;
                let c = if gc > 0.0 { self.rng[2].white() * gc } else { 0.0 };
                let xl = c + self.rng[0].white() * gi;
                let xr = c + self.rng[1].white() * gi;
                let g = post * self.gain;
                let l = soft_clip(self.chain(0, xl) * g);
                let r = soft_clip(self.chain(1, xr) * g);
                let o = &mut out[(i + f) * channels..(i + f + 1) * channels];
                if channels == 1 {
                    o[0] = (0.5 * (l + r)) as f32;
                } else {
                    o[0] = l as f32;
                    o[1] = r as f32;
                    for x in &mut o[2..] {
                        *x = 0.0;
                    }
                }
            }
            i += n;
        }
    }

    #[inline(always)]
    fn chain(&mut self, ch: usize, x: f64) -> f64 {
        let c = &self.coefs;
        let s = &mut self.ch[ch];
        let mut y = x;
        for k in 0..TILT_SECTIONS {
            y = c.tilt[k].tick(y, &mut s.tilt[k]);
        }
        y = c.warmth.tick(y, &mut s.warmth);
        for k in 0..c.lp_n2 {
            y = c.lp[k].tick(y, &mut s.lp[k]);
        }
        y = c.lp_odd.tick(y, &mut s.lp_odd);
        c.hp.tick(y, &mut s.hp)
    }
}

/// Transparent below 0.8, then a smooth knee that never exceeds ±1.
#[inline(always)]
fn soft_clip(x: f64) -> f64 {
    const T: f64 = 0.8;
    let a = x.abs();
    if a <= T {
        x
    } else {
        let over = (a - T) / (1.0 - T);
        x.signum() * (T + (1.0 - T) * over.tanh())
    }
}

/// Map a 0…1 volume control to linear gain. Squared law: fine control at
/// the quiet end where people actually listen.
pub fn volume_to_gain(v: f32) -> f64 {
    let v = v.clamp(0.0, 1.0) as f64;
    v * v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(slope: f32) -> Params {
        Params { slope, low_cut: 10.0, warmth: Params::OFF_HZ, high_cut: Params::OFF_HZ, ..Params::default() }
    }

    #[test]
    fn tilt_slope_is_accurate() {
        for slope in [-12.0f32, -9.0, -6.0, -4.5, -3.0, 0.0, 3.0, 6.0] {
            let f = [100.0, 3200.0]; // 5 octaves, away from the band edges
            let r = response_db(&p(slope), 48000.0, &f);
            let measured = (r[1] - r[0]) / 5.0;
            assert!((measured - slope as f64).abs() < 0.25, "slope {slope}: measured {measured}");
        }
    }

    #[test]
    fn ripple_is_small() {
        let freqs: Vec<f64> = (0..200).map(|i| 60.0 * (8000.0f64 / 60.0).powf(i as f64 / 199.0)).collect();
        let r = response_db(&p(-3.0), 48000.0, &freqs);
        let max_dev = freqs
            .iter()
            .zip(&r)
            .map(|(f, db)| db - (r[0] - 3.0103 * (f / 60.0).log2()))
            .fold(0.0f64, |m, d| m.max(d.abs()));
        assert!(max_dev < 0.3, "ripple {max_dev}");
    }

    #[test]
    fn output_is_bounded_and_loudness_matched() {
        let mut levels = vec![];
        for slope in [-9.0f32, -3.0, 0.0] {
            let mut s = Synth::new(48000.0, &p(slope));
            s.set_gain(1.0);
            s.snap_gain();
            let mut buf = vec![0f32; 48000 * 2 * 2];
            s.process(&mut buf, 2);
            assert!(buf.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            let tail = &buf[48000..];
            let rms = (tail.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / tail.len() as f64).sqrt();
            levels.push(20.0 * rms.log10());
        }
        for l in &levels {
            assert!(*l < -10.0 && *l > -30.0, "levels {levels:?}");
        }
    }

    #[test]
    fn butterworth_is_3db_down_at_cutoff_for_every_order() {
        for st in [6.0f32, 12.0, 18.0, 24.0, 30.0, 36.0, 42.0, 48.0] {
            let pr = Params { slope: 0.0, low_cut: 10.0, high_cut: 1000.0, steepness: st, ..Params::default() };
            let r = response_db(&pr, 48000.0, &[100.0, 1000.0, 4000.0]);
            let at_fc = r[1] - r[0];
            assert!((at_fc + 3.01).abs() < 0.1, "steepness {st}: {at_fc} dB at fc");
            let beyond = r[2] - r[1]; // 2 octaves past fc ≈ −(steepness·2)
            assert!(beyond < -(st as f64) * 2.0 + 4.0, "steepness {st}: {beyond}");
        }
    }

    #[test]
    fn handles_odd_channel_counts() {
        let mut s = Synth::new(44100.0, &Params::default());
        s.set_gain(1.0);
        for ch in [1usize, 2, 6] {
            let mut buf = vec![0f32; 512 * ch];
            s.process(&mut buf, ch);
        }
    }
}
