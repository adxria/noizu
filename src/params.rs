//! Synth parameters, the knob definitions shown in the UI, and the built-in
//! presets.

use serde::{Deserialize, Serialize};

/// Everything that shapes the sound (volume and play state live elsewhere).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    /// Spectral slope in dB per octave. 0 = white, −3 = pink, −6 = brown.
    pub slope: f32,
    /// Corner of a gentle 6 dB/oct low-pass, Hz. `OFF_HZ` = bypassed.
    pub warmth: f32,
    /// Corner of the steep Butterworth low-pass, Hz. `OFF_HZ` = bypassed.
    pub high_cut: f32,
    /// Steepness of the high cut in dB/oct (6…48, steps of 6).
    pub steepness: f32,
    /// Corner of the 12 dB/oct high-pass, Hz.
    pub low_cut: f32,
    /// Stereo width, 0 = mono (identical L/R), 1 = fully independent L/R.
    pub width: f32,
    /// Depth of the slow random swell, 0…1.
    pub motion: f32,
    /// How often the swell picks a new direction, Hz.
    pub rate: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            slope: -3.0,
            warmth: Params::OFF_HZ,
            high_cut: Params::OFF_HZ,
            steepness: 24.0,
            low_cut: 20.0,
            width: 1.0,
            motion: 0.0,
            rate: 0.12,
        }
    }
}

impl Params {
    /// Frequency knobs turned fully up mean "bypass".
    pub const OFF_HZ: f32 = 20000.0;

    /// Butterworth order for the high cut.
    pub fn order(&self) -> usize {
        ((self.steepness / 6.0).round() as usize).clamp(1, 8)
    }

    pub fn get(&self, k: Knob) -> f32 {
        match k {
            Knob::Slope => self.slope,
            Knob::Warmth => self.warmth,
            Knob::HighCut => self.high_cut,
            Knob::Steepness => self.steepness,
            Knob::LowCut => self.low_cut,
            Knob::Width => self.width,
            Knob::Motion => self.motion,
            Knob::Rate => self.rate,
        }
    }

    pub fn set(&mut self, k: Knob, v: f32) {
        let s = k.spec();
        let v = s.quantise(v.clamp(s.min, s.max));
        match k {
            Knob::Slope => self.slope = v,
            Knob::Warmth => self.warmth = v,
            Knob::HighCut => self.high_cut = v,
            Knob::Steepness => self.steepness = v,
            Knob::LowCut => self.low_cut = v,
            Knob::Width => self.width = v,
            Knob::Motion => self.motion = v,
            Knob::Rate => self.rate = v,
        }
    }

    /// Clamp everything into range (settings files can be hand-edited).
    pub fn sanitised(mut self) -> Self {
        for k in Knob::ALL {
            let v = self.get(k);
            self.set(k, if v.is_finite() { v } else { k.spec().default });
        }
        self
    }

    /// One-line technical summary, e.g. `−3 dB/oct · warmth 146 Hz · cut 517 Hz/30`.
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{} dB/oct", fmt_signed(self.slope))];
        if self.warmth < Self::OFF_HZ {
            parts.push(format!("warmth {}", fmt_hz(self.warmth)));
        }
        if self.high_cut < Self::OFF_HZ {
            parts.push(format!("cut {} @{}", fmt_hz(self.high_cut), self.steepness.round()));
        }
        if self.low_cut > 25.0 {
            parts.push(format!("low cut {}", fmt_hz(self.low_cut)));
        }
        if self.motion > 0.01 {
            parts.push("motion".into());
        }
        parts.join(" · ")
    }

    pub fn approx_eq(&self, o: &Params) -> bool {
        Knob::ALL.iter().all(|&k| {
            let s = k.spec();
            let (a, b) = (self.get(k), o.get(k));
            if s.log { (a / b).ln().abs() < 0.005 } else { (a - b).abs() <= (s.max - s.min) * 0.002 }
        })
    }
}

// ─────────────────────────────── knobs ────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Knob {
    Slope,
    Warmth,
    HighCut,
    Steepness,
    LowCut,
    Width,
    Motion,
    Rate,
}

pub struct KnobSpec {
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// Logarithmic travel (frequencies).
    pub log: bool,
    /// Detent step (0 = continuous).
    pub step: f32,
    /// Plain-language explanation shown in the UI.
    pub help: &'static str,
}

