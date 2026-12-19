# How noizu makes its sound

noizu doesn't play a recording. It computes every sample live (48,000 per second per ear) with a short chain of filters. This page walks through that chain, explains what each knob does to it, and covers what the "colours" of noise actually mean.

All of it lives in [`src/dsp.rs`](../src/dsp.rs).

## The chain

```text
white noise ─► Width ─► Slope ─► Warmth ─► High cut ─► Low cut ─► loudness match ─► soft clip ─► out
```

### 1. White noise

The raw material is **white noise**: a stream of random numbers. Every sample is independent of the last, so on average every frequency gets the same amount of energy per hertz, and the spectrum is flat. It sounds like harsh hiss, because each octave contains twice as many hertz as the one below it, so the treble dominates.

noizu uses a fast pseudo-random generator (xoshiro256+) producing uniformly distributed values. Once filtered, uniform and Gaussian noise are indistinguishable by ear and by measurement, because filtering sums many samples together (the central limit theorem).

### 2. Width: how different your ears are

Each ear gets its own generator, plus one shared generator:

```text
left  = √ρ · shared + √(1−ρ) · own_left
right = √ρ · shared + √(1−ρ) · own_right        ρ = 1 − Width
```

- **Width 0%:** both ears hear the identical signal, so the sound sits in the middle of your head.
- **Width 100%:** the two ears are completely uncorrelated, so the sound feels wide and enveloping on headphones.

The mix keeps the total energy constant, so Width never changes loudness.

### 3. Slope: the colour

This is the knob that turns white noise into pink, brown and everything in between. It sets how fast the energy falls as pitch rises, in **dB per octave**:

| Slope | Name | Power spectrum | What it sounds like |
|---|---|---|---|
| +6 dB/oct | violet | ∝ f² | fizzy, thin |
| +3 dB/oct | blue | ∝ f | bright hiss |
| 0 dB/oct | **white** | flat | hiss, like an untuned radio |
| −3 dB/oct | **pink** | ∝ 1/f | balanced: rain, a waterfall |
| −6 dB/oct | **brown / red** | ∝ 1/f² | deep rumble, distant thunder |
| −9 … −12 dB/oct | (no standard name) | ∝ 1/f³ … 1/f⁴ | very deep, almost felt |

The knob is continuous, so −4.5 dB/oct ("between pink and brown") is a perfectly valid sound.

**How it's done.** A filter with a slope like −3 dB/oct doesn't exist as a single simple circuit. A basic first-order filter only does multiples of 6 dB/oct. noizu builds the slope from a bank of 12 gentle first-order "shelf" filters, one per octave from 10 Hz to 20 kHz. Each shelf has a pole (where it starts sloping down at 6 dB/oct) and a zero (where it stops). Placing each zero a fraction β of an octave above its pole makes each shelf contribute −6 dB/oct for β of every octave, so the average slope across the band is **−6·β dB/oct**:

- β = 0.5 → −3 dB/oct (pink)
- β = 1 → −6 dB/oct (brown)
- β < 0 puts the zero below the pole, which tilts the spectrum upward (blue, violet).

With poles one octave apart, the result stays within ±0.3 dB of a perfect straight line, and the test suite checks this. It costs 12 multiply-adds per sample per ear, which is nothing.

### 4. Warmth: a soft high roll-off

Warmth is a **one-pole low-pass filter**: above its frequency, the sound falls off by an extra 6 dB per octave. That is gentle, like hearing the noise through a wall or a closed door. Turning it down makes the sound rounder and cosier without making it sound muffled. Fully up, it's off.

### 5. High cut and Steepness: the wall

High cut is a **Butterworth low-pass filter**, the standard "maximally flat" design: no bumps or dips below the cutoff, exactly −3 dB at it, then a fall-off. **Steepness** picks its order:

