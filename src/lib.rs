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

pub mod echo;
pub mod error;
pub mod iso3382;
pub mod rt;
pub mod omni;
pub mod wavread;
pub mod legacy;
pub mod pipeline;
pub mod preflight;
pub mod report;

pub use error::{BakerError, Stage};
pub use iso3382::{aggregate, point_from_band_irs, point_from_band_irs_with, point_from_ir,
                  point_from_ir_bands, BandParams, BandStat, PointParams,
                  BANDS as ISO_BANDS, BANDS_THIRD};
pub use preflight::{Finding, Report as PreflightReport, Severity as PreSeverity};
pub use pipeline::{build, check_bundle, level_tilt, require_ok, t60_vs_analytic,
                   BuildOpts, BuildOutcome, Gate, Severity, T60Row, TiltRow, Verdict};
pub use report::{BakeReport, BandMetric, Source};

/// 给 CLI 用的材质表读取入口（复用 pipeline 里的实现）。
pub fn load_materials_csv_pub(path: &std::path::Path) -> Result<rart_core::bundle::Materials, String> {
    crate::pipeline::load_materials_csv_public(path)
}

/// 默认的 6 个倍频程中心（与 `rart-core` 的分带一致）。
pub const DEFAULT_BANDS_HZ: [f64; 6] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];