impl KnobSpec {
    pub fn normalise(&self, v: f32) -> f32 {
        let t = if self.log {
            (v / self.min).ln() / (self.max / self.min).ln()
        } else {
            (v - self.min) / (self.max - self.min)
        };
        t.clamp(0.0, 1.0)
    }
    pub fn denormalise(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let v = if self.log { self.min * (self.max / self.min).powf(t) } else { self.min + (self.max - self.min) * t };
        self.quantise(v)
    }
    pub fn quantise(&self, v: f32) -> f32 {
        if self.step > 0.0 { (v / self.step).round() * self.step } else { v }
    }
}

impl Knob {
    pub const ALL: [Knob; 8] = [
        Knob::Slope,
        Knob::Warmth,
        Knob::LowCut,
        Knob::HighCut,
        Knob::Steepness,
        Knob::Width,
        Knob::Motion,
        Knob::Rate,
    ];

    pub fn spec(self) -> KnobSpec {
        match self {
            Knob::Slope => KnobSpec {
                label: "Slope",
                min: -12.0,
                max: 6.0,
                default: -3.0,
                log: false,
                step: 0.0,
                help: "The basic colour of the noise: how fast it gets quieter as pitch rises, in dB per octave. \
                       0 is white (hissy, equal energy at every frequency), −3 is pink (equal energy per octave, \
                       sounds balanced), −6 is brown (a deep rumble). Built from a bank of 12 gentle filters, one per octave.",
            },
            Knob::Warmth => KnobSpec {
                label: "Warmth",
                min: 40.0,
                max: Params::OFF_HZ,
                default: Params::OFF_HZ,
                log: true,
                step: 0.0,
                help: "A soft low-pass filter (6 dB/oct). Above this frequency the noise rolls off gently, \
                       like hearing it through a wall. Turn it down for a rounder, cosier sound; fully up is off.",
            },
            Knob::LowCut => KnobSpec {
                label: "Low cut",
                min: 10.0,
                max: 1000.0,
                default: 20.0,
                log: true,
                step: 0.0,
                help: "A high-pass filter (12 dB/oct) that removes rumble below this frequency. Raise it if the \
                       sound feels like pressure on your ears or makes your desk buzz; it also lightens deep noises.",
            },
            Knob::HighCut => KnobSpec {
                label: "High cut",
                min: 100.0,
                max: Params::OFF_HZ,
                default: Params::OFF_HZ,
                log: true,
                step: 0.0,
                help: "A low-pass filter that removes everything above this frequency. This is the biggest \
                       'darkness' control: around 500 Hz gives the muffled, deep sound of the Deep Pink preset. Fully up is off.",
            },
            Knob::Steepness => KnobSpec {
                label: "Steepness",
                min: 6.0,
                max: 48.0,
                default: 24.0,
                log: false,
                step: 6.0,
                help: "How abruptly the High cut works, in dB per octave. 6–12 is a gentle fade (natural), 30–48 \
                       is a wall (very smooth, no hiss at all). Has no effect while High cut is off.",
            },
            Knob::Width => KnobSpec {
                label: "Width",
                min: 0.0,
                max: 1.0,
                default: 1.0,
                log: false,
                step: 0.0,
                help: "How different the left and right ears are. 0 is mono (the sound sits in the middle of your \
                       head); 100% is two independent noises, which feels wide and surrounds you on headphones.",
            },
            Knob::Motion => KnobSpec {
                label: "Motion",
                min: 0.0,
                max: 1.0,
                default: 0.0,
                log: false,
                step: 0.0,
                help: "Slow, random swells: the filters and level drift up and down by a random amount, like distant \
                       surf or wind. 0 is perfectly steady, which is often best for focus.",
            },
            Knob::Rate => KnobSpec {
                label: "Rate",
                min: 0.02,
                max: 1.0,
                default: 0.12,
                log: true,
                step: 0.0,
                help: "How often the Motion swell changes direction. 0.1 Hz is one slow swell about every 10 seconds. \
                       Has no effect when Motion is 0.",
            },
        }
    }

    pub fn format(self, v: f32) -> String {
        match self {
            Knob::Slope => format!("{} dB/oct", fmt_signed(v)),
            Knob::Warmth | Knob::HighCut if v >= Params::OFF_HZ - 1.0 => "Off".into(),
            Knob::Warmth | Knob::HighCut | Knob::LowCut => fmt_hz(v),
            Knob::Steepness => format!("{} dB/oct", v.round()),
            Knob::Width | Knob::Motion => format!("{}%", (v * 100.0).round()),
            Knob::Rate => {
                if v < 0.1 {
                    format!("{:.2} Hz", v)
                } else {
                    format!("{:.1} Hz", v)
                }
            }
        }
    }
}