| Steepness | Order | Character |
|---|---|---|
| 6 dB/oct | 1 | barely a fade |
| 12 dB/oct | 2 | natural, like distance |
| 24 dB/oct | 4 | clearly filtered |
| 30–48 dB/oct | 5–8 | a wall: smooth, zero hiss |

Combined with Warmth, this is what makes noise sound "deep" instead of just "quieter". The **Deep Pink** preset, for example, is pink noise (−3.3 dB/oct) with Warmth at 165 Hz and a 30 dB/oct High cut at 531 Hz: almost all of its energy sits below 500 Hz.

### 6. Low cut: rumble removal

Low cut is a **12 dB/oct (second-order Butterworth) high-pass filter**. It removes the lowest frequencies, which matters most for deep presets. Raise it if the sound feels like pressure on your ears, or if it makes your desk or headphone cable buzz. At its minimum (10 Hz) it only removes sub-audible energy that speakers can't reproduce anyway.

### 7. Motion and Rate: slow swells

Steady noise is often best for focus, but nature isn't steady. **Motion** adds a slow, random swell: every 1/Rate seconds a new random target is picked, and the value glides there along a smooth S-curve. That value moves Warmth and High cut by up to ±1.25 octaves and the level by up to ±4 dB, together, so brighter moments are also louder, like a wave arriving. Rate 0.1 Hz means a new direction about every 10 seconds.

### 8. Loudness match

Changing the slope from white to brown changes the raw level by a huge amount. Left alone, every knob turn would also be a volume change. So whenever the sound changes, noizu evaluates the exact frequency response of the whole filter chain at 320 frequencies and works out how loud the result will be. It uses **K-weighting**, the curve behind the LUFS loudness meters used in broadcasting. It then scales the output to a fixed target loudness. A second cap stops the raw level exceeding a safe value, because K-weighting under-counts deep bass.

The result: every preset and every knob position plays at the same perceived loudness, and the volume slider is the only thing that changes how loud it is. The volume slider uses a squared curve, giving fine control at the quiet end, where background noise lives.

### 9. Safety and smoothness

- **Soft clip.** A gentle limiter above −2 dBFS guarantees the output can never exceed full scale.
- **No zipper noise.** Knob changes glide over ~60 ms, and volume and play/pause fade over ~60 ms.
- **Precision.** Everything runs in 64-bit floating point. A −12 dB/oct slope spans more than 130 dB across the band, and 32-bit floats would start to lose the quiet top end.

## Are noise colours real names?

Partly. The underlying idea is precise. The names are a mix of formal and informal.

**The precise way to describe noise** is its power spectral density as a power law: PSD ∝ 1/f^β. Equivalently, its slope is −3·β dB per octave. That number is the scientific name. "β = 1 noise" or "−3 dB/oct noise" means exactly one thing. noizu shows it everywhere: on the Slope knob, and in the summary above the spectrum.

**Some colour names are formally defined:**

- The IEC's International Electrotechnical Vocabulary (IEC 60050) defines **white** and **pink** noise.
- The US Federal Standard 1037C telecommunications glossary defines **white**, **pink**, **blue** and **black** noise. Its "black" is a telecom concept, not the deep sound the word suggests.
- **Brown** (also called **red**) isn't in those glossaries, but it is unambiguous in science and engineering: 1/f² noise, the spectrum of Brownian motion. The name honours the botanist Robert Brown; it isn't a colour.

**Many other names are informal.** "Grey", "green", "black" as a deep sound, and almost everything you see on streaming sites ("deep", "dark", "soft", "velvet" and so on) have no agreed definition. Videos labelled "pink noise" are often pink noise with heavy low-pass filtering, which is no longer strictly pink.

**How noizu names its presets:**

- **White, Pink and Brown** follow the textbook definitions exactly (0, −3 and −6 dB/oct, with only an inaudible 20 Hz low cut).
- **Every other preset** is named for what it sounds like (Deep Pink, Soft Brown, Submarine, Cabin, Fan, Shower, Distant Surf). Its exact recipe is printed underneath, so the name is never the only description.
