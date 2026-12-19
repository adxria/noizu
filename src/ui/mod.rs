//! The settings window. A separate process that the tray engine launches on
//! demand; closing it frees everything (GPU context included) while the
//! sound keeps playing.
//!
//! egui only repaints on input or when the engine sends new state, so an
//! idle open window costs ~0 % CPU as well.

mod widgets;

use crate::params::{self, Knob, Params};
use crate::protocol::{Cmd, Event, State};
use crate::theme;
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use widgets::*;

pub const WIN_W: f32 = 880.0;
pub const WIN_H: f32 = 716.0;

#[derive(Default)]
struct Inbox {
    state: Option<State>,
    connected: bool,
    focus: bool,
    quit: bool,
}

pub fn run(port: u16) -> eframe::Result {
    let icon = crate::art::app_icon(64);
    let icon = egui::IconData { rgba: crate::art::to_straight_rgba(&icon), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ノイズ  noizu")
            .with_app_id("noizu")
            .with_inner_size([WIN_W, WIN_H])
            .with_min_inner_size([780.0, 700.0])
            .with_icon(icon),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("noizu", options, Box::new(move |cc| Ok(Box::new(App::new(cc, port)))))
}

struct App {
    tx: Option<TcpStream>,
    inbox: Arc<Mutex<Inbox>>,
    st: Option<State>,
    /// Local, optimistic copies of what the user is editing.
    params: Params,
    volume: f32,
    last_edit: Instant,
    drag: Option<(DragTarget, f32)>,
    naming: Option<String>,
    help: Option<(String, String)>,
    curve: CurveCache,
    port: u16,
    last_connect_try: Instant,
    /// NOIZU_DEBUG: count frames, to verify the window really idles.
    frames: Option<(u64, Instant)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DragTarget {
    Knob(Knob),
    Volume,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, port: u16) -> Self {
        setup_fonts(&cc.egui_ctx);
        setup_style(&cc.egui_ctx);
        #[cfg(windows)]
        dark_title_bar(cc);
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let mut app = Self {
            tx: None,
            inbox,
            st: None,
            params: Params::default(),
            volume: 0.35,
            last_edit: Instant::now() - Duration::from_secs(10),
            drag: None,
            naming: None,
            help: None,
            curve: CurveCache::default(),
            port,
            last_connect_try: Instant::now(),
            frames: std::env::var_os("NOIZU_DEBUG").map(|_| (0, Instant::now())),
        };
        app.connect(&cc.egui_ctx);
        app
    }

    fn connect(&mut self, ctx: &egui::Context) {
        self.last_connect_try = Instant::now();
        let Ok(stream) = TcpStream::connect(("127.0.0.1", self.port)) else { return };
        let _ = stream.set_nodelay(true);
        let Ok(reader) = stream.try_clone() else { return };
        self.tx = Some(stream);
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            inbox.lock().unwrap().connected = true;
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                let Ok(ev) = serde_json::from_str::<Event>(&line) else { continue };
                let mut ib = inbox.lock().unwrap();
                match ev {
                    Event::State(s) => ib.state = Some(s),
                    Event::Focus => ib.focus = true,
                    Event::Quit => ib.quit = true,
                    Event::Hello { .. } => {}
                }
                drop(ib);
                ctx.request_repaint();
            }
            inbox.lock().unwrap().connected = false;
            ctx.request_repaint();
        });
    }

    fn send(&mut self, cmd: Cmd) {
        if let Some(tx) = &mut self.tx {
            let mut line = serde_json::to_string(&cmd).unwrap();
            line.push('\n');
            if tx.write_all(line.as_bytes()).is_err() {
                self.tx = None;
            }
        }
    }

    fn set_params(&mut self, p: Params) {
        if p != self.params {
            self.params = p;
            self.last_edit = Instant::now();
            self.send(Cmd::SetParams { params: p });
        }
    }

    fn set_volume(&mut self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        if (v - self.volume).abs() > 1e-4 {
            self.volume = v;
            self.last_edit = Instant::now();
            self.send(Cmd::SetVolume { volume: v });
        }
    }

    fn pull_inbox(&mut self, ctx: &egui::Context) -> bool {
        let mut ib = self.inbox.lock().unwrap();
        if ib.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if std::mem::take(&mut ib.focus) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let connected = ib.connected;
        if let Some(s) = ib.state.take() {
            // While the user is mid-gesture, keep their local values so echoes
            // of slightly older states don't make controls jitter.
            let editing = self.drag.is_some() || self.last_edit.elapsed() < Duration::from_millis(350);
            if !editing {
                self.params = s.params;
                self.volume = s.volume;
            }
            self.st = Some(s);
        }
        connected
    }

    fn current_preset(&self) -> Option<&params::Preset> {
        let st = self.st.as_ref()?;
        let id = st.preset_id.as_ref()?;
        st.presets.iter().find(|p| &p.id == id)
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        let c = theme::BG;
        [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some((n, t)) = &mut self.frames {
            *n += 1;
            if t.elapsed() > Duration::from_secs(5) {
                crate::log::line(format!("ui: {n} frames in the last 5 s"));
                *n = 0;
                *t = Instant::now();
            }
        }
        let connected = self.pull_inbox(&ctx);
        self.help = None;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, c(theme::BG));

        if !connected || self.st.is_none() {
            self.disconnected(ui, full, connected);
            return;
        }

        // Space toggles play/pause (unless typing a preset name).
        if self.naming.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.send(Cmd::TogglePlaying);
        }

        let accent = theme::accent(self.params.slope);
        let m = 24.0;
        let inner = full.shrink2(Vec2::new(m, 0.0));
        let mut y = full.top() + 18.0;

        // ── header ──
        let header = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), 52.0));
        self.header(ui, header, accent);
        y = header.bottom() + 14.0;

        // ── spectrum ──
        let spec = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), 214.0));
        self.spectrum(ui, spec, accent);
        y = spec.bottom() + 20.0;

        // ── presets ──
        let footer_h = 70.0;
        let knobs_h = 128.0;
        let presets_h = (full.bottom() - 18.0 - footer_h - 18.0 - knobs_h - 20.0 - y).max(80.0);
        let pr = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), presets_h));
        self.presets(ui, pr);
        y = pr.bottom() + 20.0;

        // ── knobs ──
        let kr = Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), knobs_h));
        self.knobs(ui, kr, accent);

        // ── footer / explanations ──
        let fr = Rect::from_min_size(
            Pos2::new(inner.left(), full.bottom() - 18.0 - footer_h),
            Vec2::new(inner.width(), footer_h),
        );
        self.footer(ui, fr);

        if self.drag.is_some() && !ctx.input(|i| i.pointer.any_down()) {
            self.drag = None;
        }
    }
}

