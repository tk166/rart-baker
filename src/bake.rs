//! **侧车烘焙编排**：质量预设（`fast` / `full`）+ 声学构件合并 + 逐面材质 + 进度流。
//!
//! 这一层是 `rart-ar` 的 `baker_sidecar.rs` 直接对接的入口（`PLAN22_6 Phase 3B §3.3`）：
//!
//! ```text
//! rart-baker build room.obj --materials m.csv -o out.sabundle \
//!     --preset fast --extra-elements elements.json --face-materials faces.json --progress-jsonl
//! ```
//!
//! # 两个预设的口径
//!
//! | 预设 | 点/m² | 射线/半球 | 极点/带 | FEM | 典型用途 |
//! |---|---|---|---|---|---|
//! | `fast` | 8 | 256 | 4 | 不做 | 拖滑块时的**秒级**预览（A/B 立刻能听）|
//! | `full` | 20 | 500 | 6 | `--fem` 可选 | 出库/验收 |
//!
//! ⚠️ `fast` 的**几何**与 `full` 完全相同（同一份合并后的网格），差别只在采样密度与极点个数，
//! 所以两者能直接对比"同一房间的两档精度"，而不是"两个房间"。
//!
//! # 顺序为什么不能换
//!
//! `载入网格 → 变换（scale / Y-up→Z-up）→ 逐面材质 → 合并声学构件 → 预检 → ART → MoD-ART → 打包`
//!
//! 构件必须在 ART **之前**进网格：ART 只认"房间壳围出的空腔"，网之外的盒子等于不存在。

use std::path::{Path, PathBuf};
use std::time::Instant;

use rart_core::bundle::Materials;
use rart_core::phys::air::AirParams;
use serde::Serialize;

use crate::elements::{
    apply_face_materials, merge_elements, parse_elements_document, ElementMergeSummary,
    FaceMaterialSummary,
};
use crate::error::{BakerError, Stage};
use crate::leak::{probe_leaks, LeakProbeReport};
use crate::mesh_preflight::{
    from_core_mesh, transform_core_mesh, MeshPreflightReport, MeshTransform,
};
use crate::pipeline::{self, BandEnergyRow, BuildOpts, BuildOutcome};
use crate::progress::{DonePayload, StageProgress};

/// 烘焙质量预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BakePreset {
    /// Fast ART 预览：低采样、少极点、无 FEM —— 多秒级迭代用
    Fast,
    /// Full ART + MoD-ART（`--fem` 可再叠加低频模态）
    Full,
}

impl BakePreset {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fast" | "preview" | "draft" => Ok(BakePreset::Fast),
            "full" | "final" | "hq" => Ok(BakePreset::Full),
            other => Err(format!(
                "未知预设 `{other}`（可选 fast = Fast ART 预览 / full = Full ART + MoD-ART）"
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            BakePreset::Fast => "fast",
            BakePreset::Full => "full",
        }
    }

    /// ART 采样：点/m²（`raves` 默认 40；fast 故意更疏以换速度）。
    pub fn points(&self) -> f64 {
        match self {
            BakePreset::Fast => 8.0,
            BakePreset::Full => 20.0,
        }
    }

    /// ART 采样：射线/半球。
    pub fn rays(&self) -> usize {
        match self {
            BakePreset::Fast => 256,
            BakePreset::Full => 500,
        }
    }

    /// 每带极点个数。
    pub fn nev(&self) -> usize {
        match self {
            BakePreset::Fast => 4,
            BakePreset::Full => 6,
        }
    }

    /// 延迟量化采样率（只影响延迟精度，与物理无关）。
    pub fn fs(&self) -> f64 {
        2000.0
    }
}

/// 一次侧车烘焙的完整输入。
#[derive(Debug, Clone)]
pub struct BakeRequest {
    pub mesh: PathBuf,
    /// raves 格式材质表。`None` = 没有给（`rart-ar` 在没有 CSV 时就不传 `--materials`），
    /// 此时从 OBJ 的 `usemtl Patch_<k>_Mat_<name>` 名字反推一张表（内置预设优先、中性兜底 + 告警）。
    pub materials_csv: Option<PathBuf>,
    pub out: PathBuf,
    pub work: PathBuf,
    pub preset: BakePreset,
    /// `--extra-elements`：水密 `AbsorberBlock` / `AcousticBaffle` 清单
    pub extra_elements: Option<PathBuf>,
    /// `--face-materials`：逐面材质覆盖（`rart-ar` 的 5 层面材质绘制的产物）
    pub face_materials: Option<PathBuf>,
    /// `--require-geometry-id`：`--face-materials` / `--extra-elements` **必须**带顶层
    /// `obj_fnv1a64` 几何指纹，缺失即报错（`false` = 向后兼容：放行但告警）
    pub require_geometry_id: bool,
    /// 额外求低频声压模态（`--fem`）
    pub with_fem: bool,
    /// `--scale` / `--y-up-to-z-up`
    pub transform: MeshTransform,
    pub air: AirParams,
    /// 显式覆盖预设采样（`--points` / `--rays` / `--nev` / `--fs`）
    pub points: Option<f64>,
    pub rays: Option<usize>,
    pub nev: Option<usize>,
    pub fs: Option<f64>,
    pub short_delay: String,
}

impl BakeRequest {
    pub fn new(mesh: impl Into<PathBuf>, out: impl Into<PathBuf>) -> Self {
        Self {
            mesh: mesh.into(),
            materials_csv: None,
            out: out.into(),
            work: PathBuf::new(),
            preset: BakePreset::Full,
            extra_elements: None,
            face_materials: None,
            require_geometry_id: false,
            with_fem: false,
            transform: MeshTransform::default(),
            air: AirParams::default(),
            points: None,
            rays: None,
            nev: None,
            fs: None,
            short_delay: String::new(),
        }
    }

    /// 实际生效的 ART/MoD-ART 参数（显式覆盖优先于预设）。
    pub fn effective_points(&self) -> f64 {
        self.points.unwrap_or_else(|| self.preset.points())
    }
    pub fn effective_rays(&self) -> usize {
        self.rays.unwrap_or_else(|| self.preset.rays())
    }
    pub fn effective_nev(&self) -> usize {
        self.nev.unwrap_or_else(|| self.preset.nev())
    }
    pub fn effective_fs(&self) -> f64 {
        self.fs.unwrap_or_else(|| self.preset.fs())
    }

    /// **短延迟策略**（空串 = 报错，最严格）。
    ///
    /// 只要带了声学构件，就必然出现"盒体与墙之间 2 mm + 空腔"这种亚厘米路径：
    /// `[实测]` 4 块离墙 50 mm 的吸声板会造出 44 µs 的路径，
    /// 按 `fs = 2000` 只有 0.09 个样本 < 3 ⇒ `ShortDelay::Error` 会直接判烘焙失败。
    /// 那不是几何错，而是**延迟量化分辨率不够**，所以：
    ///
    /// * 显式 `--short-delay` 永远优先；
    /// * `fast` 预设（交互预览）默认 `clamp`；
    /// * 带 `--extra-elements` 时默认 `clamp`（参数化构件的亚厘米间隙是设计的一部分）；
    /// * 其余情况保持空串 = 报错（与 Phase 2 行为一致，不静默放宽判据）。
    pub fn effective_short_delay(&self) -> &str {
        if !self.short_delay.is_empty() {
            return &self.short_delay;
        }
        if self.preset == BakePreset::Fast || self.extra_elements.is_some() {
            "clamp"
        } else {
            ""
        }
    }
}

