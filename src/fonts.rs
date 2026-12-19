//! Embedded font subsets (SIL OFL 1.1, see `assets/fonts/OFL.txt`).
//! ~85 KB in total, so the app looks the same everywhere and never has to
//! load multi-megabyte system fonts.

pub const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.otf");
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.otf");
/// Only the three glyphs ノイズ.
pub const NOTO_JP_NOIZU: &[u8] = include_bytes!("../assets/fonts/NotoSansJP-noizu.otf");