// ─────────────────────────────── sections ─────────────────────────────────

impl App {
    fn disconnected(&mut self, ui: &mut egui::Ui, full: Rect, connected: bool) {
        let p = ui.painter();
        p.text(
            full.center() - Vec2::new(0.0, 40.0),
            Align2::CENTER_CENTER,
            "ノイズ",
            FontId::new(40.0, jp()),
            c(theme::TEXT),
        );
        p.text(
            full.center() + Vec2::new(0.0, 6.0),
            Align2::CENTER_CENTER,
            "The noizu engine isn't running.",
            FontId::new(15.0, FontFamily::Proportional),
            c(theme::DIM),
        );
        let br = Rect::from_center_size(full.center() + Vec2::new(0.0, 52.0), Vec2::new(150.0, 36.0));
        let r = ui.interact(br, ui.scope_id().with("start"), Sense::click());
        let fill = if r.hovered() { theme::PANEL_HI } else { theme::PANEL };
        ui.painter().rect_filled(br, 10.0, c(fill));
        ui.painter().rect_stroke(br, 10.0, Stroke::new(1.0, c(theme::LINE)), StrokeKind::Inside);
        ui.painter().text(
            br.center(),
            Align2::CENTER_CENTER,
            "Start noizu",
            FontId::new(14.0, semibold()),
            c(theme::TEXT),
        );
        if r.clicked() {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--background").spawn();
            }
            self.last_connect_try = Instant::now() - Duration::from_secs(5);
        }
        if !connected && self.last_connect_try.elapsed() > Duration::from_millis(700) {
            let ctx = ui.ctx().clone();
            self.connect(&ctx);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(800));
    }

    fn header(&mut self, ui: &mut egui::Ui, r: Rect, accent: theme::Rgb) {
        let p = ui.painter().clone();
        // wordmark
        let g = p.layout_no_wrap("ノイズ".into(), FontId::new(30.0, jp()), c(theme::TEXT));
        let wm_pos = Pos2::new(r.left(), r.center().y - g.size().y / 2.0);
        let wm_w = g.size().x;
        p.galley(wm_pos, g, c(theme::TEXT));
        p.text(
            Pos2::new(r.left() + wm_w + 10.0, r.center().y + 7.0),
            Align2::LEFT_BOTTOM,
            "noizu",
            FontId::new(14.0, FontFamily::Proportional),
            c(theme::DIM),
        );

        let st = self.st.clone().unwrap();
        // play button (far right)
        let pr = Rect::from_center_size(Pos2::new(r.right() - 24.0, r.center().y), Vec2::splat(46.0));
        let resp = ui.interact(pr, ui.scope_id().with("play"), Sense::click());
        if resp.clicked() {
            self.send(Cmd::TogglePlaying);
        }
        if resp.hovered() {
            self.help = Some((
                "Play / pause".into(),
                "Also: Space in this window, middle-click the tray icon, or the button in the tray flyout.".into(),
            ));
        }
        play_button(&p, pr, st.playing, accent, resp.hovered());

        // volume
        let vr = Rect::from_min_max(
            Pos2::new(pr.left() - 300.0, r.center().y - 14.0),
            Pos2::new(pr.left() - 70.0, r.center().y + 14.0),
        );
        let resp = ui.interact(vr, ui.scope_id().with("volume"), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            self.help = Some((
                "Volume".into(),
                "Drag, click or scroll. The same slider lives in the tray: left-click the noizu icon. Levels are loudness-matched, so switching presets won't jump in volume.".into(),
            ));
            let s = ui.input(|i| i.smooth_scroll_delta.y + i.smooth_scroll_delta.x);
            if s != 0.0 {
                self.set_volume(self.volume + s / 1500.0);
            }
        }
        if let Some(pos) = resp.interact_pointer_pos()
            && resp.is_pointer_button_down_on()
        {
            self.drag = Some((DragTarget::Volume, 0.0));
            self.set_volume((pos.x - vr.left()) / vr.width());
        }
        hslider(&p, vr, self.volume, accent, resp.hovered() || resp.dragged());
        p.text(
            Pos2::new(pr.left() - 56.0, r.center().y),
            Align2::LEFT_CENTER,
            format!("{}%", (self.volume * 100.0).round()),
            FontId::new(15.0, semibold()),
            c(theme::TEXT),
        );
        // speaker glyph
        speaker_glyph(&p, Pos2::new(vr.left() - 22.0, r.center().y), self.volume);
    }

    fn spectrum(&mut self, ui: &mut egui::Ui, r: Rect, accent: theme::Rgb) {
        let p = ui.painter().clone();
        p.rect_filled(r, 16.0, c(theme::PANEL));
        p.rect_stroke(r, 16.0, Stroke::new(1.0, c(theme::LINE)), StrokeKind::Inside);

        // title: preset name, edited state, summary
        let (name, note) = match self.current_preset() {
            Some(pr) => (pr.name.clone(), pr.note.clone()),
            None => ("Custom".to_string(), String::new()),
        };
        let modified = self.st.as_ref().map(|s| s.modified).unwrap_or(false);
        let tp = Pos2::new(r.left() + 18.0, r.top() + 16.0);
        let g = p.layout_no_wrap(name, FontId::new(18.0, semibold()), c(theme::TEXT));
        let name_w = g.size().x;
        p.galley(tp, g, c(theme::TEXT));
        let mut x = tp.x + name_w + 10.0;
        if modified {
            let chip = Rect::from_min_size(Pos2::new(x, tp.y + 1.0), Vec2::new(64.0, 22.0));
            let resp = ui.interact(chip, ui.scope_id().with("revert"), Sense::click());
            p.rect_filled(chip, 11.0, c(if resp.hovered() { theme::LINE } else { theme::PANEL_HI }));
            p.text(
                chip.center(),
                Align2::CENTER_CENTER,
                "Revert",
                FontId::new(12.0, FontFamily::Proportional),
                c(theme::DIM),
            );
            if resp.clicked() {
                self.send(Cmd::RevertPreset);
                self.last_edit = Instant::now() - Duration::from_secs(10);
            }
            if resp.hovered() {
                self.help = Some(("Edited".into(), "You've changed this preset's knobs. Revert goes back to the saved version; + Save keeps your version as a new preset.".into()));
            }
            x = chip.right() + 10.0;
        }
        if !note.is_empty() {
            p.text(
                Pos2::new(x, tp.y + 12.0),
                Align2::LEFT_CENTER,
                note,
                FontId::new(12.5, FontFamily::Proportional),
                c(theme::FAINT),
            );
        }
        p.text(
            Pos2::new(r.right() - 18.0, tp.y + 12.0),
            Align2::RIGHT_CENTER,
            self.params.summary(),
            FontId::new(12.5, FontFamily::Proportional),
            c(theme::DIM),
        );

        let plot = Rect::from_min_max(
            Pos2::new(r.left() + 18.0, r.top() + 54.0),
            Pos2::new(r.right() - 18.0, r.bottom() - 30.0),
        );
        let curve = self.curve.get(&self.params);
        let plot_info = draw_plot(&p, plot, curve, accent);

        // draggable filter handles on the curve
        let handles = [(Knob::LowCut, "LOW CUT"), (Knob::Warmth, "WARMTH"), (Knob::HighCut, "HIGH CUT")];
        let mut new_params = self.params;
        for (k, label) in handles {
            let f = self.params.get(k);
            let off = f >= Params::OFF_HZ - 1.0;
            // A bypassed Warmth would sit under the High cut handle at 20 kHz.
            if off && k == Knob::Warmth {
                continue;
            }
            let hp = plot_info.point_at(f as f64, curve);
            let hit = Rect::from_center_size(hp, Vec2::splat(22.0));
            let resp = ui.interact(hit, ui.scope_id().with(("handle", label)), Sense::drag());
            let active = resp.hovered() || resp.dragged();
            if active {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                let spec = k.spec();
                self.help = Some((
                    format!("{} · {}", spec.label, k.format(f)),
                    format!("{}  Drag the handle sideways, or use the knob below.", spec.help),
                ));
            }
            if resp.dragged()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let hz = plot_info.freq_at(pos.x) as f32;
                new_params.set(k, hz);
                self.drag = Some((DragTarget::Knob(k), 0.0));
            }
            filter_handle(&p, hp, label, accent, active, off);
        }
        self.set_params(new_params);
    }

    fn presets(&mut self, ui: &mut egui::Ui, r: Rect) {
        let p = ui.painter().clone();
        section_label(&p, r.left_top(), "PRESETS");
        let st = self.st.clone().unwrap();
        let area = Rect::from_min_max(Pos2::new(r.left(), r.top() + 22.0), r.max);
        let cols = 6usize;
        let gap = 10.0;
        let cw = (area.width() - gap * (cols as f32 - 1.0)) / cols as f32;
        let ch = 52.0;
        let mut del: Option<String> = None;
        let mut load: Option<String> = None;
        let mut start_naming = false;

        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let origin = ui.cursor().min;
                let n = st.presets.len() + 1;
                let rows = n.div_ceil(cols);
                let (_, _) = ui.allocate_exact_size(Vec2::new(area.width() - 2.0, rows as f32 * (ch + gap) - gap), Sense::hover());
                let p = ui.painter();
                for i in 0..n {
                    let (row, col) = (i / cols, i % cols);
                    let cr = Rect::from_min_size(origin + Vec2::new(col as f32 * (cw + gap), row as f32 * (ch + gap)), Vec2::new(cw, ch));
                    if i == st.presets.len() {
                        // "+ Save" card
                        let resp = ui.interact(cr, ui.scope_id().with("save-card"), Sense::click());
                        save_card(p, cr, resp.hovered());
                        if resp.clicked() {
                            start_naming = true;
                        }
                        if resp.hovered() {
                            self.help = Some(("Save preset".into(), "Keep the current sound as your own preset. Saving with an existing name updates that preset.".into()));
                        }
                        continue;
                    }
                    let pr = &st.presets[i];
                    let selected = st.preset_id.as_deref() == Some(pr.id.as_str());
                    let resp = ui.interact(cr, ui.scope_id().with(("preset", &pr.id)), Sense::click());
                    let x_rect = Rect::from_center_size(Pos2::new(cr.right() - 12.0, cr.top() + 12.0), Vec2::splat(16.0));
                    let over_x = !pr.builtin && resp.hovered() && ui.input(|i| i.pointer.hover_pos()).map(|h| x_rect.contains(h)).unwrap_or(false);
                    preset_card(p, cr, pr, selected, resp.hovered(), over_x);
                    if resp.clicked() {
                        if over_x {
                            del = Some(pr.id.clone());
                        } else {
                            load = Some(pr.id.clone());
                        }
                    }
                    if resp.hovered() {
                        self.help = Some((pr.name.clone(), format!("{} — {}", pr.note, pr.params.summary())));
                    }
                }
            });
        });
        if let Some(id) = load {
            self.last_edit = Instant::now() - Duration::from_secs(10);
            self.send(Cmd::LoadPreset { id });
        }
        if let Some(id) = del {
            self.send(Cmd::DeletePreset { id });
        }
        if start_naming {
            let suggestion = self.current_preset().filter(|p| !p.builtin).map(|p| p.name.clone()).unwrap_or_default();
            self.naming = Some(suggestion);
        }
    }

    fn knobs(&mut self, ui: &mut egui::Ui, r: Rect, accent: theme::Rgb) {
        let p = ui.painter().clone();
        let groups: [(&str, &[Knob]); 3] = [
            ("COLOUR", &[Knob::Slope, Knob::Warmth]),
            ("FILTER", &[Knob::LowCut, Knob::HighCut, Knob::Steepness]),
            ("SPACE & MOTION", &[Knob::Width, Knob::Motion, Knob::Rate]),
        ];
        let group_gap = 28.0;
        let cell = (r.width() - group_gap * 2.0) / 8.0;
        let mut x = r.left();
        let mut new_params = self.params;
        let reference = self.current_preset().map(|p| p.params);
        for (label, knobs) in groups {
            let gw = cell * knobs.len() as f32;
            section_label(&p, Pos2::new(x, r.top()), label);
            p.line_segment(
                [Pos2::new(x + label.len() as f32 * 7.4 + 12.0, r.top() + 7.0), Pos2::new(x + gw - 8.0, r.top() + 7.0)],
                Stroke::new(1.0, c(theme::LINE)),
            );
            for (i, &k) in knobs.iter().enumerate() {
                let kr = Rect::from_min_size(
                    Pos2::new(x + i as f32 * cell, r.top() + 22.0),
                    Vec2::new(cell, r.height() - 22.0),
                );
                let spec = k.spec();
                let v = self.params.get(k);
                let dial = Rect::from_center_size(Pos2::new(kr.center().x, kr.top() + 38.0), Vec2::splat(58.0));
                let resp =
                    ui.interact(dial.expand(6.0), ui.scope_id().with(("knob", k as u8)), Sense::click_and_drag());
                let dim = matches!(k, Knob::Steepness) && self.params.high_cut >= Params::OFF_HZ - 1.0
                    || matches!(k, Knob::Rate) && self.params.motion <= 0.001;
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    self.help = Some((format!("{} · {}", spec.label, k.format(v)), spec.help.to_string()));
                }
                // drag: accumulate in normalised space so stepped knobs still move smoothly
                if resp.drag_started() {
                    self.drag = Some((DragTarget::Knob(k), spec.normalise(v)));
                }
                if resp.dragged() {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let dy = resp.drag_delta().y;
                    if let Some((DragTarget::Knob(dk), acc)) = &mut self.drag
                        && *dk == k
                    {
                        *acc = (*acc - dy / if fine { 1000.0 } else { 220.0 }).clamp(0.0, 1.0);
                        new_params.set(k, spec.denormalise(*acc));
                    }
                }
                if resp.hovered() {
                    let s = ui.input(|i| i.smooth_scroll_delta.y);
                    if s != 0.0 {
                        let step =
                            if spec.step > 0.0 { spec.step / (spec.max - spec.min) * s.signum() } else { s / 900.0 };
                        new_params.set(k, spec.denormalise(spec.normalise(v) + step));
                    }
                }
                if resp.double_clicked() {
                    let back = reference.map(|p| p.get(k)).unwrap_or(spec.default);
                    new_params.set(k, back);
                }
                knob(&p, dial, k, spec.normalise(v), accent, resp.hovered() || resp.dragged(), dim);
                p.text(
                    Pos2::new(kr.center().x, dial.bottom() + 14.0),
                    Align2::CENTER_CENTER,
                    spec.label,
                    FontId::new(13.0, semibold()),
                    c(if dim { theme::FAINT } else { theme::TEXT }),
                );
                p.text(
                    Pos2::new(kr.center().x, dial.bottom() + 31.0),
                    Align2::CENTER_CENTER,
                    k.format(v),
                    FontId::new(12.0, FontFamily::Proportional),
                    c(theme::DIM),
                );
            }
            x += gw + group_gap;
        }
        self.set_params(new_params);
    }

    fn footer(&mut self, ui: &mut egui::Ui, r: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(r, 14.0, c(theme::PANEL));

        // naming a new preset replaces the help text
        if let Some(mut name) = self.naming.take() {
            p.text(
                Pos2::new(r.left() + 18.0, r.center().y),
                Align2::LEFT_CENTER,
                "Preset name",
                FontId::new(13.0, semibold()),
                c(theme::TEXT),
            );
            let er = Rect::from_min_size(Pos2::new(r.left() + 120.0, r.center().y - 15.0), Vec2::new(300.0, 30.0));
            let resp = ui.put(
                er,
                egui::TextEdit::singleline(&mut name)
                    .hint_text("e.g. Late night")
                    .font(FontId::new(14.0, FontFamily::Proportional))
                    .char_limit(40)
                    .margin(Vec2::new(10.0, 6.0)),
            );
            if !resp.has_focus() && !resp.lost_focus() {
                resp.request_focus();
            }
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let save = text_button(
                ui,
                Rect::from_min_size(Pos2::new(er.right() + 10.0, er.top()), Vec2::new(70.0, 30.0)),
                "Save",
                true,
            );
            let cancel = text_button(
                ui,
                Rect::from_min_size(Pos2::new(er.right() + 88.0, er.top()), Vec2::new(76.0, 30.0)),
                "Cancel",
                false,
            );
            if (save || enter) && !name.trim().is_empty() {
                self.send(Cmd::SavePreset { name });
            } else if !(cancel || esc) {
                self.naming = Some(name);
            }
            return;
        }

        let audio_ok = self.st.as_ref().map(|s| s.audio_ok).unwrap_or(true);
        let (title, body) = self.help.clone().unwrap_or_else(|| {
            if !audio_ok {
                return (
                    "No audio output".into(),
                    "noizu couldn't open a sound device. Plug in headphones or speakers (or pick a default device in Windows) and it will start by itself.".into(),
                );
            }
            (
                "Tip".into(),
                "Hover any control to learn what it does. Knobs: drag up/down (Shift = fine), scroll, double-click to reset. Closing this window keeps noizu playing in the tray.".into(),
            )
        });
        let text_w = r.width() - 230.0;
        let mut job = egui::text::LayoutJob::default();
        job.append(
            &format!("{title}   "),
            0.0,
            egui::TextFormat::simple(FontId::new(13.0, semibold()), c(theme::TEXT)),
        );
        job.append(&body, 0.0, egui::TextFormat::simple(FontId::new(13.0, FontFamily::Proportional), c(theme::DIM)));
        job.wrap.max_width = text_w;
        job.wrap.max_rows = 3;
        let g = p.layout_job(job);
        p.galley(Pos2::new(r.left() + 18.0, r.center().y - g.size().y / 2.0), g, c(theme::DIM));

        // autostart toggle + quit
        let st = self.st.clone().unwrap();
        let tr = Rect::from_min_size(Pos2::new(r.right() - 200.0, r.center().y - 11.0), Vec2::new(180.0, 22.0));
        let resp = ui.interact(tr, ui.scope_id().with("autostart"), Sense::click());
        toggle(&p, tr, "Start with Windows", st.autostart, resp.hovered());
        if resp.clicked() {
            self.send(Cmd::SetAutostart { enabled: !st.autostart });
        }
        if resp.hovered() {
            self.help = Some(("Start with Windows".into(), "Launch noizu quietly into the tray when you sign in, resuming the sound you had. You can also turn this off in Task Manager → Startup apps.".into()));
        }
    }
}