/// 给 `rart-ar` / 冒烟测试看的**结构化烘焙摘要**（`--progress-jsonl` 的 `done` 事件由它生成）。
#[derive(Debug, Clone, Serialize)]
pub struct BakeSummary {
    pub preset: String,
    pub bundle_path: String,
    /// 烘焙级告警（例如"没有材质表、用了推定材质"；构件/面材质的告警各自在子报告里）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// 喂给 ART 的材质表来源（CSV 路径，或 `null` = 从 OBJ 反推）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materials_csv: Option<String>,
    /// 6 个倍频程中心频率
    pub band_hz: Vec<f64>,
    /// 6 带 T20（`None` = 记录不足，不可测）
    pub t20_s: Vec<Option<f64>>,
    /// 6 带 T30
    pub t30_s: Vec<Option<f64>>,
    /// 6 带 D50（0–1）
    pub d50: Vec<Option<f64>>,
    /// **M2 质量门禁 ①**（T60 vs Eyring，判据 `max|err| < 15%`）。
    ///
    /// ⚠️ 这是**质量**判据，不是"烘焙成功与否"：重吸声房间（一堆 `AbsorberBlock`）本来就
    /// 容易超 15 %（ART 的扩散场极限 = Eyring，而强吸声时两种近似分道扬镳）。
    /// 所以侧车模式下它**不影响退出码**，只作为 `done` 事件里的一个字段交给 UI
    /// （HUD 可以标"质量警告"，但不能把一次成功写出产物的烘焙判成崩溃）。
    pub t60_gate_ok: bool,
    /// 该判据的最差逐带偏差（%）；无有效对比项时为 `None`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worst_t60_err_pct: Option<f64>,
    /// **几何泄漏探针**的逃逸射线数。
    ///
    /// 0 只表示"**本次采样**没检出逃逸"，**不是**闭合证明：闭合还要拓扑水密 + 全量采样
    /// （见 `crate::leak::LeakVerdict`）。有限条射线看得见"真开口"（> 0），
    /// 看不见小于采样步长的孔（`rs-review/audit-82beb0ff` 的 `hole.obj`）。
    pub escaped_rays: usize,
    /// ART 自己的 `raw_escaped`：掠射采样底噪（**不是**漏声判据，仅供诊断对比）
    pub art_escaped_rays: usize,
    /// 泄漏探针明细（含拓扑体检、采样覆盖率与结论，见 `crate::leak`）
    pub leak_probe: LeakProbeReport,
    /// ART 发射的射线总数
    pub total_rays: usize,
    pub num_triangles: usize,
    pub num_patches: usize,
    pub num_vertices: usize,
    /// 合并声学构件**之后**的几何预检（开放边/非流形/退化/尺度）
    pub mesh_preflight: MeshPreflightReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elements: Option<ElementMergeSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_materials: Option<FaceMaterialSummary>,
    pub points_per_sqm: f64,
    pub rays_per_hemisphere: usize,
    pub nev: usize,
    pub fs: f64,
    /// 实际生效的短延迟策略（空串 = 严格报错）
    pub short_delay: String,
    pub with_fem: bool,
    pub elapsed_ms: u64,
}

impl BakeSummary {
    /// 转成 JSONL 的 `done` 载荷。
    pub fn done_payload(&self) -> DonePayload {
        DonePayload {
            bundle_path: Some(self.bundle_path.clone()),
            band_hz: self.band_hz.clone(),
            t20_s: self.t20_s.clone(),
            t30_s: self.t30_s.clone(),
            d50: self.d50.clone(),
            escaped_rays: Some(self.escaped_rays),
            geometry_evidence: Some(serde_json::json!({
                "verdict": self.leak_probe.verdict_label(),
                "origins": self.leak_probe.num_origins,
                "triangles": self.leak_probe.num_triangles,
                "coverage_pct": self.leak_probe.coverage_pct,
                "area_coverage_pct": self.leak_probe.area_coverage_pct,
                "exhaustive": self.leak_probe.exhaustive,
                "open_edges": self.leak_probe.topology.open_edges,
                "non_manifold_edges": self.leak_probe.topology.non_manifold_edges,
                "degenerate_triangles": self.leak_probe.topology.degenerate_triangles,
            })),
            art_escaped_rays: Some(self.art_escaped_rays),
            total_rays: Some(self.total_rays),
            preset: Some(self.preset.clone()),
            num_triangles: Some(self.num_triangles),
            num_patches: Some(self.num_patches),
            t60_gate_ok: Some(self.t60_gate_ok),
            worst_t60_err_pct: self.worst_t60_err_pct,
        }
    }
}

/// 没给材质表时的**中性兜底**表面（α 0.12–0.20、s 0.20）：既不是全反射也不是吸声体。
pub const FALLBACK_ABSORPTION: [f64; 6] = [0.12, 0.12, 0.14, 0.16, 0.18, 0.20];
/// 见 [`FALLBACK_ABSORPTION`]。
pub const FALLBACK_SCATTERING: [f64; 6] = [0.20, 0.20, 0.20, 0.20, 0.20, 0.20];

/// 从 OBJ 的 `usemtl Patch_<k>_Mat_<name>` 反推一张材质表。
///
/// `rart-ar` 的 `baker_sidecar` **只在 CSV 真的存在时才传 `--materials`**
/// （它的面材质是 `--face-materials` 的内联系数给的），所以这个入口必须存在，
/// 否则整条侧车链路会在"没有材质 CSV"这个**正常**场景里退化成"参数错误"。
///
/// 规则（显式数据永远优先）：
/// 1. 名字命中内置预设（`mineral_wool_absorber` / `felt` / …，大小写与分隔符不敏感）⇒ 用预设；
/// 2. 否则用 [`FALLBACK_ABSORPTION`] / [`FALLBACK_SCATTERING`] 中性兜底，并在报表里告警；
/// 3. 之后 `--face-materials` 的声明与 `--extra-elements` 的内联系数照样覆盖。
///
/// 返回 `(材质表, 命中预设的名字, 用兜底的名字)`。
pub fn derive_materials_table(
    mesh: &Path,
) -> Result<(Materials, Vec<String>, Vec<String>), String> {
    let txt = std::fs::read_to_string(mesh)
        .map_err(|e| format!("读 {} 失败: {e}", mesh.display()))?;
    let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for line in txt.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = l.strip_prefix("usemtl") else {
            continue;
        };
        let tag = rest.trim();
        if tag.is_empty() {
            continue;
        }
        // 与 `Mesh::from_raves_obj` 同一口径：`_Mat_` 之后就是材质名
        names.insert(tag.split("_Mat_").nth(1).unwrap_or("default").to_string());
    }
    if names.is_empty() {
        names.insert("default".to_string());
    }
    let mut table = std::collections::BTreeMap::new();
    let mut preset_hits = Vec::new();
    let mut fallbacks = Vec::new();
    for name in names {
        let (alpha, scatter) = match crate::elements::BandMaterial::preset(&name) {
            Some(b) => {
                preset_hits.push(name.clone());
                (b.alpha, b.scatter)
            }
            None => {
                fallbacks.push(name.clone());
                (FALLBACK_ABSORPTION, FALLBACK_SCATTERING)
            }
        };
        table.insert(
            name,
            rart_core::bundle::Material {
                absorption: alpha.to_vec(),
                scattering: scatter.to_vec(),
                transmission_loss: Vec::new(),
            },
        );
    }
    Ok((
        Materials {
            band_centers_hz: crate::DEFAULT_BANDS_HZ.to_vec(),
            materials: table,
        },
        preset_hits,
        fallbacks,
    ))
}

