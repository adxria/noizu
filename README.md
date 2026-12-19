# noizu ノイズ

A tiny background-noise generator for Windows that lives in the system tray.

![noizu](docs/hero.png)

noizu synthesises steady noise in real time for focus, masking or sleep. Set it up once, tuck it into the tray, and change the volume from there. It is built to be left running all day, including while you play games. With the window closed it uses no GPU at all, a few megabytes of memory and a fraction of a percent of one CPU core.

## Features

- **Volume from the tray.** Left-click the tray icon for a small flyout with a volume slider and play/pause. Middle-click the icon to pause, right-click for presets and settings.
- **Knobs that mean something.** Eight controls, each mapped directly onto one stage of the synthesiser: Slope, Warmth, Low cut, High cut, Steepness, Width, Motion and Rate. Hover any of them and the window explains what it does in plain words.
- **A live spectrum.** The curve at the top is the exact frequency response of the current sound. You can drag the filter handles on it.
- **Presets.** Ten built-in starting points, from textbook White, Pink and Brown to shaped sounds like Deep Pink, Cabin or Distant Surf. Save your own with **+ Save current**.
- **Loudness-matched.** Every setting plays at the same perceived loudness, so switching presets or turning a knob never blasts you.
- **Polite with your system.** Pausing or muting closes the audio device completely. It follows Windows when you switch outputs, such as plugging in headphones, and fades in and out instead of clicking.

## Install

Download `noizu.exe` from the [latest release](../../releases/latest) and run it. It is a single portable executable and needs no installer or admin rights.

The first launch opens the window. Turn on **Start with Windows** if you want noizu to start quietly in the tray when you sign in, resuming whatever you were playing.

Settings and your presets are stored in `%APPDATA%\noizu\settings.json`. To uninstall, turn off Start with Windows, quit noizu from the tray menu, and delete the executable and that folder.

## Using it

![The tray flyout](docs/flyout.png)

| Where | Action | Result |
|---|---|---|
| Tray icon | Left-click | Volume flyout. Drag or scroll anywhere on it; arrow keys and Space work too |
| Tray icon | Middle-click | Play / pause |
| Tray icon | Right-click | Presets, Start with Windows, Quit |
| Window | Drag a knob up/down | Change it (hold Shift for fine control) |
| Window | Scroll on a knob | Nudge it |
| Window | Double-click a knob | Reset it to the preset's value |
| Window | Space | Play / pause |

Closing the window keeps the sound playing. Quit from the tray menu to stop noizu entirely.

## How the sound is made

Each ear gets its own white noise, which passes through a chain of filters:

```text
white noise ─► Width ─► Slope ─► Warmth ─► High cut ─► Low cut ─► loudness match ─► output
                        (tilt)   (6 dB/oct)  (6–48 dB/oct) (12 dB/oct)
                                     ▲            ▲
                                     └── Motion ──┘  slow random swells
```

[docs/synthesis.md](docs/synthesis.md) covers every stage and every knob, and explains what names like "pink" and "brown" actually mean. Short version: White, Pink and Brown have exact definitions, which the presets of those names follow precisely. The rest are names for the sound, with the technical recipe shown under each one.

## Building

Requires Rust 1.95 or newer (Windows: the default MSVC toolchain).

```sh
cargo build --release
# → target/release/noizu.exe
```

Useful while developing:

```sh
cargo test                                       # DSP tests (slope accuracy, filters, levels)
cargo run --release -- --render pink pink.wav 10 # render a preset to a WAV file, no sound card needed
```

The code also builds and runs on Linux, without the tray: the engine runs headless and opens the window. That is handy for working on the DSP and the UI.

[docs/architecture.md](docs/architecture.md) explains how the pieces fit together and why.

## Credits

Made by adoria with [Claude](https://claude.ai) (Anthropic) as co-author.

Fonts: [Inter](https://rsms.me/inter/) and a three-glyph subset of [Noto Sans CJK JP](https://github.com/notofonts/noto-cjk), both under the SIL Open Font License (`assets/fonts/OFL.txt`).

## License

[MIT](LICENSE)
