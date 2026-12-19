# Architecture

noizu's main goal is to be invisible when you're not using it: no GPU, minimal memory and near-zero CPU, while still having a pleasant window when you want to tweak the sound. Those two goals pull against each other, so the app is split into two processes. They are the same executable started in two modes.

```text
┌──────────────────────── noizu.exe (engine, always running) ────────────────────────┐
│                                                                                     │
│  main thread: Win32 message loop                                                    │
│    ├─ tray icon + right-click menu  (tray-icon crate)                               │
│    └─ volume flyout                 (layered window, drawn on the CPU with tiny-skia)│
│                                                                                     │
│  audio controller thread ── owns the WASAPI stream (cpal)                           │
│    └─ audio callback ── dsp::Synth  (filters, ~0.3 % of one core)                   │
│                                                                                     │
│  IPC thread ── 127.0.0.1:47392, one JSON message per line                           │
│  save thread ── writes settings.json 1 s after the last change                      │
└─────────────────────────────────────────▲───────────────────────────────────────────┘
                                          │ loopback TCP
┌─────────────────────────────────────────┴──── noizu.exe --ui (only while open) ─────┐
│  egui window (eframe + OpenGL). Repaints only on input or new state.                │
└─────────────────────────────────────────────────────────────────────────────────────┘
```

## Why two processes?

A GPU-rendered window is the easiest way to get a smooth, good-looking UI, but a GPU context costs tens of megabytes and sometimes keeps a GPU awake, even while hidden. noizu is meant to run all day, including during games, so the window is a separate process that is started on demand and **exits completely when closed**. The always-on engine never touches the GPU:

- The tray icon is a 32×32 bitmap drawn once on the CPU.
- The flyout is a layered Win32 window. It is redrawn on the CPU only while it is open and something changes.

## The engine

- **Audio** ([`engine/audio.rs`](../src/engine/audio.rs)). A controller thread owns the output stream. It opens the stream only when there is something to hear. Paused or muted, the stream is closed after a fade, which drops CPU use to zero and releases the device, so laptops can sleep. Every 2 seconds while playing, it checks whether the Windows default output has changed and reopens on the new device.
- **Lock-free audio callback.** The callback never blocks. New parameters arrive through a `try_lock` mailbox, and the volume is an atomic.
- **Single instance.** The engine binds a fixed loopback port. Launching noizu again connects to it, asks the running engine to show its window, and exits.
- **Settings** go to `%APPDATA%\noizu\settings.json`, written atomically (temp file + rename), debounced by one second. Problems such as a missing audio device are logged to `noizu.log` in the same folder, because the app has no console.
- **Start with Windows** uses `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, so no admin rights are needed, and it shows up in Task Manager → Startup apps.

## The window

- Built with [egui](https://github.com/emilk/egui) through eframe, with the OpenGL backend (lighter than wgpu).
- All controls are custom-painted ([`ui/widgets.rs`](../src/ui/widgets.rs)): knobs, the spectrum, preset cards, the toggle.
- The spectrum curve is computed analytically from the same filter code the audio uses (`dsp::response_db`), so it is exactly what you hear, with no FFT of the audio.
- egui runs in reactive mode: no frames are drawn unless you move the mouse or the engine sends new state, so an idle open window uses ~0 % CPU too.
- Dark title bar via DWM, coloured to match the window on Windows 11.

## Fonts

The app embeds about 85 KB of fonts: subsets of Inter Regular/SemiBold, plus only the three glyphs ノイズ from Noto Sans CJK JP. It looks identical on every machine and never loads multi-megabyte system CJK fonts into memory.

## Considered and not chosen

- **Tauri.** WebView2 costs 100+ MB per window and adds a JavaScript toolchain. A good fit for document-like apps, heavy for a knob panel.
- **GPUI.** Lovely, but young, sparsely documented on Windows, and GPU-first by design.
- **A single process with a hidden window.** Simpler, but it keeps the GPU context and its memory alive all day.

## Repository layout

```text
src/
  main.rs          command-line modes
  dsp.rs           the synthesiser and its tests
  params.rs        parameters, knob definitions, built-in presets
  protocol.rs      engine ⇄ window messages
  settings.rs      settings.json
  theme.rs         shared colours (accent follows the noise colour)
  art.rs           procedural icon artwork, CPU text rendering
  fonts.rs         embedded font subsets
  render.rs        offline WAV rendering (--render)
  engine/          tray engine: audio, tray, flyout, autostart, IPC
  ui/              the settings window
assets/            icon, Windows manifest, fonts
docs/              documentation and screenshots
```

## Debugging

- `noizu.log` in `%APPDATA%\noizu` records audio-device changes and errors.
- `NOIZU_DEBUG=1` logs tray events, pins the flyout open at start-up, and makes the window log its frame rate. That's useful for checking that it really idles at zero frames.
- `noizu --render <preset> out.wav [seconds]` renders a preset offline. The output is bit-identical across platforms, which makes the DSP easy to test.
