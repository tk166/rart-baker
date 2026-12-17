//! 指标报告（ISO 3382-1 的主体部分）。
//!
//! # 口径（**报告里必须写明，否则数字会被误读**）
//!
//! | 字段 | 口径 |
//! |---|---|
//! | `t30_s` | **T30**（ISO 3382-1 的正式参数名）：−5…−35 dB 段测斜率后按 60 dB 外推（`60·Δt/30`）。⛔ 标准里**没有 "T60"** 这个参数 |
//! | `edt_s` | 0…−10 dB 的 EDC 斜率（早期衰变）|
//! | `c50_db` / `c80_db` | 早/晚能量比，切点 50 ms / 80 ms |
//! | `d50` | 50 ms 内能量占比（0…1）|
//! | `ts_ms` | 中心时间 |
//!
//! ⚠️ 每个值都是**逐带**算的（对该带滤波后的 IR），不是全带 IR 上算完再拆分——
//! 这两者结果不同，混用会让不同来源的报告无法比较。

use serde::{Deserialize, Serialize};

/// 单个频段的指标。
///
/// # 为什么缺失值用 `Option` 而不是 `NaN`（`PLAN22_4` 的 I3）
///
/// 旧实现用 `f64::NAN` 表示"没有这个指标"，`serde_json` 会把它写成 `null`；
/// 而 `null` **读回时会失败**（`f64` 不接受 `null`）⇒ `report.json` 写完就读不回来，
/// 任何"读产物 → 再分析"的流程都被静默打断。
///
/// 现在：缺失 = `None`（JSON 里是 `null`，读回也是 `None`），present = `Some(v)`。
/// `#[serde(default)]` 保证**旧版 `null` 报告也能读进来**（读成 `None`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BandMetric {
    pub band_hz: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t30_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edt_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c50_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c80_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d50: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts_ms: Option<f64>,
}

/// `f64` → `Option<f64>`：`NaN`/`inf` 都算缺失（JSON 无法表达它们）。
fn fin(x: f64) -> Option<f64> {
    if x.is_finite() { Some(x) } else { None }
}

/// 报告来源（可复现性：同一个数字，来自 IR 还是极点，含义不同）。
///
/// ⚠️ `Poles` 一路给出的是"最慢极点/调和平均"的近似，**不是** ISO 3382-1 定义的
/// EDC 反向积分斜率 ⇒ 只能当内部体检，不能当验收数据（见 `rart-core/doc/EVAL01`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// 由脉冲响应算出（全套指标）
    Ir,
    /// 由产物里的极点 T60 汇总（**只有 T60**，其余字段为 NaN）
    Poles,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakeReport {
    pub source: Source,
    /// 采样率；`None` = 该报告不是从 IR 算的（极点路径）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<f64>,
    pub bands: Vec<BandMetric>,
    /// 口径说明，跟着报告走（防止脱离文档后数字被误读）
    pub note: String,
    // ── 结构化验收字段（Phase B，向后兼容旧版无此字段的 JSON）──
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convention: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptable: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub short_bands_hz: Vec<f64>,
}

impl BakeReport {
    /// 从脉冲响应算全套指标。
    ///
    /// `centers_hz` 是频段中心频率（至少 1 个）。空输入返回空报告而不是 panic
    /// —— 烘焙流水线上"某带没有数据"是正常情况，不该炸掉整个报告。
    pub fn from_ir(ir: &[f64], fs: f64, centers_hz: &[f64]) -> Self {
        use rart_core::metrics as m;
        let mut bands = Vec::with_capacity(centers_hz.len());
        // ⚠️ ISO 的时间窗从**直达到达时刻**算（大空间时延可达 50 ms 以上），先定起点
        let onset = m::direct_onset(ir, fs);
        for &fc in centers_hz {
            // ⚠️ **零相位**（2026-12-12）：因果二阶带通的拖尾会被 Schroeder 积分当成房间衰减，
            // 实测在两端偏 +20~33 %（见 EVAL01 §22.2）。量指标一律用零相位版。
            let xf = if centers_hz.len() == 1 { ir.to_vec() }
                     else { m::fractional_octave_filter_zero_phase(ir, fs, fc, 1.0) };
            // EDC 类用未截断信号；窗口类用对齐后的
            let x = if onset < xf.len() { xf[onset..].to_vec() } else { Vec::new() };
            let t30 = m::t30(&xf, fs);
            bands.push(BandMetric {
                band_hz: fc,
                // ⚠️ `t30()` 返回的**已经是 60 dB 外推值**（`metrics::t_from_edc` 里是 `60·Δt/span`）。
                // `[踩过]` 第一版在这里又乘了 2，报告直接偏大一倍（注入 0.30 s 量出 0.603 s）——
                // 这正是"口径没写清"的典型：函数名叫 `t30`，返回的却是 T60。
                t30_s: fin(t30),
                edt_s: fin(m::edt(&xf, fs)),
                c50_db: fin(m::c50(&x, fs)),
                c80_db: fin(m::c80(&x, fs)),
                d50: fin(m::d50(&x, fs)),
                ts_ms: fin(m::centre_time(&x, fs) * 1e3),
            });
        }
        Self {
            source: Source::Ir,
            fs: fin(fs),
            bands,
            note: "t30 = metrics::t30()，即 ISO 3382-1 的 T30（−5…−35 dB 段斜率按 60 dB 外推，已含外推，勿再 ×2）；逐带计算（对该带滤波后的 IR）。⛔ ISO 3382-1 无 T60 参数".into(),
            convention: Some("iso".into()),
            methods: vec!["ir-edc".into()],
            acceptable: Some(true),
            short_bands_hz: Vec::new(),
        }
    }

