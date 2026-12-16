//! **ISO 3382-1 评估**：按标准定义逐倍频程给出参数，并按 BRAS 的做法做多测点统计。
//!
//! # 依据（见 `261204-space-audio/doc/EVAL01_验收标准与文献依据_BRAS与ISO3382.md`）
//!
//! ISO 3382-1:2009 定义的八项参数：`T20`、`T30`、`EDT`、`C50`、`C80`、`D50`、`Ts`、`G`。
//! ⛔ **标准里没有 "T60"**——我们以前一直把 T30 叫成 T60。
//!
//! # 本模块与旧代码的区别（都是"按标准"的具体体现）
//!
//! | 项 | 旧做法 | 现在 |
//! |---|---|---|
//! | 频带 | 6 个倍频程（125…4000）| 标准范围 **63…4000 Hz**（63 可选，这里默认带上）|
//! | 统计 | 单点 | **多测点均值 + 空间标准差**（BRAS 的公开验证报告就是这个做法）|
//! | 电平 | "相对 125 Hz 的倾斜"（非标准量）| **`G`（相对自由场 10 m）**，未标定时明确标"相对值" |
//! | 命名 | T60 | **T30**（−5…−35 dB，`60·Δt/30`）|
//!
//! # `G` 的标定（必须诚实标注）
//!
//! `G = 10·log10(p²/p²₁₀ₘ)` 需要测量时的**声源标定**（BRAS 数据集里给了校准信息）。
//! 没有标定时本模块给 **`G_rel`**（相对本场第 1 带），并在报告里写明——
//! 拿相对量当绝对 `G` 与文献比，是最常见的错误之一。

use rart_core::metrics as m;

/// 标准倍频程中心（ISO 3382-1 的有效范围；63 Hz 按标准为可选）。
pub const BANDS: [f64; 7] = [63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];

/// **1/3 倍频程中心，80 Hz … 16 kHz**——与 BRAS 官方 `Evaluation_CR*.txt` 的频带完全一致。
///
/// `[为什么必须单独列]` 官方 txt 是 1/3 倍频程（`bandsPerOctave = 3`、
/// `frequencyRange = [80 16000]`，见 `calculateRoomAcousticParameters.m`）。
/// 用 1 倍频程去比会同时错在带宽与中心频率上，Δ 里分不清是"我们算错"还是"口径不同"。
pub const BANDS_THIRD: [f64; 24] = [
    80.0, 100.0, 125.0, 155.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0,
    1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6350.0, 8000.0, 10000.0,
    12500.0, 16000.0,
];

/// 单个测点、单个频段的标准参数。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct BandParams {
    pub band_hz: f64,
    /// T30（−5…−35 dB，按 60 dB 外推）
    pub t30_s: f64,
    /// T20（−5…−25 dB）
    pub t20_s: f64,
    /// EDT（0…−10 dB）
    pub edt_s: f64,
    pub c50_db: f64,
    pub c80_db: f64,
    pub d50: f64,
    pub ts_ms: f64,
    /// 声强级。`calibrated = false` 时它是**相对值**（相对本场 63 Hz 带）。
    pub g_db: f64,
}

/// 一个测点（一对源-接收）的全套参数。
#[derive(Debug, Clone, serde::Serialize)]
pub struct PointParams {
    pub name: String,
    pub bands: Vec<BandParams>,
}

/// 统计结果：均值与**空间标准差**（标准差才是"仿真与实测是否相符"的判据所在）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct BandStat {
    pub band_hz: f64,
    pub mean: BandParams,
    pub std: BandParams,
    pub n: usize,
}

/// 从一条 IR 算一个测点的全套参数。
///
/// `fs` 采样率；`calib` 若为 `None`，`G` 为相对值（明确标注，不假装是绝对值）。
pub fn point_from_ir(name: &str, ir: &[f64], fs: f64) -> PointParams {
    point_from_ir_bands(name, ir, fs, &BANDS, 1.0)
}