/// 烘焙结果：`summary` 给机器，`outcome` 给人读报表与门禁。
#[derive(Debug)]
pub struct BakeResult {
    pub summary: BakeSummary,
    pub outcome: BuildOutcome,
}

/// **跑一次侧车烘焙**。
///
/// `progress` 在每个真实阶段边界被调用（见 [`crate::progress`]）；
/// `done` 由调用方在拿到 [`BakeResult`] 之后发出（它需要 `bundle_path` 等业务字段）。
pub fn bake(
    request: &BakeRequest,
    progress: &mut dyn FnMut(&StageProgress),
) -> Result<BakeResult, BakerError> {
    let started = Instant::now();
    if !request.mesh.exists() {
        return Err(BakerError::new(
            Stage::Load,
            format!("找不到网格 {}", request.mesh.display()),
        ));
    }
    if let Some(p) = &request.materials_csv {
        if !p.exists() {
            return Err(BakerError::new(
                Stage::Materials,
                format!("找不到材质表 {}", p.display()),
            ));
        }
    }
    if !is_obj(&request.mesh) {
        return Err(BakerError::new(
            Stage::Load,
            format!(
                "烘焙只接受 raves 命名的 OBJ（`usemtl Patch_<k>_Mat_<name>`），收到 {}。\
                 GLB/glTF 请先在 `rart-ar` 里完成面材质绘制再导出 OBJ",
                request.mesh.display()
            ),
        ));
    }

    // ── ① 材质 + 几何
    let mut warnings: Vec<String> = Vec::new();
    // 反推表里"用了中性兜底"的名字 —— 告警必须**等面材质刷完之后**再判定：
    // `rart-ar` 会把画过的面全部内联覆盖，那时这些名字已经没有任何三角形引用，
    // 报"α 是猜的"就是**假警报**（假警报会让真警报失效）。
    let mut derived_fallback_names: Vec<String> = Vec::new();
    let mut derived_summary: Option<(usize, Vec<String>)> = None;
    let mut mats: Materials = match &request.materials_csv {
        Some(p) => pipeline::load_materials_csv_public(p)
            .map_err(|e| BakerError::new(Stage::Materials, e))?,
        None => {
            // `rart-ar` 在"没有材质 CSV"时就不传 `--materials`（面材质走 `--face-materials`）
            let (derived, preset_hits, fallbacks) =
                derive_materials_table(&request.mesh).map_err(|e| {
                    BakerError::new(Stage::Materials, format!("反推材质表失败: {e}"))
                })?;
            derived_fallback_names = fallbacks;
            derived_summary = Some((derived.materials.len(), preset_hits));
            derived
        }
    };
    let mut mesh = rart_core::Mesh::from_raves_obj(&request.mesh, Some(&mats))
        .map_err(|e| BakerError::new(Stage::Load, e))?;
    let base_triangles = mesh.num_triangles();

    // ── ② 变换（单位换算 / Y-up→Z-up；纯旋转，不破绕序）
    if !request.transform.is_identity() {
        transform_core_mesh(&mut mesh, request.transform);
    }

    // ── ③ 逐面材质（必须早于构件合并：覆盖按下标/按 patch 寻址）
    let mut face_materials = None;
    if let Some(path) = &request.face_materials {
        let txt = std::fs::read_to_string(path).map_err(|e| {
            BakerError::new(
                Stage::Materials,
                format!("读逐面材质 {} 失败: {e}", path.display()),
            )
        })?;
        // 几何标识必须先对得上：换模型之后混用旧 `face_materials.json` 会让逐面覆盖
        // 落到别的面上（面序变了），而整条链路仍然 "成功" —— 这就是 `03`。
        // `[cross-review H1]` 文件里没有指纹时不能静默放行：默认给一条显式告警，
        // `--require-geometry-id` 下直接失败。
        warnings.extend(validate_face_materials_identity(
            &txt,
            &request.mesh,
            &path.display().to_string(),
            request.require_geometry_id,
        )?);
        let s = apply_face_materials(&mut mesh, &mut mats, &txt, &path.display().to_string())
            .map_err(|e| BakerError::new(Stage::Materials, e))?;
        face_materials = Some(s);
    }

    // ── ③.5 反推材质表的告警（**只报仍然被三角形引用的兜底材质**）
    // Count patches created by partial paint as part of the room.
    let base_patches = mesh.num_patches();
    if let Some((n_materials, preset_hits)) = &derived_summary {
        let referenced = referenced_material_names(&mesh, &mats);
        // ⚠️ 判据是**系数**而不是名字：`rart-ar` 的面材质常常沿用同一套预设名字
        // （OBJ 里叫 `Carpet`，`--face-materials` 里也叫 `Carpet`）——那时 `Carpet` 的系数
        // 早已被内联值覆盖，再报"α 是猜的"就是假警报。
        let still_guessed: Vec<&String> = derived_fallback_names
            .iter()
            .filter(|n| referenced.iter().any(|r| r == *n))
            .filter(|n| still_on_fallback(&mats, n))
            .collect();
        if still_guessed.is_empty() {
            warnings.push(format!(
                "未提供 --materials：已从 OBJ 的 usemtl 名字反推材质表（{n_materials} 个材质，\
                 命中内置预设 {} 个 {:?}）；其余名字已被 --face-materials 全覆盖，未使用中性兜底",
                preset_hits.len(),
                preset_hits
            ));
        } else {
            warnings.push(format!(
                "未提供 --materials：反推材质表（{n_materials} 个材质，命中内置预设 {} 个 {:?}），\
                 其中 {} 个表面**仍在用中性兜底**（α {:.2}–{:.2}）{:?} ⇒ 这些面的声学结果是猜的",
                preset_hits.len(),
                preset_hits,
                still_guessed.len(),
                FALLBACK_ABSORPTION[0],
                FALLBACK_ABSORPTION[5],
                still_guessed
            ));
        }
    }

    // ── ④ 声学构件 → 水密盒 → 合并进房间壳（ART 之前！）
    let mut elements = None;
    if let Some(path) = &request.extra_elements {
        let txt = std::fs::read_to_string(path).map_err(|e| {
            BakerError::new(
                Stage::Prep,
                format!("读声学构件 {} 失败: {e}", path.display()),
            )
        })?;
        // `[cross-review M3]` 构件清单也有自己的几何指纹：按 patch/面序合并，几何一变就会
        // 把板塞到别处（甚至越界）而烘焙照样 exit 0 ⇒ 与 `--face-materials` 同一套规则。
        // 只读一次、只解析一次：`parse_elements_document` 同时给出构件列表与顶层指纹。
        let (list, geometry_id) = parse_elements_document(&txt)
            .map_err(|e| BakerError::new(Stage::Prep, format!("{e}（{}）", path.display())))?;
        warnings.extend(check_geometry_id(
            geometry_id.as_deref(),
            &request.mesh,
            &path.display().to_string(),
            "--extra-elements",
            Stage::Prep,
            request.require_geometry_id,
        )?);
        let s = merge_elements(&mut mesh, &mut mats, &list)
            .map_err(|e| BakerError::new(Stage::Prep, e))?;
        elements = Some(s);
    }

    // ── ⑤ 合并后的几何预检（开放边/非流形/退化/尺度）
    let merged_preflight = from_core_mesh(&mesh);
    let mut detail = format!(
        "Loaded {} tris / {} patches",
        mesh.num_triangles(),
        mesh.num_patches()
    );
    if mesh.num_triangles() != base_triangles {
        detail.push_str(&format!(
            "（房间 {} tris / {} patches + 构件 {} tris / {} patches）",
            base_triangles,
            base_patches,
            mesh.num_triangles() - base_triangles,
            mesh.num_patches().saturating_sub(base_patches)
        ));
    }
    if !merged_preflight.is_watertight {
        detail.push_str(&format!(
            "；⚠️ 非水密：开放边 {}、非流形边 {}、退化三角形 {}",
            merged_preflight.open_boundary_edges.len(),
            merged_preflight.non_manifold_edges.len(),
            merged_preflight.degenerate_triangles.len()
        ));
    }
    progress(&StageProgress::new(crate::progress::Stage::LoadMesh, 8.0, detail));

    // ── ⑥ 几何泄漏探针：检出逃逸 ⇒ 确实有开口；零逃逸只说明"本次采样没看见"
    //    （闭合结论要拓扑水密 + 全量采样一起满足，见 `crate::leak::LeakVerdict`）
    let leak_probe = probe_leaks(&mesh);
    // ── ⑥.5 **零逃逸不是闭合证明**：拓扑、覆盖率、采样结果分别写进告警（`10`）
    warnings.extend(leak_evidence_warnings(
        &leak_probe,
        merged_preflight.is_watertight,
        merged_preflight.open_boundary_edges.len(),
        merged_preflight.non_manifold_edges.len(),
        merged_preflight.degenerate_triangles.len(),
    ));

    // ── ⑦ 烘焙（ART → MoD-ART → 打包 → 门禁），进度由 pipeline 真实回调
    let short_delay = request.effective_short_delay().to_string();
    let opts = BuildOpts {
        mesh: request.mesh.clone(),
        // `build_from_parts` 不再从磁盘读材质/网格，这两个字段只是 recipe 侧的记录
        materials_csv: request.materials_csv.clone().unwrap_or_default(),
        out: request.out.clone(),
        work: request.work.clone(),
        points: request.effective_points(),
        rays: request.effective_rays(),
        nev: request.effective_nev(),
        fs: request.effective_fs(),
        short_delay: short_delay.clone(),
        air: request.air,
    };
    let num_vertices = mesh.num_vertices();
    let num_triangles = mesh.num_triangles();
    let num_patches = mesh.num_patches();
    let outcome = pipeline::build_from_parts(&opts, mats, mesh, request.with_fem, progress)?;

    // ── ⑧ 逐带指标（T20 / T30 / D50 同源，`d50` 由 EDC 反向积分直接给出）
    let band_hz: Vec<f64> = if outcome.bundle.materials.band_centers_hz.is_empty() {
        crate::DEFAULT_BANDS_HZ.to_vec()
    } else {
        outcome.bundle.materials.band_centers_hz.clone()
    };
    let rows: Vec<BandEnergyRow> = if outcome.bands.is_empty() {
        band_hz
            .iter()
            .map(|&fc| BandEnergyRow { band_hz: fc, t20_s: None, t30_s: None, d50: None })
            .collect()
    } else {
        outcome.bands.clone()
    };
    // ── ⑨ M2 质量门禁 ①（T60 vs Eyring）：**只作为质量信号**，不再是"成功/失败"
    let (t60_gate_ok, worst_t60_err_pct) = t60_gate(&outcome.t60);
    let summary = BakeSummary {
        preset: request.preset.as_str().to_string(),
        bundle_path: request.out.display().to_string(),
        warnings,
        materials_csv: request
            .materials_csv
            .as_ref()
            .map(|p| p.display().to_string()),
        band_hz,
        t20_s: rows.iter().map(|r| r.t20_s).collect(),
        t30_s: rows.iter().map(|r| r.t30_s).collect(),
        d50: rows.iter().map(|r| r.d50).collect(),
        t60_gate_ok,
        worst_t60_err_pct,
        escaped_rays: leak_probe.escaped_rays,
        art_escaped_rays: outcome.art_escaped_rays,
        leak_probe,
        total_rays: outcome.art_total_rays,
        num_triangles,
        num_patches,
        num_vertices,
        mesh_preflight: merged_preflight,
        elements,
        face_materials,
        points_per_sqm: opts.points,
        rays_per_hemisphere: opts.rays,
        nev: opts.nev,
        fs: opts.fs,
        short_delay,
        with_fem: request.with_fem,
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    Ok(BakeResult { summary, outcome })
}

/// **M2 质量门禁 ①**：逐带 `|T60(模态) − T60(Eyring)| / T60(Eyring) < 15 %`。
///
/// 返回 `(是否通过, 最差偏差%)`；`outcome.t60` 里没有有限对比项时判**不通过**（`None`），
/// 与 `main.rs` 旧口径保持一致——旧行为是"没有有效对比项 ⇒ ❌"。
///
/// ⚠️ 这是**质量**判据：强吸声房间（一堆 `AbsorberBlock`）本来就容易超 15 %，因为 ART 的
/// 扩散场极限是 Eyring、而强吸声时两个近似会分道扬镳。所以它只进 `done` 事件（HUD 标"质量警告"），
/// **不**决定侧车进程的退出码（见 [`exit_code`]）。
pub fn t60_gate(rows: &[crate::pipeline::T60Row]) -> (bool, Option<f64>) {
    let worst = rows
        .iter()
        .filter_map(|r| r.err_vs_eyring_pct.is_finite().then_some(r.err_vs_eyring_pct.abs()))
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |a| a.max(v))));
    match worst {
        Some(w) => (w < 15.0, Some(w)),
        None => (false, None),
    }
}

