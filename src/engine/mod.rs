//! The always-running part of noizu: audio, settings, the tray icon, and a
//! loopback socket the settings window connects to.

mod audio;
pub mod autostart;
#[cfg(windows)]
mod flyout;
#[cfg(windows)]
mod tray;

use crate::params::{self, Params, Preset};
use crate::protocol::{self, Cmd, Event, State};
use crate::settings::Settings;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::Child;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

pub struct Engine {
    settings: Mutex<Settings>,
    audio: audio::Audio,
    clients: Mutex<Vec<(u64, TcpStream)>>,
    save_tx: Mutex<mpsc::Sender<()>>,
    ui: Mutex<Option<Child>>,
    port: u16,
    /// Called (from any thread) when the tray should redraw.
    waker: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Called to quit via the tray's thread, so the icon is removed cleanly.
    quitter: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

pub fn run(open_ui: bool) {
    let listener = match TcpListener::bind(("127.0.0.1", protocol::PORT)) {
        Ok(l) => l,
        Err(_) => {
            // Something holds our port. If it's another noizu, hand over and exit.
            if hand_over_to_running_instance() {
                return;
            }
            // Something else entirely: run anyway on a random port (no single-instance).
            TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback")
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(protocol::PORT);
    autostart::refresh();

    let settings = Settings::load();
    let (save_tx, save_rx) = mpsc::channel();
    let engine = Arc::new_cyclic(|weak: &std::sync::Weak<Engine>| {
        let w = weak.clone();
        let audio = audio::Audio::start(settings.params, move || {
            if let Some(e) = w.upgrade() {
                e.broadcast_state();
                e.wake();
            }
        });
        Engine {
            settings: Mutex::new(settings),
            audio,
            clients: Mutex::new(vec![]),
            save_tx: Mutex::new(save_tx),
            ui: Mutex::new(None),
            port,
            waker: OnceLock::new(),
            quitter: OnceLock::new(),
        }
    });
    engine.push_audio();

    // Debounced saver: write settings 1 s after the last change.
    let e = engine.clone();
    std::thread::Builder::new()
        .name("noizu-save".into())
        .spawn(move || {
            while save_rx.recv().is_ok() {
                while save_rx.recv_timeout(Duration::from_millis(1000)).is_ok() {}
                e.save_now();
            }
        })
        .unwrap();

    let e = engine.clone();
    std::thread::Builder::new().name("noizu-ipc".into()).spawn(move || serve(listener, e)).unwrap();

    if open_ui {
        engine.show_ui();
    }

    #[cfg(windows)]
    tray::run(engine);

    #[cfg(not(windows))]
    {
        // No tray outside Windows (dev builds): just keep serving until Quit.
        let _ = engine;
        loop {
            std::thread::park();
        }
    }
}

/// Returns true if another noizu engine answered and was asked to show its window.
fn hand_over_to_running_instance() -> bool {
    let Ok(mut s) =
        TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, protocol::PORT).into(), Duration::from_millis(500))
    else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_millis(1000)));
    let mut line = String::new();
    if BufReader::new(&s).read_line(&mut line).is_err() {
        return false;
    }
    match serde_json::from_str::<Event>(&line) {
        Ok(Event::Hello { app, .. }) if app == protocol::APP_TAG => {
            let _ = writeln!(s, "{}", serde_json::to_string(&Cmd::ShowUi).unwrap());
            let _ = s.flush();
            true
        }
        _ => false,
    }
}

fn serve(listener: TcpListener, engine: Arc<Engine>) {
    let mut next_id = 0u64;
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        next_id += 1;
        let id = next_id;
        let e = engine.clone();
        std::thread::Builder::new().name("noizu-client".into()).spawn(move || e.client(id, stream)).ok();
    }
}