/// 与 [`point_from_ir`] 相同，但**频带与分数带宽可指定**（如 1/3 倍频程对 BRAS）。
///
/// `fraction = 1.0` 是倍频程，`1.0/3.0` 是 1/3 倍频程（`Q = 1/(2·sinh(ln2/2·BW))`）。
pub fn point_from_ir_bands(name: &str, ir: &[f64], fs: f64, band_list: &[f64], fraction: f64) -> PointParams {
    // ⚠️ **对齐直达声起点**：ISO 的 50/80 ms 时间窗从直达到达时刻算。
    // 大空间里这个时延可达 50 ms 以上，不对齐会让 C80/D50 彻底错（见 `metrics::direct_onset`）。
    let onset = m::direct_onset(ir, fs);
    let bands = band_list.iter().map(|&fc| {
        // ⚠️ 逐带在该带**滤波后的 IR** 上算（不能在全带上算完再拆，两者结果不同）
        // ⚠️ **零相位**：因果滤波的拖尾会冒充房间衰减（实测两端偏 +20~33 %，中频仅 1–2 %）
        let xf = m::fractional_octave_filter_zero_phase(ir, fs, fc, fraction);
        // EDC 类用未截断信号（与时间原点无关，且截断会削掉低频直达声）；
        // 窗口类用对齐到直达声的信号（ISO 的 50/80 ms 从直达算）。
        let x = if onset < xf.len() { &xf[onset..] } else { &xf[..0] };
        BandParams {
            band_hz: fc,
            t30_s: m::t30(&xf, fs),
            t20_s: m::t20(&xf, fs),
            edt_s: m::edt(&xf, fs),
            c50_db: m::c50(&x, fs),
            c80_db: m::c80(&x, fs),
            d50: m::d50(&x, fs),
            ts_ms: m::centre_time(&x, fs) * 1e3,
            // `G`：能量口径。相对值 = 相对 63 Hz 带（标定后才是绝对 G）
            g_db: 10.0 * energy(&xf).max(1e-30).log10(),
        }
    }).collect::<Vec<_>>();
    // 归一到首带 ⇒ G_rel；标注见报告头（空 band_list 时不 panic）
    let g0 = bands.first().map(|b| b.g_db).unwrap_or(0.0);
    let bands = bands.into_iter().map(|mut b| { b.g_db -= g0; b }).collect();
    PointParams { name: name.to_string(), bands }
}

/// 从**逐带 IR**（每带一条独立 IR，已含该带系数）直接算参数。
///
/// 用于自由场/板阵列类仿真（`rart-baker sim-rs` 输出 6 声道，第 i 声道 = 第 i 带）。
/// ⚠️ 与实测侧的口径差：实测是先宽带再逐带滤波，这里是逐带合成 —— GA 的常规做法，
/// 对脉冲序列的时域参数影响可忽略，但不是数学等价（见 `omni.rs` 文档）。
pub fn point_from_band_irs(name: &str, band_irs: &[Vec<f64>], fs: f64) -> PointParams {
    point_from_band_irs_with(name, band_irs, fs, &crate::DEFAULT_BANDS_HZ)
}

/// 逐带 IR 版本，**频带中心显式给出**。
///
/// ⚠️ `[踩过 2026-12-12]` 原来这里按 [`BANDS`]（**63 Hz 起 7 个**）贴标签，
/// 而 `sim-rs` 输出的是 **125 Hz 起 6 个** ⇒ 每条指标都**错一格**
/// （125 Hz 的数被记成 63 Hz，4000 Hz 的数丢了）。频带必须由调用方给。
pub fn point_from_band_irs_with(name: &str, band_irs: &[Vec<f64>], fs: f64, band_list: &[f64]) -> PointParams {
    // ⚠️ **对齐直达声起点**（ISO 的时间窗从直达算，不是从第 0 样本算）。
    // 逐带 IR 没有"宽带信号"，用各带之和当宽带等价物。
    let n_max = band_irs.iter().map(|b| b.len()).max().unwrap_or(0);
    let mut sum = vec![0.0f64; n_max];
    for b in band_irs { for (k, v) in b.iter().enumerate() { sum[k] += v } }
    let onset = m::direct_onset(&sum, fs);
    let bands = band_list.iter().enumerate().map(|(i, &fc)| {
        let x = band_irs.get(i).map(|v| v.as_slice()).unwrap_or(&[]);
        // 与 `point_from_ir_bands` 严格同口径：EDC 类用未截断信号，50/80 ms 窗口类对齐直达声起点 `onset`。
        let tail = if onset < x.len() { &x[onset..] } else { &x[..0] };
        BandParams {
            band_hz: fc,
            t30_s: if x.is_empty() { f64::NAN } else { m::t30(x, fs) },
            t20_s: if x.is_empty() { f64::NAN } else { m::t20(x, fs) },
            edt_s: if x.is_empty() { f64::NAN } else { m::edt(x, fs) },
            c50_db: if tail.is_empty() { f64::NAN } else { m::c50(tail, fs) },
            c80_db: if tail.is_empty() { f64::NAN } else { m::c80(tail, fs) },
            d50: if tail.is_empty() { f64::NAN } else { m::d50(tail, fs) },
            ts_ms: if tail.is_empty() { f64::NAN } else { m::centre_time(tail, fs) * 1e3 },
            g_db: if x.is_empty() { 0.0 } else { 10.0 * energy(x).max(1e-30).log10() },
        }
    }).collect();
    PointParams { name: name.to_string(), bands }
}

