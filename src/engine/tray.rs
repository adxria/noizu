//! Tray icon, its right-click menu, and the Win32 message loop that drives
//! them (and the flyout).
//!
//! Left click → volume flyout · middle click → play/pause · right click → menu.

use super::{Engine, flyout};
use crate::protocol::Cmd;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

struct MenuState {
    menu: Menu,
    play: MenuItem,
    autostart: CheckMenuItem,
    presets: Vec<(String, CheckMenuItem)>,
}

fn build_menu(engine: &Engine) -> MenuState {
    let st = engine.snapshot();
    let menu = Menu::new();
    let open = MenuItem::with_id("open", "Open noizu", true, None);
    let play = MenuItem::with_id("play", if st.playing { "Pause" } else { "Play" }, true, None);
    let sub = Submenu::new("Presets", true);
    let mut presets = vec![];
    for (i, p) in st.presets.iter().enumerate() {
        // separate built-ins from the user's own presets
        if i > 0 && !p.builtin && st.presets[i - 1].builtin {
            let _ = sub.append(&PredefinedMenuItem::separator());
        }
        let item = CheckMenuItem::with_id(
            format!("preset:{}", p.id),
            &p.name,
            true,
            st.preset_id.as_deref() == Some(&p.id),
            None,
        );
        let _ = sub.append(&item);
        presets.push((p.id.clone(), item));
    }
    let autostart = CheckMenuItem::with_id("autostart", "Start with Windows", true, st.autostart, None);
    let quit = MenuItem::with_id("quit", "Quit noizu", true, None);
    let _ = menu.append_items(&[
        &open,
        &play,
        &PredefinedMenuItem::separator(),
        &sub,
        &PredefinedMenuItem::separator(),
        &autostart,
        &quit,
    ]);
    MenuState { menu, play, autostart, presets }
}

fn light_taskbar() -> bool {
    let key: Vec<u16> =
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize".encode_utf16().chain(Some(0)).collect();
    let val: Vec<u16> = "SystemUsesLightTheme".encode_utf16().chain(Some(0)).collect();
    let mut data: u32 = 0;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            val.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    r == 0 && data == 1
}

fn icon(light: bool, playing: bool) -> Icon {
    let pm = crate::art::tray_icon(32, light, playing);
    Icon::from_rgba(crate::art::to_straight_rgba(&pm), 32, 32).expect("icon")
}

fn tooltip(engine: &Engine) -> String {
    let st = engine.snapshot();
    if st.playing {
        format!("noizu — {} · {}%", engine.title(), (st.volume * 100.0).round())
    } else {
        format!("noizu — paused ({})", engine.title())
    }
}

pub fn run(engine: Arc<Engine>) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let hwnd = flyout::create(engine.clone());
    let hwnd_bits = hwnd as usize;
    let _ = engine.waker.set(Box::new(move || unsafe {
        PostMessageW(hwnd_bits as _, flyout::WM_APP_REFRESH, 0, 0);
    }));
    let _ = engine.quitter.set(Box::new(move || unsafe {
        PostMessageW(hwnd_bits as _, flyout::WM_APP_QUIT, 0, 0);
    }));

    let mut light = light_taskbar();
    let mut playing = engine.snapshot().playing;
    let mut menu = build_menu(&engine);
    let mut preset_ids: Vec<String> = menu.presets.iter().map(|(id, _)| id.clone()).collect();
    let mut tray: Option<TrayIcon> = TrayIconBuilder::new()
        .with_icon(icon(light, playing))
        .with_tooltip(tooltip(&engine))
        .with_menu(Box::new(menu.menu.clone()))
        .with_menu_on_left_click(false)
        .build()
        .ok();
    if tray.is_none() {
        crate::log::line("tray: could not create the tray icon");
    }

    // NOIZU_DEBUG=1: log tray events and pop the flyout open at start-up
    // (handy for testing under Wine, whose tray doesn't forward clicks reliably).
    let debug = std::env::var_os("NOIZU_DEBUG").is_some();
    if debug {
        flyout::PINNED.store(true, Ordering::Relaxed);
        flyout::toggle((1200, 1000, 0, 0));
    }

    let tray_rx = TrayIconEvent::receiver();
    let menu_rx = MenuEvent::receiver();
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        while let Ok(ev) = tray_rx.try_recv() {
            if debug {
                crate::log::line(format!("tray: {ev:?}"));
            }
            if let TrayIconEvent::Click { button, button_state: MouseButtonState::Up, rect, .. } = ev {
                match button {
                    MouseButton::Left => {
                        let a = (
                            rect.position.x as i32,
                            rect.position.y as i32,
                            rect.size.width as i32,
                            rect.size.height as i32,
                        );
                        flyout::toggle(a);
                    }
                    MouseButton::Middle => engine.apply(Cmd::TogglePlaying),
                    _ => {}
                }
            }
        }
        while let Ok(ev) = menu_rx.try_recv() {
            let id = ev.id().0.as_str();
            match id {
                "open" => engine.show_ui(),
                "play" => engine.apply(Cmd::TogglePlaying),
                "autostart" => engine.apply(Cmd::SetAutostart { enabled: !engine.snapshot().autostart }),
                "quit" => flyout::QUIT.store(true, Ordering::Release),
                _ => {
                    if let Some(pid) = id.strip_prefix("preset:") {
                        engine.apply(Cmd::LoadPreset { id: pid.to_string() });
                    }
                }
            }
            // muda toggles check items itself on click; re-sync from state
            flyout::REFRESH.store(true, Ordering::Release);
        }

        if flyout::QUIT.load(Ordering::Acquire) {
            drop(tray.take()); // removes the icon from the tray immediately
            engine.shutdown_and_exit();
        }
        if flyout::REFRESH.swap(false, Ordering::AcqRel) {
            let st = engine.snapshot();
            if flyout::THEME_CHANGED.swap(false, Ordering::AcqRel) {
                light = light_taskbar();
                playing = !st.playing; // force an icon update below
            }
            let ids: Vec<String> = st.presets.iter().map(|p| p.id.clone()).collect();
            if ids != preset_ids {
                menu = build_menu(&engine);
                preset_ids = ids;
                if let Some(t) = &tray {
                    t.set_menu(Some(Box::new(menu.menu.clone())));
                }
            }
            menu.play.set_text(if st.playing { "Pause" } else { "Play" });
            menu.autostart.set_checked(st.autostart);
            for (id, item) in &menu.presets {
                item.set_checked(st.preset_id.as_deref() == Some(id));
            }
            if let Some(t) = &tray {
                if st.playing != playing {
                    playing = st.playing;
                    let _ = t.set_icon(Some(icon(light, playing)));
                }
                let _ = t.set_tooltip(Some(tooltip(&engine)));
            }
            flyout::refresh(hwnd);
        }
    }
}