/// **退出码口径**（`[cross-review M2]` 修正）。
///
/// | 模式 | 产物写成 | M2 质量门禁 | 退出码 |
/// |---|---|---|---|
/// | 侧车（`--progress-jsonl` / `--preset fast` / `--extra-elements`）| ✅ | ✅ | `0` |
/// | 侧车 | ✅ | ❌ | **`0`**（质量警告，不是崩溃）|
/// | 侧车 | ❌ | — | `1`（在 `bake()` 里就以错误返回，走不到这里）|
/// | legacy `build`（无上述任何开关）| ✅ | ✅ | `0` |
/// | legacy `build` | ✅ | ❌ | `1`（保持 Phase 2 的 CI 门禁语义不变）|
///
/// 旧行为把"质量门禁没过"和"烘焙崩了"都用 `1` 表达：`rart-ar` 的重吸声房间（一堆
/// `AbsorberBlock`）会**必然**触发 15 % 判据，于是"成功写出 `.sabundle`"被 HUD 标成失败。
/// 侧车模式下退出码只回答一个问题：**产物写成了没有**。
pub fn exit_code(t60_gate_ok: bool, sidecar_mode: bool) -> i32 {
    if sidecar_mode || t60_gate_ok {
        0
    } else {
        1
    }
}

/// 该材质**现在是否仍然是中性兜底**（系数与 [`FALLBACK_ABSORPTION`]/[`FALLBACK_SCATTERING`] 完全一致）。
///
/// 用来判"这个面的声学系数到底还是不是猜的"：名字相同不算数——`--face-materials` 会用内联值
/// 覆盖同名材质（OBJ 与面材质用同一个预设名字是常态），那时的系数已经是真实数据。
pub fn still_on_fallback(mats: &Materials, name: &str) -> bool {
    match mats.materials.get(name) {
        Some(m) => {
            m.absorption == FALLBACK_ABSORPTION.to_vec()
                && m.scattering == FALLBACK_SCATTERING.to_vec()
        }
        None => false,
    }
}