fn text_button(ui: &mut egui::Ui, r: Rect, label: &str, primary: bool) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("btn", label)), Sense::click());
    let p = ui.painter();
    let fill = match (primary, resp.hovered()) {
        (true, false) => theme::TEXT,
        (true, true) => [0xff, 0xff, 0xff],
        (false, false) => theme::PANEL_HI,
        (false, true) => theme::LINE,
    };
    p.rect_filled(r, 8.0, c(fill));
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(13.0, semibold()),
        c(if primary { theme::BG } else { theme::TEXT }),
    );
    resp.clicked()
}

// ─────────────────────────────── setup ────────────────────────────────────

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}
pub fn jp() -> FontFamily {
    FontFamily::Name("jp".into())
}

fn setup_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions};
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("inter".into(), Arc::new(FontData::from_static(crate::fonts::INTER_REGULAR)));
    fonts.font_data.insert("inter-semibold".into(), Arc::new(FontData::from_static(crate::fonts::INTER_SEMIBOLD)));
    fonts.font_data.insert("noto-jp".into(), Arc::new(FontData::from_static(crate::fonts::NOTO_JP_NOIZU)));
    let prop = fonts.families.entry(FontFamily::Proportional).or_default();
    prop.insert(0, "inter".into());
    prop.push("noto-jp".into());
    let mut sb = vec!["inter-semibold".to_string(), "noto-jp".to_string()];
    sb.extend(fonts.families[&FontFamily::Proportional].iter().skip(1).cloned());
    fonts.families.insert(semibold(), sb);
    fonts.families.insert(jp(), vec!["noto-jp".into(), "inter-semibold".into()]);
    ctx.set_fonts(fonts);
}

