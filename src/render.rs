//! Offline rendering to a WAV file: `noizu --render <preset-id> <out.wav> [seconds]`.
//! Handy for testing the synth without a sound card and for comparing presets.

use crate::{dsp::Synth, params};
use std::io::{self, Write};

pub fn render_wav(preset: &str, path: &str, seconds: f64) -> io::Result<()> {
    let p = params::builtins()
        .into_iter()
        .find(|p| p.id == preset)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("unknown preset '{preset}'")))?;
    let sr = 48000u32;
    let frames = (seconds * sr as f64) as usize;
    let mut synth = Synth::new(sr as f64, &p.params);
    synth.set_gain(1.0);
    synth.snap_gain();
    let mut buf = vec![0f32; frames * 2];
    synth.process(&mut buf, 2);

    let mut f = io::BufWriter::new(std::fs::File::create(path)?);
    let data_len = (buf.len() * 2) as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&sr.to_le_bytes())?;
    f.write_all(&(sr * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_len.to_le_bytes())?;
    for x in buf {
        f.write_all(&((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())?;
    }
    f.flush()
}