fn energy(x: &[f64]) -> f64 { x.iter().map(|v| v * v).sum() }

/// 多测点聚合：均值 + 空间标准差（BRAS / 商业验证报告的统计口径）。
pub fn aggregate(points: &[PointParams]) -> Vec<BandStat> {
    let n = points.len();
    if n == 0 { return Vec::new() }
    let nb = points.iter().map(|p| p.bands.len()).min().unwrap_or(0);
    (0..nb).map(|b| {
        let pick = |f: fn(&BandParams) -> f64| -> Vec<f64> {
            points.iter().map(|p| f(&p.bands[b])).collect()
        };
        let stat = |vals: &[f64]| -> (f64, f64) {
            let ok: Vec<f64> = vals.iter().copied().filter(|v| v.is_finite()).collect();
            if ok.is_empty() { return (f64::NAN, f64::NAN) }
            let mean = ok.iter().sum::<f64>() / ok.len() as f64;
            let var = if ok.len() > 1 {
                ok.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (ok.len() - 1) as f64
            } else { 0.0 };
            (mean, var.sqrt())
        };
        let mut mean = BandParams { band_hz: points[0].bands[b].band_hz, ..Default::default() };
        let mut std = BandParams { band_hz: points[0].bands[b].band_hz, ..Default::default() };
        macro_rules! fill {
            ($($f:ident),*) => {$(
                let v = pick(|x| x.$f);
                let (mu, sd) = stat(&v);
                mean.$f = mu;
                std.$f = sd;
            )*};
        }
        fill!(t30_s, t20_s, edt_s, c50_db, c80_db, d50, ts_ms, g_db);
        BandStat { band_hz: points[0].bands[b].band_hz, mean, std, n }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Phase A 门禁 (`B-P0-2`)**：带 50 ms 前导静音的逐带 IR，`point_from_band_irs_with`
    /// 必须按 `onset` 对齐直达声起点再算 `C50`/`C80`/`D50`/`Ts`，结果必须与无前导静音版本一致。
    #[test]
    fn band_irs_leading_silence_invariance() {
        let fs = 48000.0;
        let lead = (0.050 * fs) as usize; // 50 ms 前导静音
        let n = (0.500 * fs) as usize;

        let mut base = vec![0.0f64; n];
        base[0] = 1.0; // 直达声
        base[(0.020 * fs) as usize] = 0.5; // +20 ms 早反射（在 50/80 ms 窗内）
        base[(0.120 * fs) as usize] = 0.5; // +120 ms 晚反射（在 50/80 ms 窗外）

        let mut shifted = vec![0.0f64; lead + n];
        shifted[lead..].copy_from_slice(&base);

        let bands = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];
        let p0 = point_from_band_irs_with("zero", &vec![base; 6], fs, &bands);
        let p1 = point_from_band_irs_with("lead50ms", &vec![shifted; 6], fs, &bands);

        let b0 = &p0.bands[3];
        let b1 = &p1.bands[3];
        assert!(
            (b0.c50_db - b1.c50_db).abs() < 0.05,
            "C50 受前导静音污染：{:.3} vs {:.3} dB",
            b0.c50_db, b1.c50_db
        );
        assert!(
            (b0.c80_db - b1.c80_db).abs() < 0.05,
            "C80 受前导静音污染：{:.3} vs {:.3} dB",
            b0.c80_db, b1.c80_db
        );
        assert!(
            (b0.d50 - b1.d50).abs() < 1e-3,
            "D50 受前导静音污染：{:.4} vs {:.4}",
            b0.d50, b1.d50
        );
        assert!(
            (b0.ts_ms - b1.ts_ms).abs() < 1.0,
            "Ts 受前导静音污染：{:.2} vs {:.2} ms",
            b0.ts_ms, b1.ts_ms
        );
    }
}
