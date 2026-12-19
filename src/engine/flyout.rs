//! The tray flyout: a small popover above the tray icon with play/pause, the
//! current preset and a volume slider, styled like Windows 11's own quick
//! settings.
//!
//! It is a layered Win32 window drawn on the CPU with tiny-skia, and only
//! redrawn when something changes while it is open. Hidden, it costs nothing.

use super::Engine;
use crate::art::{self, solid};
use crate::protocol::Cmd;
use crate::theme;
use ab_glyph::FontRef;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tiny_skia::{FillRule, Pixmap, Transform};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_REFRESH: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3; // lives in Win32::UI::Controls, which we otherwise don't need
pub const WM_APP_QUIT: u32 = WM_APP + 2;

/// Set by the window procedure, consumed by the tray loop.
pub static REFRESH: AtomicBool = AtomicBool::new(false);
pub static QUIT: AtomicBool = AtomicBool::new(false);
pub static THEME_CHANGED: AtomicBool = AtomicBool::new(false);
/// Debug only: keep the flyout open when it loses focus.
pub static PINNED: AtomicBool = AtomicBool::new(false);

// Layout, in logical (96-dpi) pixels.
const W: f32 = 320.0;
const H: f32 = 112.0;
const SHADOW: f32 = 16.0;
const PAD: f32 = 16.0;
const PLAY_R: f32 = 18.0;
const SLIDER_Y: f32 = 84.0;
const SLIDER_RIGHT: f32 = W - PAD - 46.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    None,
    Play,
    Open,
    Slider,
}

struct State {
    engine: Arc<Engine>,
    hwnd: HWND,
    regular: FontRef<'static>,
    semibold: FontRef<'static>,
    visible: bool,
    scale: f32,
    hover: Hit,
    dragging: bool,
    tracking_leave: bool,
    hidden_at: Option<Instant>,
}

thread_local! {
    #[allow(clippy::missing_const_for_thread_local)] // it is const; the lint misfires here
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Create the (hidden) flyout window. Returns its handle, which the tray
/// loop also uses as the target for cross-thread wake-up messages.
pub fn create(engine: Arc<Engine>) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = w("noizu_flyout");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            w("noizu").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let regular = FontRef::try_from_slice(crate::fonts::INTER_REGULAR).expect("font");
        let semibold = FontRef::try_from_slice(crate::fonts::INTER_SEMIBOLD).expect("font");
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                engine,
                hwnd,
                regular,
                semibold,
                visible: false,
                scale: 1.0,
                hover: Hit::None,
                dragging: false,
                tracking_leave: false,
                hidden_at: None,
            })
        });
        hwnd
    }
}

/// Show (or hide, if already open) the flyout next to the tray icon.
/// `anchor` is the icon's rectangle in physical pixels (x, y, w, h).
pub fn toggle(anchor: (i32, i32, i32, i32)) {
    let (hwnd, show) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(st) = s.as_mut() else { return (std::ptr::null_mut(), false) };
        // The click that dismissed the flyout (by stealing focus) shouldn't reopen it.
        let just_hidden = st.hidden_at.map(|t| t.elapsed() < Duration::from_millis(350)).unwrap_or(false);
        (st.hwnd, !st.visible && !just_hidden)
    });
    if hwnd.is_null() {
        return;
    }
    if show { show_at(hwnd, anchor) } else { hide(hwnd) }
}

fn show_at(hwnd: HWND, anchor: (i32, i32, i32, i32)) {
    unsafe {
        let (mut ax, mut ay, aw, ah) = anchor;
        if aw == 0 && ah == 0 {
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            (ax, ay) = (p.x, p.y);
        }
        let center = POINT { x: ax + aw / 2, y: ay + ah / 2 };
        let mon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
        let work = mi.rcWork;
        let (cw, ch) = ((W * scale) as i32, (H * scale) as i32);
        let gap = (12.0 * scale) as i32;
        // Card position: above a bottom taskbar, below a top one, beside a side one.
        let mut cx = center.x - cw / 2;
        let mut cy = if center.y >= work.bottom {
            work.bottom - gap - ch
        } else if center.y <= work.top {
            work.top + gap
        } else {
            center.y - ch / 2
        };
        if center.x >= work.right {
            cx = work.right - gap - cw;
        } else if center.x <= work.left {
            cx = work.left + gap;
        }
        cx = cx.clamp(work.left + gap, (work.right - gap - cw).max(work.left + gap));
        cy = cy.clamp(work.top + gap, (work.bottom - gap - ch).max(work.top + gap));
        let sh = (SHADOW * scale) as i32;
        let pos = POINT { x: cx - sh, y: cy - sh };

        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.scale = scale;
                st.visible = true;
                st.hover = Hit::None;
            }
        });
        redraw(hwnd, Some(pos));
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn hide(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.visible = false;
            st.dragging = false;
            st.hidden_at = Some(Instant::now());
        }
    });
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
}