/// **当前网格里还有哪些材质名被三角形实际引用**（按名字排序、去重）。
///
/// 反推材质表的告警靠它判"兜底材质到底有没有被真的用上"：`rart-ar` 把画过的面全部内联覆盖，
/// 那些名字虽然还在表里，但已经没有三角形引用 ⇒ 不该报"α 是猜的"。
pub fn referenced_material_names(mesh: &rart_core::Mesh, mats: &Materials) -> Vec<String> {
    let names: Vec<&String> = mats.materials.keys().collect();
    let mut used = std::collections::BTreeSet::new();
    for &mid in &mesh.material_ids {
        if let Some(n) = names.get(mid as usize) {
            used.insert((*n).clone());
        }
    }
    used.into_iter().collect()
}

/// 从 JSON 顶层取几何指纹 `obj_fnv1a64`。
///
/// `Ok(None)` = 字段根本没出现（旧导出 / 手写文件）；`Ok(Some(hex))` = 出现了；
/// `Err` = 出现了但不是非空字符串（`null` / `""` / `" "` / 数字）——文件坏了，
/// 不能把它当成"没有指纹"轻轻放过。
fn geometry_id_from_root(
    root: &serde_json::Value,
    source: &str,
    stage: Stage,
) -> Result<Option<String>, BakerError> {
    let Some(v) = root.get("obj_fnv1a64") else {
        return Ok(None);
    };
    let want = v
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BakerError::new(stage, format!("{source}: invalid obj_fnv1a64")))?;
    Ok(Some(want.to_string()))
}

/// 几何指纹校验（`--face-materials` / `--extra-elements` 共用同一套规则）。
///
/// `[cross-review H1 / M3]` 只对"有指纹且不一致"报错是不够的：旧导出**根本没有**这个字段，
/// 于是"换过模型 + 旧逐面/旧构件数据"这条路（面序对不上 ⇒ 刷错面/塞错位置）依然畅通，
/// 而报表里看不出任何异常。所以缺失时：
///
/// * 默认（`require == false`）⇒ **放行但必须留痕**：返回一条显式告警，绝不假装校验过；
/// * `--require-geometry-id`（`require == true`）⇒ 直接 `Err`，不给"悄悄按旧面序刷"的机会。
///
/// * 字段存在且一致 ⇒ 放行，不产生告警；
/// * 字段存在但不同 ⇒ `Err`（绝不继续烘焙）。
///
/// 返回的 `Vec<String>` 是必须并进烘焙告警的兼容提示（缺失指纹时一条；其余为空）。
fn check_geometry_id(
    want: Option<&str>,
    mesh: &Path,
    source: &str,
    what: &str,
    stage: Stage,
    require: bool,
) -> Result<Vec<String>, BakerError> {
    let Some(want) = want else {
        if require {
            return Err(BakerError::new(
                stage,
                format!(
                    "{source}: `--require-geometry-id` 要求 {what} 顶层带 `obj_fnv1a64` 几何指纹，\
                     但文件里没有 ⇒ 无法确认这份数据还属于当前网格（面序可能已经变了），\
                     拒绝烘焙；请用当前网格重新导出，或去掉 --require-geometry-id 接受兼容放行"
                ),
            ));
        }
        return Ok(vec![format!(
            "{what} 缺少 obj_fnv1a64 几何指纹，已按旧版兼容放行（无法校验是否匹配当前网格）"
        )]);
    };
    let bytes = std::fs::read(mesh).map_err(|e| {
        BakerError::new(
            stage,
            format!("读网格 {} 失败（校验 {what} 的几何指纹）: {e}", mesh.display()),
        )
    })?;
    let got = rart_core::bundle::fnv1a64_hex(&bytes);
    if !got.eq_ignore_ascii_case(want) {
        return Err(BakerError::new(
            stage,
            format!(
                "{source}: obj_fnv1a64 = {want} 与本次网格 {} 的 {got} 不一致 ⇒ {what} 是按\
                 另一份几何导出的（面序对不上会刷错面），拒绝应用；请重新导出",
                mesh.display()
            ),
        ));
    }
    Ok(Vec::new())
}

/// 校验 `--face-materials` 的**几何标识**（顶层可选字段 `obj_fnv1a64`）。
///
/// `[03]` 的第二半：`rart-ar` 换过模型之后，旧的 `face_materials.json` 仍可能被拼进请求，
/// 逐面覆盖就会按**旧面序**落到新几何的别的面上，而烘焙照样 `exit 0`。
/// `rart-ar` 导出时把当时 `room.obj` 的 FNV-1a 64 写进这个字段，这里拿实际 OBJ 字节对比。
///
/// `[cross-review H1]` 字段缺失时**不再静默**：返回一条兼容告警（`require == true` 时改为
/// 硬 `Err`），让"没法校验"这件事在报表里看得见。
pub fn validate_face_materials_identity(
    txt: &str,
    mesh: &Path,
    source: &str,
    require: bool,
) -> Result<Vec<String>, BakerError> {
    let parsed: serde_json::Value = serde_json::from_str(txt)
        .map_err(|e| BakerError::new(Stage::Materials, format!("{source} 解析失败: {e}")))?;
    let want = geometry_id_from_root(&parsed, source, Stage::Materials)?;
    check_geometry_id(
        want.as_deref(),
        mesh,
        source,
        "--face-materials",
        Stage::Materials,
        require,
    )
}

