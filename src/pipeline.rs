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
use rart_core::room::absorption::N_BANDS;

use crate::error::{BakerError, Stage};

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

/// 一键烘焙：几何 → ART → 模态 → 产物 → 门禁 → 报告。
///
/// # 为什么内部还是调老 CLI 的三个子命令
///
/// `art` / `modart` / `bake` 各自 100~270 行、且已充分验证（含 GPU、采样器对比、
/// 停止策略等分支）。把它们**整体**重写成库函数是一次高风险大改，收益只是"少一层 argv"。
/// ⇒ 本轮先做**编排 + 门禁 + 独立对拍**（这是 M2 真正缺的东西），
/// 把"拆成类型化步骤"留作后续（见 `doc/M2.md` 的待办）。
///
/// ⚠️ 阶段归属是**刻意**的：失败时能直接说出卡在第几步（老 CLI 的立身之本）。
pub fn build(opts: &BuildOpts) -> Result<BuildOutcome, BakerError> {
    if !opts.mesh.exists() {
        return Err(BakerError::new(Stage::Load, format!("找不到 {}", opts.mesh.display())));
    }
    std::fs::create_dir_all(&opts.work)
        .map_err(|e| BakerError::new(Stage::Prep, format!("建 {} 失败: {e}", opts.work.display())))?;

    // ── ② 预检（`[实测]` 教训：超出设计范围的输入必须**提前**警告，不能静默出数）
    let mesh_prep = load_prep_mesh(&opts.mesh).map_err(|e| BakerError::new(Stage::Load, e))?;
    let mats = load_materials_csv(&opts.materials_csv).map_err(|e| BakerError::new(Stage::Materials, e))?;
    let pf = crate::preflight::check(&mesh_prep, &mats,
        &crate::preflight::Opts { points: opts.points, rays: opts.rays, fs: opts.fs });
    if !pf.can_proceed() {
        let e = pf.errors().next().unwrap();
        return Err(BakerError::new(e_port(e.check), format!("预检不通过 `{}`：{}", e.check, e.detail)));
    }

    // ④ ART 积分（最贵的一步：鞋盒 6 patch 约 2 s，真实房间分钟级）
    run_cli(Stage::Integrate, &[
        "art".into(), opts.mesh.display().to_string(),
        "--materials".into(), opts.materials_csv.display().to_string(),
        "-o".into(), opts.work.display().to_string(),
        "--points".into(), opts.points.to_string(),
        "--rays".into(), opts.rays.to_string(),
        // `[S0-C]` 温湿度必须落进 ART —— 否则永远用默认 50 %RH/20 °C，
        // 与 BRAS 给出的实测值不符（CR4 是 20.9 °C / 37.5 %RH）。
        "--temperature".into(), format!("{}", opts.air.temperature_c),
        "--humidity".into(), format!("{}", opts.air.relative_humidity_pct),
        // 空气吸收口径：`center` = fc（BRAS/ISO），`lower` = fc/√2（raves）
        "--air-at".into(), match opts.air.band_eval {
            rart_core::phys::air::BandFreqEval::Center => "center".into(),
            rart_core::phys::air::BandFreqEval::LowerBoundary => "lower".into(),
        },
    ])?;

    // ⑤ MoD-ART 模态分解
    run_cli(Stage::Modal, &[
        "modart".into(), opts.work.display().to_string(),
        "--nev".into(), opts.nev.to_string(),
        "--fs".into(), opts.fs.to_string(),
        "--short-delay".into(), opts.short_delay.clone(),
    ])?;

    // ⑧ 打包产物
    run_cli(Stage::Package, &[
        "bake".into(), opts.work.display().to_string(),
        "-o".into(), opts.out.display().to_string(),
        "--nev".into(), opts.nev.to_string(),
        "--fs".into(), opts.fs.to_string(),
        "--short-delay".into(), opts.short_delay.clone(),
    ])?;

    let bundle = Bundle::read(&opts.out)
        .map_err(|e| BakerError::new(Stage::Package, format!("读回产物失败: {e}")))?;

    // 门禁 + 两条独立对拍
    let verdict = check_bundle(&bundle);
    if let Some(g) = verdict.errors().next() {
        return Err(BakerError::new(g.step, format!("门禁 `{}` 不通过：{}", g.check, g.detail)));
    }
    let t60 = t60_vs_analytic_with(&bundle, opts.air);
    let tilt = level_tilt(&bundle, opts.fs);
    Ok(BuildOutcome { bundle, verdict, t60, tilt, preflight: pf })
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

/// 委托给 `rart-core` 唯一 raves-OBJ 解析器（`PLAN22_6 Phase 3 / S1-C`）。
fn load_prep_mesh(path: &Path) -> Result<rart_core::room::prep::Mesh, String> {
    rart_core::Mesh::from_raves_obj(path, None)
}

pub fn load_materials_csv_public(path: &Path) -> Result<rart_core::bundle::Materials, String> {
    rart_core::bundle::Materials::from_raves_csv(path)
}

fn load_materials_csv(path: &Path) -> Result<rart_core::bundle::Materials, String> {
    rart_core::bundle::Materials::from_raves_csv(path)
}

fn run_cli(stage: Stage, args: &[String]) -> Result<(), BakerError> {
    let code = crate::legacy::run_baker(args.to_vec());
    if code != 0 {
        return Err(BakerError::new(stage, format!("老 CLI `{}` 退出码 {code}", args[0])));
    }
    Ok(())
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
    let bundled_edc = |band: usize| -> Option<rart_core::modart::edc::EdcResult> {
        if b.poles.band_summary.is_empty() {
            return None;
        }
        let fc = centers.get(band).copied();
        let entry = fc
            .and_then(|f| {
                b.poles
                    .band_summary
                    .iter()
                    .find(|s| s.band_hz.is_finite() && (s.band_hz - f).abs() / f.max(1.0) < 0.05)
            })
            .or_else(|| b.poles.band_summary.get(band))?;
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
    let summary = rart_core::late::band_t60_summary(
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
pub fn level_tilt(b: &Bundle, fs: f64) -> Vec<TiltRow> {
    use rart_core::room::absorption::N_BANDS;
    let (modal, _) = rart_core::late::pole_bands_from_bundle(&b.poles, N_BANDS, fs);
    let alpha = mean_alpha(b);
    let s = b.topology.surface_m2;
    let centers: Vec<f64> = if b.materials.band_centers_hz.is_empty() {
        vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0]
    } else { b.materials.band_centers_hz.clone() };
    // 扩散场：|P|² = ω² / (π A)，A = Σ α S
    let diffuse: Vec<f64> = (0..N_BANDS).map(|band| {
        let fc = centers.get(band).copied().unwrap_or(1000.0);
        let a = (alpha[band] * s).max(1e-12);
        rart_core::late::diffuse_pressure_sq(2.0 * std::f64::consts::PI * fc, a)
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