impl Engine {
    fn client(self: Arc<Self>, id: u64, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        let Ok(mut writer) = stream.try_clone() else { return };
        let hello = Event::Hello { app: protocol::APP_TAG.into(), version: env!("CARGO_PKG_VERSION").into() };
        let state = Event::State(self.snapshot());
        if send(&mut writer, &hello).is_err() || send(&mut writer, &state).is_err() {
            return;
        }
        self.clients.lock().unwrap().push((id, writer));
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            match serde_json::from_str::<Cmd>(&line) {
                Ok(cmd) => self.apply(cmd),
                Err(e) => crate::log::line(format!("ipc: bad command: {e}")),
            }
        }
        self.clients.lock().unwrap().retain(|(i, _)| *i != id);
    }

    pub fn snapshot(&self) -> State {
        let s = self.settings.lock().unwrap();
        let presets = all_presets(&s);
        let modified = match &s.preset_id {
            Some(id) => presets.iter().find(|p| &p.id == id).map(|p| !p.params.approx_eq(&s.params)).unwrap_or(false),
            None => false,
        };
        let st = self.audio.status();
        State {
            volume: s.volume,
            playing: s.playing,
            params: s.params,
            preset_id: s.preset_id.clone(),
            modified,
            presets,
            autostart: autostart::is_enabled(),
            audio_ok: st.ok,
            device: st.device,
        }
    }

    /// Name of the current preset (with a • when edited), for the tray.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn title(&self) -> String {
        let st = self.snapshot();
        let name = st
            .preset_id
            .as_ref()
            .and_then(|id| st.presets.iter().find(|p| &p.id == id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Custom".into());
        if st.modified { format!("{name} •") } else { name }
    }

    pub fn apply(&self, cmd: Cmd) {
        let mut audio_changed = true;
        {
            let mut s = self.settings.lock().unwrap();
            match cmd {
                Cmd::SetParams { params } => s.params = params.sanitised(),
                Cmd::SetVolume { volume } => s.volume = volume.clamp(0.0, 1.0),
                Cmd::SetPlaying { playing } => s.playing = playing,
                Cmd::TogglePlaying => s.playing = !s.playing,
                Cmd::LoadPreset { id } => {
                    if let Some(p) = all_presets(&s).into_iter().find(|p| p.id == id) {
                        s.params = p.params;
                        s.preset_id = Some(p.id);
                    }
                }
                Cmd::RevertPreset => {
                    if let Some(id) = s.preset_id.clone()
                        && let Some(p) = all_presets(&s).into_iter().find(|p| p.id == id)
                    {
                        s.params = p.params;
                    }
                }
                Cmd::SavePreset { name } => {
                    let name = name.trim().chars().take(40).collect::<String>();
                    if name.is_empty() {
                        return;
                    }
                    let params = s.params;
                    let note = "Your preset".to_string();
                    let id = if let Some(p) = s.user_presets.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&name)) {
                        p.params = params;
                        p.note = note;
                        p.id.clone()
                    } else {
                        let id = format!("user-{}", unique_suffix());
                        s.user_presets.push(Preset { id: id.clone(), name, note, params, builtin: false });
                        id
                    };
                    s.preset_id = Some(id);
                    audio_changed = false;
                }
                Cmd::DeletePreset { id } => {
                    s.user_presets.retain(|p| p.id != id);
                    if s.preset_id.as_deref() == Some(id.as_str()) {
                        s.preset_id = None;
                    }
                    audio_changed = false;
                }
                Cmd::SetAutostart { enabled } => {
                    drop(s);
                    if !autostart::set(enabled) {
                        crate::log::line("autostart: registry update failed");
                    }
                    self.broadcast_state();
                    self.wake();
                    return;
                }
                Cmd::ShowUi => {
                    drop(s);
                    self.show_ui();
                    return;
                }
                Cmd::Quit => {
                    drop(s);
                    self.request_quit();
                    return;
                }
            }
        }
        if audio_changed {
            self.push_audio();
        }
        let _ = self.save_tx.lock().unwrap().send(());
        self.broadcast_state();
        self.wake();
    }

    fn push_audio(&self) {
        let s = self.settings.lock().unwrap();
        self.audio.set(&s.params, s.volume, s.playing);
    }

    fn broadcast_state(&self) {
        self.broadcast(&Event::State(self.snapshot()));
    }

    fn broadcast(&self, ev: &Event) {
        let mut clients = self.clients.lock().unwrap();
        clients.retain_mut(|(_, w)| send(w, ev).is_ok());
    }

    fn wake(&self) {
        if let Some(w) = self.waker.get() {
            w();
        }
    }

    fn save_now(&self) {
        let s = self.settings.lock().unwrap().clone();
        if let Err(e) = s.save() {
            crate::log::line(format!("settings: save failed: {e}"));
        }
    }

    /// Open the settings window, or bring it forward if it's already open.
    pub fn show_ui(&self) {
        let mut ui = self.ui.lock().unwrap();
        if let Some(child) = ui.as_mut()
            && matches!(child.try_wait(), Ok(None))
        {
            drop(ui);
            self.broadcast(&Event::Focus);
            return;
        }
        let exe = std::env::current_exe().expect("current exe");
        match std::process::Command::new(exe).args(["--ui", "--port", &self.port.to_string()]).spawn() {
            Ok(c) => *ui = Some(c),
            Err(e) => crate::log::line(format!("ui: failed to start: {e}")),
        }
    }

    pub fn request_quit(&self) {
        match self.quitter.get() {
            Some(q) => q(),
            None => self.shutdown_and_exit(),
        }
    }

    /// Tell the window to close, save, fade out, exit.
    pub fn shutdown_and_exit(&self) -> ! {
        self.broadcast(&Event::Quit);
        for (_, c) in self.clients.lock().unwrap().iter() {
            let _ = c.shutdown(Shutdown::Both);
        }
        self.save_now();
        self.audio.shutdown();
        std::process::exit(0)
    }
}

fn all_presets(s: &Settings) -> Vec<Preset> {
    let mut v = params::builtins();
    v.extend(s.user_presets.iter().cloned());
    v
}

fn send(w: &mut TcpStream, ev: &Event) -> std::io::Result<()> {
    let mut line = serde_json::to_string(ev).map_err(std::io::Error::other)?;
    line.push('\n');
    w.write_all(line.as_bytes())
}

fn unique_suffix() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("{:x}", t.as_millis())
}

#[allow(dead_code)]
fn _assert_params_send(_: Params) {}