/// Redraw if visible (called when the engine state changes).
pub fn refresh(hwnd: HWND) {
    let visible = STATE.with(|s| s.borrow().as_ref().map(|st| st.visible).unwrap_or(false));
    if visible {
        redraw(hwnd, None);
    }
}

// ─────────────────────────────── drawing ──────────────────────────────────

fn redraw(hwnd: HWND, pos: Option<POINT>) {
    let pm = STATE.with(|s| s.borrow().as_ref().map(paint));
    let Some(pm) = pm else { return };
    unsafe { blit(hwnd, &pm, pos) };
}

fn paint(st: &State) -> Pixmap {
    let s = st.scale;
    let snap = st.engine.snapshot();
    let accent = theme::accent(snap.params.slope);
    let (pw, ph) = (((W + 2.0 * SHADOW) * s).ceil() as u32, ((H + 2.0 * SHADOW) * s).ceil() as u32);
    let mut pm = Pixmap::new(pw, ph).unwrap();
    let t = Transform::from_scale(s, s).pre_translate(SHADOW, SHADOW);
    let fill = |pm: &mut Pixmap, path: &tiny_skia::Path, paint: &tiny_skia::Paint| {
        pm.fill_path(path, paint, FillRule::Winding, t, None);
    };

    // soft shadow: stacked translucent rounded rects
    for i in 0..10 {
        let g = 1.0 + i as f32 * 1.4;
        let a = 0.035 * (1.0 - i as f32 / 10.0);
        fill(&mut pm, &art::rounded_rect(-g, -g + 4.0, W + 2.0 * g, H + 2.0 * g, 12.0 + g), &solid([0, 0, 0], a));
    }
    // card
    fill(&mut pm, &art::rounded_rect(-1.0, -1.0, W + 2.0, H + 2.0, 13.0), &solid(theme::LINE, 1.0));
    fill(&mut pm, &art::rounded_rect(0.0, 0.0, W, H, 12.0), &solid(theme::PANEL, 1.0));

    // play / pause
    let (pcx, pcy) = (PAD + PLAY_R, PAD + PLAY_R);
    let hover_a = if st.hover == Hit::Play { 1.0 } else { 0.9 };
    fill(&mut pm, &art::circle(pcx, pcy, PLAY_R), &solid(accent, hover_a));
    let ink = [0x15, 0x14, 0x19];
    if snap.playing {
        for dx in [-4.5f32, 1.5] {
            fill(&mut pm, &art::rounded_rect(pcx + dx, pcy - 6.5, 3.2, 13.0, 1.2), &solid(ink, 1.0));
        }
    } else {
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(pcx - 4.0, pcy - 7.0);
        pb.line_to(pcx + 7.0, pcy);
        pb.line_to(pcx - 4.0, pcy + 7.0);
        pb.close();
        fill(&mut pm, &pb.finish().unwrap(), &solid(ink, 1.0));
    }

    // open-window button (a little mixer icon)
    let (ox, oy, os) = (W - PAD - 32.0, PAD + 2.0, 32.0);
    if st.hover == Hit::Open {
        fill(&mut pm, &art::rounded_rect(ox, oy, os, os, 8.0), &solid(theme::PANEL_HI, 1.0));
    }
    for (i, k) in [0.35f32, 0.7, 0.5].iter().enumerate() {
        let x = ox + 10.0 + i as f32 * 6.0;
        fill(&mut pm, &art::rounded_rect(x - 0.75, oy + 9.0, 1.5, 14.0, 0.75), &solid(theme::DIM, 1.0));
        fill(&mut pm, &art::circle(x, oy + 9.0 + 14.0 * k, 2.4), &solid(theme::TEXT, 1.0));
    }

    // text (drawn in device pixels for crispness)
    let tx = (PAD + 2.0 * PLAY_R + 12.0) * s;
    let max_w = (ox - 10.0) * s - tx;
    let title = ellipsize(&st.semibold, 14.5 * s, &st.engine.title(), max_w);
    art::draw_text(
        &mut pm,
        &st.semibold,
        14.5 * s,
        tx + SHADOW * s,
        (PAD + 15.0 + SHADOW) * s,
        theme::TEXT,
        1.0,
        &title,
    );
    let sub = if !snap.audio_ok {
        "No audio output found".to_string()
    } else if !snap.playing {
        "Paused".to_string()
    } else {
        snap.device.clone().map(|d| format!("Playing on {d}")).unwrap_or_else(|| "Playing".into())
    };
    let sub = ellipsize(&st.regular, 12.0 * s, &sub, max_w);
    art::draw_text(&mut pm, &st.regular, 12.0 * s, tx + SHADOW * s, (PAD + 32.0 + SHADOW) * s, theme::DIM, 1.0, &sub);

    // volume slider
    let (x0, x1) = (PAD + 2.0, SLIDER_RIGHT);
    let v = snap.volume;
    let xv = x0 + (x1 - x0) * v;
    fill(&mut pm, &art::rounded_rect(x0, SLIDER_Y - 2.5, x1 - x0, 5.0, 2.5), &solid(theme::LINE, 1.0));
    if v > 0.0 {
        fill(&mut pm, &art::rounded_rect(x0, SLIDER_Y - 2.5, (xv - x0).max(5.0), 5.0, 2.5), &solid(accent, 1.0));
    }
    let r = if st.dragging || st.hover == Hit::Slider { 9.0 } else { 8.0 };
    fill(&mut pm, &art::circle(xv, SLIDER_Y + 1.0, r + 1.0), &solid([0, 0, 0], 0.25));
    fill(&mut pm, &art::circle(xv, SLIDER_Y, r), &solid([0xf4, 0xf2, 0xf8], 1.0));
    fill(&mut pm, &art::circle(xv, SLIDER_Y, r * 0.42), &solid(accent, 1.0));
    let pct = format!("{}%", (v * 100.0).round());
    let pw_ = art::measure(&st.semibold, 13.0 * s, &pct);
    art::draw_text(
        &mut pm,
        &st.semibold,
        13.0 * s,
        (W - PAD + SHADOW) * s - pw_,
        (SLIDER_Y + 4.5 + SHADOW) * s,
        theme::TEXT,
        1.0,
        &pct,
    );
    pm
}