    /// 从产物的极点汇总（只有 T60；用于"产物自检"而不必重跑仿真）。
    ///
    /// ⚠️ `[S0-C / C-L1 修，2026-12-14]` **旧实现用的是等权调和平均**，
    /// 它**在任何场景都错 60–70 %**（CR2：0.543 s vs 官方 1.345 s）。
    /// 而 `PLAN22 §12.1` 曾把它当"W6 的全部"，理由写在 `pipeline.rs` 的注释里
    /// （"调和平均低估 −82 % ⇒ 用最慢"）——但 `report.rs` 从来没改成最慢。
    ///
    /// 现在口径由 [`Convention`] 显式决定（默认 **ISO ⇒ EDC**），
    /// 并把 `method` 写进报告，**不许再出现"没有口径标签的 T60"**。
    pub fn from_poles(modes: &[rart_core::bundle::Mode], centers_hz: &[f64]) -> Self {
        Self::from_poles_with(modes, centers_hz, rart_core::Convention::default(), None)
    }

    /// **优先用产物里的 `band_summary`**（`S1-B`，2026-12-14）。
    ///
    /// `[为什么]` EDC 需要 SSM + delays + etendues，而这三样只在**烘焙时**有；
    /// 产物若带了 `band_summary`（`method == "edc"`），消费者就不必降级成最慢极点。
    /// 这是解除 `PLAN22_3 §7` 阻塞 **B-1** 的唯一途径。
    ///
    /// 缺 `band_summary`（旧产物）时退回 [`Self::from_poles`] 并在 `note` 里写明降级。
    pub fn from_bundle(b: &rart_core::bundle::Bundle) -> Self {
        let centers: Vec<f64> = if b.materials.band_centers_hz.is_empty() {
            crate::DEFAULT_BANDS_HZ.to_vec()
        } else { b.materials.band_centers_hz.clone() };
        let conv = rart_core::Convention::default();
        if b.poles.band_summary.is_empty() {
            let mut r = Self::from_poles(&b.poles.modes, &centers);
            r.note = format!("{}（⚠️ 产物无 band_summary，已降级）", r.note);
            return r;
        }
        // 按频率对齐匹配 band_summary（5% 容差，避免 5 带/非标准带序按裸下标错位；
        // 仅当 band_summary 完全不含任何有限正频率时才允许旧产物下标回退，`REV-P1-7 ③`）
        let has_valid_hz = b
            .poles
            .band_summary
            .iter()
            .any(|s| s.band_hz.is_finite() && s.band_hz > 0.0);
        let match_summary = |i: usize, fc: f64| -> Option<&rart_core::bundle::BandSummary> {
            if has_valid_hz {
                b.poles
                    .band_summary
                    .iter()
                    .find(|s| s.band_hz.is_finite() && (s.band_hz - fc).abs() / fc.max(1.0) < 0.05)
            } else {
                b.poles.band_summary.get(i)
            }
        };
        let bands = centers.iter().enumerate().map(|(i, &fc)| {
            let s = match_summary(i, fc);
            BandMetric {
                band_hz: fc,
                t30_s: s.and_then(|s| if s.record_short { None } else { s.t30_s }).and_then(fin),
                edt_s: s.and_then(|s| s.edt_s).and_then(fin),
                c50_db: None, c80_db: None, d50: None, ts_ms: None,
            }
        }).collect::<Vec<_>>();
        let methods: Vec<String> = b.poles.band_summary.iter().map(|s| s.method.clone()).collect();
        let short: Vec<usize> = b.poles.band_summary.iter().enumerate()
            .filter(|(_, s)| s.record_short).map(|(i, _)| i).collect();
        let short_bands_hz: Vec<f64> = b.poles.band_summary.iter()
            .filter(|s| s.record_short && s.band_hz.is_finite())
            .map(|s| s.band_hz)
            .collect();
        // ⚠️ `[判据抓到的真缺陷]` 这里原来只看 `method`，于是"口径是 EDC"就被判成
        // 「可用」——**哪怕该带的记录根本没到 −35 dB（`H6` 闸 ① 不通过）**。
        // 记录不足时 T30 是**拟合出来的假值**（SRIRACHA 125 Hz 曾因此偏 −32 %）。
        let acceptable = short.is_empty() && methods.iter().all(|m| {
            rart_core::T60Summary::parse(m).map(|t| t.is_acceptable_for_verification()).unwrap_or(false)
        });
        Self {
            source: Source::Poles, fs: None, bands,
            note: format!(
                "口径 {}（逐带 {:?}）；{}；记录不足的带 {:?}（`H6` 闸）",
                conv, methods,
                if acceptable { "可用" } else if !short.is_empty() { "⛔ 有频带记录不足（`H6` 闸），**不可用于验收**" } else { "⛔ 不与 ISO 3382-1 同口径，**不可用于验收**" },
                short
            ),
            convention: Some(format!("{conv}")),
            methods,
            acceptable: Some(acceptable),
            short_bands_hz,
        }
    }