pub fn fmt_hz(v: f32) -> String {
    if v >= 10000.0 {
        format!("{:.0} kHz", v / 1000.0)
    } else if v >= 1000.0 {
        format!("{:.1} kHz", v / 1000.0)
    } else {
        format!("{:.0} Hz", v)
    }
}

pub fn fmt_signed(v: f32) -> String {
    let r = (v * 10.0).round() / 10.0;
    let s = if (r - r.round()).abs() < 1e-3 { format!("{:.0}", r.abs()) } else { format!("{:.1}", r.abs()) };
    if r < -0.05 {
        format!("−{s}")
    } else if r > 0.05 {
        format!("+{s}")
    } else {
        s
    }
}

// ─────────────────────────────── presets ──────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    /// Short line shown under the name.
    pub note: String,
    pub params: Params,
    #[serde(default)]
    pub builtin: bool,
}

fn builtin(id: &str, name: &str, note: &str, params: Params) -> Preset {
    Preset { id: id.into(), name: name.into(), note: note.into(), params, builtin: true }
}

/// The built-in presets. "White", "Pink" and "Brown" are the textbook
/// spectra (power ∝ 1/f^α with α = 0, 1, 2); the others are named for what
/// they sound like.
pub fn builtins() -> Vec<Preset> {
    let d = Params::default();
    vec![
        builtin(
            "deep-pink",
            "Deep Pink",
            "Pink, warmed and walled off at 530 Hz",
            Params { slope: -3.3, warmth: 165.0, high_cut: 531.0, steepness: 30.0, low_cut: 10.0, ..d },
        ),
        builtin("pink", "Pink", "1/f · equal energy per octave", Params { slope: -3.0, low_cut: 20.0, ..d }),
        builtin("brown", "Brown", "1/f² · Brownian / red noise", Params { slope: -6.0, low_cut: 20.0, ..d }),
        builtin("white", "White", "flat · equal energy per Hz", Params { slope: 0.0, low_cut: 20.0, ..d }),
        builtin(
            "soft-brown",
            "Soft Brown",
            "Brown with the fizz taken off",
            Params { slope: -6.0, high_cut: 1400.0, steepness: 12.0, low_cut: 25.0, ..d },
        ),
        builtin(
            "submarine",
            "Submarine",
            "Very deep, felt more than heard",
            Params { slope: -7.5, warmth: 220.0, high_cut: 320.0, steepness: 24.0, low_cut: 22.0, ..d },
        ),
        builtin(
            "cabin",
            "Cabin",
            "Steady airliner hum at cruise",
            Params { slope: -4.5, warmth: 700.0, high_cut: 2200.0, steepness: 18.0, low_cut: 45.0, width: 0.7, ..d },
        ),
        builtin(
            "fan",
            "Fan",
            "Bedroom fan across the room",
            Params { slope: -3.5, warmth: 1800.0, high_cut: 5000.0, steepness: 12.0, low_cut: 90.0, width: 0.45, ..d },
        ),
        builtin(
            "shower",
            "Shower",
            "Bright, airy rush of water",
            Params {
                slope: -1.5,
                high_cut: 9000.0,
                steepness: 12.0,
                low_cut: 250.0,
                width: 1.0,
                motion: 0.12,
                rate: 0.3,
                ..d
            },
        ),
        builtin(
            "surf",
            "Distant Surf",
            "Slow swells, like waves far off",
            Params {
                slope: -4.5,
                warmth: 600.0,
                high_cut: 1600.0,
                steepness: 18.0,
                low_cut: 30.0,
                motion: 0.7,
                rate: 0.09,
                ..d
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_are_in_range() {
        for p in builtins() {
            assert_eq!(p.params, p.params.sanitised(), "{}", p.id);
        }
    }
    #[test]
    fn knob_norm_roundtrip() {
        for k in Knob::ALL {
            let s = k.spec();
            let v = s.denormalise(s.normalise(s.default));
            assert!((v - s.default).abs() / s.default.abs().max(1.0) < 1e-3, "{k:?}");
        }
    }
}