fn setup_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = c(theme::BG);
        v.window_fill = c(theme::PANEL);
        v.extreme_bg_color = c(theme::BG);
        v.selection.bg_fill = Color32::from_rgba_unmultiplied(0xff, 0x7e, 0xb3, 90);
        v.selection.stroke = Stroke::new(1.0, c(theme::TEXT));
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, c(theme::LINE));
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, c(theme::DIM));
        v.widgets.active.bg_stroke = Stroke::new(1.0, c(theme::TEXT));
        v.text_cursor.stroke = Stroke::new(2.0, c(theme::TEXT));
        v.override_text_color = Some(c(theme::TEXT));
        s.spacing.scroll = egui::style::ScrollStyle::floating();
    });
}

#[cfg(windows)]
fn dark_title_bar(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let Ok(h) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(w) = h.as_raw() else { return };
    let hwnd = w.hwnd.get() as *mut core::ffi::c_void;
    unsafe {
        let on: i32 = 1;
        // DWMWA_USE_IMMERSIVE_DARK_MODE
        DwmSetWindowAttribute(hwnd, 20, (&on as *const i32).cast(), 4);
        // DWMWA_CAPTION_COLOR (Windows 11): blend the title bar into the window
        let b = theme::BG;
        let colorref: u32 = b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16;
        DwmSetWindowAttribute(hwnd, 35, (&colorref as *const u32).cast(), 4);
    }
}
