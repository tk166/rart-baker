//! # RART Baker
//!
//! 空间音频**离线烘焙**：几何预处理 → ART → MoD-ART → 指标报告 → `.sabundle`。
//!
//! 架构见 `rart-core` 仓的 `doc/PLAN21_全链路架构_RART_Core_Baker_SpatialAudio.md`。
//!
//! # 现状（M2 骨架）
//!
//! | 能力 | 状态 |
//! |---|---|
//! | 老 CLI 的 16 个子命令（`inspect` / `repair` / `art` / `modart` / `bake` / `verify` …）| ✅ **整块移植复用**（`src/legacy.rs`，零逻辑改动）|
//! | 产物门禁（`gate`）| ✅ 新增，7 条判据 |
//! | 指标报告（`report`）| ✅ 新增，ISO 3382-1 主体 |
//! | 建模 GUI / 3D 预览 | ❌ 未做（`PLAN21 §3.2`，M4）|
//! | **一键流水线** `build`（ART → 模态 → 产物 → 门禁 → 报告）| ✅ `pipeline::build` |
//! | 类型化步骤（把 `cmd_*` 拆成带结构参数的库函数）| ❌ 待做（现在是编排老 CLI 子命令）|
//!
//! # 为什么先移植而不是重写
//!
//! 老 CLI 是"每步一个独立关卡"的产物，逻辑已验证；重写只会引入回归。
//! 新骨架（`pipeline` / `report` / `error`）是**增量**：它把"判据"从 CLI 里抽出来，
//! 变成可以被 GUI、CI、其他程序调用的库函数。

#[cfg(feature = "eval")]
pub mod echo;
pub mod bake;
pub mod elements;
pub mod error;
mod fem_bake;
pub mod leak;
pub mod mesh_preflight;
pub mod model_io;
pub mod progress;
#[cfg(feature = "eval")]
pub mod iso3382;
#[cfg(feature = "eval")]
pub mod rt;
#[cfg(feature = "eval")]
pub mod omni;
#[cfg(feature = "eval")]
pub mod plate_ka;
#[cfg(feature = "eval")]
pub mod wavread;
pub mod legacy;
pub mod pipeline;
pub mod provenance;
pub mod preflight;
pub mod report;

pub use error::{BakerError, Stage};
pub use bake::{bake, BakePreset, BakeRequest, BakeResult, BakeSummary};
pub use elements::{
    apply_face_materials, load_elements, merge_elements, AbGroup, AcousticElement,
    BandMaterial, ElementKind, ElementMergeSummary, FaceGroup, FaceMaterialSummary, PanelBox,
    WALL_CLEARANCE_M,
};
pub use leak::{probe_leaks, LeakProbeReport};
pub use mesh_preflight::{
    analyze_mesh_preflight, from_core_mesh as mesh_preflight_from_core,
    MeshPreflightReport, MeshTransform,
};
pub use model_io::{load_any_mesh, TriMesh};
pub use progress::{DonePayload, ProgressEvent, ProgressJsonl, StageProgress};
#[cfg(feature = "eval")]
pub use iso3382::{aggregate, point_from_band_irs, point_from_band_irs_with, point_from_ir,
                  point_from_ir_bands, BandParams, BandStat, PointParams,
                  BANDS as ISO_BANDS, BANDS_THIRD};
pub use preflight::{Finding, Report as PreflightReport, Severity as PreSeverity};
#[allow(deprecated)]
pub use pipeline::{build, check_bundle, level_tilt, require_ok, t60_vs_analytic,
                   BuildOpts, BuildOutcome, Gate, Severity, T60Row, TiltRow, Verdict};
pub use report::{BakeReport, BandMetric, Source};

/// 给 CLI 用的材质表读取入口（复用 pipeline 里的实现）。
pub fn load_materials_csv_pub(path: &std::path::Path) -> Result<rart_core::bundle::Materials, String> {
    crate::pipeline::load_materials_csv_public(path)
}

/// 读 **逐角度实测 α 表**（BRAS 的 `mat_*_{30,45,60}deg.csv` 汇总）。
///
/// 格式（第一行表头必须这样开头，`angle_deg` 是**入射角**，单位度）：
/// ```text
/// name,angle_deg,125,250,500,1000,2000,4000
/// RockFonSonarG,30,0.114,0.259,0.414,0.733,0.905,0.855
/// RockFonSonarG,45,...
/// ```
/// 返回逐行 `(name, angle_deg, α[6])`；由调用方按名字归成 `Vec<(angle, α)>` 后
/// 交给 `Absorber::set_angle_table`。
pub fn load_angle_csv_public(path: &std::path::Path) -> Result<Vec<(String, f64, [f64; 6])>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut out = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() { continue }
        let mut it = line.split(',');
        let name = it.next().unwrap_or("").trim().to_string();
        if ln == 0 || name.eq_ignore_ascii_case("name") || name.eq_ignore_ascii_case("material") {
            continue
        }
        let ang: f64 = it.next().and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| format!("第 {ln} 行：angle_deg 不是数字"))?;
        let a: Vec<f64> = it.filter_map(|s| s.trim().parse().ok()).collect();
        if a.len() != 6 {
            return Err(format!("第 {ln} 行（{name}）：要 6 个频带 α，实际 {}", a.len()));
        }
        if !(0.0..=90.0).contains(&ang) {
            return Err(format!("第 {ln} 行（{name}）：angle_deg = {ang} 超出 0–90"));
        }
        if a.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(format!("第 {ln} 行（{name}）：α 必须 0–1"));
        }
        out.push((name, ang, [a[0], a[1], a[2], a[3], a[4], a[5]]));
    }
    if out.is_empty() { return Err(format!("{} 里没有数据行", path.display())) }
    Ok(out)
}

/// 默认的 6 个倍频程中心（单一真源来自 `rart-core`）。
pub const DEFAULT_BANDS_HZ: [f64; 6] = rart_core::room::absorption::OCTAVE_CENTERS_HZ;