/// 校验 `--extra-elements` 的**几何标识**（顶层可选字段 `obj_fnv1a64`，`[cross-review M3]`）。
///
/// 与 `--face-materials` 同一套规则：构件按 patch / 面序合并进房间壳，几何一变，旧清单就会
/// 把吸声板塞到墙上别的位置（甚至越界），而烘焙照样 `exit 0`。
pub fn validate_extra_elements_identity(
    txt: &str,
    mesh: &Path,
    source: &str,
    require: bool,
) -> Result<Vec<String>, BakerError> {
    let (_, geometry_id) = parse_elements_document(txt)
        .map_err(|e| BakerError::new(Stage::Prep, format!("{e}（{source}）")))?;
    check_geometry_id(
        geometry_id.as_deref(),
        mesh,
        source,
        "--extra-elements",
        Stage::Prep,
        require,
    )
}

/// 把**泄漏证据的三项**（拓扑 / 采样覆盖率 / 本次采样结果）分别翻成告警。
///
/// `[10]` 的实质：`escaped_rays == 0` 只说明"这次采样没看见开口"。
/// `hole.obj` 前墙留 2 cm 三角孔时，408 条探针射线零逃逸、内部质量门禁还通过了，
/// 但拓扑有 3 条开放边（`rs-review/audit-82beb0ff/hole.log`）。所以：
///
/// * **检出逃逸** ⇒ 直接说确实有开口（肯定证据，比零逃逸强得多）；
/// * **拓扑不水密** ⇒ 明说"零逃逸不能当闭合证据"，并给出开放边/非流形边条数；
/// * **采样被削减** ⇒ 明说结论只描述这次采样（起点/方向不是全量）。
///
/// 三者都通过（拓扑水密 + 全量采样 + 零逃逸）时才不产生告警。
pub fn leak_evidence_warnings(
    probe: &LeakProbeReport,
    topology_watertight: bool,
    open_edges: usize,
    non_manifold_edges: usize,
    degenerate_triangles: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    if probe.escaped_rays > 0 {
        out.push(format!(
            "几何泄漏：{} 条探针射线逃逸（来自 {} 个三角形对面，共 {} 条射线）⇒ 壳体确实有开口，\
             闭合判据不成立（拓扑开放边 {}、非流形边 {}）",
            probe.escaped_rays, probe.escaped_origins, probe.total_rays, open_edges, non_manifold_edges
        ));
        return out;
    }
    if !topology_watertight {
        out.push(format!(
            "几何泄漏：本次探针**未检出逃逸**，但拓扑不水密（开放边 {open_edges}、非流形边 \
             {non_manifold_edges}、退化三角形 {degenerate_triangles}）⇒ 不能据此判\"闭合\"；\
             零逃逸只描述这 {} 条射线的采样（覆盖面数 {:.1}%、面积 {:.1}%）",
            probe.total_rays, probe.coverage_pct, probe.area_coverage_pct
        ));
    }
    if !probe.exhaustive {
        out.push(format!(
            "几何泄漏探针被削减（起点 {}/{} 个三角形、方向 {}/{}）⇒ 本次零逃逸只是这次采样的\
             结论，不是闭合证明；要闭合结论请提高探针预算，或看拓扑体检",
            probe.num_origins,
            probe.num_triangles,
            probe.rays_per_origin,
            crate::leak::DIRECTIONS
        ));
    }
    out
}