    /// 带显式口径 + EDC 回调的版本。
    ///
    /// `edc_fn(band)` 给出该带的 `EdcResult`（由 `modart::edc` 递推得到）；
    /// 传 `None` 时 `Edc` 口径会**降级为 `SlowestPole` 并在 `method` 里照实标注**。
    pub fn from_poles_with(
        modes: &[rart_core::bundle::Mode],
        centers_hz: &[f64],
        conv: rart_core::Convention,
        edc_fn: Option<&dyn Fn(usize) -> Option<rart_core::modart::edc::EdcResult>>,
    ) -> Self {
        let pairs: Vec<(usize, f64)> = modes
            .iter()
            .filter_map(|m| (m.band as usize).checked_sub(1).map(|bi| (bi, m.t60)))
            .collect();
        let summary = rart_core::room::late_summary::band_t60_summary(&pairs, conv.t60_summary(), edc_fn);
        let bands = centers_hz.iter().enumerate().map(|(b, &fc)| BandMetric {
            band_hz: fc,
            t30_s: summary.get(b).and_then(|s| fin(s.t60)),
            edt_s: None, c50_db: None, c80_db: None, d50: None, ts_ms: None,
        }).collect::<Vec<_>>();
        // 实际用到的方法（可能因缺 EDC 而降级）取多数带的结果，并逐带写清
        let used: Vec<String> = summary.iter().take(centers_hz.len()).map(|s| s.method.name().to_string()).collect();
        let acceptable = summary.iter().take(centers_hz.len()).all(|s| s.acceptable());
        let count: Vec<usize> = summary.iter().take(centers_hz.len()).map(|s| s.count).collect();
        Self {
            source: Source::Poles, fs: None, bands,
            note: format!(
                "口径 {}（逐带 {:?}）；各带极点个数 {:?}；{}",
                conv, used, count,
                if acceptable {
                    "可用".to_string()
                } else {
                    "⛔ 该方法不与 ISO 3382-1 同口径，**不可用于验收**".to_string()
                }
            ),
            convention: Some(format!("{conv}")),
            methods: used,
            acceptable: Some(acceptable),
            short_bands_hz: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rart_core::bundle::{BandSummary, Bundle, Geometry, Manifest, Materials, Poles, Topology, FORMAT_VERSION};

    #[test]
    fn from_bundle_missing_125hz_does_not_mismap_250hz() {
        let b = Bundle {
            manifest: Manifest {
                version: FORMAT_VERSION,
                created_at: "test".into(),
                generator: "report_test".into(),
                files: Default::default(),
                recipe: Default::default(),
            },
            geometry: Geometry {
                vertices: vec![],
                triangles: vec![],
                normals: vec![],
                patch_ids: vec![],
                material_ids: vec![],
            },
            materials: Materials {
                band_centers_hz: vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0],
                materials: Default::default(),
            },
            poles: Poles {
                modes: vec![],
                modes_per_band: Default::default(),
                // 仅含 5 带（缺 125 Hz）
                band_summary: [250.0, 500.0, 1000.0, 2000.0, 4000.0]
                    .iter()
                    .enumerate()
                    .map(|(i, &f)| BandSummary {
                        band_hz: f,
                        method: "edc".into(),
                        count: 2,
                        t30_s: Some(1.0 + 0.1 * i as f64),
                        t20_s: Some(1.0 + 0.1 * i as f64),
                        edt_s: None,
                        fit_rms_db: Some(0.1),
                        record_short: false,
                        tail_db: Some(-60.0),
                    })
                    .collect(),
                paths: None,
            },
            kernels: None,
            fem_modes: None,
            topology: Topology {
                open_edges: 0,
                nonmanifold_edges: 0,
                degenerate_triangles: 0,
                surface_m2: 1.0,
                volume_m3: 1.0,
                normals_inward: true,
                mean_absorption: vec![],
            },
        };
        let rep = BakeReport::from_bundle(&b);
        assert_eq!(rep.bands.len(), 6);
        assert!(
            rep.bands[0].t30_s.is_none(),
            "缺 125 Hz 时不得把 250 Hz 错映射到 125 Hz，实得 {:?}",
            rep.bands[0].t30_s
        );
        assert_eq!(rep.bands[1].t30_s, Some(1.0));
        assert_eq!(rep.bands[5].t30_s, Some(1.4));
    }
}