fn ellipsize(font: &FontRef, px: f32, text: &str, max_w: f32) -> String {
    if art::measure(font, px, text) <= max_w {
        return text.to_string();
    }
    let mut s: String = text.into();
    while !s.is_empty() && art::measure(font, px, &(s.clone() + "…")) > max_w {
        s.pop();
    }
    s.trim_end().to_string() + "…"
}

unsafe fn blit(hwnd: HWND, pm: &Pixmap, pos: Option<POINT>) {
    unsafe {
        let (w_, h_) = (pm.width() as i32, pm.height() as i32);
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w_;
        bmi.bmiHeader.biHeight = -h_; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if !dib.is_null() && !bits.is_null() {
            // tiny-skia: premultiplied RGBA → GDI: premultiplied BGRA
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w_ * h_ * 4) as usize);
            for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(pm.data().as_chunks::<4>().0) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }
            let old = SelectObject(mem, dib);
            let size = SIZE { cx: w_, cy: h_ };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let ppos = pos.as_ref().map(|p| p as *const POINT).unwrap_or(std::ptr::null());
            UpdateLayeredWindow(hwnd, screen, ppos, &size, mem, &src, 0, &blend, ULW_ALPHA);
            SelectObject(mem, old);
            DeleteObject(dib);
        }
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}

// ─────────────────────────────── input ────────────────────────────────────