fn is_obj(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("obj"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_documented_budgets() {
        assert_eq!(BakePreset::parse("fast").unwrap(), BakePreset::Fast);
        assert_eq!(BakePreset::parse("FAST").unwrap(), BakePreset::Fast);
        assert_eq!(BakePreset::parse("preview").unwrap(), BakePreset::Fast);
        assert_eq!(BakePreset::parse("full").unwrap(), BakePreset::Full);
        assert!(BakePreset::parse("ultra").is_err());
        assert!(BakePreset::Fast.points() < BakePreset::Full.points());
        assert!(BakePreset::Fast.rays() < BakePreset::Full.rays());
        assert!(BakePreset::Fast.nev() < BakePreset::Full.nev());
        assert_eq!(BakePreset::Fast.as_str(), "fast");
        assert_eq!(BakePreset::Full.as_str(), "full");
    }

    #[test]
    fn explicit_overrides_win_over_preset() {
        let mut r = BakeRequest::new("m.obj", "out.sabundle");
        r.materials_csv = Some(PathBuf::from("m.csv"));
        r.preset = BakePreset::Fast;
        assert_eq!(r.effective_points(), BakePreset::Fast.points());
        r.points = Some(40.0);
        r.rays = Some(2000);
        r.nev = Some(8);
        r.fs = Some(5000.0);
        assert_eq!(r.effective_points(), 40.0);
        assert_eq!(r.effective_rays(), 2000);
        assert_eq!(r.effective_nev(), 8);
        assert_eq!(r.effective_fs(), 5000.0);
    }

    fn t60_row(err: f64) -> crate::pipeline::T60Row {
        crate::pipeline::T60Row {
            band_hz: 1000.0,
            t60_modal: 0.5,
            t60_sabine: 0.5,
            t60_eyring: 0.5,
            err_vs_eyring_pct: err,
            method: "edc".into(),
        }
    }

    /// `[cross-review M2]` 退出码必须把"产物写成"与"质量门禁"分开。
    #[test]
    fn exit_code_separates_quality_gate_from_bake_success() {
        // 侧车模式：产物写成 ⇒ 0（质量门禁没过也只是警告，不是崩溃）
        assert_eq!(exit_code(true, true), 0);
        assert_eq!(exit_code(false, true), 0, "重吸声房间不该被判成失败");
        // legacy build：保持 Phase 2 的 CI 门禁语义
        assert_eq!(exit_code(true, false), 0);
        assert_eq!(exit_code(false, false), 1);
    }

    #[test]
    fn t60_gate_uses_the_worst_band_and_needs_at_least_one_comparable_band() {
        assert_eq!(t60_gate(&[t60_row(3.0), t60_row(-14.9)]), (true, Some(14.9)));
        assert_eq!(t60_gate(&[t60_row(3.0), t60_row(-15.0)]), (false, Some(15.0)));
        assert_eq!(
            t60_gate(&[t60_row(3.0), t60_row(-42.5)]),
            (false, Some(42.5)),
            "重吸声房间的典型偏差必须被如实报出来"
        );
        // 没有有限对比项 ⇒ 不通过（与旧口径一致），且没有最差值
        assert_eq!(t60_gate(&[]), (false, None));
        assert_eq!(t60_gate(&[t60_row(f64::NAN)]), (false, None));
    }

    #[test]
    fn non_obj_mesh_is_refused_with_migration_hint() {
        let msgs: Vec<String> = ["room.glb", "room.gltf", "room.txt"]
            .iter()
            .map(|n| {
                assert!(!is_obj(Path::new(n)), "{n} 不该被当作 OBJ");
                n.to_string()
            })
            .collect();
        assert_eq!(msgs.len(), 3);
        assert!(is_obj(Path::new("room.OBJ")));
    }

    #[test]
    fn missing_inputs_fail_at_the_right_stage() {
        let r = BakeRequest::new("no_such_room.obj", "out.sabundle");
        let err = bake(&r, &mut |_| {}).unwrap_err();
        assert_eq!(err.stage, Stage::Load);

        let dir = std::env::temp_dir().join(format!("rart_baker_bake_req_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("r.obj");
        std::fs::write(&obj, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        // 显式给了一个不存在的材质表 ⇒ 必须在 Materials 阶段报错
        let mut r2 = BakeRequest::new(&obj, dir.join("o.sabundle"));
        r2.materials_csv = Some(PathBuf::from("no_such.csv"));
        let err = bake(&r2, &mut |_| {}).unwrap_err();
        assert_eq!(err.stage, Stage::Materials);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `rart-ar` 在"没有材质 CSV"时就不传 `--materials`：反推材质表必须能跑通，
    /// 并且**内置预设优先、未知名字用中性兜底 + 告警**。
    #[test]
    fn materials_table_can_be_derived_from_obj_usemtl_names() {
        let dir = std::env::temp_dir().join(format!("rart_baker_derive_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("room.obj");
        std::fs::write(
            &obj,
            "\
v 0 0 0
v 6 0 0
v 0 5 0
v 0 0 3
usemtl Patch_1_Mat_Mineral_Wool_Absorber
f 1 2 3
usemtl Patch_2_Mat_Mystery_Fabric
f 1 3 4
",
        )
        .unwrap();
        let (mats, preset_hits, fallbacks) = derive_materials_table(&obj).unwrap();
        assert_eq!(mats.band_centers_hz, crate::DEFAULT_BANDS_HZ.to_vec());
        assert_eq!(mats.materials.len(), 2);
        assert_eq!(preset_hits, vec!["Mineral_Wool_Absorber".to_string()]);
        assert_eq!(fallbacks, vec!["Mystery_Fabric".to_string()]);
        // 预设命中 ⇒ 1 kHz 强吸；未知名字 ⇒ 中性兜底（既不是 0 也不是 1）
        assert!(mats.materials["Mineral_Wool_Absorber"].absorption[3] > 0.9);
        assert_eq!(
            mats.materials["Mystery_Fabric"].absorption.to_vec(),
            FALLBACK_ABSORPTION.to_vec()
        );

        // 没有 usemtl 的 OBJ 也要给出可用表（默认材质名）
        let plain = dir.join("plain.obj");
        std::fs::write(&plain, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let (m, _, fb) = derive_materials_table(&plain).unwrap();
        assert_eq!(m.materials.len(), 1);
        assert!(m.materials.contains_key("default"));
        assert_eq!(fb, vec!["default".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 兜底材质的告警必须**只针对仍被引用的名字**：被 `--face-materials` 全面覆盖之后不能再报。
    #[test]
    fn referenced_material_names_track_what_is_actually_used() {
        use rart_core::bundle::Material;
        let dir = std::env::temp_dir().join(format!("rart_baker_refs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("room.obj");
        std::fs::write(
            &obj,
            "\
v 0 0 0
v 6 0 0
v 0 5 0
v 0 0 3
usemtl Patch_1_Mat_Mystery_A
f 1 2 3
usemtl Patch_2_Mat_Mystery_B
f 1 3 4
",
        )
        .unwrap();
        let (mut mats, _, fallbacks) = derive_materials_table(&obj).unwrap();
        assert_eq!(
            fallbacks,
            vec!["Mystery_A".to_string(), "Mystery_B".to_string()],
            "Carpet/Drywall 现在是预设，必须用真正未知的名字测兜底"
        );
        // 反推出来的名字**确实**还在兜底系数上
        assert!(still_on_fallback(&mats, "Mystery_A"));
        assert!(still_on_fallback(&mats, "Mystery_B"));
        // 反推表的键序（BTreeMap）就是 material_id 顺序
        let mesh = rart_core::Mesh::from_raves_obj(&obj, Some(&mats)).unwrap();
        assert_eq!(
            referenced_material_names(&mesh, &mats),
            vec!["Mystery_A".to_string(), "Mystery_B".to_string()]
        );

        // 把两个面都刷成 "Painted"（内联系数）⇒ 兜底名字不再被引用
        mats.materials.insert(
            "Painted".to_string(),
            Material {
                absorption: vec![0.1; 6],
                scattering: vec![0.1; 6],
                transmission_loss: Vec::new(),
            },
        );
        let painted_id = mats.materials.keys().position(|k| k == "Painted").unwrap() as u32;
        let mut mesh = mesh;
        for mid in mesh.material_ids.iter_mut() {
            *mid = painted_id;
        }
        assert_eq!(
            referenced_material_names(&mesh, &mats),
            vec!["Painted".to_string()],
            "全覆盖之后不该再有兜底名字被引用"
        );
        // 同名覆盖：名字还叫 Mystery_A，但系数已是内联值 ⇒ 不再算"猜的"
        mats.materials.insert(
            "Mystery_A".to_string(),
            Material {
                absorption: vec![0.05, 0.10, 0.20, 0.45, 0.65, 0.70],
                scattering: vec![0.1; 6],
                transmission_loss: Vec::new(),
            },
        );
        assert!(
            !still_on_fallback(&mats, "Mystery_A"),
            "同名被内联系数覆盖后不该再报兜底"
        );
        assert!(still_on_fallback(&mats, "Mystery_B"), "没被覆盖的仍是兜底");
        assert!(!still_on_fallback(&mats, "Nonexistent"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `[03]`：`--face-materials` 的 `obj_fnv1a64` 与本次 OBJ 不一致 ⇒ `Stage::Materials`；
    /// 旧文件没有这个字段 ⇒ 兼容放行，但必须**留痕**（`[cross-review H1]`）。
    #[test]
    fn face_materials_geometry_identity_is_checked_when_present() {
        let dir = std::env::temp_dir().join(format!("rart_baker_fnv_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("room.obj");
        let obj_text = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        std::fs::write(&obj, obj_text).unwrap();
        let digest = rart_core::bundle::fnv1a64_hex(obj_text.as_bytes());

        // ① 缺失字段：旧导出/手写文件 ⇒ 放行，但必须给出一条显式告警（不假装校验过）
        let legacy = r#"{"overrides":[{"triangles":[0],"material":"felt"}]}"#;
        let warns = validate_face_materials_identity(legacy, &obj, "fm.json", false).unwrap();
        assert_eq!(warns.len(), 1, "缺失指纹必须留痕：{warns:?}");
        assert!(warns[0].contains("--face-materials"), "{warns:?}");
        assert!(warns[0].contains("obj_fnv1a64"), "{warns:?}");
        assert!(warns[0].contains("兼容放行"), "{warns:?}");
        // `--require-geometry-id`：同样的文件必须硬失败，且点名参数
        let err = validate_face_materials_identity(legacy, &obj, "fm.json", true).unwrap_err();
        assert_eq!(err.stage, Stage::Materials);
        assert!(err.detail.contains("--require-geometry-id"), "{}", err.detail);

        // ② 一致 ⇒ 放行且**不产生**告警
        let ok = format!(r#"{{"obj_fnv1a64":"{digest}","overrides":[]}}"#);
        assert!(validate_face_materials_identity(&ok, &obj, "fm.json", true)
            .unwrap()
            .is_empty());

        // ③ 不一致（换过模型）⇒ Materials 阶段报错，并点名两边的标识
        for invalid in [r#"{"obj_fnv1a64":null}"#, r#"{"obj_fnv1a64":" "}"#] {
            assert!(validate_face_materials_identity(invalid, &obj, "fm.json", false).is_err());
        }
        let bad = r#"{"obj_fnv1a64":"0000000000000000","overrides":[]}"#;
        let err = validate_face_materials_identity(bad, &obj, "fm.json", false).unwrap_err();
        assert_eq!(err.stage, Stage::Materials);
        assert!(err.detail.contains("不一致"), "{}", err.detail);
        assert!(err.detail.contains("0000000000000000"), "{}", err.detail);
        assert!(err.detail.contains(&digest), "{}", err.detail);

        // ④ 大小写不敏感（hex 常被大写写出来）
        let upper = format!(r#"{{"obj_fnv1a64":"{}","overrides":[]}}"#, digest.to_uppercase());
        assert!(validate_face_materials_identity(&upper, &obj, "fm.json", false)
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `[cross-review M3]` `--extra-elements` 的 `obj_fnv1a64`：一致 ⇒ 放行；
    /// 不一致 ⇒ `Stage::Prep` 硬报错（绝不带着错配的构件继续烘焙）；
    /// 缺失 ⇒ 默认告警放行，`--require-geometry-id` 下硬报错。
    #[test]
    fn extra_elements_geometry_identity_is_checked_when_present() {
        let dir = std::env::temp_dir().join(format!("rart_baker_fnv_el_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("room.obj");
        let obj_text = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        std::fs::write(&obj, obj_text).unwrap();
        let digest = rart_core::bundle::fnv1a64_hex(obj_text.as_bytes());
        let element = r#"{"id":"A1","kind":"absorber_block","width_m":1.2,"height_m":0.6,
                          "thickness_m":0.1,"center":[1,2,1.5]}"#;

        // ① 一致（大小写不敏感）⇒ 放行且无告警
        let ok = format!(r#"{{"obj_fnv1a64":"{}","elements":[{element}]}}"#, digest.to_uppercase());
        let warns = validate_extra_elements_identity(&ok, &obj, "el.json", true).unwrap();
        assert!(warns.is_empty(), "{warns:?}");

        // ② 不一致 ⇒ Prep 阶段硬报错，点名两边的指纹
        let bad = format!(r#"{{"obj_fnv1a64":"0000000000000000","elements":[{element}]}}"#);
        let err = validate_extra_elements_identity(&bad, &obj, "el.json", false).unwrap_err();
        assert_eq!(err.stage, Stage::Prep);
        assert!(err.detail.contains("不一致"), "{}", err.detail);
        assert!(err.detail.contains("--extra-elements"), "{}", err.detail);
        assert!(err.detail.contains(&digest), "{}", err.detail);

        // ③ 缺失 ⇒ 默认告警放行（点名兼容），`--require-geometry-id` 下硬报错
        let missing = format!(r#"{{"elements":[{element}]}}"#);
        let warns = validate_extra_elements_identity(&missing, &obj, "el.json", false).unwrap();
        assert_eq!(warns.len(), 1, "{warns:?}");
        assert!(warns[0].contains("--extra-elements"), "{warns:?}");
        assert!(warns[0].contains("兼容放行"), "{warns:?}");
        let err = validate_extra_elements_identity(&missing, &obj, "el.json", true).unwrap_err();
        assert_eq!(err.stage, Stage::Prep);
        assert!(err.detail.contains("--require-geometry-id"), "{}", err.detail);

        // ④ 裸数组形态没有顶层 ⇒ 同样按"缺失"处理（不能假装校验过）
        let bare = format!("[{element}]");
        assert_eq!(
            validate_extra_elements_identity(&bare, &obj, "el.json", false)
                .unwrap()
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn leak_probe(
        escaped: usize,
        open_edges: usize,
        exhaustive: bool,
    ) -> LeakProbeReport {
        use crate::leak::TopologyReport;
        LeakProbeReport {
            num_origins: if exhaustive { 20 } else { 8 },
            rays_per_origin: if exhaustive { 24 } else { 8 },
            total_rays: 480,
            escaped_rays: escaped,
            escaped_origins: if escaped > 0 { 1 } else { 0 },
            offset_m: 1e-3,
            subsampled: !exhaustive,
            num_triangles: 20,
            coverage_pct: if exhaustive { 100.0 } else { 40.0 },
            area_coverage_pct: if exhaustive { 100.0 } else { 40.0 },
            exhaustive,
            topology: TopologyReport {
                num_triangles: 20,
                open_edges,
                non_manifold_edges: 0,
                degenerate_triangles: 0,
            },
        }
    }

    /// `[10]`：拓扑 / 覆盖率 / 采样结果必须**分开**报，零逃逸不许被当成闭合。
    #[test]
    fn leak_evidence_warnings_separate_topology_coverage_and_escapes() {
        // 三项都合格（拓扑水密 + 全量采样 + 零逃逸）⇒ 没有告警
        assert!(leak_evidence_warnings(&leak_probe(0, 0, true), true, 0, 0, 0).is_empty());

        // 真检出逃逸 ⇒ 肯定证据
        let w = leak_evidence_warnings(&leak_probe(12, 0, true), true, 0, 0, 0);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("确实有开口"), "{}", w[0]);

        // 零逃逸但拓扑有开放边（hole.obj 的形状）⇒ 明说不能当闭合证据
        let w = leak_evidence_warnings(&leak_probe(0, 3, true), false, 3, 0, 0);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("未检出逃逸"), "{}", w[0]);
        assert!(w[0].contains("开放边 3"), "{}", w[0]);
        assert!(w[0].contains("不能据此判"), "{}", w[0]);

        // 零逃逸但采样被削减 ⇒ 只说"这次采样"
        let w = leak_evidence_warnings(&leak_probe(0, 0, false), true, 0, 0, 0);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("削减"), "{}", w[0]);
        assert!(w[0].contains("8/20"), "{}", w[0]);

        // 两者都不满足 ⇒ 两条告警都要出现
        let w = leak_evidence_warnings(&leak_probe(0, 3, false), false, 3, 0, 0);
        assert_eq!(w.len(), 2, "{w:?}");
    }
}
