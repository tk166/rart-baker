//! 流水线的**门禁**：只靠一份 `Bundle` 就能查的那些判据。
//!
//! # 设计取舍
//!
//! 真正的烘焙步骤（ART 积分、特征分解）需要几何与材质输入，没法从产物反推；
//! 但**产物自身的自洽性**可以查，而且这正是发出去之前必须有的一道门：
//! 一旦坏产物流到运行时，表现是"声音不对"而不是"报错"，极难定位。
//!
//! ⇒ 本模块只做"读进来的产物可信吗"这一件事，覆盖 `PLAN21 §3.4` 的第 1/3/4 条。

use rart_core::bundle::{Bundle, FORMAT_VERSION};

use crate::error::{BakerError, Stage};
use crate::progress::{Stage as ProgressStage, StageProgress};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// 不通过 ⇒ 不许出产物
    Error,
    /// 可疑但已知可接受（打印出来让人判断）
    Warn,
}

#[derive(Debug, Clone)]
pub struct Gate {
    pub step: Stage,
    pub check: &'static str,
    pub severity: Severity,
    pub detail: String,
    pub ok: bool,
}

impl Gate {
    fn pass(step: Stage, check: &'static str, detail: impl Into<String>) -> Self {
        Self { step, check, severity: Severity::Error, detail: detail.into(), ok: true }
    }
    fn fail(step: Stage, check: &'static str, detail: impl Into<String>) -> Self {
        Self { step, check, severity: Severity::Error, detail: detail.into(), ok: false }
    }
    fn warn(step: Stage, check: &'static str, detail: impl Into<String>) -> Self {
        Self { step, check, severity: Severity::Warn, detail: detail.into(), ok: false }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Verdict {
    pub gates: Vec<Gate>,
}

impl Verdict {
    /// 全部 `Error` 级门都过了吗。
    pub fn ok(&self) -> bool {
        !self.gates.iter().any(|g| !g.ok && g.severity == Severity::Error)
    }
    pub fn errors(&self) -> impl Iterator<Item = &Gate> {
        self.gates.iter().filter(|g| !g.ok && g.severity == Severity::Error)
    }
    pub fn warnings(&self) -> impl Iterator<Item = &Gate> {
        self.gates.iter().filter(|g| !g.ok && g.severity == Severity::Warn)
    }
}

/// 对一份产物跑全部门禁。
pub fn check_bundle(b: &Bundle) -> Verdict {
    let mut v = Verdict::default();

    // ① 版本：major 不一致直接拒（与 `Bundle::read` 同一口径，但这里给出可读原因）
    if b.manifest.version.major != FORMAT_VERSION.major {
        v.gates.push(Gate::fail(
            Stage::Package, "format-major",
            format!("产物 major={}，本工具支持 major={}", b.manifest.version.major, FORMAT_VERSION.major),
        ));
    } else {
        v.gates.push(Gate::pass(Stage::Package, "format-major", format!("v{}", b.manifest.version)));
    }

    // ② 几何：非空、索引都在范围、法向朝内（朝外会让 T60 差几个数量级，是 REF01 的著名坑）
    let n_tri = b.geometry.num_triangles();
    let n_mat = b.materials.materials.len() as u32;
    let n_patch = b.geometry.num_patches() as u32;
    if n_tri == 0 {
        v.gates.push(Gate::fail(Stage::Load, "geometry-nonempty", "三角形数为 0"));
    } else {
        v.gates.push(Gate::pass(Stage::Load, "geometry-nonempty", format!("{n_tri} 三角形 / {n_patch} patch")));
    }
    match b.geometry.material_ids.iter().copied().max() {
        Some(m) if m >= n_mat => v.gates.push(Gate::fail(
            Stage::Materials, "material-index",
            format!("material_ids 最大 {m} 越界（材质只有 {n_mat} 个）"),
        )),
        _ => v.gates.push(Gate::pass(Stage::Materials, "material-index", format!("{n_mat} 个材质"))),
    }
    if !b.topology.normals_inward {
        // ⚠️ 只警告不拦：法向判定是"指向质心投票"，对非凸房间会误判
        v.gates.push(Gate::warn(
            Stage::Prep, "normals-inward",
            "法向可能朝外（REF01：朝外会让 T60 从 282 s 掉到 0.085 s）——请人工确认",
        ));
    } else {
        v.gates.push(Gate::pass(Stage::Prep, "normals-inward", "法向朝内"));
    }
    if b.topology.open_edges > 0 {
        v.gates.push(Gate::warn(
            Stage::Prep, "mesh-closed",
            format!("{} 条开放边（房间应是闭合网格；开放边会漏能量）", b.topology.open_edges),
        ));
    }

    // ③ 材质系数范围：α / s 必须在 [0,1]
    let mut bad = Vec::new();
    for (name, m) in &b.materials.materials {
        for (i, &a) in m.absorption.iter().enumerate() {
            if !(0.0..=1.0).contains(&a) { bad.push(format!("{name}.α[{i}]={a}")) }
        }
        for (i, &s) in m.scattering.iter().enumerate() {
            if !(0.0..=1.0).contains(&s) { bad.push(format!("{name}.s[{i}]={s}")) }
        }
    }
    if bad.is_empty() {
        v.gates.push(Gate::pass(Stage::Materials, "coefficients-in-range",
                                 format!("{} 个材质全部在 [0,1]", b.materials.materials.len())));
    } else {
        v.gates.push(Gate::fail(Stage::Materials, "coefficients-in-range", bad.join(", ")));
    }

    // ④ 极点：`\lambda < 1` ⟺ `t60 > 0`（`t60 = −6/(log10|λ|·fs)`），与 fs 无关
    let mut bad_t60 = Vec::new();
    for (i, m) in b.poles.modes.iter().enumerate() {
        if !m.t60.is_finite() || m.t60 <= 0.0 { bad_t60.push(format!("mode[{i}] b={} t60={}", m.band, m.t60)) }
    }
    if b.poles.modes.is_empty() {
        v.gates.push(Gate::fail(Stage::Modal, "poles-on-unit-circle", "没有极点"));
    } else if !bad_t60.is_empty() {
        v.gates.push(Gate::fail(
            Stage::Modal, "poles-on-unit-circle",
            format!("{} 个极点不衰减（|λ|≥1 ⇒ 能量不灭），前 3 个：{}",
                    bad_t60.len(), bad_t60.iter().take(3).cloned().collect::<Vec<_>>().join("; ")),
        ));
    } else {
        v.gates.push(Gate::pass(Stage::Modal, "poles-on-unit-circle",
                                 format!("{} 个极点全部 |λ|<1", b.poles.modes.len())));
    }

    // ⑤ 特征向量等长 + 与 PathTable 槽位数一致
    let np = b.poles.modes.first().map_or(0, |m| m.left.len());
    match b.poles.validate(np) {
        Ok(()) => {
            if let Some(t) = &b.poles.paths {
                if t.num_slots != np {
                    v.gates.push(Gate::fail(
                        Stage::Modal, "eigenvector-shape",
                        format!("特征向量长度 {np} ≠ path_table.num_slots {}", t.num_slots),
                    ));
                } else {
                    v.gates.push(Gate::pass(
                        Stage::Modal, "eigenvector-shape",
                        format!("长度一致 = {np}（与 path_table 对齐）"),
                    ));
                }
            } else {
                v.gates.push(Gate::pass(Stage::Modal, "eigenvector-shape", format!("长度一致 = {np}")));
            }
        }
        Err(e) => v.gates.push(Gate::fail(Stage::Modal, "eigenvector-shape", e)),
    }

    // ⑥ 逐带覆盖：有极点的带数 vs 材质声明频段数（缺带发出 Warn）
    let expect_bands = b.materials.band_centers_hz.len().max(1);
    let covered = (1..=expect_bands as u32)
        .filter(|b_| b.poles.modes.iter().any(|m| m.band == *b_)).count();
    if covered < expect_bands {
        v.gates.push(Gate::warn(
            Stage::Modal, "band-coverage",
            format!("仅 {covered}/{expect_bands} 个频带有极点（缺失频带将在运行时退回 Sabine）"),
        ));
    } else {
        v.gates.push(Gate::pass(
            Stage::Modal, "band-coverage",
            format!("{covered}/{expect_bands} 个频带均有极点"),
        ));
    }

    // ⑥b `band_summary` 与 H6 记录长度闸
    if b.poles.band_summary.is_empty() {
        v.gates.push(Gate::warn(
            Stage::Modal, "band-summary",
            "产物缺少 band_summary（旧产物或未做 EDC 汇总，验收将降级为最慢极点）",
        ));
    } else {
        let short_hz: Vec<String> = b
            .poles
            .band_summary
            .iter()
            .filter(|s| s.record_short)
            .map(|s| format!("{:.0}Hz", s.band_hz))
            .collect();
        if !short_hz.is_empty() {
            v.gates.push(Gate::warn(
                Stage::Modal, "h6-record-length",
                format!("{} 个频带记录余量不足 (record_short)：{}，不可用于正式验收",
                        short_hz.len(), short_hz.join(", ")),
            ));
        } else {
            v.gates.push(Gate::pass(
                Stage::Modal, "band-summary",
                format!("{} 个频带均含完整 EDC/H6 汇总", b.poles.band_summary.len()),
            ));
        }
    }

    // ⑦ 路径表：v1.1 起应有（缺了表示旧产物，运行时按"槽位 = 路径号"退让）
    match &b.poles.paths {
        Some(_) => v.gates.push(Gate::pass(Stage::Package, "path-table", "有路径表")),
        None => v.gates.push(Gate::warn(Stage::Package, "path-table",
                                        "无路径表（旧产物）；运行时按「槽位 = 路径号」处理")),
    }

    v
}

/// 门禁不通过 ⇒ 转成带阶段的错误（给 `?` 用）。
pub fn require_ok(b: &Bundle) -> Result<Verdict, BakerError> {
    let v = check_bundle(b);
    if let Some(g) = v.errors().next() {
        return Err(BakerError::new(g.step, format!("门禁 `{}` 不通过：{}", g.check, g.detail)));
    }
    Ok(v)
}

// ─────────────────────────────────────────────────────────────
// M2 一键流水线 + 独立方法对拍
// ─────────────────────────────────────────────────────────────

use std::path::{Path, PathBuf};

/// 一键烘焙的输入参数。
#[derive(Debug, Clone)]
pub struct BuildOpts {
    pub mesh: PathBuf,
    /// raves 格式材质表（首行 `Frequencies,...`，每材质两行：α 与 s）
    pub materials_csv: PathBuf,
    /// 最终产物目录
    pub out: PathBuf,
    /// 中间产物（raves 格式）目录；可复用（ART 很贵，别每次都重算）
    pub work: PathBuf,
    /// ART 采样：点/m²
    pub points: f64,
    /// ART 采样：射线/半球
    pub rays: usize,
    /// 每带极点个数
    pub nev: usize,
    /// 延迟量化用的采样率（只影响延迟精度，与物理无关）
    pub fs: f64,
    /// 短延迟处理策略：`clamp` / `drop`；空串 = 报错（默认，最严格）
    pub short_delay: String,
    /// **空气吸收参数**（`S0-C`）。原来 `BuildOpts` 没有这个字段 ⇒ ART 永远用默认 50 %RH/20 °C，
    /// 而 BRAS 每个场景都给了实测温湿度（CR2 19.5/41.7、CR3 22.4/40.9、CR4 20.9/37.5）。
    pub air: rart_core::phys::air::AirParams,
}

impl Default for BuildOpts {
    fn default() -> Self {
        Self {
            mesh: PathBuf::new(), materials_csv: PathBuf::new(),
            out: PathBuf::new(), work: PathBuf::new(),
            points: 20.0, rays: 500, nev: 6, fs: 2000.0, short_delay: String::new(),
            air: rart_core::phys::air::AirParams::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildOutcome {
    pub bundle: Bundle,
    pub verdict: Verdict,
    /// 逐带 T60：模态（产物）vs Sabine vs Eyring（独立方法）
    pub t60: Vec<T60Row>,
    /// 逐带电平倾斜对照（`PLAN18 §21.8`）
    pub tilt: Vec<TiltRow>,
    /// 输入预检（Warn 级的项意味着"这次的结果可能不可信"）
    pub preflight: crate::preflight::Report,
    /// 逐带 T20 / T30 / D50（`--progress-jsonl` 的 `done` 事件直接取这个）
    pub bands: Vec<BandEnergyRow>,
    /// ART 自己的"没打到任何面"计数（`ArtModel::raw_escaped`）。
    ///
    /// ⚠️ **不要拿它当几何漏声的判据**：`[实测 2027-01-01]` 3×3×3、6×5×3、20×15×8 m 三个
    /// 完全闭合的鞋盒都给出同一个 4596（只随 `rays_per_hemisphere` 线性变化）
    /// ⇒ 那是掠射射线被共面/边沿判据拒掉的**采样底噪**。
    /// 真正的漏声判据是 [`crate::leak::probe_leaks`]。
    pub art_escaped_rays: usize,
    /// ART 发射的射线总数
    pub art_total_rays: usize,
}

/// 单个频段的**能量类**指标（全部来自同一次 EDC 递推，口径自洽）。
///
/// * `t20_s` / `t30_s`：−5…−25 dB / −5…−35 dB 段斜率按 60 dB 外推；
/// * `d50`：50 ms 内能量占比，由 Schroeder 反向积分直接给出（见 [`d50_from_energy`]）。
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct BandEnergyRow {
    pub band_hz: f64,
    pub t20_s: Option<f64>,
    pub t30_s: Option<f64>,
    pub d50: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct T60Row {
    // ⚠️ 字段名沿用 `t60_*` 是历史包袱；**量是 T30**（ISO 3382-1 无 T60）。见 EVAL01 §4.1。
    pub band_hz: f64,
    /// 最慢模态对应的衰变时间（**T30 近似**，非 ISO 的 EDC 斜率）
    pub t60_modal: f64,
    pub t60_sabine: f64,
    pub t60_eyring: f64,
    /// 相对 Eyring 的偏差（%）；`ART 的扩散场极限 = Eyring`，所以拿 Eyring 当参照
    pub err_vs_eyring_pct: f64,
    /// 该行 `t60_modal` 实际用的汇总口径（`edc` / `slowest-pole` / `harmonic-mean`）。
    ///
    /// ⚠️ `[S0-C / C-L1]` 报告里**不许**出现没有口径标签的 T60。
    pub method: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TiltRow {
    pub band_hz: f64,
    /// 模态残差给出的逐带电平（相对第 1 带，dB）
    pub modal_db: f64,
    /// 扩散场公式给出的逐带电平（相对第 1 带，dB）
    pub diffuse_db: f64,
    pub diff_db: f64,
}

/// 一键烘焙（全类型化内存流水线，`PLAN23_1 Phase C`）：
/// 几何载入 → 预检 → ART 积分 → MoD-ART 模态分解 + EDC → v1.1 产物打包 → 门禁 → 独立对拍。
///
/// 零 `run_cli` 字符串拼接、零中间 `.mtx` 写盘再读回、零 ARPACK 重复求解。
/// 若 `opts.work` 非空，会额外将 ART 中间量（`path_*.csv` / `ART_kernel_band_*.mtx`）
/// 写出到工作目录供离线排查；若 `opts.work` 为空，则全程纯内存执行。
pub fn build(opts: &BuildOpts) -> Result<BuildOutcome, BakerError> {
    build_with_progress(opts, false, &mut |_| {})
}

/// 与 build 相同，另求低频声压模态并写入 fem_modes.bin。
/// 沿用 fem 评估的 0.25 m 体素、120 Hz 上限、60 个候选特征对和 0.5 m 采样。
pub fn build_with_fem(opts: &BuildOpts) -> Result<BuildOutcome, BakerError> {
    build_with_progress(opts, true, &mut |_| {})
}

/// 带**阶段进度回调**的一键烘焙（`--progress-jsonl` 的数据源，`PLAN22_6 Phase 3B §3.2`）。
///
/// 回调只在**真实阶段边界**触发——载入完成 / ART 积分完成 / 逐带 EDC 拟合 / 写盘 / 门禁——
/// 而不是按时间猜百分比：`rart-ar` 的进度条必须能对上真实工作量。
pub fn build_with_progress(
    opts: &BuildOpts,
    with_fem: bool,
    progress: &mut dyn FnMut(&StageProgress),
) -> Result<BuildOutcome, BakerError> {
    if !opts.mesh.exists() {
        return Err(BakerError::new(
            Stage::Load,
            format!("找不到 {}", opts.mesh.display()),
        ));
    }
    if !opts.materials_csv.exists() {
        return Err(BakerError::new(
            Stage::Materials,
            format!("找不到 {}", opts.materials_csv.display()),
        ));
    }

    // ── ① / ③ 载入材质与几何（按 CSV 键序绑定 material_id，缺材质直接报错）
    let mats = load_materials_csv(&opts.materials_csv)
        .map_err(|e| BakerError::new(Stage::Materials, e))?;
    let mesh = rart_core::Mesh::from_raves_obj(&opts.mesh, Some(&mats))
        .map_err(|e| BakerError::new(Stage::Load, e))?;
    progress(&StageProgress::new(
        ProgressStage::LoadMesh,
        8.0,
        format!(
            "Loaded {} tris / {} patches（{}）",
            mesh.num_triangles(),
            mesh.num_patches(),
            opts.mesh.display()
        ),
    ));
    build_from_parts(opts, mats, mesh, with_fem, progress)
}

/// 用**内存里的网格与材质**烘焙：`--extra-elements` / `--face-materials` 合并之后走这里
/// （合并后的几何必须在 ART **之前**就位，否则"加了吸声板"等于没加）。
pub fn build_from_parts(
    opts: &BuildOpts,
    mats: rart_core::bundle::Materials,
    mesh: rart_core::Mesh,
    with_fem: bool,
    progress: &mut dyn FnMut(&StageProgress),
) -> Result<BuildOutcome, BakerError> {
    // ── ② 输入预检（超出设计范围的输入提前拦截/警告）
    let pf = crate::preflight::check(
        &mesh,
        &mats,
        &crate::preflight::Opts {
            points: opts.points,
            rays: opts.rays,
            fs: opts.fs,
        },
    );
    if !pf.can_proceed() {
        let e = pf.errors().next().unwrap();
        return Err(BakerError::new(
            e_port(e.check),
            format!("预检不通过 `{}`：{}", e.check, e.detail),
        ));
    }
    let inward = mesh.check_normals_inward_per_component();
    if !inward.is_inward() {
        return Err(BakerError::new(
            Stage::Prep,
            format!(
                "法向多数朝外（朝内 {} / 朝外 {}）⇒ ART 会算错",
                inward.inward, inward.outward
            ),
        ));
    }

    // ── ④ ART 形状因子与传递核积分（内存直传，显式 AirParams）
    let (style, skip_mode, art_opts) = benchmark_art();
    let model = rart_core::art::full_integrate::integrate_full_air_opts(
        style,
        &mesh,
        &mats,
        opts.points,
        opts.rays,
        opts.air,
        skip_mode,
        &art_opts,
    )
    .map_err(|e| BakerError::new(Stage::Integrate, e))?;

    if !opts.work.as_os_str().is_empty() {
        write_art_work_dir(&opts.work, &model)
            .map_err(|e| BakerError::new(Stage::Integrate, e))?;
    }
    progress(&StageProgress::new(
        ProgressStage::ArtRays,
        40.0,
        format!(
            "Traced {} rays over {} patches（escaped {}）",
            model.raw_total_rays, model.num_patches, model.raw_escaped
        ),
    ));

    // ── ⑤ MoD-ART 模态分解 + 逐带 EDC（单次建 SSM、单次 ARPACK、零重跑）
    let short_mode = match opts.short_delay.as_str() {
        "" | "error" => rart_core::modart::ssm::ShortDelay::Error,
        "clamp" => rart_core::modart::ssm::ShortDelay::Clamp,
        "drop" => rart_core::modart::ssm::ShortDelay::Drop,
        other => {
            return Err(BakerError::new(
                Stage::Modal,
                format!("未知 short_delay 策略 `{other}`（可选 error / clamp / drop）"),
            ));
        }
    };
    let plan = rart_core::modart::ssm::DelayPlan::new(&model.path_delays, opts.fs, short_mode)
        .map_err(|e| BakerError::new(Stage::Modal, e))?;
    if plan.touched > 0 {
        eprintln!("短路径 {short_mode:?} 处理 {} 条", plan.touched);
    }
    let n_paths = plan.delays.len();
    let weights = plan.weights(&model.path_etendues)
        .map_err(|e| BakerError::new(Stage::Modal, e))?;
    let et_f32: Vec<f32> = weights.iter().map(|&x| x as f32).collect();
    let edc_rec = rart_core::modart::edc::Recursion {
        fs: opts.fs,
        steps: ((opts.fs * 4.0) as usize).max(4000),
        floor: 1e-7,
        floor_hold: 16,
        min_record_ratio: 0.9,
    };

    let mut all_modes = Vec::new();
    let mut band_summary = Vec::new();
    let mut bands_out: Vec<BandEnergyRow> = Vec::with_capacity(model.band_kernels.len());
    let n_bands = model.band_kernels.len().max(1);
    for (bi, bk) in model.band_kernels.iter().enumerate() {
        let band = bi + 1;
        let kernel = plan.kernel(&bk.kernel)
            .map_err(|e| BakerError::new(Stage::Modal, format!("频段 {band}: {e}")))?;
        let ss = rart_core::modart::ssm::build_ssm(&kernel, &plan.delays)
            .map_err(|e| BakerError::new(Stage::Modal, format!("频段 {band} 建 SSM 失败: {e}")))?;

        let mut arp = rart_core::modart::arpack::ArpackSolver::default();
        arp.sample_rate = opts.fs;
        arp.num_thresh = Some(opts.nev);
        arp.t60_thresh = Some(0.5);
        let set = rart_core::modart::PoleSolver::solve(&arp, &ss.ssm, opts.nev, 1.0)
            .map_err(|e| BakerError::new(Stage::Modal, format!("频段 {band} ARPACK 失败: {e}")))?;

        let ropts = rart_core::modart::residue::ResidueOpts {
            kernel: &kernel,
            etendues: &et_f32,
            num_paths: n_paths,
        };
        let res = rart_core::modart::residue::extract(&set, &ropts, ss.size)
            .map_err(|e| BakerError::new(Stage::Modal, format!("频段 {band} 残差失败: {e}")))?;
        let bands = vec![band as u32; set.right.len()];
        let poles = rart_core::modart::residue::to_poles(&set, &res, &bands, opts.fs)
            .map_err(|e| BakerError::new(Stage::Modal, format!("频段 {band} 极点转换失败: {e}")))?;

        let dec = rart_core::modart::edc::energy_decay2(&ss, &weights, edc_rec);
        let r = rart_core::modart::edc::fit_edc_checked(
            &dec.energy,
            edc_rec.fs,
            edc_rec.min_record_ratio,
        );
        let fc = mats
            .band_centers_hz
            .get(bi)
            .copied()
            .unwrap_or(f64::NAN);
        band_summary.push(rart_core::bundle::BandSummary {
            band_hz: fc,
            method: "edc".into(),
            count: set.right.len(),
            t30_s: r.t30,
            t20_s: r.t20,
            edt_s: None,
            fit_rms_db: if r.t30_rms_db.is_finite() {
                Some(r.t30_rms_db)
            } else {
                None
            },
            record_short: r.record_short,
            tail_db: Some(r.tail_db),
        });
        // D50 与 T20/T30 出自**同一次** EDC 递推，口径自洽（见 `d50_from_energy`）
        bands_out.push(BandEnergyRow {
            band_hz: fc,
            t20_s: r.t20,
            t30_s: r.t30,
            d50: d50_from_energy(&dec.energy, edc_rec.fs),
        });
        all_modes.extend(poles.modes);
        progress(&StageProgress::new(
            ProgressStage::EdcFit,
            40.0 + 46.0 * (bi + 1) as f64 / n_bands as f64,
            format!(
                "Fitted band {}/{}（{} Hz，T20 {}）",
                bi + 1,
                n_bands,
                if fc.is_finite() { format!("{fc:.0}") } else { "?".into() },
                match r.t20 {
                    Some(t) => format!("{t:.3} s"),
                    None => "记录不足".into(),
                }
            ),
        ));
    }
    if all_modes.is_empty() {
        return Err(BakerError::new(Stage::Modal, "未求得任何有效模态"));
    }

    // ── ⑧ 组装 v1.1 .sabundle（共用单零槽位处理无效对，杜绝 O(N²) OOM）
    let np = model.num_patches;
    let mut pairs: Vec<Option<u32>> = vec![None; np * np];
    for i in 0..np {
        for j in 0..np {
            let v = model.path_indexing[i + j * np];
            if v > 0 {
                pairs[i * np + j] = plan.slot((v - 1) as usize);
            }
        }
    }
    let mut next_slot = all_modes.first().map_or(0, |m| m.left.len());
    let n_invalid = pairs.iter().filter(|p| p.is_none()).count();
    let extra = usize::from(n_invalid > 0);
    if extra > 0 {
        let shared = next_slot as u32;
        for p in pairs.iter_mut() {
            if p.is_none() {
                *p = Some(shared);
            }
        }
        next_slot += 1;
        for m in all_modes.iter_mut() {
            m.left.push(0.0);
            m.right.push(0.0);
        }
    }
    let table = rart_core::bundle::PathTable {
        pairs,
        num_slots: next_slot,
        num_valid_pairs: np * np,
        planar_slots: extra,
    };

    let mut per_band: std::collections::BTreeMap<u32, usize> = Default::default();
    for m in &all_modes {
        *per_band.entry(m.band).or_insert(0) += 1;
    }

    let geometry = mesh.to_bundle_geometry();
    // 与 Bundle::write 的 patches.bin FNV-1a-64 同源，消除双口径哈希漂移（`REV-P1-7`）
    let geom_hash = geometry.geom_hash();
    let volume_m3 = mesh.volume().abs();
    let surface_m2 = mesh.surface_area();
    let mut recipe = rart_core::bundle::Recipe::default();
    recipe.volume_m3 = Some(volume_m3);
    recipe.surface_m2 = Some(surface_m2);
    recipe.num_patches = Some(mesh.num_patches());
    recipe.num_triangles = Some(mesh.num_triangles());
    recipe.num_paths = Some(n_paths);
    recipe.points_per_square_meter = Some(opts.points);
    recipe.rays_per_hemisphere = Some(opts.rays as u32);
    recipe.band_centers_hz = mats.band_centers_hz.clone();
    recipe.convention = Some(rart_core::Convention::default().name().to_string());
    recipe.air_temperature_c = Some(opts.air.temperature_c);
    recipe.air_humidity_pct = Some(opts.air.relative_humidity_pct);
    recipe.air_band_eval = Some(match opts.air.band_eval {
        rart_core::phys::air::BandFreqEval::Center => "center".into(),
        rart_core::phys::air::BandFreqEval::LowerBoundary => "lower".into(),
    });
    recipe.sampler = Some(style.name().to_string());
    recipe.skip_mode = Some(match skip_mode {
        rart_core::art::full_integrate::SkipMode::PerTriangle => "per-tri",
        rart_core::art::full_integrate::SkipMode::PerPatch => "per-patch",
    }.into());
    recipe.fs = Some(opts.fs);
    recipe.nev = Some(opts.nev);
    recipe.short_delay = Some(if opts.short_delay.is_empty() {
        "error".to_owned()
    } else {
        opts.short_delay.clone()
    });
    recipe.visibility = Some(art_opts.visibility.name().to_owned());
    recipe.fill_empty_diffuse = Some(art_opts.fill_empty_diffuse);
    recipe.diffuse_columns_filled = Some(model.diffuse_columns_filled);
    recipe.specular_columns_filled = Some(model.specular_columns_filled);
    recipe.geom_hash = Some(geom_hash);

    let fem_modes = if with_fem {
        Some(crate::fem_bake::solve(&mesh, &mats)
            .map_err(|e| BakerError::new(Stage::Modal, format!("FEM: {e}")))?)
    } else {
        None
    };
    let mut bundle = Bundle {
        manifest: rart_core::bundle::Manifest {
            version: FORMAT_VERSION,
            created_at: now_unix_s(),
            generator: format!("rart-baker {}", env!("CARGO_PKG_VERSION")),
            files: Default::default(),
            recipe,
        },
        geometry,
        materials: mats,
        poles: rart_core::bundle::Poles {
            modes: all_modes,
            modes_per_band: per_band,
            band_summary,
            paths: Some(table),
        },
        kernels: None,
        fem_modes,
        topology: rart_core::bundle::Topology {
            open_edges: rart_core::prep::repair::count_open_edges(&mesh),
            nonmanifold_edges: rart_core::prep::repair::count_nonmanifold_edges(&mesh),
            degenerate_triangles: 0,
            surface_m2,
            volume_m3,
            normals_inward: inward.is_inward(),
            mean_absorption: Vec::new(),
        },
    };
    bundle.topology.mean_absorption = mean_alpha(&bundle).to_vec();

    progress(&StageProgress::new(
        ProgressStage::WriteBundle,
        92.0,
        format!("Writing .sabundle → {}", opts.out.display()),
    ));
    bundle
        .write(&opts.out)
        .map_err(|e| BakerError::new(Stage::Package, format!("写出产物失败: {e}")))?;
    let bundle = Bundle::read(&opts.out)
        .map_err(|e| BakerError::new(Stage::Package, format!("读回产物失败: {e}")))?;

    // ── ⑦ 门禁 + 两条独立对拍
    let verdict = check_bundle(&bundle);
    if let Some(g) = verdict.errors().next() {
        return Err(BakerError::new(
            g.step,
            format!("门禁 `{}` 不通过：{}", g.check, g.detail),
        ));
    }
    let t60 = t60_vs_analytic_with(&bundle, opts.air);
    #[allow(deprecated)]
    let tilt = level_tilt(&bundle, opts.fs);
    progress(&StageProgress::new(
        ProgressStage::WriteBundle,
        97.0,
        format!(
            "Verified bundle（{} modes / {} paths，门禁通过）",
            bundle.poles.modes.len(),
            n_paths
        ),
    ));
    Ok(BuildOutcome {
        bundle,
        verdict,
        t60,
        tilt,
        preflight: pf,
        bands: bands_out,
        art_escaped_rays: model.raw_escaped,
        art_total_rays: model.raw_total_rays,
    })
}

fn now_unix_s() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

/// **D50**（50 ms 内能量占比）——由 Schroeder 反向积分直接给出。
///
/// 定义 `EDC(t) = ∫ₜ^∞ h²(τ)dτ`（Schroeder 反向积分），于是
/// `∫₀^{50 ms} h² dt = EDC(0) − EDC(50 ms)`，取比值：
///
/// ```text
/// D50 = 1 − EDC(50 ms) / EDC(0)
/// ```
///
/// ⇒ 与 ISO 3382-1 的 D50 定义**等价**（不是近似），而且与 T20/T30 出自同一份
/// `modart::edc` 递推能量，报告内部不会出现"两个口径打架"。
///
/// ⚠️ `energy` 必须是**逐样本能量**（`Decay::energy` / `EdcResult::energy`），不是 EDC 本身。
pub fn d50_from_energy(energy: &[f64], fs: f64) -> Option<f64> {
    if energy.len() < 8 || !(fs > 0.0) || !fs.is_finite() {
        return None;
    }
    let mut edc = vec![0.0f64; energy.len()];
    let mut acc = 0.0f64;
    for k in (0..energy.len()).rev() {
        acc += energy[k].max(0.0);
        edc[k] = acc;
    }
    let e0 = edc[0];
    if !(e0 > 0.0) || !e0.is_finite() {
        return None;
    }
    let k50 = ((0.05 * fs).round() as usize).min(energy.len() - 1);
    let d = 1.0 - edc[k50] / e0;
    if d.is_finite() {
        Some(d.clamp(0.0, 1.0))
    } else {
        None
    }
}

fn write_art_work_dir(
    dir: &Path,
    model: &rart_core::art::kernel::ArtModel,
) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("建工作目录 {} 失败: {e}", dir.display()))?;
    let csv = |v: &[f64]| {
        v.iter()
            .map(|x| format!("{x:.18}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    std::fs::write(dir.join("path_lengths.csv"), csv(&model.path_lengths) + "\n")
        .map_err(|e| format!("写 path_lengths.csv: {e}"))?;
    std::fs::write(dir.join("path_delays.csv"), csv(&model.path_delays) + "\n")
        .map_err(|e| format!("写 path_delays.csv: {e}"))?;
    std::fs::write(dir.join("path_etendues.csv"), csv(&model.path_etendues) + "\n")
        .map_err(|e| format!("写 path_etendues.csv: {e}"))?;

    let np = model.num_patches;
    let mut mm = String::from("%%MatrixMarket matrix coordinate integer general\n");
    let nz: Vec<(usize, usize, i32)> = (0..np * np)
        .filter(|&k| model.path_indexing[k] > 0)
        .map(|k| (k % np, k / np, model.path_indexing[k]))
        .collect();
    mm.push_str(&format!("{np} {np} {}\n", nz.len()));
    for (i, j, v) in &nz {
        mm.push_str(&format!("{} {} {v}\n", i + 1, j + 1));
    }
    std::fs::write(dir.join("path_indexing.mtx"), mm)
        .map_err(|e| format!("写 path_indexing.mtx: {e}"))?;

    for (bi, bk) in model.band_kernels.iter().enumerate() {
        let n = bk.kernel.rows;
        let mut s = String::from("%%MatrixMarket matrix coordinate real general\n");
        s.push_str(&format!("{n} {n} {}\n", bk.kernel.nnz()));
        for r in 0..n {
            for p in bk.kernel.indptr[r] as usize..bk.kernel.indptr[r + 1] as usize {
                s.push_str(&format!(
                    "{} {} {:.18e}\n",
                    r + 1,
                    bk.kernel.indices[p] + 1,
                    bk.kernel.data[p]
                ));
            }
        }
        std::fs::write(dir.join(format!("ART_kernel_band_{}.mtx", bi + 1)), s)
            .map_err(|e| format!("写 ART_kernel_band_{}.mtx: {e}", bi + 1))?;
    }
    Ok(())
}

/// 预检项 → 阶段归属（让报错能说"卡在第几步"）。
fn e_port(check: &str) -> Stage {
    match check {
        "geometry-volume" | "mesh-open" | "mesh-nonmanifold" | "degenerate-triangles" => Stage::Prep,
        "normals-inward" | "patch-count" | "patch-too-coarse" | "patch-coarse" => Stage::Prep,
        "material-range" | "band-count" | "material-scattering" => Stage::Materials,
        "sampling-points" | "sampling-rays" | "delay-quantization" => Stage::Integrate,
        _ => Stage::Prep,
    }
}

pub fn load_materials_csv_public(path: &Path) -> Result<rart_core::bundle::Materials, String> {
    rart_core::bundle::Materials::from_raves_csv(path)
}

fn load_materials_csv(path: &Path) -> Result<rart_core::bundle::Materials, String> {
    rart_core::bundle::Materials::from_raves_csv(path)
}

/// 逐带平均吸声系数（面积加权）。
pub(crate) fn mean_alpha(b: &Bundle) -> [f64; rart_core::room::absorption::N_BANDS] {
    use rart_core::room::absorption::N_BANDS;
    let mut out = [0.0f64; N_BANDS];
    let names: Vec<String> = b.materials.materials.keys().cloned().collect();
    let n_tri = b.geometry.num_triangles();
    let mut area = vec![0.0f64; names.len()];
    let mut total = 0.0f64;
    for t in 0..n_tri {
        let Some([i, j, k]) = b.geometry.triangles.get(t * 3..t * 3 + 3).map(|s| [s[0], s[1], s[2]]) else { continue };
        let v = |idx: u32| -> [f64; 3] {
            let o = idx as usize * 3;
            [b.geometry.vertices[o] as f64, b.geometry.vertices[o + 1] as f64, b.geometry.vertices[o + 2] as f64]
        };
        let (a, bb, c) = (v(i), v(j), v(k));
        let e1 = [bb[0] - a[0], bb[1] - a[1], bb[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cr = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let ar = 0.5 * (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt();
        let mi = b.geometry.material_ids.get(t).copied().unwrap_or(0) as usize;
        if mi < area.len() { area[mi] += ar }
        total += ar;
    }
    for (mi, name) in names.iter().enumerate() {
        let Some(m) = b.materials.materials.get(name) else { continue };
        for band in 0..N_BANDS {
            out[band] += m.absorption.get(band).copied().unwrap_or(0.0) * area[mi];
        }
    }
    if total > 0.0 { for v in out.iter_mut() { *v /= total } }
    out
}

/// 逐带 T60：模态（产物）vs **Sabine** vs **Eyring**。
///
/// # 为什么把 Eyring 当主参照
///
/// `[实测·既有结论]` **ART 的扩散场极限等于 Eyring，不是 Sabine**
/// （用 Sabine 当参照会误判：ART/Sabine 从 0.99 掉到 0.58，而 ART/Eyring 稳定在 1.001）。
/// ⇒ 判据必须是 "vs Eyring"，否则**会把正确的实现判成错的**。
pub fn t60_vs_analytic(b: &Bundle) -> Vec<T60Row> {
    t60_vs_analytic_with(b, rart_core::phys::air::AirParams::default())
}

/// 同 [`t60_vs_analytic`]，但显式给定空气参数（`S0-C`：口径不许隐式）。
pub fn t60_vs_analytic_with(
    b: &Bundle, air_params: rart_core::phys::air::AirParams,
) -> Vec<T60Row> {
    t60_vs_analytic_full(b, air_params, rart_core::Convention::default(), None)
}

/// 最新入口：显式给定**口径**与 **EDC 回调**。
pub fn t60_vs_analytic_full(
    b: &Bundle, air_params: rart_core::phys::air::AirParams,
    convention: rart_core::Convention,
    edc_fn: Option<&dyn Fn(usize) -> Option<rart_core::modart::edc::EdcResult>>,
) -> Vec<T60Row> {
    use rart_core::room::absorption::N_BANDS;
    let alpha = mean_alpha(b);
    let v = b.topology.volume_m3;
    let s = b.topology.surface_m2;
    let pairs: Vec<(usize, f64)> = b
        .poles
        .modes
        .iter()
        .filter_map(|m| (m.band as usize).checked_sub(1).map(|bi| (bi, m.t60)))
        .collect();
    let centers: Vec<f64> = if b.materials.band_centers_hz.is_empty() {
        vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0]
    } else {
        b.materials.band_centers_hz.clone()
    };
    // ⚠️⚠️ `[S0-C / C-L1 / B-P0-1]` 优先复用产物内已烘焙的 `band_summary`（EDC 结果），
    // 避免 `t60_vs_analytic_with` 传入 `edc_fn = None` 时静默退化为 `SlowestPole`；
    // 当 `record_short == true` 时显式把 `t30` 置 `None`，遵守 H6 闸不放行不可信拟合。
    let has_valid_hz = b
        .poles
        .band_summary
        .iter()
        .any(|s| s.band_hz.is_finite() && s.band_hz > 0.0);
    let bundled_edc = |band: usize| -> Option<rart_core::modart::edc::EdcResult> {
        if b.poles.band_summary.is_empty() {
            return None;
        }
        let fc = centers.get(band).copied();
        let entry = if has_valid_hz {
            fc.and_then(|f| {
                b.poles
                    .band_summary
                    .iter()
                    .find(|s| s.band_hz.is_finite() && (s.band_hz - f).abs() / f.max(1.0) < 0.05)
            })?
        } else {
            b.poles.band_summary.get(band)?
        };
        Some(rart_core::modart::edc::EdcResult {
            energy: Vec::new(),
            t20: if entry.record_short { None } else { entry.t20_s },
            t30: if entry.record_short { None } else { entry.t30_s },
            t30_rms_db: f64::NAN,
            t30_samples: 0,
            record_short: entry.record_short,
            tail_db: entry.tail_db.unwrap_or(f64::NAN),
        })
    };
    let auto_edc: Option<&dyn Fn(usize) -> Option<rart_core::modart::edc::EdcResult>> =
        if edc_fn.is_some() {
            edc_fn
        } else if !b.poles.band_summary.is_empty() {
            Some(&bundled_edc)
        } else {
            None
        };
    let summary = rart_core::room::late_summary::band_t60_summary(
        &pairs, convention.t60_summary(), auto_edc);
    let t_modal: [f64; N_BANDS] = std::array::from_fn(|i| summary[i].t60);

    (0..N_BANDS).map(|band| {
        let a = alpha[band].clamp(1e-4, 0.9999);
        let fc = centers.get(band).copied().unwrap_or(1000.0);
        // ⚠️⚠️ **口径（raves 的做法，见 tools/raves_fixture/modart_analytic.py）**：
        // ① Eyring 必须含**空气吸收** `4mV`，否则小屋高频会"凭空偏短"
        //    （`[实测]` 4 kHz 时 4mV 能占总量的三十几个百分点）；
        // ② `[S0-C 改判 2026-12-14]` 空气吸收必须用**中心频率** `fc`，不是下边界 `fc/√2`。
        //
        //    旧注释说"raves 用下边界，弄错 4 kHz 差 ~10 %"——**那是 raves 自己的口径**。
        //    `[实测]` 用 CR4 官方 S/V + 面积加权 ᾱ 算 Eyring：
        //      `fc`    六带偏差 +0.4 / −0.0 / −0.1 / +0.0 / **+0.3 %**
        //      `fc/√2` 六带偏差 +1.1 / +0.7 / +1.5 / +5.0 / **+16.3 %**
        //    ⇒ **BRAS 的 `fitted_estimates` 是按中心拟合的**，复算也必须用中心。
        let m = air_params.m_per_m_at_band(fc);
        let t_sab = if s > 0.0 { 0.161 * v / (s * a) } else { f64::NAN };
        let mut t_eyr = if s > 0.0 { rart_core::phys::analytic::eyring(v, s, a, m) } else { f64::NAN };
        if !t_eyr.is_finite() { t_eyr = f64::NAN }
        let tm = t_modal[band];
        T60Row {
            band_hz: fc,
            t60_modal: tm,
            t60_sabine: t_sab,
            t60_eyring: t_eyr,
            method: summary[band].method.name().to_string(),
            err_vs_eyring_pct: if t_eyr.is_finite() && t_eyr > 0.0 && tm.is_finite() {
                (tm - t_eyr) / t_eyr * 100.0
            } else { f64::NAN },
        }
    }).collect()
}

/// ⛔ **已作废，不要用作判据**（2026-12-11 RAC 对拍推翻）。
///
/// # 为什么作废
///
/// RAC 吃下我们产物里的同一份残差，渲出的逐带倾斜是**上升并饱和**（+15 dB）；
/// 而本函数用 `pole_bands_from_bundle` 从同一份数据算出的是**下降**（−7 dB）。
/// 方向相反 ⇒ 错的是这个"残差 → 能量"的派生公式，不是残差本身。
///
/// ⇒ 电平口径的正确参照是 **RAC 渲染的 IR**（见 `oracle/rac` 与 `doc/M2.md §7`），
/// 不是 `ω²/(πA)` 这种稳态扩散场公式。
///
/// 保留本函数仅为**历史对照**（能复现 −7 dB 那条错线）。
///
/// **`PLAN18 §21.8` 的逐带倾斜对照**：模态残差 vs 扩散场公式。
///
/// 绝对电平差一个源标定常数（比不了），但**带与带的比值**不受任何全局常数影响
/// ⇒ 倾斜对上才说明量级可信。这是 M2 里唯一能拿产物直接验的能量判据。
#[deprecated(note = "已于 2026-12-11 RAC 对拍证伪作废；仅留作历史对照")]
#[allow(deprecated)]
pub fn level_tilt(b: &Bundle, fs: f64) -> Vec<TiltRow> {
    use rart_core::room::absorption::N_BANDS;
    let (modal, _) = rart_core::room::late_summary::pole_bands_from_bundle(&b.poles, N_BANDS, fs);
    let alpha = mean_alpha(b);
    let s = b.topology.surface_m2;
    let centers: Vec<f64> = if b.materials.band_centers_hz.is_empty() {
        vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0]
    } else { b.materials.band_centers_hz.clone() };
    // 扩散场：|P|² = ω² / (π A)，A = Σ α S
    let diffuse: Vec<f64> = (0..N_BANDS).map(|band| {
        let fc = centers.get(band).copied().unwrap_or(1000.0);
        let a = (alpha[band] * s).max(1e-12);
        rart_core::room::late_summary::diffuse_pressure_sq(2.0 * std::f64::consts::PI * fc, a)
    }).collect();
    let db = |x: f64| 10.0 * x.max(1e-30).log10();
    let m0 = db(modal[0]);
    let d0 = db(diffuse[0]);
    (0..N_BANDS).map(|band| {
        let md = db(modal[band]) - m0;
        let dd = db(diffuse[band]) - d0;
        TiltRow { band_hz: centers.get(band).copied().unwrap_or(f64::NAN),
                  modal_db: md, diffuse_db: dd, diff_db: md - dd }
    }).collect()
}

/// Shared solver settings for build and art, matching the published five-room benchmark.
pub(crate) fn benchmark_art() -> (
    rart_core::art::sampler::SamplerStyle,
    rart_core::art::full_integrate::SkipMode,
    rart_core::art::kernel::ArtOpts,
) {
    use rart_core::art::{
        full_integrate::SkipMode,
        kernel::{ArtOpts, Visibility},
        sampler::SamplerStyle,
    };
    (
        SamplerStyle::Interior,
        SkipMode::PerTriangle,
        ArtOpts {
            visibility: Visibility::Intersect,
            fill_empty_diffuse: true,
            dump_rays: None,
        },
    )
}

#[test]
fn art_defaults_match_site_replay() {
    let (style, skip, opts) = benchmark_art();
    assert_eq!(style.name(), "interior");
    assert_eq!(skip, rart_core::art::full_integrate::SkipMode::PerTriangle);
    assert_eq!(opts.visibility.name(), "intersect");
    assert!(opts.fill_empty_diffuse);
}
