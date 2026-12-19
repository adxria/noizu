//! noizu ノイズ – a tiny background-noise generator that lives in the tray.
//!
//! One executable, two roles:
//! - `noizu`              start the tray engine and open the window
//! - `noizu --background` start the tray engine only (used at sign-in)
//! - `noizu --ui`         the settings window (started by the engine)
//! - `noizu --render <preset> <out.wav> [seconds]`  render a preset offline

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg_attr(not(windows), allow(dead_code))] // tray artwork is Windows-only
mod art;
mod dsp;
mod engine;
mod fonts;
mod log;
mod params;
mod protocol;
mod render;
mod settings;
mod theme;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| args.iter().position(|a| a == name);

    if arg("--ui").is_some() {
        let port = arg("--port").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok()).unwrap_or(protocol::PORT);
        if let Err(e) = ui::run(port) {
            log::line(format!("ui: {e}"));
        }
    } else if let Some(i) = arg("--render") {
        attach_console();
        let (Some(preset), Some(out)) = (args.get(i + 1), args.get(i + 2)) else {
            eprintln!("usage: noizu --render <preset-id> <out.wav> [seconds]");
            eprintln!("presets: {}", params::builtins().iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", "));
            std::process::exit(2);
        };
        let secs = args.get(i + 3).and_then(|s| s.parse().ok()).unwrap_or(30.0);
        if let Err(e) = render::render_wav(preset, out, secs) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    } else if let Some(i) = arg("--write-icon") {
        // Dev helper: regenerate assets/noizu.ico from the procedural artwork.
        let out = args.get(i + 1).map(String::as_str).unwrap_or("assets/noizu.ico");
        art::write_ico(std::path::Path::new(out), &[16, 20, 24, 32, 40, 48, 64, 128, 256]).expect("write icon");
    } else if arg("--version").is_some() {
        attach_console();
        println!("noizu {}", env!("CARGO_PKG_VERSION"));
    } else {
        engine::run(arg("--background").is_none());
    }
}

/// Release builds have no console window; reattach to the parent terminal so
/// the command-line tools above can print.
fn attach_console() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}
