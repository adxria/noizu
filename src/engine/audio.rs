//! Audio output. A small controller thread owns the cpal stream: it starts
//! the stream when there is something to play, stops it (after a fade) when
//! paused or muted, so a paused noizu uses no CPU at all and releases the
//! audio device, and follows the Windows default output device when it changes
//! (headphones plugged in, etc.).

use crate::dsp::{self, Synth};
use crate::params::Params;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

struct Shared {
    current: Mutex<Params>,
    /// New parameters for the audio callback (taken with try_lock, so the
    /// callback never blocks).
    mailbox: Mutex<Option<Params>>,
    gain: AtomicU32,
    silent: AtomicBool,
    failed: AtomicBool,
}

#[derive(Clone, Default)]
pub struct Status {
    pub ok: bool,
    pub device: Option<String>,
}

enum Msg {
    Run(bool),
    Shutdown(mpsc::Sender<()>),
}

pub struct Audio {
    tx: mpsc::Sender<Msg>,
    shared: Arc<Shared>,
    status: Arc<Mutex<Status>>,
}

impl Audio {
    pub fn start(params: Params, on_status: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            current: Mutex::new(params),
            mailbox: Mutex::new(None),
            gain: AtomicU32::new(0f32.to_bits()),
            silent: AtomicBool::new(true),
            failed: AtomicBool::new(false),
        });
        let status = Arc::new(Mutex::new(Status { ok: true, device: None }));
        let (tx, rx) = mpsc::channel();
        let (sh, st) = (shared.clone(), status.clone());
        std::thread::Builder::new()
            .name("noizu-audio-ctl".into())
            .spawn(move || controller(rx, sh, st, on_status))
            .expect("spawn audio controller");
        Self { tx, shared, status }
    }

    pub fn set(&self, params: &Params, volume: f32, playing: bool) {
        *self.shared.current.lock().unwrap() = *params;
        *self.shared.mailbox.lock().unwrap() = Some(*params);
        let gain = if playing { dsp::volume_to_gain(volume) as f32 } else { 0.0 };
        self.shared.gain.store(gain.to_bits(), Ordering::Relaxed);
        let _ = self.tx.send(Msg::Run(gain > 0.0));
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Fade out and close the device. Blocks for at most ~0.5 s.
    pub fn shutdown(&self) {
        self.shared.gain.store(0f32.to_bits(), Ordering::Relaxed);
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(Msg::Shutdown(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_millis(800));
        }
    }
}

fn controller(rx: mpsc::Receiver<Msg>, shared: Arc<Shared>, status: Arc<Mutex<Status>>, on_status: impl Fn()) {
    let host = cpal::default_host();
    let mut stream: Option<(cpal::Stream, Option<cpal::DeviceId>)> = None;
    let mut want = false;
    let mut last_error = String::new();
    let set_status = |s: Status| {
        let mut cur = status.lock().unwrap();
        let changed = cur.ok != s.ok || cur.device != s.device;
        *cur = s;
        drop(cur);
        if changed {
            on_status();
        }
    };

    loop {
        // Only wake up periodically while we're actually trying to play.
        let msg = if want || stream.is_some() {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            }
        };
        match msg {
            Some(Msg::Run(r)) => want = r,
            Some(Msg::Shutdown(ack)) => {
                if stream.is_some() {
                    wait_silent(&shared, 400);
                }
                drop(stream.take());
                let _ = ack.send(());
                return;
            }
            None => {}
        }
        // Coalesce a burst of updates (e.g. dragging the volume slider).
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Run(r) => want = r,
                Msg::Shutdown(ack) => {
                    drop(stream.take());
                    let _ = ack.send(());
                    return;
                }
            }
        }

        if want {
            let default_id = host.default_output_device().and_then(|d| d.id().ok());
            let rebuild = match &stream {
                None => true,
                Some((_, id)) => shared.failed.load(Ordering::Relaxed) || (default_id.is_some() && *id != default_id),
            };
            if rebuild {
                drop(stream.take());
                shared.failed.store(false, Ordering::Relaxed);
                match build(&host, &shared) {
                    Ok((s, id, name)) => {
                        crate::log::line(format!("audio: playing on '{name}'"));
                        last_error.clear();
                        stream = Some((s, id));
                        set_status(Status { ok: true, device: Some(name) });
                    }
                    Err(e) => {
                        // retried every 2 s; only log when the reason changes
                        if e != last_error {
                            crate::log::line(format!("audio: could not open output: {e}"));
                            last_error = e;
                        }
                        set_status(Status { ok: false, device: None });
                    }
                }
            }
        } else if stream.is_some() {
            wait_silent(&shared, 400);
            // A Run(true) may have arrived during the fade.
            let resumed = matches!(rx.try_recv(), Ok(Msg::Run(true)));
            if resumed {
                want = true;
            } else {
                drop(stream.take());
            }
        }
    }
}

fn wait_silent(shared: &Shared, max_ms: u64) {
    let t = Instant::now();
    while !shared.silent.load(Ordering::Relaxed) && t.elapsed() < Duration::from_millis(max_ms) {
        std::thread::sleep(Duration::from_millis(15));
    }
}

type Built = (cpal::Stream, Option<cpal::DeviceId>, String);

fn build(host: &cpal::Host, shared: &Arc<Shared>) -> Result<Built, String> {
    let device = host.default_output_device().ok_or("no output device")?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "Default output".into());
    let id = device.id().ok();
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.config();
    let stream = match format {
        cpal::SampleFormat::F32 => run::<f32>(&device, config, shared),
        cpal::SampleFormat::I16 => run::<i16>(&device, config, shared),
        cpal::SampleFormat::I32 => run::<i32>(&device, config, shared),
        cpal::SampleFormat::U16 => run::<u16>(&device, config, shared),
        other => return Err(format!("unsupported sample format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, id, name))
}

fn run<T>(device: &cpal::Device, config: cpal::StreamConfig, shared: &Arc<Shared>) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut synth = Synth::new(config.sample_rate as f64, &shared.current.lock().unwrap());
    let sh = shared.clone();
    let err_sh = shared.clone();
    let mut scratch: Vec<f32> = Vec::new();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                if let Ok(mut m) = sh.mailbox.try_lock()
                    && let Some(p) = m.take()
                {
                    synth.set_params(&p);
                }
                synth.set_gain(f32::from_bits(sh.gain.load(Ordering::Relaxed)) as f64);
                if scratch.len() < data.len() {
                    scratch.resize(data.len(), 0.0);
                }
                let buf = &mut scratch[..data.len()];
                synth.process(buf, channels);
                for (o, &x) in data.iter_mut().zip(buf.iter()) {
                    *o = T::from_sample(x);
                }
                sh.silent.store(synth.is_silent(), Ordering::Relaxed);
            },
            move |e| {
                crate::log::line(format!("audio: stream error: {e}"));
                err_sh.failed.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| e.to_string())
}
