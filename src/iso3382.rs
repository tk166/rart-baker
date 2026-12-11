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
    let bands = BANDS.iter().map(|&fc| {
        // ⚠️ 逐带在该带**滤波后的 IR** 上算（不能在全带上算完再拆，两者结果不同）
        let x = m::octave_filter(ir, fs, fc);
        BandParams {
            band_hz: fc,
            t30_s: m::t30(&x, fs),
            t20_s: m::t20(&x, fs),
            edt_s: m::edt(&x, fs),
            c50_db: m::c50(&x, fs),
            c80_db: m::c80(&x, fs),
            d50: m::d50(&x, fs),
            ts_ms: m::centre_time(&x, fs) * 1e3,
            // `G`：能量口径。相对值 = 相对 63 Hz 带（标定后才是绝对 G）
            g_db: 10.0 * energy(&x).max(1e-30).log10(),
        }
    }).collect::<Vec<_>>();
    // 归一到 63 Hz 带 ⇒ G_rel；标注见报告头
    let g0 = bands[0].g_db;
    let bands = bands.into_iter().map(|mut b| { b.g_db -= g0; b }).collect();
    PointParams { name: name.to_string(), bands }
}

/// 从**逐带 IR**（每带一条独立 IR，已含该带系数）直接算参数。
///
/// 用于自由场/板阵列类仿真（`rart-baker sim-rs` 输出 6 声道，第 i 声道 = 第 i 带）。
/// ⚠️ 与实测侧的口径差：实测是先宽带再逐带滤波，这里是逐带合成 —— GA 的常规做法，
/// 对脉冲序列的时域参数影响可忽略，但不是数学等价（见 `omni.rs` 文档）。
pub fn point_from_band_irs(name: &str, band_irs: &[Vec<f64>], fs: f64) -> PointParams {
    let bands = BANDS.iter().enumerate().map(|(i, &fc)| {
        let x = band_irs.get(i).map(|v| v.as_slice()).unwrap_or(&[]);
        BandParams {
            band_hz: fc,
            t30_s: if x.is_empty() { f64::NAN } else { m::t30(x, fs) },
            t20_s: if x.is_empty() { f64::NAN } else { m::t20(x, fs) },
            edt_s: if x.is_empty() { f64::NAN } else { m::edt(x, fs) },
            c50_db: if x.is_empty() { f64::NAN } else { m::c50(x, fs) },
            c80_db: if x.is_empty() { f64::NAN } else { m::c80(x, fs) },
            d50: if x.is_empty() { f64::NAN } else { m::d50(x, fs) },
            ts_ms: if x.is_empty() { f64::NAN } else { m::centre_time(x, fs) * 1e3 },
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
    let nb = points[0].bands.len();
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
