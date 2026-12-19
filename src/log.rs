//! Minimal append-only log in the settings folder (`noizu.log`). The app has
//! no console, so this is where audio-device problems end up.

use std::io::Write;

pub fn line(msg: impl AsRef<str>) {
    let path = crate::settings::dir().join("noizu.log");
    let _ = std::fs::create_dir_all(crate::settings::dir());
    // keep it small: start over past 256 KB
    if std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{secs}] {}", msg.as_ref());
    }
    #[cfg(debug_assertions)]
    eprintln!("{}", msg.as_ref());
}
