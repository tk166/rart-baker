//! 最小 WAV 读取（16/24/32-bit PCM 与 float32，单/双声道 → 下混单声道）。
//!
//! ⚠️ `[已知重复]` `rart-spatial/src/wav.rs` 里有一份读写更全的实现。
//! 两份并存是暂时的：正解是抽一个 `rart-audio-io` 小 crate，
//! 但 Baker 不该依赖运行时 app ⇒ 先各留一份，等第三个使用者出现再合并。

pub struct Wav { pub fs: f64, pub mono: Vec<f64>, pub channels: Vec<Vec<f64>> }

fn u32le(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o+1], b[o+2], b[o+3]]) }
fn u16le(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o+1]]) }

pub fn read_wav_mono(bytes: &[u8]) -> Result<Wav, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("不是 RIFF/WAVE".into())
    }
    let (mut pos, mut fmt, mut data) = (12usize, None, None);
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32le(bytes, pos + 4) as usize;
        let body = pos + 8;
        match id {
            b"fmt " if body + 16 <= bytes.len() => {
                fmt = Some((u16le(bytes, body) as u32, u16le(bytes, body + 2) as usize,
                            u32le(bytes, body + 4) as f64, u16le(bytes, body + 14) as usize));
            }
            b"data" => data = Some((body, len.min(bytes.len().saturating_sub(body)))),
            _ => {}
        }
        pos = body + len + (len & 1);
    }
    let (tag, ch, fs, bits) = fmt.ok_or("缺 fmt 块")?;
    let (off, len) = data.ok_or("缺 data 块")?;
    if ch == 0 { return Err("声道数 0".into()) }
    let bps = bits / 8;
    if bps == 0 { return Err("位深 0".into()) }
    let frames = len / (bps * ch);
    let mut channels: Vec<Vec<f64>> = vec![Vec::with_capacity(frames); ch];
    let mut mono = Vec::with_capacity(frames);
    for f in 0..frames {
        let mut acc = 0.0f64;
        for c in 0..ch {
            let o = off + (f * ch + c) * bps;
            let v = match (tag, bits) {
                (1, 16) => i16::from_le_bytes([bytes[o], bytes[o + 1]]) as f64 / 32768.0,
                (1, 24) => ((i32::from_le_bytes([bytes[o], bytes[o+1], bytes[o+2], 0])) >> 8) as f64 / 8_388_608.0,
                (1, 32) => i32::from_le_bytes([bytes[o], bytes[o+1], bytes[o+2], bytes[o+3]]) as f64 / 2_147_483_648.0,
                (3, 32) => f32::from_le_bytes([bytes[o], bytes[o+1], bytes[o+2], bytes[o+3]]) as f64,
                (t, b) => return Err(format!("不支持 tag={t} bits={b}")),
            };
            acc += v;
            channels[c].push(v);
        }
        mono.push(acc / ch as f64);
    }
    Ok(Wav { fs, mono, channels })
}