fn hit(st: &State, px: i32, py: i32) -> Hit {
    let (x, y) = (px as f32 / st.scale - SHADOW, py as f32 / st.scale - SHADOW);
    let (pcx, pcy) = (PAD + PLAY_R, PAD + PLAY_R);
    if (x - pcx).powi(2) + (y - pcy).powi(2) <= (PLAY_R + 3.0).powi(2) {
        Hit::Play
    } else if (W - PAD - 34.0..=W - PAD + 2.0).contains(&x) && (PAD..=PAD + 36.0).contains(&y) {
        Hit::Open
    } else if (PAD - 6.0..=SLIDER_RIGHT + 10.0).contains(&x) && (y - SLIDER_Y).abs() <= 16.0 {
        Hit::Slider
    } else {
        Hit::None
    }
}

fn slider_value(st: &State, px: i32) -> f32 {
    let x = px as f32 / st.scale - SHADOW;
    ((x - (PAD + 2.0)) / (SLIDER_RIGHT - PAD - 2.0)).clamp(0.0, 1.0)
}

fn nudge(st: &State, delta: f32) {
    let v = st.engine.snapshot().volume;
    // snap to whole percents so repeated nudges land on round numbers
    let nv = ((v + delta) * 100.0).round() / 100.0;
    st.engine.apply(Cmd::SetVolume { volume: nv.clamp(0.0, 1.0) });
}

fn xy(l: LPARAM) -> (i32, i32) {
    ((l & 0xffff) as i16 as i32, ((l >> 16) & 0xffff) as i16 as i32)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_REFRESH => {
            REFRESH.store(true, Ordering::Release);
            return 0;
        }
        WM_APP_QUIT => {
            QUIT.store(true, Ordering::Release);
            return 0;
        }
        WM_SETTINGCHANGE => {
            THEME_CHANGED.store(true, Ordering::Release);
            REFRESH.store(true, Ordering::Release);
        }
        WM_ACTIVATE if (wp & 0xffff) as u32 == WA_INACTIVE && !PINNED.load(Ordering::Relaxed) => {
            hide(hwnd);
            return 0;
        }
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            let need_track = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(st) = s.as_mut() else { return false };
                let mut changed = false;
                if st.dragging {
                    st.engine.apply(Cmd::SetVolume { volume: slider_value(st, x) });
                } else {
                    let h = hit(st, x, y);
                    changed = h != st.hover;
                    st.hover = h;
                }
                let need = !st.tracking_leave;
                st.tracking_leave = true;
                if changed { true } else { need }
            });
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut tme) };
                redraw(hwnd, None);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.tracking_leave = false;
                    st.hover = Hit::None;
                }
            });
            redraw(hwnd, None);
            return 0;
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lp);
            let h = STATE.with(|s| s.borrow().as_ref().map(|st| hit(st, x, y)).unwrap_or(Hit::None));
            match h {
                Hit::Play => with_engine(|e| e.apply(Cmd::TogglePlaying)),
                Hit::Open => {
                    hide(hwnd);
                    with_engine(|e| e.show_ui());
                }
                Hit::Slider => {
                    STATE.with(|s| {
                        if let Some(st) = s.borrow_mut().as_mut() {
                            st.dragging = true;
                            st.engine.apply(Cmd::SetVolume { volume: slider_value(st, x) });
                        }
                    });
                    unsafe { SetCapture(hwnd) };
                }
                Hit::None => {}
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let was = STATE.with(|s| {
                s.borrow_mut().as_mut().map(|st| std::mem::replace(&mut st.dragging, false)).unwrap_or(false)
            });
            if was {
                unsafe { ReleaseCapture() };
                redraw(hwnd, None);
            }
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xffff) as i16 as f32 / 120.0;
            STATE.with(|s| {
                if let Some(st) = s.borrow().as_ref() {
                    nudge(st, delta * 0.02);
                }
            });
            return 0;
        }
        WM_KEYDOWN => {
            let vk = wp as u16;
            match vk {
                VK_ESCAPE => hide(hwnd),
                VK_SPACE => with_engine(|e| e.apply(Cmd::TogglePlaying)),
                VK_LEFT | VK_DOWN => STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        nudge(st, -0.02)
                    }
                }),
                VK_RIGHT | VK_UP => STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        nudge(st, 0.02)
                    }
                }),
                _ => {}
            }
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn with_engine(f: impl FnOnce(&Arc<Engine>)) {
    let e = STATE.with(|s| s.borrow().as_ref().map(|st| st.engine.clone()));
    if let Some(e) = e {
        f(&e);
    }
}
