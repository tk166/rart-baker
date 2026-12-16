//! WAV 读取适配：复用 [`rart_core::audio::wav`]（`PLAN22_6 Phase 3 / S1-C` 消除重复实现）。

pub struct Wav {
    pub fs: f64,
    pub mono: Vec<f64>,
    pub channels: Vec<Vec<f64>>,
}

pub fn read_wav_mono(bytes: &[u8]) -> Result<Wav, String> {
    let audio = rart_core::audio::wav::read_wav(bytes)?;
    Ok(Wav {
        fs: audio.fs,
        mono: audio.mono_f64(),
        channels: audio.channels_f64(),
    })
}
