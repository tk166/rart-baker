//! **参数化声学构件**（`AbsorberBlock` / `AcousticBaffle`）→ 水密盒网格 → 合并进烘焙几何。
//!
//! # 为什么必须"合并进房间壳"而不是单独烘焙
//!
//! ART 是**封闭腔内的辐射度积分**：它只认"房间壳围出来的空腔"。用户摆的吸声板在物理上是
//! 空腔里的**实心障碍物**，它们的表面同样是声学边界 ⇒ 必须变成房间网格的一部分，
//! 否则"加了 4 块吸声板"在 ART 眼里等于什么都没变。
//!
//! # 三条硬约束（`PLAN22_6 Phase 3B §3.3`）
//!
//! 1. **水密**：每个构件是 12 个三角形的闭合盒（8 顶点，绕序朝外）。
//!    `rart-core` 的 `check_normals_inward_per_component` 会把"腔内实心障碍物"判为
//!    **期望正有符号体积**，所以**朝外绕序**才是对的（与房间壳的朝内相反）。
//! 2. **离墙 2 mm**：贴墙的共面会让 `SideAnalyzer`/Z-fighting 退化，也容易造出面积≈0 的三角形。
//!    所以盒体沿 `+normal` 方向额外推 `air_gap_m + 2 mm`。
//! 3. **逐面 6 带材质**：`front`（+normal）/`back`（−normal）/`side`（4 个侧面）各自 6 带
//!    `α_b`、`s_b`，作为独立材质写进 `Materials`，每个盒面自成一个 patch
//!    （ART 的辐射度分辨率按 patch 走，整块板一个 patch 会把吸声摊平）。
//!
//! # JSON 契约（`rart-ar` → `rart-baker`）
//!
//! ```json
//! {"elements": [
//!   {"kind": "absorber_block", "id": "A1", "enabled": true, "ab_group": "A",
//!    "width_m": 1.2, "height_m": 0.6, "thickness_m": 0.10, "air_gap_m": 0.05,
//!    "center": [1.0, 2.0, 1.5], "right": [1,0,0], "up": [0,1,0], "normal": [0,0,1],
//!    "material": "mineral_wool_absorber"},
//!   {"kind": "acoustic_baffle", "id": "B1", "thickness_m": 0.10,
//!    "center": [3.0, 2.0, 1.2],
//!    "front_mat": {"name": "face", "alpha": [.1,.3,.7,.9,.9,.9]},
//!    "back_mat": "mineral_wool_absorber", "side_mat": "acoustic_foam"}]}
//! ```
//!
//! 字段名与 Workstream 3A/3C 的 Rust 结构体一致（`width_m`/`height_m`/`thickness_m`/
//! `air_gap_m`/`center`/`right`/`up`/`normal`/`ab_group`/`front_mat`/`back_mat`/`side_mat`），
//! 同时容忍 `width`、`type`、`position`、`yaw_deg` 等常见别名与裸数组（无外层对象）。

use std::collections::HashMap;
use std::path::Path;

use rart_core::bundle::{Material, Materials};
use rart_core::room::prep::Mesh;
use serde::Serialize;

use crate::mesh_preflight::analyze_mesh_preflight;

/// **离墙净空（米）**：2 mm。共面贴墙会让 ART 的可见性/面积统计退化。
pub const WALL_CLEARANCE_M: f64 = 0.002;

/// 构件厚度上限（m）：超过就是"柱子/家具"，不该走声学构件路径。
pub const MAX_THICKNESS_M: f64 = 1.0;

/// `air_gap_m` 的设计范围（与 UI 滑块一致）。
pub const MAX_AIR_GAP_M: f64 = 0.30;

/// `AcousticBaffle` 的厚度设计范围（与 UI 滑块一致；超范围只警告不拒绝）。
pub const BAFFLE_THICKNESS_RANGE_M: (f64, f64) = (0.05, 0.30);

/// 6 带系数（`α_b` / `s_b`），顺序 125…4000 Hz。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BandMaterial {
    pub alpha: [f64; 6],
    pub scatter: [f64; 6],
}

impl BandMaterial {
    pub fn new(alpha: [f64; 6], scatter: [f64; 6]) -> Self {
        Self { alpha, scatter }
    }

    /// 内置预设（名字大小写/下划线/连字符/空格都不敏感）。
    ///
    /// # 两组来源（顺序即优先级）
    ///
    /// 1. **与 `rart-ar` 的 9 个预设库逐值对齐**（`[2027-01-01，p3c 提供权威表]`）：
    ///    `rart-ar` 的 `--face-materials` / `--extra-elements` **总是内联系数**，所以这组数值
    ///    只在"调用方只给了名字、没给系数"时才被用到——那时必须给出**和 `rart-ar` 界面显示一致**
    ///    的结果，否则同一个预设名在两侧对应两种声学（用户调 A/B 会看到对不上的曲线）。
    /// 2. **`rart-baker` 自带的 3 个便利预设**（`acoustic_foam` / `ceiling_cloud` / `felt`）：
    ///    `rart-ar` 没有这三个名字，纯 CLI 用户可以直接用。
    ///
    /// ⚠️ **不接受 `"default"`**：`default` 是 OBJ/glTF 里"没写材质"的占位名，
    /// 把它映射成强吸声体等于让一面没标材质的墙变成吸声板（`[实测]` 侧车反推材质表时
    /// 就会踩到：`--materials` 省略 ⇒ 名字 `default` ⇒ α 0.94 的"矿棉"）。
    pub fn preset(name: &str) -> Option<Self> {
        let key: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        Some(match key.as_str() {
            // ── ① 与 `rart-ar` 预设库逐值对齐 ──────────────────────────
            // Concrete
            "concrete" => Self::new(
                [0.01, 0.01, 0.02, 0.02, 0.02, 0.03],
                [0.05; 6],
            ),
            // Drywall
            "drywall" | "gypsum" | "gypsumboard" | "plasterboard" => Self::new(
                [0.10, 0.10, 0.08, 0.06, 0.05, 0.05],
                [0.10; 6],
            ),
            // Glass
            "glass" | "window" | "glazing" => Self::new(
                [0.35, 0.25, 0.18, 0.12, 0.07, 0.04],
                [0.02; 6],
            ),
            // Carpet
            "carpet" | "rug" => Self::new(
                [0.08, 0.24, 0.57, 0.69, 0.71, 0.73],
                [0.35; 6],
            ),
            // Wood Slats（唯一逐带给了 s 的一个）
            "woodslats" | "woodslat" | "slats" | "woodslatpanel" => Self::new(
                [0.15, 0.20, 0.18, 0.12, 0.10, 0.10],
                [0.25, 0.25, 0.30, 0.30, 0.35, 0.35],
            ),
            // Velvet Seats
            "velvetseats" | "velvet" | "seats" | "upholstered" => Self::new(
                [0.44, 0.60, 0.75, 0.84, 0.87, 0.90],
                [0.40; 6],
            ),
            // Mineral Wool Absorber
            "mineralwoolabsorber" | "mineralwool" | "absorber" | "panel" => Self::new(
                [0.30, 0.60, 0.90, 0.95, 0.97, 0.98],
                [0.45; 6],
            ),
            // Broadband Bass Trap
            "broadbandbasstrap" | "basstrap" | "cornertrap" => Self::new(
                [0.70, 0.80, 0.85, 0.80, 0.75, 0.70],
                [0.30; 6],
            ),
            // Diffuser（强散射、弱吸声）
            "diffuser" | "diffusion" | "skyline" | "qrd" => Self::new(
                [0.10, 0.10, 0.12, 0.10, 0.10, 0.10],
                [0.85; 6],
            ),

            // ── ② `rart-baker` 自带的便利预设（`rart-ar` 没有这些名字）──
            // 三聚氰胺/聚氨酯声学海绵
            "acousticfoam" | "foam" | "melamine" => Self::new(
                [0.08, 0.22, 0.55, 0.82, 0.90, 0.92],
                [0.10, 0.15, 0.25, 0.30, 0.30, 0.30],
            ),
            // 吊顶吸声云（吊挂，两面都朝空气）——高频好、低频弱
            "ceilingcloud" | "cloud" => Self::new(
                [0.10, 0.30, 0.62, 0.85, 0.92, 0.94],
                [0.15, 0.25, 0.35, 0.40, 0.40, 0.40],
            ),
            // 薄毛毡（10 mm）：中高频吸一点，低频基本全反
            "felt" | "thinpanel" => Self::new(
                [0.03, 0.08, 0.20, 0.45, 0.70, 0.80],
                [0.10, 0.15, 0.20, 0.25, 0.25, 0.25],
            ),
            _ => return None,
        })
    }

    fn validate(&self, tag: &str) -> Result<(), String> {
        for (i, &a) in self.alpha.iter().enumerate() {
            if !(0.0..=1.0).contains(&a) {
                return Err(format!("{tag} 的 α[{i}] = {a} 超出 [0,1]"));
            }
        }
        for (i, &s) in self.scatter.iter().enumerate() {
            if !(0.0..=1.0).contains(&s) {
                return Err(format!("{tag} 的 s[{i}] = {s} 超出 [0,1]"));
            }
        }
        Ok(())
    }
}

/// 构件某个面的材质来源。
///
/// * [`MaterialRef::Bands`]：JSON 里直接给了 6 带系数（或用了内置预设名）；
/// * [`MaterialRef::Named`]：引用**材质表里已有的名字**——`rart-ar` 的 6 带预设库
///   （Concrete / Drywall / Mineral Wool Absorber …）就是走这条：它把这些材质写进
///   `materials.csv`，构件 JSON 里只写名字，两侧不必各自维护一份系数副本。
#[derive(Debug, Clone, PartialEq)]
pub enum MaterialRef {
    Bands(BandMaterial),
    Named(String),
}

impl MaterialRef {
    /// 解析成 6 带系数：**材质表优先，内置预设兜底**。
    ///
    /// `[为什么表优先]` 材质表是用户/`rart-ar` 显式给的数据（可能是实测值），
    /// 而内置预设只是"没给数据时的合理默认"。名字同时命中两者时，显式数据必须赢
    /// （否则"我把矿棉的实测 α 写进 materials.csv 了，却被内置预设悄悄顶掉"）。
    pub fn resolve(&self, mats: &Materials) -> Result<BandMaterial, String> {
        match self {
            MaterialRef::Bands(b) => Ok(*b),
            MaterialRef::Named(n) => {
                if let Some(m) = mats.materials.get(n) {
                    return Ok(BandMaterial::new(
                        fixed6(&m.absorption, n)?,
                        fixed6(&m.scattering, n)?,
                    ));
                }
                if let Some(b) = BandMaterial::preset(n) {
                    return Ok(b);
                }
                Err(format!(
                    "材质 `{n}` 既不在材质表里（现有：{:?}），也不是内置预设名",
                    mats.materials.keys().collect::<Vec<_>>()
                ))
            }
        }
    }

    /// 给人看的名字（报表用）。
    pub fn label(&self) -> String {
        match self {
            MaterialRef::Bands(_) => "(inline)".to_string(),
            MaterialRef::Named(n) => n.clone(),
        }
    }
}

/// 把任意长度的系数向量规整成 6 带（不足补 0，超出报错，非有限数报错）。
fn fixed6(v: &[f64], name: &str) -> Result<[f64; 6], String> {
    if v.len() > 6 {
        return Err(format!("材质 `{name}` 给了 {} 个系数（6 带只能是 6 个）", v.len()));
    }
    let mut out = [0.0f64; 6];
    for (i, slot) in out.iter_mut().enumerate() {
        let val = v.get(i).copied().unwrap_or(0.0);
        if !(0.0..=1.0).contains(&val) {
            return Err(format!("材质 `{name}` 的系数[{i}] = {val} 超出 [0,1]"));
        }
        *slot = val;
    }
    Ok(out)
}

/// 盒体的三个材质组（对应 `AcousticBaffle` 的独立材质槽）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceGroup {
    /// `+normal` 面（朝向房间/观众的一侧）
    Front,
    /// `−normal` 面（贴墙或背向一侧）
    Back,
    /// 4 个侧面
    Side,
}

impl FaceGroup {
    pub fn as_str(&self) -> &'static str {
        match self {
            FaceGroup::Front => "front",
            FaceGroup::Back => "back",
            FaceGroup::Side => "side",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    AbsorberBlock,
    AcousticBaffle,
}

impl ElementKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ElementKind::AbsorberBlock => "absorber_block",
            ElementKind::AcousticBaffle => "acoustic_baffle",
        }
    }
}

/// A/B 对比分组（`rart-ar` 的 A/B 快照开关）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AbGroup {
    A,
    B,
    Both,
}

impl AbGroup {
    pub fn as_str(&self) -> &'static str {
        match self {
            AbGroup::A => "A",
            AbGroup::B => "B",
            AbGroup::Both => "both",
        }
    }
}

/// 一个声学构件的**几何**（8 顶点盒）：`center ± (right·w/2 + up·h/2 + normal·t/2)`。
#[derive(Debug, Clone, PartialEq)]
pub struct PanelBox {
    pub width_m: f64,
    pub height_m: f64,
    pub thickness_m: f64,
    pub center: [f64; 3],
    /// 正交基（右手系）：`right × up · normal > 0`
    pub right: [f64; 3],
    pub up: [f64; 3],
    pub normal: [f64; 3],
}

impl PanelBox {
    /// 构造：把用户给的三轴正交化（`normal` 优先保持）。
    pub fn new(
        width_m: f64,
        height_m: f64,
        thickness_m: f64,
        center: [f64; 3],
        right: [f64; 3],
        up: [f64; 3],
        normal: [f64; 3],
        yaw_deg: f64,
    ) -> Result<Self, String> {
        for (tag, v) in [("width_m", width_m), ("height_m", height_m), ("thickness_m", thickness_m)] {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("{tag} 必须为正有限数（实际 {v}）"));
            }
        }
        if !center.iter().all(|v| v.is_finite()) {
            return Err(format!("center 必须是有限数（实际 {center:?}）"));
        }
        let mut n = normalize(normal).ok_or_else(|| format!("normal {normal:?} 长度为 0"))?;
        // 先把 right 投到 n 的正交补上
        let mut r = normalize(orthogonalize(right, n))
            .or_else(|| any_perpendicular(n))
            .ok_or_else(|| "无法构造 right 轴".to_string())?;
        // up 用 Gram-Schmidt 收尾；若给的 up 与 n/r 共面则退回 n × r
        let u = normalize(orthogonalize(orthogonalize(up, n), r))
            .unwrap_or_else(|| cross(n, r));
        // 保证右手系，否则绕序整体翻转（盒体会变成"朝内"，被判成房间的反面）。
        // ⚠️ 修正时**翻 right 而不是翻 up**：`yaw_deg` 是绕 up 的，用户给的 up 必须保持原方向，
        // 否则"逆时针"会变成"顺时针"。
        if dot(cross(r, u), n) < 0.0 {
            r = scale(r, -1.0);
        }
        // 偏航：绕**用户给的 up** 逆时针（从 +up 方向看），right 与 normal 一起转
        if yaw_deg.is_finite() && yaw_deg != 0.0 {
            let th = yaw_deg.to_radians();
            r = rotate_about(r, u, th);
            n = rotate_about(n, u, th);
            r = normalize(orthogonalize(r, n))
                .ok_or_else(|| "绕 up 旋转后 right 轴退化".to_string())?;
            n = normalize(n).ok_or_else(|| "绕 up 旋转后 normal 轴退化".to_string())?;
        }
        Ok(Self { width_m, height_m, thickness_m, center, right: r, up: u, normal: n })
    }

    /// 沿 `+normal` 平移（离墙净空 + 空腔深度）。
    pub fn offset_along_normal(&self, d: f64) -> Self {
        let mut out = self.clone();
        out.center = add(self.center, scale(self.normal, d));
        out
    }

    /// 8 个顶点（顺序与 [`Self::TRIANGLES`] 对应）。
    pub fn corners(&self) -> [[f64; 3]; 8] {
        let hw = self.width_m * 0.5;
        let hh = self.height_m * 0.5;
        let ht = self.thickness_m * 0.5;
        // 局部坐标 (a,b,c) ∈ {−,+}³ → right/up/normal
        let mut out = [[0.0f64; 3]; 8];
        let signs = [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ];
        for (i, s) in signs.iter().enumerate() {
            let p = add(
                add(
                    add(self.center, scale(self.right, s[0] * hw)),
                    scale(self.up, s[1] * hh),
                ),
                scale(self.normal, s[2] * ht),
            );
            out[i] = p;
        }
        out
    }

    /// 12 个三角形（**外向绕序** ⇒ 有符号体积为正 ⇒ 被当作腔内实心障碍物）。
    pub const TRIANGLES: [[usize; 3]; 12] = [
        [0, 2, 1], [0, 3, 2], // −normal（back）
        [4, 5, 6], [4, 6, 7], // +normal（front）
        [0, 1, 5], [0, 5, 4], // −up
        [3, 7, 6], [3, 6, 2], // +up
        [0, 4, 7], [0, 7, 3], // −right
        [1, 2, 6], [1, 6, 5], // +right
    ];

    /// 6 个"盒面"：`(材质组, 起始三角形下标)`，每个盒面 2 个三角形自成一个 patch。
    pub const FACES: [(FaceGroup, usize); 6] = [
        (FaceGroup::Back, 0),
        (FaceGroup::Front, 2),
        (FaceGroup::Side, 4),
        (FaceGroup::Side, 6),
        (FaceGroup::Side, 8),
        (FaceGroup::Side, 10),
    ];

    pub fn surface_area_m2(&self) -> f64 {
        let (w, h, t) = (self.width_m, self.height_m, self.thickness_m);
        2.0 * (w * h + w * t + h * t)
    }

    pub fn volume_m3(&self) -> f64 {
        self.width_m * self.height_m * self.thickness_m
    }

    /// 生成 `(顶点, 三角形, 每个盒面的材质组)`。
    pub fn triangulated(&self) -> (Vec<[f64; 3]>, Vec<[usize; 3]>, Vec<FaceGroup>) {
        let verts = self.corners().to_vec();
        let mut tris = Vec::with_capacity(12);
        let mut groups = Vec::with_capacity(12);
        for (group, start) in Self::FACES {
            for k in 0..2 {
                tris.push(Self::TRIANGLES[start + k]);
                groups.push(group);
            }
        }
        (verts, tris, groups)
    }
}

/// 一个声学构件（几何 + 逐面材质 + A/B 分组）。
#[derive(Debug, Clone, PartialEq)]
pub struct AcousticElement {
    pub id: String,
    pub kind: ElementKind,
    pub enabled: bool,
    pub ab_group: AbGroup,
    pub panel: PanelBox,
    /// 空腔深度（m）；盒体最终沿 `+normal` 推 `air_gap_m + 2 mm`
    pub air_gap_m: f64,
    pub front: MaterialRef,
    pub back: MaterialRef,
    pub side: MaterialRef,
}

impl AcousticElement {
    /// 合并时的实际盒体位置（含空腔 + 2 mm 离墙净空）。
    pub fn placed_box(&self) -> PanelBox {
        self.panel
            .offset_along_normal(self.air_gap_m + WALL_CLEARANCE_M)
    }
}

// ─────────────────────────────────────────────────────────────
// JSON 解析（宽容：别名 + 裸数组）
// ─────────────────────────────────────────────────────────────

/// 读 `--extra-elements` 文件。
///
/// 接受两种顶层形状：`{"elements":[…]}`（含 `acoustic_elements` / `items` 别名）或裸数组 `[…]`。
pub fn load_elements(path: &Path) -> Result<Vec<AcousticElement>, String> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读声学构件文件 {} 失败: {e}", path.display()))?;
    parse_elements_json(&txt).map_err(|e| format!("{}（{}）", e, path.display()))
}

/// 从 JSON 文本解析构件列表。
pub fn parse_elements_json(txt: &str) -> Result<Vec<AcousticElement>, String> {
    parse_elements_document(txt).map(|(list, _)| list)
}

/// 从 JSON 文本解析**构件列表 + 顶层几何指纹** `obj_fnv1a64`（`[cross-review M3]`）。
///
/// 返回 `(elements, obj_fnv1a64)`：
///
/// * `None` = 文件里**没有**这个字段（旧导出 / 手写文件）——由调用方决定"兼容放行 + 告警"
///   还是 `--require-geometry-id` 下的硬报错；
/// * `Some(hex)` = 导出时那份网格的 FNV-1a 64，调用方拿它和当前 OBJ 字节对比；
/// * 字段出现但不是非空字符串（`null` / `""` / 数字）⇒ `Err`：
///   文件坏了，**不能**当成"没有指纹"轻轻放过。
///
/// 为什么要这个字段：构件按 patch / 面序合并进房间壳（见 [`merge_elements`]），几何一变，
/// 旧清单就会把吸声板塞到墙上别的位置（甚至越界），而烘焙照样 `exit 0` —— 与
/// `--face-materials` 的 `[03]` 是同一类静默错配。
pub fn parse_elements_document(
    txt: &str,
) -> Result<(Vec<AcousticElement>, Option<String>), String> {
    let root: serde_json::Value =
        serde_json::from_str(txt).map_err(|e| format!("声学构件 JSON 解析失败: {e}"))?;
    let geometry_id = match &root {
        serde_json::Value::Object(o) => match o.get("obj_fnv1a64") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "声学构件 JSON 的 `obj_fnv1a64` 必须是非空 hex 字符串".to_string()
                    })?
                    .to_string(),
            ),
        },
        // 裸数组形态没有"顶层"，自然也没有指纹（调用方按"缺失"处理）
        _ => None,
    };
    let list = match &root {
        serde_json::Value::Array(a) => a.clone(),
        serde_json::Value::Object(o) => {
            let arr = first_key(o, &["elements", "acoustic_elements", "acousticElements", "items"])
                .ok_or_else(|| {
                    "JSON 对象缺少 `elements` 数组（或直接给一个构件数组）".to_string()
                })?;
            arr.as_array()
                .ok_or_else(|| "`elements` 必须是数组".to_string())?
                .clone()
        }
        _ => return Err("声学构件 JSON 顶层必须是对象或数组".to_string()),
    };
    let mut out = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        out.push(parse_element(v, i)?);
    }
    Ok((out, geometry_id))
}

fn parse_element(v: &serde_json::Value, index: usize) -> Result<AcousticElement, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| format!("elements[{index}] 不是对象"))?;
    let id = get_str(obj, &["id", "name", "uid"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("elem_{index}"));
    let tag = format!("构件 `{id}`");

    let kind_raw = get_str(obj, &["kind", "type", "element_type", "elementType", "variant"])
        .unwrap_or("absorber_block");
    let kind_key: String = kind_raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    let kind = match kind_key.as_str() {
        "absorberblock" | "absorber" | "block" | "panel" | "wallflush" | "ceilingcloud"
        | "cornertrap" | "" => ElementKind::AbsorberBlock,
        "acousticbaffle" | "baffle" | "floorstanding" | "ceilingsuspended" => {
            ElementKind::AcousticBaffle
        }
        other => {
            return Err(format!(
                "elements[{index}]（{id}）的 kind = `{other}` 不认识（可选 absorber_block / acoustic_baffle）"
            ))
        }
    };

    let enabled = get_bool(obj, &["enabled", "visible", "active"], true);
    let ab_group = match get_str(obj, &["ab_group", "abGroup", "group", "ab"])
        .unwrap_or("both")
        .to_ascii_lowercase()
        .as_str()
    {
        "a" => AbGroup::A,
        "b" => AbGroup::B,
        "both" | "" => AbGroup::Both,
        other => return Err(format!("{tag} 的 ab_group = `{other}` 不认识（可选 A / B / both）")),
    };

    // 尺寸：三种写法都收（`width_m` / `width` / `size: [w,h,t]`）
    let size = get_vec3(obj, &["size", "dimensions", "size_m"]);
    let width_m = get_f64(obj, &["width_m", "width", "w"])
        .or_else(|| size.map(|s| s[0]))
        .ok_or_else(|| format!("{tag} 缺少 width_m"))?;
    let height_m = get_f64(obj, &["height_m", "height", "h"])
        .or_else(|| size.map(|s| s[1]))
        .ok_or_else(|| format!("{tag} 缺少 height_m"))?;
    let thickness_m = get_f64(obj, &["thickness_m", "thickness", "depth_m", "depth", "t"])
        .or_else(|| size.map(|s| s[2]))
        .ok_or_else(|| format!("{tag} 缺少 thickness_m"))?;
    if thickness_m > MAX_THICKNESS_M {
        return Err(format!(
            "{tag} 的 thickness_m = {thickness_m} m > {MAX_THICKNESS_M} m（这不是吸声构件，是家具/柱子）"
        ));
    }

    let air_gap_m = get_f64(obj, &["air_gap_m", "air_gap", "airGap", "gap_m", "gap"]).unwrap_or(0.0);
    if !(0.0..=MAX_AIR_GAP_M).contains(&air_gap_m) {
        return Err(format!(
            "{tag} 的 air_gap_m = {air_gap_m} m 超出 0..={MAX_AIR_GAP_M} m"
        ));
    }

    let center = get_vec3(obj, &["center", "position", "pos", "origin", "location"])
        .ok_or_else(|| format!("{tag} 缺少 center：[x, y, z]（米）"))?;
    let right = get_vec3(obj, &["right", "right_axis", "u_axis"]).unwrap_or([1.0, 0.0, 0.0]);
    let up = get_vec3(obj, &["up", "up_axis", "v_axis"]).unwrap_or([0.0, 1.0, 0.0]);
    let normal = get_vec3(obj, &["normal", "normal_axis", "n_axis"]).unwrap_or([0.0, 0.0, 1.0]);
    let yaw_deg = get_f64(obj, &["yaw_deg", "rotation_y_deg", "yaw", "rotation_deg"]).unwrap_or(0.0);

    let panel = PanelBox::new(
        width_m, height_m, thickness_m, center, right, up, normal, yaw_deg,
    )
    .map_err(|e| format!("{tag}: {e}"))?;

    // 材质：`material` 同时作用于三面；`front_mat`/`back_mat`/`side_mat` 单独覆盖
    let all = obj
        .get("material")
        .or_else(|| obj.get("mat"))
        .or_else(|| obj.get("material_name"));
    let mut front = parse_material_ref(all, &tag, "front")?;
    let mut back = front.clone();
    let mut side = front.clone();
    if let Some(v) = obj.get("front_mat").or_else(|| obj.get("front_material")) {
        front = parse_material_ref(Some(v), &tag, "front_mat")?;
    }
    if let Some(v) = obj.get("back_mat").or_else(|| obj.get("back_material")) {
        back = parse_material_ref(Some(v), &tag, "back_mat")?;
    }
    if let Some(v) = obj.get("side_mat").or_else(|| obj.get("side_material")) {
        side = parse_material_ref(Some(v), &tag, "side_mat")?;
    }

    Ok(AcousticElement {
        id,
        kind,
        enabled,
        ab_group,
        panel,
        air_gap_m,
        front,
        back,
        side,
    })
}

/// 解析一个材质声明：**先查内置预设 → 否则视为材质表里的名字**（`rart-ar` 的预设库走这条），
/// 也接受 `{alpha, scatter}` 直接给系数。
///
/// 为什么名字不立即校验：`--face-materials` / `--extra-elements` 可能先于/后于材质表出现，
/// 真正能不能解析要在 merge 阶段拿 `Materials` 查（报错时会把现有名字列出来）。
fn parse_material_ref(
    v: Option<&serde_json::Value>,
    tag: &str,
    face: &str,
) -> Result<MaterialRef, String> {
    let Some(v) = v else {
        // 没有给材质时套默认（矿棉），但这条会在 merge 的 warnings 里被点名
        return Ok(MaterialRef::Bands(
            BandMaterial::preset("mineral_wool_absorber").expect("内置预设必须存在"),
        ));
    };
    let out = match v {
        // 字符串一律按"名字"处理：resolve 时**材质表优先、内置预设兜底**
        serde_json::Value::String(name) => MaterialRef::Named(name.clone()),
        serde_json::Value::Object(o) => {
            let alpha = get_bands(o, &["alpha", "absorption", "absorption_coefficients", "a"]);
            let scatter = get_bands(o, &["scatter", "scattering", "scattering_coefficients", "s"]);
            match (alpha, scatter) {
                (Some(alpha), Some(s)) => MaterialRef::Bands(BandMaterial::new(alpha, s)),
                (Some(alpha), None) => MaterialRef::Bands(BandMaterial::new(alpha, [0.2; 6])),
                (None, _) => {
                    if let Some(name) = get_str(o, &["name", "preset", "id"]) {
                        // `{"name": "…"}` 也是名字引用（表优先、预设兜底）
                        MaterialRef::Named(name.to_string())
                    } else {
                        return Err(format!(
                            "{tag} 的 {face} 材质对象缺少 `alpha`（6 个倍频程）"
                        ));
                    }
                }
            }
        }
        _ => return Err(format!("{tag} 的 {face} 材质必须是字符串或对象")),
    };
    if let MaterialRef::Bands(b) = &out {
        b.validate(&format!("{tag}.{face}"))?;
    }
    Ok(out)
}

// ─────────────────────────────────────────────────────────────
// 合并进烘焙几何
// ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct MergedElement {
    pub id: String,
    pub kind: &'static str,
    pub ab_group: &'static str,
    pub center: [f64; 3],
    /// 该构件第一个三角形在合并后网格里的下标
    pub first_triangle: usize,
    pub num_triangles: usize,
    pub num_patches: usize,
    pub surface_area_m2: f64,
    pub volume_m3: f64,
    pub front_material: String,
    pub back_material: String,
    pub side_material: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ElementMergeSummary {
    pub num_elements: usize,
    pub num_absorber_blocks: usize,
    pub num_acoustic_baffles: usize,
    pub num_disabled: usize,
    pub added_vertices: usize,
    pub added_triangles: usize,
    pub added_patches: usize,
    pub added_materials: usize,
    pub wall_clearance_m: f64,
    pub warnings: Vec<String>,
    pub elements: Vec<MergedElement>,
}

/// 把构件盒合并进 `mesh`（并给 `mats` 补上逐面材质）。
///
/// 只处理 `enabled` 的构件；`AirGap`/净空在这里落地。
/// 每个构件贡献 8 顶点 / 12 三角形 / **6 patch**（6 个盒面各自一个 patch）。
pub fn merge_elements(
    mesh: &mut Mesh,
    mats: &mut Materials,
    elements: &[AcousticElement],
) -> Result<ElementMergeSummary, String> {
    let mut summary = ElementMergeSummary {
        num_elements: elements.len(),
        wall_clearance_m: WALL_CLEARANCE_M,
        ..Default::default()
    };
    if mats.band_centers_hz.len() != 6 {
        return Err(format!(
            "材质表给了 {} 个频段，声学构件的 α/s 是 6 带（125…4000 Hz）⇒ 无法对齐",
            mats.band_centers_hz.len()
        ));
    }
    for e in elements {
        match e.kind {
            ElementKind::AbsorberBlock => summary.num_absorber_blocks += 1,
            ElementKind::AcousticBaffle => summary.num_acoustic_baffles += 1,
        }
        if !e.enabled {
            summary.num_disabled += 1;
        }
        if e.air_gap_m == 0.0 {
            summary
                .warnings
                .push(format!("构件 `{}` 的 air_gap_m = 0（只保留 2 mm 图示净空）", e.id));
        }
        if e.kind == ElementKind::AcousticBaffle {
            let (lo, hi) = BAFFLE_THICKNESS_RANGE_M;
            if !(lo..=hi).contains(&e.panel.thickness_m) {
                summary.warnings.push(format!(
                    "构件 `{}`（baffle）的 thickness_m = {} 超出设计范围 {lo}..={hi}",
                    e.id, e.panel.thickness_m
                ));
            }
        }
    }

    // ── ① 先解析三面材质（`Named` 要查材质表；解析阶段不能改表，否则会借用到一半的表）
    let mut resolved: Vec<(String, BandMaterial, BandMaterial, BandMaterial)> = Vec::new();

    // ── ⓪ 构件 id 必须唯一：id 是材质键前缀（`<id>__front`）也是报表身份。
    // 两个同名构件会让后一组的同名材质撞上前一键（后缀化后两块的板共用一组 α），
    // 而且 `MergedElement` 也分不清谁是谁 ⇒ 在合并前直接拒绝，绝不静默串味。
    let mut seen_ids: HashMap<&str, usize> = HashMap::new();
    for (i, e) in elements.iter().filter(|e| e.enabled).enumerate() {
        if let Some(first) = seen_ids.insert(e.id.as_str(), i) {
            return Err(format!(
                "构件 id `{}` 重复（第 {} 个与第 {} 个 enabled 构件）⇒ 材质键 \
                 `{}__front/__back/__side` 会互相覆盖，拒绝合并",
                e.id,
                first + 1,
                i + 1,
                e.id
            ));
        }
    }

    for e in elements.iter().filter(|e| e.enabled) {
        let front = e
            .front
            .resolve(mats)
            .map_err(|err| format!("构件 `{}` 的 front 材质：{err}", e.id))?;
        let back = e
            .back
            .resolve(mats)
            .map_err(|err| format!("构件 `{}` 的 back 材质：{err}", e.id))?;
        let side = e
            .side
            .resolve(mats)
            .map_err(|err| format!("构件 `{}` 的 side 材质：{err}", e.id))?;
        resolved.push((e.id.clone(), front, back, side));
    }

    // ── ①.5 重叠告警：两个构件的盒体一旦互相穿模，合并后网格会出现大量非流形边
    // （同一个位置被 4 个三角形共用），ART 的 patch 归属就没法定义。
    let boxes: Vec<(String, [[f64; 3]; 2])> = elements
        .iter()
        .filter(|e| e.enabled)
        .map(|e| {
            let c = e.placed_box().corners();
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for p in c {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            (e.id.clone(), [lo, hi])
        })
        .collect();
    for i in 0..boxes.len() {
        for j in (i + 1)..boxes.len() {
            let (a, b) = (&boxes[i], &boxes[j]);
            let overlap = (0..3).all(|k| a.1[0][k] < b.1[1][k] && b.1[0][k] < a.1[1][k]);
            if overlap {
                summary.warnings.push(format!(
                    "构件 `{}` 与 `{}` 的盒体重叠 ⇒ 合并后会出现非流形边（patch 归属二义），请挪开",
                    a.0, b.0
                ));
            }
        }
    }

    // ── ② 注册材质（BTreeMap 键序就是 ART 的 `material_id` 顺序）。
    // ⚠️ **每次插表都会改变已有材质的下标**（BTreeMap 按名字排序），所以必须同步重映射
    // `mesh.material_ids`。`[实测]` 漏掉这一步会让房间墙用上吸声板的 α
    // （500 Hz 的 T20 从 0.44 s 掉到 0.08 s，因为 "wall" 排序落在 12 块面板材质之后）。
    //
    // ⚠️ 登记出来的**实际键**必须回传给 ③：同名不同系数时键会被后缀化（`A1__front__2`），
    // 而旧实现的 ③ 仍按原名 `A1__front` 取下标 ⇒ 取到的是**用户自己的**那个材质，
    // 板的 front 面会用上墙的 α（系数静默串味，报表上却看不出来）。
    let mut slot_names: Vec<[String; 3]> = Vec::with_capacity(resolved.len());
    for (id, front, back, side) in &resolved {
        let mut names: [String; 3] = [String::new(), String::new(), String::new()];
        for (k, (group, bands)) in [
            (FaceGroup::Front, front),
            (FaceGroup::Back, back),
            (FaceGroup::Side, side),
        ]
        .into_iter()
        .enumerate()
        {
            let base = format!("{id}__{}", group.as_str());
            let reg = register_material(mesh, mats, &base, *bands)?;
            if let Some(collided) = &reg.collided_with {
                summary.warnings.push(format!(
                    "构件 `{id}` 的 {} 面材质与材质表里已有的 `{collided}` 同名但系数不同 ⇒ \
                     改用独立键 `{}`（原 `{collided}` 的系数与引用它的面保持不变）",
                    group.as_str(),
                    reg.name
                ));
            }
            summary.added_materials += usize::from(reg.added);
            names[k] = reg.name;
        }
        slot_names.push(names);
    }

    // ── ②.5 材质名 → 下标（BTreeMap 迭代序，与 `material_ids_in_csv_order` 完全一致）
    let rank: HashMap<&str, u32> = mats
        .materials
        .keys()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i as u32))
        .collect();
    let rank_of = |name: &str| -> Result<u32, String> {
        rank.get(name)
            .copied()
            .ok_or_else(|| format!("内部错误：材质 `{name}` 未注册"))
    };

    // ── ③ 追加几何：8 顶点 + 12 三角形 + 6 patch
    let mut next_patch = mesh.num_patches() as u32;
    for (elem_idx, e) in elements.iter().filter(|e| e.enabled).enumerate() {
        let placed = e.placed_box();
        let (verts, tris, groups) = placed.triangulated();

        // 防御：合并前确认每个盒体自身水密（否则 ART 会漏能量，而且很难定位）
        let rep = analyze_mesh_preflight(&verts, &tris);
        if !rep.is_watertight {
            return Err(format!(
                "构件 `{}` 生成的盒体不是水密网格（开放边 {} / 非流形 {} / 退化 {}）",
                e.id,
                rep.open_boundary_edges.len(),
                rep.non_manifold_edges.len(),
                rep.degenerate_triangles.len()
            ));
        }

        let base = mesh.num_vertices() as u32;
        for p in &verts {
            mesh.vertices
                .extend([p[0] as f32, p[1] as f32, p[2] as f32]);
        }
        let first_triangle = mesh.num_triangles();

        // 3 个面组各自的材质下标 —— 必须用 ② 登记时的**实际键**（同名冲突时可能带后缀）
        let names = slot_names.get(elem_idx).ok_or_else(|| {
            format!("内部错误：构件 `{}` 的材质键没有登记（enabled 列表不一致）", e.id)
        })?;
        let mat_of: HashMap<FaceGroup, u32> = [
            (FaceGroup::Front, rank_of(&names[0])?),
            (FaceGroup::Back, rank_of(&names[1])?),
            (FaceGroup::Side, rank_of(&names[2])?),
        ]
        .into_iter()
        .collect();

        // ⚠️ **每个盒面一个 patch**（6 个），而**材质按面组**（3 组）。
        // 若把 4 个侧面并进同一个 patch，该 patch 内会有 4 个不同平面 ⇒
        // `SkipMode::PerPatch` 的共面判据失效（`rart-core` 会打
        // "非共面 patch + PerPatch" 警告），ART 的辐射度分辨率也会被摊平。
        let mut face_patches: Vec<u32> = Vec::with_capacity(PanelBox::FACES.len());
        for (face_idx, (group, start)) in PanelBox::FACES.iter().enumerate() {
            let patch = next_patch + face_idx as u32;
            face_patches.push(patch);
            let mat_id = mat_of[group];
            for k in 0..2 {
                let t = tris[start + k];
                debug_assert_eq!(groups[start + k], *group);
                mesh.triangles
                    .extend([base + t[0] as u32, base + t[1] as u32, base + t[2] as u32]);
                mesh.patch_ids.push(patch);
                mesh.material_ids.push(mat_id);
            }
        }
        next_patch += PanelBox::FACES.len() as u32;

        summary.added_vertices += verts.len();
        summary.added_triangles += tris.len();
        summary.added_patches += face_patches.len();
        summary.elements.push(MergedElement {
            id: e.id.clone(),
            kind: e.kind.as_str(),
            ab_group: e.ab_group.as_str(),
            center: placed.center,
            first_triangle,
            num_triangles: tris.len(),
            num_patches: face_patches.len(),
            surface_area_m2: placed.surface_area_m2(),
            volume_m3: placed.volume_m3(),
            front_material: names[0].clone(),
            back_material: names[1].clone(),
            side_material: names[2].clone(),
        });
    }

    mesh.validate()?;
    Ok(summary)
}

// ─────────────────────────────────────────────────────────────
// `--face-materials`（逐面材质覆盖）
// ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct FaceMaterialSummary {
    pub num_overrides: usize,
    pub triangles_changed: usize,
    pub added_materials: usize,
    /// 拆分前**同时含多种材质**的 patch 数（逐面覆盖只刷到 patch 的一部分三角形）。
    pub mixed_patches: usize,
    /// 因拆分而**新增**的 patch 数（`0` = 没有任何 patch 被拆，几何编号完全没动）。
    pub added_patches: usize,
    pub warnings: Vec<String>,
}

/// 把 `--face-materials` 里的逐面覆盖应用到 `mesh`（`rart-ar` 的面材质绘制结果）。
///
/// 接受三种写法（都会归一化）：
/// ```json
/// {"materials": {"carpet": {"alpha": [...], "scatter": [...]}},
///  "overrides": [{"triangles": [0,1,2], "material": "carpet"},
///                {"patch": 3, "material": "wood_slats"},
///                {"tri": 7, "material": "glass"}]}
/// ```
/// 或 `{"overrides": {"0": "carpet", "1": "carpet", "patch:3": "wood"}}`，或直接给数组。
///
/// # patch 必须同质（`codex 复核` 的缺陷）
///
/// ART 用 **patch** 当辐射度单元，而 `rart_core::room::art::kernel::patch_materials_from_mesh`
/// **只读该 patch 第一个三角形的 `material_id`**（`kernel.rs:1028`）。逐面覆盖常常只刷到
/// 一个 patch 的一部分三角形（`rart-ar` 是按三角形绘制的），这时 patch 内混有两种材质，
/// 整块 patch 会按**首面**材质计算 ⇒ 用户刷过的面静默用上别人的 α、报表上看不出来。
///
/// ⇒ 应用完毕（材质下标已稳定）后调 [`split_mixed_material_patches`]：按
/// `(原 patch, 最终 material_id)` **稳定**拆分，见该函数的约定。
///
/// # 同一个面被两个覆盖项抢着刷（`[cross-review M1]`）
///
/// 两个覆盖项命中同一个三角形却给出**不同材质**（名字或系数不同）时，旧实现是"后写的赢"
/// —— 静默 last-write-wins，用户刷了两遍而报表只反映最后一次 ⇒ 现在在应用前直接拒绝，
/// 报错点名三角形下标与两种材质；同一材质重复刷（含同一组内联系数）无害，照常通过。
pub fn apply_face_materials(
    mesh: &mut Mesh,
    mats: &mut Materials,
    txt: &str,
    source: &str,
) -> Result<FaceMaterialSummary, String> {
    let root: serde_json::Value =
        serde_json::from_str(txt).map_err(|e| format!("{source} 解析失败: {e}"))?;
    let mut summary = FaceMaterialSummary::default();

    let obj = root.as_object();
    // `materials` 里声明的系数（名字 → 6 带）。
    // ⚠️ 这里**只解析、不改表**：后面"应用前校验"可能因为越界面/坏 patch/未知材质名失败，
    // 那时表和网格必须一个字节都没动（否则失败一次就永久污染了材质表）。
    let mut declared: Vec<(String, BandMaterial)> = Vec::new();
    if let Some(map) = obj
        .and_then(|o| o.get("materials"))
        .and_then(|m| m.as_object())
    {
        for (name, spec) in map {
            let bands = parse_material_ref(Some(spec), source, name)?
                .resolve(mats)
                .map_err(|e| format!("{source}: materials.`{name}`：{e}"))?;
            declared.push((name.clone(), bands));
        }
    }
    let declared_names: std::collections::HashSet<String> =
        declared.iter().map(|(n, _)| n.clone()).collect();

    // 覆盖项：数组，或 `{tri: name}` / `{patch:n: name}` 对象
    let mut items: Vec<OverrideItem> = Vec::new();
    let overrides = obj
        .and_then(|o| o.get("overrides").or_else(|| o.get("faces")))
        .unwrap_or(&root);
    match overrides {
        serde_json::Value::Array(list) => {
            for (i, item) in list.iter().enumerate() {
                let o = item
                    .as_object()
                    .ok_or_else(|| format!("{source}: overrides[{i}] 不是对象"))?;
                let mat_val = o
                    .get("material")
                    .or_else(|| o.get("mat"))
                    .or_else(|| o.get("name"))
                    .ok_or_else(|| format!("{source}: overrides[{i}] 缺少 material"))?;
                let (name, bands) = parse_override_material(mat_val, source, i)?;
                // 名字是不是**调用方显式给的**：`{"alpha":…}` 这种纯内联系数没有名字，
                // 解析阶段会用 `__override_<i>` 占位 —— 那个占位名不是材质身份，
                // 判"同面重复覆盖是否冲突"时不能拿它去比（否则同一组系数会被当成两种材质）。
                let explicit_name = match mat_val {
                    serde_json::Value::String(_) => true,
                    serde_json::Value::Object(m) => get_str(m, &["name", "preset"]).is_some(),
                    _ => false,
                };
                let tris_raw = collect_triangle_indices(o, source, i)?;
                // `{"patch": 3, "material": "wood"}` 也支持（按 patch 整块刷）
                let patch = parse_patch(o, source, i)?;
                if patch.is_some() && matches!(&tris_raw, Some(t) if !t.is_empty()) {
                    summary.warnings.push(format!(
                        "{source}: overrides[{i}] 同时给了 `triangles` 与 `patch` ⇒ 按 patch 生效\
                         （triangles 被忽略）"
                    ));
                }
                if let Some(t) = &tris_raw {
                    if t.is_empty() {
                        return Err(format!(
                            "{source}: overrides[{i}].triangles = []（空数组）⇒ 这一项覆盖不到任何面"
                        ));
                    }
                }
                if tris_raw.is_none() && patch.is_none() {
                    return Err(format!(
                        "{source}: overrides[{i}] 既没有 `triangles` 也没有 `patch` ⇒ 覆盖会静默落空"
                    ));
                }
                items.push(OverrideItem {
                    tris: tris_raw.unwrap_or_default(),
                    patch,
                    name,
                    bands,
                    explicit_name,
                });
            }
        }
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let name = v
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("{source}: 覆盖项 `{k}` 的值必须是材质名"))?;
                if let Some(rest) = k.strip_prefix("patch:") {
                    let p: usize = rest
                        .parse()
                        .map_err(|_| format!("{source}: `{k}` 的 patch 号不是整数"))?;
                    items.push(OverrideItem {
                        tris: Vec::new(),
                        patch: Some(p),
                        name,
                        bands: None,
                        explicit_name: true,
                    });
                } else {
                    let t: usize = k
                        .parse()
                        .map_err(|_| format!("{source}: 覆盖项的键 `{k}` 不是三角形下标"))?;
                    items.push(OverrideItem {
                        tris: vec![t],
                        patch: None,
                        name,
                        bands: None,
                        explicit_name: true,
                    });
                }
            }
        }
        _ => return Err(format!("{source}: overrides 必须是数组或对象")),
    }

    // ── ③ **应用前校验**（`03` 的判据）：越界面 / 不存在的 patch / 未知材质名在这里全部失败，
    //    而且这时材质表和 `mesh.material_ids` 都还没动 ⇒ 失败不会留下半成品。
    //
    //    `[cross-review M1]` 同一个三角形被**两个覆盖项**命中且材质不同时，旧实现是后写的赢
    //    （静默 last-write-wins）：用户刷了两遍，报表只反映最后一次，既不报错也不告警。
    //    ⇒ 这里按「三角形 → 已认领的材质身份」建表，冲突直接拒绝；同一材质重复刷、
    //    以及互不相交的覆盖仍然照常通过（见 [`override_material_identity`]）。
    //    每项只算一次身份（`identities`），每个三角形只记"先认领它的覆盖项下标"
    //    —— 大网格全量覆盖时也不会为每个面克隆字符串。
    let identities: Vec<(String, String)> = items
        .iter()
        .map(|it| override_material_identity(it, &declared, mats))
        .collect();
    let mut targets: Vec<Vec<usize>> = Vec::with_capacity(items.len());
    let mut claimed: HashMap<usize, usize> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        let label = format!("{source}: overrides[{i}]");
        let tris = resolve_target_triangles(mesh, &item.tris, item.patch, &label)?;
        if item.bands.is_none() {
            let known = declared_names.contains(item.name.as_str())
                || mats.materials.contains_key(&item.name)
                || BandMaterial::preset(&item.name).is_some();
            if !known {
                return Err(format!(
                    "{label}: 材质 `{}` 既没在 `materials` 里声明，也不是材质表里已有的名字或内置预设\
                     （现有：{:?}）",
                    item.name,
                    mats.materials.keys().collect::<Vec<_>>()
                ));
            }
        }
        let (signature, described) = &identities[i];
        for &t in &tris {
            match claimed.get(&t) {
                Some(&prev) if identities[prev].0 != *signature => {
                    return Err(format!(
                        "{label}: 三角形 {t} 已经被 overrides[{prev}]（{}）指定过材质，\
                         这里又要刷成 {described} ⇒ 两个覆盖项在该面上互相冲突（后写的会静默\
                         覆盖先写的，报表里看不出来），拒绝应用；请合并成一项，或改成同一个材质",
                        identities[prev].1
                    ));
                }
                // 同一个三角形被刷成**同一个材质**：无害的重复，允许（不产生告警噪音）
                Some(_) => {}
                None => {
                    claimed.insert(t, i);
                }
            }
        }
        targets.push(tris);
    }

    // ── ④ 现在才改材质表：先注册 `materials` 的声明。
    //    同名但系数不同 ⇒ 用唯一键（`name__2`…），**绝不覆盖**表里已有材质
    //    （覆盖会让所有引用该名字的墙一起换 α，包括用户根本没选中的面）。
    let mut declared_slot: HashMap<String, String> = HashMap::new();
    for (name, bands) in declared {
        let reg = register_material(mesh, mats, &name, bands)?;
        if let Some(collided) = &reg.collided_with {
            summary.warnings.push(format!(
                "{source}: materials.`{name}` 与材质表里已有的 `{collided}` 同名但系数不同 ⇒ \
                 改用独立键 `{}`（原 `{collided}` 的系数与引用它的面保持不变）",
                reg.name
            ));
        }
        summary.added_materials += usize::from(reg.added);
        declared_slot.insert(name, reg.name);
    }

    // ── ⑤ 逐项应用（校验已经全部通过，这里不会再失败）
    for (i, (item, tris)) in items.iter().zip(targets.iter()).enumerate() {
        let label = format!("{source}: overrides[{i}]");
        let key: String = match &item.bands {
            // 内联系数（或 `{"name":…, "alpha":…}`）⇒ 注册；同名不同值自动唯一化
            Some(bands) => {
                let reg = register_material(mesh, mats, &item.name, *bands)?;
                if let Some(collided) = &reg.collided_with {
                    summary.warnings.push(format!(
                        "{label}: 材质 `{collided}` 与材质表里已有的同名材质系数不同 ⇒ 改用独立键 \
                         `{}`（原 `{collided}` 不受影响）",
                        reg.name
                    ));
                }
                summary.added_materials += usize::from(reg.added);
                reg.name
            }
            // 只给名字：`materials` 声明优先，其次材质表现有条目，最后内置预设
            None => match declared_slot.get(&item.name) {
                Some(k) => k.clone(),
                None => match mats.materials.get(&item.name) {
                    Some(_) => item.name.clone(),
                    None => {
                        let bands = BandMaterial::preset(&item.name).ok_or_else(|| {
                            format!("{label}: 材质 `{}` 无法解析", item.name)
                        })?;
                        let reg = register_material(mesh, mats, &item.name, bands)?;
                        summary.added_materials += usize::from(reg.added);
                        reg.name
                    }
                },
            },
        };
        // 名字 → 下标每次重算：这一轮可能刚插了新键（BTreeMap 键序 = material_id）
        let mat_id = material_rank(mats, &key)?;
        summary.num_overrides += 1;
        for &t in tris {
            if mesh.material_ids[t] != mat_id {
                mesh.material_ids[t] = mat_id;
                summary.triangles_changed += 1;
            }
        }
    }

    // ── ⑥ 混合材质 patch 必须拆开。
    //    `material_ids` 到这里已经**终态**（每次插表都已重映射过），所以拆分口径是确定的：
    //    `(原 patch 号, 最终 material_id)` —— 同样的输入永远得到同样的 patch 编号。
    //    ⚠️ 这一步只改 `patch_ids`，**不动三角形顺序/下标**：`rart-ar` 的面索引与
    //    构件的 `first_triangle` 都按下标对齐。
    let split = split_mixed_material_patches(mesh);
    summary.mixed_patches = split.mixed;
    summary.added_patches = split.added;
    if split.mixed > 0 {
        summary.warnings.push(format!(
            "{source}: {} 个 patch 内有多种材质（逐面覆盖只刷到其中一部分三角形）⇒ 已按 \
             (原 patch, 材质下标) 拆分为同质 patch，新增 {} 个（原有同质 patch 编号一个未动，\
             首面所在的子块沿用原号、新号从原 patch 数之后连续分配）；ART 的 \
             `patch_materials_from_mesh` 只读首面，不拆会让整块 patch 按首面的材质计算",
            split.mixed, split.added
        ));
    }
    mesh.validate()?;
    Ok(summary)
}

/// 混合材质 patch 的拆分统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PatchSplit {
    /// 拆分前同时含 ≥2 种材质的 patch 个数
    mixed: usize,
    /// 拆分后新增的 patch 个数
    added: usize,
}

/// 把**混合材质**的 patch 拆成同质 patch（一个 patch 只能有一种材质）。
///
/// # 为什么（`codex 复核` 指出的缺陷）
///
/// `rart_core::room::art::kernel::patch_materials_from_mesh`（`kernel.rs:1028`）给每个
/// patch 取**第一个三角形**的 `material_id`：ART 的辐射度单元是 patch，所以 patch 内一旦
/// 混有两种材质，后一种材质的面就被静默当成首面的材质算 —— α/s 全错却没有任何报错。
///
/// # 稳定拆分口径（只取决于「原 patch 号 + 最终 material_id」）
///
/// 逐个原 patch（升序）看它含哪几种材质：
///
/// 1. 只有一种 ⇒ **完全不动**（编号、三角形集合都不变）——"原先已有同质 patch 编号"保持不变；
/// 2. 多于一种 ⇒ 把**首面材质**（`patch_materials_from_mesh` 读的那个面）所在的子块留在
///    **原 patch 号**上，其余每种材质各得一个新 patch 号；
/// 3. 新 patch 号从"原 patch 数"开始连续分配：原 patch 升序 → patch 内材质下标升序
///    ⇒ 同一份输入永远是同一套编号（不依赖 map 迭代序 / 线程调度）。
///
/// 拆分后 `0..num_patches()` 仍然连续无空洞（每个原 patch 至少留住首面一个三角形，
/// 新 patch 也各自至少一个三角形），因此 `Mesh::num_patches()`（= max + 1）依旧是正确
/// 的 patch 总数，后续 `merge_elements` 追加的构件 patch 号自然接在尾部，不会与房间的
/// patch 号相撞。
///
/// 幂等：对已经同质的网格再调一次不会再改任何东西（`mixed = added = 0`）。
fn split_mixed_material_patches(mesh: &mut Mesh) -> PatchSplit {
    let mut stats = PatchSplit::default();
    let nt = mesh.num_triangles();
    let np = mesh.num_patches();
    if nt == 0 || np == 0 {
        return stats;
    }
    // patch → 三角形（升序 = 三角形的原始顺序，拆分不改三角形顺序）
    let mut patch_tris: Vec<Vec<usize>> = vec![Vec::new(); np];
    for t in 0..nt {
        // np = max + 1 ⇒ 一定在界内；真的越界也是 `validate()` 该报的错，这里不掩盖
        if let Some(v) = patch_tris.get_mut(mesh.patch_ids[t] as usize) {
            v.push(t);
        }
    }
    // 新 patch 号紧接在原 patch 之后 ⇒ 原编号一个都不动
    let mut next = np as u32;
    for tris in &patch_tris {
        if tris.len() < 2 {
            continue; // 单三角形 patch 天然同质
        }
        let first_mat = mesh.material_ids[tris[0]];
        let mut mats: Vec<u32> = tris.iter().map(|&t| mesh.material_ids[t]).collect();
        mats.sort_unstable();
        mats.dedup();
        if mats.len() < 2 {
            continue; // 已经同质 ⇒ 编号与三角形集合都不动
        }
        stats.mixed += 1;
        for &mid in &mats {
            if mid == first_mat {
                continue; // 首面材质留在原 patch 号上
            }
            let fresh = next;
            next += 1;
            stats.added += 1;
            for &t in tris {
                if mesh.material_ids[t] == mid {
                    mesh.patch_ids[t] = fresh;
                }
            }
        }
    }
    if stats.added > 0 {
        debug_assert_eq!(
            mesh.num_patches(),
            np + stats.added,
            "拆分后 patch 总数必须是「原数 + 新增数」（编号连续无空洞）"
        );
        debug_assert!(
            (0..mesh.num_triangles()).all(|t| {
                let p = mesh.patch_ids[t] as usize;
                p < mesh.num_patches()
            }),
            "拆分后 patch 号必须都在 0..num_patches 内"
        );
    }
    stats
}

/// 一次材质登记的**结果**。
#[derive(Debug, Clone, PartialEq)]
struct RegisteredMaterial {
    /// 实际使用的材质表键（同名冲突时是唯一化后的名字）
    name: String,
    /// 是否新增了一个键（false = 复用已有同系数键）
    added: bool,
    /// 与请求同名、但系数不同的已有键（发生唯一化时给出）
    collided_with: Option<String>,
}

/// 材质表里已有的条目是否**就是**这组 6 带系数。
fn material_matches(existing: &Material, bands: &BandMaterial) -> bool {
    existing.absorption == bands.alpha.to_vec()
        && existing.scattering == bands.scatter.to_vec()
        && existing.transmission_loss.is_empty()
}

/// 材质名 → 下标（`BTreeMap` 迭代序，与 `material_ids_in_csv_order` 完全一致）。
fn material_rank(mats: &Materials, name: &str) -> Result<u32, String> {
    mats.materials
        .keys()
        .position(|k| k == name)
        .map(|i| i as u32)
        .ok_or_else(|| format!("内部错误：材质 `{name}` 未注册"))
}

/// 把一组 6 带系数登记进材质表，**绝不覆盖同名但不同系数的已有材质**。
///
/// 规则（同名不同值必须能共存，否则会改到用户没选中的面）：
///
/// 1. 表里已有同名键且系数一致 ⇒ **复用**（表不动，`added = false`）；
/// 2. 表里没有同名键 ⇒ 直接用这个名字（`added = true`）；
/// 3. 表里已有同名键但系数不同 ⇒ 找/建一个唯一键 `name__2`、`name__3`…，
///    原键与引用它的面**一个字节都不动**，并回传 `collided_with` 让调用方告警。
///
/// 返回的 `name` 就是调用方必须用来取 `material_id` 的键（旧实现按请求名取下标，
/// 唯一化之后会取到别人的材质）。
fn register_material(
    mesh: &mut Mesh,
    mats: &mut Materials,
    requested: &str,
    bands: BandMaterial,
) -> Result<RegisteredMaterial, String> {
    if let Some(existing) = mats.materials.get(requested) {
        if material_matches(existing, &bands) {
            return Ok(RegisteredMaterial {
                name: requested.to_string(),
                added: false,
                collided_with: None,
            });
        }
    } else {
        insert_material_remapping(mesh, mats, requested, bands)?;
        return Ok(RegisteredMaterial {
            name: requested.to_string(),
            added: true,
            collided_with: None,
        });
    }

    let mut k = 2u32;
    loop {
        let alt = format!("{requested}__{k}");
        match mats.materials.get(&alt) {
            Some(m) if material_matches(m, &bands) => {
                return Ok(RegisteredMaterial {
                    name: alt,
                    added: false,
                    collided_with: Some(requested.to_string()),
                });
            }
            Some(_) => k += 1,
            None => {
                insert_material_remapping(mesh, mats, &alt, bands)?;
                return Ok(RegisteredMaterial {
                    name: alt,
                    added: true,
                    collided_with: Some(requested.to_string()),
                });
            }
        }
    }
}

/// 往材质表插一个材质，**并把 `mesh.material_ids` 重映射到新键序**。
///
/// ⚠️ 这是**底层写表操作**：同名键已存在时它会覆盖（且不重映射，因为键集不变）。
/// 因此调用方**必须先**用 [`register_material`] 判过同名冲突 —— 直接拿它覆盖会把
/// 所有引用该名字的面一起换掉（用户没选中的墙也会变）。
///
/// # 为什么必须重映射（这条踩过）
///
/// ART 用 `Materials.materials`（`BTreeMap<String, Material>`）的**键序**当 `material_id`
/// （见 `rart_core::room::art::kernel::material_ids_in_csv_order`）。
/// 中途插入名字会在字典序上插到已有名字**之前**，把旧下标整体后移：
/// `[实测]` 房间的 `"wall"` 从 0 变成 12（12 块面板材质都排在它前面）⇒
/// 房间墙被按吸声板的 α 计算，500 Hz 的 T20 从 0.44 s 掉到 0.08 s。
///
/// 返回 `Ok(1)` = 新增了一个材质；`Ok(0)` = 只是覆盖了同名材质（键序不变）。
///
/// `Err` = 插表之后**旧的某个名字在新表里找不到**（`BTreeMap` 只会增键，理论上不可能）——
/// 这时**绝不能**像旧实现那样 `unwrap_or(0)` 把该名字静默映射到 0 号材质
/// （那会让一批三角形悄悄换成别人的 α，且没有任何报错）：直接拒绝整次合并。
fn insert_material_remapping(
    mesh: &mut Mesh,
    mats: &mut Materials,
    name: &str,
    bands: BandMaterial,
) -> Result<usize, String> {
    let material = Material {
        absorption: bands.alpha.to_vec(),
        scattering: bands.scatter.to_vec(),
        transmission_loss: Vec::new(),
    };
    if mats.materials.contains_key(name) {
        mats.materials.insert(name.to_string(), material);
        return Ok(0); // 键集不变 ⇒ 下标不变
    }
    let old_names: Vec<String> = mats.materials.keys().cloned().collect();
    mats.materials.insert(name.to_string(), material);
    let new_rank: HashMap<&str, u32> = mats
        .materials
        .keys()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i as u32))
        .collect();
    let mut remap: Vec<u32> = Vec::with_capacity(old_names.len());
    for n in &old_names {
        match new_rank.get(n.as_str()) {
            Some(&r) => remap.push(r),
            None => {
                return Err(format!(
                    "内部错误：插入材质 `{name}` 之后，原材质 `{n}` 从表里消失了 ⇒ \
                     无法安全重映射 material_id（拒绝静默回退到 0 号材质）"
                ))
            }
        }
    }
    for mid in mesh.material_ids.iter_mut() {
        let old = *mid as usize;
        if old < remap.len() {
            *mid = remap[old];
        }
    }
    Ok(1)
}

/// 一条**已解析**的逐面覆盖项（解析阶段不改材质表；校验通过后才应用）。
struct OverrideItem {
    /// `triangles` / `tri` 给的面下标（可能是空，表示按 patch 寻址）
    tris: Vec<usize>,
    /// 按 patch 整块刷
    patch: Option<usize>,
    /// 材质名（`__override_N` 表示内联系数没给名字）
    name: String,
    /// `Some` = 内联系数；`None` = 按名字引用（声明 / 材质表 / 内置预设）
    bands: Option<BandMaterial>,
    /// 名字是不是调用方**显式给**的（`__override_N` 占位名不算 ⇒ 判冲突时只比系数）
    explicit_name: bool,
}

/// 一条覆盖项的**解析后材质身份**：`(签名, 人类可读描述)`。
///
/// `[cross-review M1]` 同一个三角形被两个覆盖项命中时，要能判"它们是不是同一种材质"：
///
/// * 签名 = 「显式材质名 + 6 带 α/s」——名字或系数不同就是两种材质；
/// * 纯内联系数（没有显式名字）只比系数：同一组系数重复刷同一面不算冲突；
/// * 解析优先级与应用路径（⑤）一致：`materials` 声明 → 材质表 → 内置预设。
fn override_material_identity(
    item: &OverrideItem,
    declared: &[(String, BandMaterial)],
    mats: &Materials,
) -> (String, String) {
    let bands = match &item.bands {
        Some(b) => Some(*b),
        None => declared
            .iter()
            .find(|(n, _)| *n == item.name)
            .map(|(_, b)| *b)
            .or_else(|| materials_bands(mats, &item.name))
            .or_else(|| BandMaterial::preset(&item.name)),
    };
    match bands {
        Some(b) => {
            let name = if item.explicit_name {
                item.name.as_str()
            } else {
                ""
            };
            (
                format!("{name}|{:?}|{:?}", b.alpha, b.scatter),
                if name.is_empty() {
                    format!("内联系数 α {:?} / s {:?}", b.alpha, b.scatter)
                } else {
                    format!("`{name}`（α {:?} / s {:?}）", b.alpha, b.scatter)
                },
            )
        }
        // 名字解析不到系数：③ 的"未知材质"检查已经报错了，这里只给一条可读身份兜底
        None => (
            format!("name:{}", item.name),
            format!("`{}`", item.name),
        ),
    }
}

/// 材质表里的条目 → 6 带系数（频段数不是 6 时没有可比性 ⇒ `None`）。
fn materials_bands(mats: &Materials, name: &str) -> Option<BandMaterial> {
    let m = mats.materials.get(name)?;
    if m.absorption.len() != 6 || m.scattering.len() != 6 {
        return None;
    }
    let mut alpha = [0.0f64; 6];
    let mut scatter = [0.0f64; 6];
    for i in 0..6 {
        alpha[i] = m.absorption[i];
        scatter[i] = m.scattering[i];
    }
    Some(BandMaterial::new(alpha, scatter))
}

/// 解析覆盖项的目标三角形：**越界与空目标一律报错**（绝不静默丢面）。
///
/// `[03]` 的复现：给有效 Cornell 映射追加 `999999` 之后，旧实现 `filter(|t| t < n)`
/// 把这一个下标悄悄扔掉，进程仍然 `exit 0` —— 用户以为那一面刷上了，报表里也没有任何异常。
///
/// `[cross-review L1]` 同时给了 `patch` 与 `triangles` 时，按 patch 生效、`triangles` 被忽略
/// （调用方已经告警），但**越界检查不能连坐跳过**：越界下标说明调用方的面序已经和当前网格
/// 对不上，那是"这份数据不属于这个网格"的证据，不该因为"反正不用"就放行。
fn resolve_target_triangles(
    mesh: &Mesh,
    tris: &[usize],
    patch: Option<usize>,
    label: &str,
) -> Result<Vec<usize>, String> {
    check_triangle_indices_in_range(mesh, tris, label)?;
    if let Some(p) = patch {
        let n_patches = mesh.num_patches();
        if p >= n_patches {
            return Err(format!(
                "{label}: patch {p} 不存在（网格只有 {n_patches} 个 patch，合法 0..={}）\
                 ⇒ 覆盖会静默落空，拒绝应用",
                n_patches.saturating_sub(1)
            ));
        }
        let out: Vec<usize> = (0..mesh.num_triangles())
            .filter(|&t| mesh.patch_ids[t] as usize == p)
            .collect();
        if out.is_empty() {
            return Err(format!(
                "{label}: patch {p} 没有任何三角形（patch 号不连续）⇒ 覆盖会静默落空，拒绝应用"
            ));
        }
        return Ok(out);
    }
    if tris.is_empty() {
        return Err(format!(
            "{label}: 既没有 `triangles` 也没有 `patch` ⇒ 覆盖会静默落空，拒绝应用"
        ));
    }
    Ok(tris.to_vec())
}

/// 三角形下标越界检查（`[03]` / `[cross-review L1]`）：**绝不 `filter` 掉坏下标**。
fn check_triangle_indices_in_range(
    mesh: &Mesh,
    tris: &[usize],
    label: &str,
) -> Result<(), String> {
    let n = mesh.num_triangles();
    let mut bad: Vec<usize> = tris.iter().copied().filter(|&t| t >= n).collect();
    if bad.is_empty() {
        return Ok(());
    }
    bad.sort_unstable();
    bad.dedup();
    let shown: Vec<usize> = bad.iter().copied().take(8).collect();
    Err(format!(
        "{label}: {} 个三角形下标越界（网格只有 {n} 个三角形，合法 0..={}）：{:?}{}",
        bad.len(),
        n.saturating_sub(1),
        shown,
        if bad.len() > shown.len() { " …" } else { "" }
    ))
}

/// 读覆盖项的三角形下标：**严格**（非整数条目必须报错）。
///
/// 旧实现 `filter_map(|v| v.as_u64())` 把所有非整数条目静默丢掉：`"3"`、`3.5`、`null`
/// 都会让那一面悄悄没有材质，而报表只显示"少刷了一个面"。返回 `None` = 该字段根本没出现
/// （与"给了空数组"是两件事，调用方要能区分）。
fn collect_triangle_indices(
    o: &serde_json::Map<String, serde_json::Value>,
    source: &str,
    idx: usize,
) -> Result<Option<Vec<usize>>, String> {
    if let Some(arr) = o
        .get("triangles")
        .or_else(|| o.get("tris"))
        .or_else(|| o.get("indices"))
        .or_else(|| o.get("tri_indices"))
    {
        let list = arr
            .as_array()
            .ok_or_else(|| format!("{source}: overrides[{idx}].triangles 必须是数组"))?;
        let mut out = Vec::with_capacity(list.len());
        for (k, v) in list.iter().enumerate() {
            let t = v.as_u64().ok_or_else(|| {
                format!(
                    "{source}: overrides[{idx}].triangles[{k}] = {v} 不是非负整数\
                     （拒绝静默丢面）"
                )
            })?;
            if t > usize::MAX as u64 {
                return Err(format!(
                    "{source}: overrides[{idx}].triangles[{k}] = {t} 超出本机 usize 上限"
                ));
            }
            out.push(t as usize);
        }
        return Ok(Some(out));
    }
    if let Some(t) = o.get("tri").or_else(|| o.get("triangle")) {
        let t = t.as_u64().ok_or_else(|| {
            format!("{source}: overrides[{idx}].tri 必须是三角形下标（非负整数），实得 {t}")
        })?;
        if t > usize::MAX as u64 {
            return Err(format!(
                "{source}: overrides[{idx}].tri = {t} 超出本机 usize 上限"
            ));
        }
        return Ok(Some(vec![t as usize]));
    }
    Ok(None)
}

/// 读覆盖项的 `patch`（字段存在但不是非负整数 ⇒ 报错，不再静默当成"没写"）。
fn parse_patch(
    o: &serde_json::Map<String, serde_json::Value>,
    source: &str,
    idx: usize,
) -> Result<Option<usize>, String> {
    match o.get("patch").or_else(|| o.get("patch_id")) {
        None => Ok(None),
        Some(v) => {
            let p = v.as_u64().ok_or_else(|| {
                format!("{source}: overrides[{idx}].patch 必须是 patch 号（非负整数），实得 {v}")
            })?;
            if p > usize::MAX as u64 {
                return Err(format!(
                    "{source}: overrides[{idx}].patch = {p} 超出本机 usize 上限"
                ));
            }
            Ok(Some(p as usize))
        }
    }
}

/// 解析一条覆盖项的材质：`(名字, 内联系数?)`。
///
/// * 字符串 ⇒ 纯名字引用（解析推迟到校验/应用阶段，才能报"未知材质"并区分声明优先级）；
/// * 对象带 `alpha` ⇒ 内联系数（`{"name":…, "alpha":…}` 同时给名字）；
/// * 对象只带 `name`/`preset` ⇒ 名字引用。
fn parse_override_material(
    mat_val: &serde_json::Value,
    source: &str,
    idx: usize,
) -> Result<(String, Option<BandMaterial>), String> {
    match mat_val {
        serde_json::Value::String(name) => Ok((name.clone(), None)),
        serde_json::Value::Object(o) => {
            let reference = parse_material_ref(Some(mat_val), source, "override")?;
            let name = get_str(o, &["name", "preset"])
                .map(str::to_string)
                .unwrap_or_else(|| format!("__override_{idx}"));
            match reference {
                MaterialRef::Bands(b) => Ok((name, Some(b))),
                MaterialRef::Named(n) => Ok((n, None)),
            }
        }
        _ => Err(format!(
            "{source}: overrides[{idx}].material 必须是材质名或内联系数对象"
        )),
    }
}

// ─────────────────────────────────────────────────────────────
// 小工具
// ─────────────────────────────────────────────────────────────

fn first_key<'a>(
    o: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a serde_json::Value> {
    keys.iter().find_map(|k| o.get(*k))
}

pub(crate) fn get_f64(o: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(v) = o.get(*k) {
            if let Some(f) = v.as_f64() {
                return Some(f);
            }
            if let Some(s) = v.as_str() {
                if let Ok(f) = s.parse::<f64>() {
                    return Some(f);
                }
            }
        }
    }
    None
}

pub(crate) fn get_bool(
    o: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
    default: bool,
) -> bool {
    for k in keys {
        if let Some(v) = o.get(*k) {
            if let Some(b) = v.as_bool() {
                return b;
            }
        }
    }
    default
}

pub(crate) fn get_str<'a>(
    o: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a str> {
    keys.iter().find_map(|k| o.get(*k).and_then(|v| v.as_str()))
}

pub(crate) fn get_vec3(
    o: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<[f64; 3]> {
    for k in keys {
        if let Some(a) = o.get(*k).and_then(|v| v.as_array()) {
            if a.len() == 3 {
                let x = a[0].as_f64()?;
                let y = a[1].as_f64()?;
                let z = a[2].as_f64()?;
                return Some([x, y, z]);
            }
        }
    }
    None
}

/// 读 6 带系数：接受 6 元素数组，或 `{"125":0.2,…}` 对象（按中心频率取值）。
fn get_bands(o: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<[f64; 6]> {
    for k in keys {
        let Some(v) = o.get(*k) else { continue };
        if let Some(a) = v.as_array() {
            if a.len() == 6 {
                let mut out = [0.0f64; 6];
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = a[i].as_f64()?;
                }
                return Some(out);
            }
        }
        if let Some(m) = v.as_object() {
            let centers = rart_core::room::absorption::OCTAVE_CENTERS_HZ;
            let mut out = [0.0f64; 6];
            let mut ok = true;
            for (i, c) in centers.iter().enumerate() {
                // 允许 "125" / "125Hz" / "125.0" 这些键
                let found = m.iter().find(|(key, _)| {
                    key.trim_end_matches(|ch: char| !ch.is_ascii_digit() && ch != '.')
                        .parse::<f64>()
                        .map(|hz| (hz - c).abs() < 1.0)
                        .unwrap_or(false)
                });
                match found.and_then(|(_, val)| val.as_f64()) {
                    Some(f) => out[i] = f,
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                return Some(out);
            }
        }
    }
    None
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub(crate) fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn normalize(a: [f64; 3]) -> Option<[f64; 3]> {
    let len = dot(a, a).sqrt();
    if !(len > 1e-12) || !len.is_finite() {
        None
    } else {
        Some(scale(a, 1.0 / len))
    }
}

/// `v` 去掉沿单位轴 `axis` 的分量。
pub(crate) fn orthogonalize(v: [f64; 3], axis: [f64; 3]) -> [f64; 3] {
    add(v, scale(axis, -dot(v, axis)))
}

fn any_perpendicular(n: [f64; 3]) -> Option<[f64; 3]> {
    let candidate = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    normalize(orthogonalize(candidate, n))
}

/// Rodrigues 旋转：绕单位轴 `k` 逆时针转 `theta` 弧度。
fn rotate_about(v: [f64; 3], k: [f64; 3], theta: f64) -> [f64; 3] {
    let (s, c) = theta.sin_cos();
    add(
        add(scale(v, c), scale(cross(k, v), s)),
        scale(k, dot(k, v) * (1.0 - c)),
    )
}

/// 便捷：材料表里所有材质的名字，**按 ART 的 `material_id` 顺序**
/// （`BTreeMap` 键序 = `material_ids_in_csv_order` 的排序口径）。
pub fn material_names(mats: &Materials) -> Vec<String> {
    mats.materials.keys().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_preflight::from_core_mesh;
    use std::collections::BTreeMap;

    fn mats6() -> Materials {
        let mut m = BTreeMap::new();
        m.insert(
            "wall".to_string(),
            Material {
                absorption: vec![0.2; 6],
                scattering: vec![0.1; 6],
                transmission_loss: Vec::new(),
            },
        );
        Materials { band_centers_hz: vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0], materials: m }
    }

    /// 朝内的房间鞋盒（与烘焙链路一致的 6 patch / 12 三角形）。
    fn room_mesh() -> Mesh {
        let mut mesh = Mesh::default();
        let v = [
            [0.0f32, 0.0, 0.0], [6.0, 0.0, 0.0], [6.0, 5.0, 0.0], [0.0, 5.0, 0.0],
            [0.0, 0.0, 3.0], [6.0, 0.0, 3.0], [6.0, 5.0, 3.0], [0.0, 5.0, 3.0],
        ];
        for p in v {
            mesh.vertices.extend(p);
        }
        // 外向绕序再翻成朝内
        let quads = [
            [0usize, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [3, 7, 6, 2], [0, 4, 7, 3], [1, 2, 6, 5],
        ];
        let mut pid = 0u32;
        for q in quads {
            for t in [[q[0], q[2], q[1]], [q[0], q[3], q[2]]] {
                mesh.triangles
                    .extend([t[0] as u32, t[1] as u32, t[2] as u32]);
                mesh.patch_ids.push(pid);
                mesh.material_ids.push(0);
            }
            pid += 1;
        }
        mesh
    }

    fn element_json(kind: &str, id: &str) -> String {
        element_json_at(kind, id, [1.0, 2.0, 1.5], [0.0, 0.0, 1.0])
    }

    fn element_json_at(kind: &str, id: &str, center: [f64; 3], normal: [f64; 3]) -> String {
        let [cx, cy, cz] = center;
        let [nx, ny, nz] = normal;
        format!(
            r#"{{"kind":"{kind}","id":"{id}","enabled":true,"ab_group":"A",
                 "width_m":1.2,"height_m":0.6,"thickness_m":0.10,"air_gap_m":0.05,
                 "center":[{cx},{cy},{cz}],"right":[1,0,0],"up":[0,1,0],"normal":[{nx},{ny},{nz}],
                 "material":"mineral_wool_absorber"}}"#
        )
    }

    /// 在 `mats6()` 之上加自定义材质（名字 → 6 带 α，散射固定 0.1）。
    fn mats_with(extra: &[(&str, [f64; 6])]) -> Materials {
        let mut m = mats6();
        for (name, alpha) in extra {
            m.materials.insert(
                (*name).to_string(),
                Material {
                    absorption: alpha.to_vec(),
                    scattering: vec![0.1; 6],
                    transmission_loss: Vec::new(),
                },
            );
        }
        m
    }

    fn rank_of(mats: &Materials, name: &str) -> u32 {
        mats.materials
            .keys()
            .position(|k| k == name)
            .unwrap_or_else(|| {
                panic!(
                    "材质 `{name}` 不在表里：{:?}",
                    mats.materials.keys().collect::<Vec<_>>()
                )
            }) as u32
    }

    /// 把网格所有三角形指到同一个材质（建表顺序变了之后重新对齐 test fixture）。
    fn set_all_materials(mesh: &mut Mesh, id: u32) {
        for m in mesh.material_ids.iter_mut() {
            *m = id;
        }
    }

    /// 一个 patch 里是否**只剩一种材质**（`patch_materials_from_mesh` 读首面的前提）。
    fn patches_are_homogeneous(mesh: &Mesh) -> bool {
        let mut seen: HashMap<u32, u32> = HashMap::new();
        for t in 0..mesh.num_triangles() {
            match seen.get(&mesh.patch_ids[t]) {
                None => {
                    seen.insert(mesh.patch_ids[t], mesh.material_ids[t]);
                }
                Some(&m) if m != mesh.material_ids[t] => return false,
                Some(_) => {}
            }
        }
        true
    }

    /// 每个 patch 有 3 个三角形（用来验证"一个 patch 内 3 种材质"的拆分顺序）。
    fn single_patch_3_tris() -> Mesh {
        let mut mesh = Mesh::default();
        for p in [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ] {
            mesh.vertices.extend(p);
        }
        for t in [[0u32, 1, 2], [1, 3, 2], [0, 2, 3]] {
            mesh.triangles.extend(t);
            mesh.patch_ids.push(0);
            mesh.material_ids.push(0);
        }
        mesh
    }

    #[test]
    fn preset_lookup_is_case_and_separator_insensitive() {
        let a = BandMaterial::preset("Mineral Wool Absorber").unwrap();
        let b = BandMaterial::preset("mineral_wool_absorber").unwrap();
        let c = BandMaterial::preset("MINERALWOOLABSORBER").unwrap();
        assert_eq!(a, b);
        assert_eq!(b, c);
        assert!(BandMaterial::preset("nonsense").is_none());
        assert!(a.alpha[3] > 0.8, "矿棉 1 kHz 必须强吸");
        // `default` 是"没写材质"的占位名，绝不允许落到任一预设上
        assert!(BandMaterial::preset("default").is_none(), "default 不能当预设");
    }

    /// `rart-ar` 的 9 个预设必须**逐值**对齐（`[2027-01-01 p3c 权威表]`）：
    /// 名字-only 的载荷只有在两侧数值一致时才能给出和 UI 相同的声学。
    #[test]
    fn presets_mirror_the_rart_ar_library_band_for_band() {
        let expect: [(&str, [f64; 6], [f64; 6]); 9] = [
            ("Concrete", [0.01, 0.01, 0.02, 0.02, 0.02, 0.03], [0.05; 6]),
            ("Drywall", [0.10, 0.10, 0.08, 0.06, 0.05, 0.05], [0.10; 6]),
            ("Glass", [0.35, 0.25, 0.18, 0.12, 0.07, 0.04], [0.02; 6]),
            ("Carpet", [0.08, 0.24, 0.57, 0.69, 0.71, 0.73], [0.35; 6]),
            (
                "Wood Slats",
                [0.15, 0.20, 0.18, 0.12, 0.10, 0.10],
                [0.25, 0.25, 0.30, 0.30, 0.35, 0.35],
            ),
            ("Velvet Seats", [0.44, 0.60, 0.75, 0.84, 0.87, 0.90], [0.40; 6]),
            ("Mineral Wool Absorber", [0.30, 0.60, 0.90, 0.95, 0.97, 0.98], [0.45; 6]),
            ("Broadband Bass Trap", [0.70, 0.80, 0.85, 0.80, 0.75, 0.70], [0.30; 6]),
            ("Diffuser", [0.10, 0.10, 0.12, 0.10, 0.10, 0.10], [0.85; 6]),
        ];
        for (name, alpha, scatter) in expect {
            let p = BandMaterial::preset(name)
                .unwrap_or_else(|| panic!("缺少预设 `{name}`"));
            assert_eq!(p.alpha, alpha, "`{name}` 的 α 与 rart-ar 不一致");
            assert_eq!(p.scatter, scatter, "`{name}` 的 s 与 rart-ar 不一致");
            // 任何一个预设都不许等于中性兜底（否则"是否还在猜"的判据会误报）
            assert_ne!(
                (p.alpha, p.scatter),
                (
                    crate::bake::FALLBACK_ABSORPTION,
                    crate::bake::FALLBACK_SCATTERING
                ),
                "`{name}` 不能等于中性兜底"
            );
        }
        // 子集：单独验证跨仓库同名的两个
        assert_eq!(BandMaterial::preset("mineral wool").unwrap().alpha[0], 0.30);
        assert_eq!(BandMaterial::preset("corner_trap").unwrap().alpha[0], 0.70);
    }

    #[test]
    fn box_geometry_is_watertight_and_outward() {
        let p = PanelBox::new(
            1.2, 0.6, 0.1, [1.0, 2.0, 1.5], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 0.0,
        )
        .unwrap();
        let (verts, tris, groups) = p.triangulated();
        assert_eq!(verts.len(), 8);
        assert_eq!(tris.len(), 12);
        assert_eq!(groups.len(), 12);
        let rep = analyze_mesh_preflight(&verts, &tris);
        assert!(rep.is_watertight, "{rep:?}");
        // 朝外绕序 ⇒ 正有符号体积（腔内实心障碍物的正确约定）
        assert!(rep.signed_volume_m3 > 0.0, "V = {}", rep.signed_volume_m3);
        assert!((rep.signed_volume_m3 - p.volume_m3()).abs() < 1e-9);
        assert!((rep.surface_area_m2 - p.surface_area_m2()).abs() < 1e-9);
        // 6 个盒面：front / back / 4 个 side
        assert_eq!(groups.iter().filter(|g| **g == FaceGroup::Front).count(), 2);
        assert_eq!(groups.iter().filter(|g| **g == FaceGroup::Back).count(), 2);
        assert_eq!(groups.iter().filter(|g| **g == FaceGroup::Side).count(), 8);
    }

    #[test]
    fn frame_is_orthonormalized_and_right_handed() {
        // 故意给斜的 right/up
        let p = PanelBox::new(
            1.0, 1.0, 0.1, [0.0; 3],
            [1.0, 1.0, 0.0], [0.0, 1.0, 1.0], [0.0, 0.0, 1.0], 0.0,
        )
        .unwrap();
        for (a, b) in [(p.right, p.up), (p.up, p.normal), (p.right, p.normal)] {
            assert!(dot(a, b).abs() < 1e-12, "轴必须两两正交: {} ", dot(a, b));
        }
        assert!(dot(cross(p.right, p.up), p.normal) > 0.0, "必须是右手系");
        assert!((dot(p.normal, p.normal) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn yaw_rotates_about_up_axis() {
        // 右手系基准（Z-up 房间里的 x 指向墙）：right=+y、up=+z、normal=+x
        let make = |yaw: f64| {
            PanelBox::new(
                1.0, 1.0, 0.1, [0.0; 3], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], yaw,
            )
            .unwrap()
        };
        let base = make(0.0);
        assert!((base.right[1] - 1.0).abs() < 1e-9, "{:?}", base.right);
        assert!((base.up[2] - 1.0).abs() < 1e-9, "{:?}", base.up);
        assert!((base.normal[0] - 1.0).abs() < 1e-9, "{:?}", base.normal);

        // 绕 +up(=+z) 逆时针 90°：right(+y) → −x，normal(+x) → +y
        let yawed = make(90.0);
        assert!((yawed.right[0] + 1.0).abs() < 1e-9, "{:?}", yawed.right);
        assert!((yawed.normal[1] - 1.0).abs() < 1e-9, "{:?}", yawed.normal);
        // up 不动（用户给的 up 必须保持，否则"逆时针"会变"顺时针"）
        assert!((yawed.up[2] - 1.0).abs() < 1e-9, "{:?}", yawed.up);
        // 转完仍然是正交右手系（否则盒体绕序会翻）
        assert!(dot(cross(yawed.right, yawed.up), yawed.normal) > 0.0);
        for (a, b) in [
            (yawed.right, yawed.up),
            (yawed.up, yawed.normal),
            (yawed.right, yawed.normal),
        ] {
            assert!(dot(a, b).abs() < 1e-12, "yaw 后必须仍然正交");
        }
    }

    #[test]
    fn air_gap_and_clearance_shift_only_along_normal() {
        let e = parse_elements_json(&format!("[{}]", element_json("absorber_block", "A1")))
            .unwrap()
            .remove(0);
        let placed = e.placed_box();
        assert!((placed.center[2] - (1.5 + 0.05 + WALL_CLEARANCE_M)).abs() < 1e-12);
        assert!((placed.center[0] - 1.0).abs() < 1e-12);
        assert!((placed.center[1] - 2.0).abs() < 1e-12);
    }

    #[test]
    fn merging_panels_keeps_room_watertight_and_adds_patches() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let before = from_core_mesh(&mesh);
        assert!(before.is_watertight);

        let elems = parse_elements_json(&serde_json::to_string(&serde_json::json!({
            "elements": [
                serde_json::from_str::<serde_json::Value>(&element_json("absorber_block", "A1")).unwrap(),
                serde_json::from_str::<serde_json::Value>(
                    &element_json_at("acoustic_baffle", "B1", [4.0, 2.0, 1.5], [0.0, 0.0, 1.0])
                ).unwrap(),
            ]
        })).unwrap()).unwrap();
        assert_eq!(elems.len(), 2);
        assert_eq!(elems[1].kind, ElementKind::AcousticBaffle);

        let summary = merge_elements(&mut mesh, &mut mats, &elems).unwrap();
        assert_eq!(summary.num_absorber_blocks, 1);
        assert_eq!(summary.num_acoustic_baffles, 1);
        assert_eq!(summary.added_vertices, 16);
        assert_eq!(summary.added_triangles, 24);
        assert_eq!(summary.added_patches, 12, "每个构件 6 个盒面 patch");
        assert_eq!(summary.added_materials, 6, "2 构件 × 3 面组");
        assert_eq!(mesh.num_patches(), 6 + 12);
        assert!(
            summary.warnings.is_empty(),
            "两个构件分开摆，不该有重叠告警：{:?}",
            summary.warnings
        );

        let after = from_core_mesh(&mesh);
        assert!(after.is_watertight, "合并后仍必须水密: {after:?}");
        assert!(after.signed_volume_m3.abs() < before.signed_volume_m3.abs(),
                "腔内实心盒会减少净体积: {} → {}", before.signed_volume_m3, after.signed_volume_m3);

        // 每个新 patch 的材质都在材质表里
        for t in (12..mesh.num_triangles()).step_by(2) {
            let mid = mesh.material_ids[t] as usize;
            assert!(mid < mats.materials.len(), "material_id 越界");
            assert_eq!(mats.materials.values().nth(mid).unwrap().absorption.len(), 6);
        }
        // 三角形数与 patch/material 长度必须自洽（校验器会查）
        assert_eq!(mesh.material_ids.len(), mesh.num_triangles());
        assert_eq!(mesh.patch_ids.len(), mesh.num_triangles());
    }

    /// 回归：插材质会改变 `BTreeMap` 键序 = ART 的 `material_id`，
    /// 漏掉重映射会让**房间墙用上吸声板的 α**（500 Hz T20 从 0.44 s 掉到 0.08 s）。
    #[test]
    fn material_indices_stay_aligned_after_inserting_element_materials() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        assert_eq!(
            mats.materials.keys().next().map(String::as_str),
            Some("wall"),
            "前置条件：合并前 wall 是 0 号材质"
        );
        assert!(mesh.material_ids.iter().all(|&m| m == 0));

        let elems = parse_elements_json(&format!("[{}]", element_json("absorber_block", "A1")))
            .unwrap();
        merge_elements(&mut mesh, &mut mats, &elems).unwrap();

        let names: Vec<String> = mats.materials.keys().cloned().collect();
        let wall_id = names.iter().position(|n| n == "wall").expect("wall 必须还在表里") as u32;
        assert_ne!(wall_id, 0, "面板材质按字典序插到了 wall 前面 ⇒ 下标必然移动");
        for t in 0..12 {
            assert_eq!(
                mesh.material_ids[t], wall_id,
                "房间三角形 {t} 的材质必须仍指向 wall（实得 {}）",
                mesh.material_ids[t]
            );
        }
        assert_eq!(
            mats.materials["wall"].absorption[2], 0.20,
            "wall 的 500 Hz α 不许被面板覆盖"
        );
        // 面板三角形必须指向矿棉预设（α 与 `rart-ar` 的预设库逐值对齐 ⇒ 500 Hz = 0.90）
        for t in 12..mesh.num_triangles() {
            let m = &mats.materials[names[mesh.material_ids[t] as usize].as_str()];
            assert!(
                (m.absorption[2] - 0.90).abs() < 1e-9,
                "面板三角形 {t} 的材质 α(500 Hz) = {}",
                m.absorption[2]
            );
        }
    }

    #[test]
    fn named_material_from_the_materials_table_is_resolved() {
        // `rart-ar` 的 6 带预设库走这条：构件 JSON 只写名字，系数在 materials.csv 里
        let mut mats = mats6();
        mats.materials.insert(
            "Mineral Wool Absorber".to_string(),
            Material {
                absorption: vec![0.15, 0.45, 0.80, 0.95, 0.95, 0.95],
                scattering: vec![0.3; 6],
                transmission_loss: Vec::new(),
            },
        );
        let json = r#"[{"kind":"absorber_block","id":"A9","width_m":1.0,"height_m":1.0,
                       "thickness_m":0.1,"center":[1,1,1],"material":"Mineral Wool Absorber"}]"#;
        let elems = parse_elements_json(json).unwrap();
        let bands = elems[0].front.resolve(&mats).expect("名字必须能在表里解析");
        assert_eq!(bands.alpha[2], 0.80);

        let mut mesh = room_mesh();
        merge_elements(&mut mesh, &mut mats, &elems).unwrap();
        assert_eq!(mats.materials["A9__front"].absorption[3], 0.95);

        // 表里没有的名字必须报错并列出可用的名字
        let bad = parse_elements_json(
            r#"[{"width_m":1,"height_m":1,"thickness_m":0.1,"center":[0,0,0],"material":"Nope"}]"#,
        )
        .unwrap();
        let err = bad[0].front.resolve(&mats).unwrap_err();
        assert!(err.contains("Nope") && err.contains("现有"), "{err}");
    }

    #[test]
    fn disabled_elements_are_not_merged() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let json = format!("[{}]", element_json("absorber_block", "A1").replace("\"enabled\":true", "\"enabled\":false"));
        let elems = parse_elements_json(&json).unwrap();
        let summary = merge_elements(&mut mesh, &mut mats, &elems).unwrap();
        assert_eq!(summary.num_disabled, 1);
        assert_eq!(summary.added_triangles, 0);
        assert_eq!(mesh.num_triangles(), 12);
        assert_eq!(mats.materials.len(), 1);
    }

    #[test]
    fn per_face_materials_are_independent() {
        let json = r#"{
            "elements": [{
                "kind": "acoustic_baffle", "id": "B7",
                "width_m": 1.0, "height_m": 1.0, "thickness_m": 0.1,
                "center": [2.0, 2.0, 1.0],
                "front_mat": {"name": "face", "alpha": [0.9,0.9,0.9,0.9,0.9,0.9]},
                "back_mat": "felt",
                "side_mat": "acoustic_foam"
            }]
        }"#;
        let elems = parse_elements_json(json).unwrap();
        match &elems[0].front {
            MaterialRef::Bands(b) => assert_eq!(b.alpha[0], 0.9),
            other => panic!("front 应该是内联系数，实得 {other:?}"),
        }
        assert_eq!(
            elems[0].back,
            MaterialRef::Named("felt".to_string())
        );
        assert_eq!(
            elems[0].side,
            MaterialRef::Named("acoustic_foam".to_string())
        );
    }

    #[test]
    fn out_of_range_values_are_rejected_with_reasons() {
        let bad_gap = r#"[{"width_m":1,"height_m":1,"thickness_m":0.1,"center":[0,0,0],"air_gap_m":0.5}]"#;
        let err = parse_elements_json(bad_gap).unwrap_err();
        assert!(err.contains("air_gap_m"), "{err}");

        let no_center = r#"[{"width_m":1,"height_m":1,"thickness_m":0.1}]"#;
        let err = parse_elements_json(no_center).unwrap_err();
        assert!(err.contains("center"), "{err}");

        let bad_kind = r#"[{"kind":"speaker","width_m":1,"height_m":1,"thickness_m":0.1,"center":[0,0,0]}]"#;
        let err = parse_elements_json(bad_kind).unwrap_err();
        assert!(err.contains("speaker"), "{err}");

        let bad_alpha = r#"[{"width_m":1,"height_m":1,"thickness_m":0.1,"center":[0,0,0],"material":{"alpha":[1.5,0,0,0,0,0]}}]"#;
        let err = parse_elements_json(bad_alpha).unwrap_err();
        assert!(err.contains("超出 [0,1]"), "{err}");
    }

    #[test]
    fn aliases_and_bare_array_are_accepted() {
        let json = r#"[
            {"type": "AbsorberBlock", "name": "panel-1", "visible": true, "abGroup": "b",
             "size": [1.0, 0.5, 0.08], "position": [1, 1, 1], "airGap": 0.02,
             "material": "felt"},
            {"kind": "Baffle", "id": "B2", "width": 2.0, "height": 1.0, "depth": 0.1,
             "center": [2, 2, 1], "yaw_deg": 30, "side_mat": "felt"}
        ]"#;
        let elems = parse_elements_json(json).unwrap();
        assert_eq!(elems.len(), 2);
        assert_eq!(elems[0].id, "panel-1");
        assert_eq!(elems[0].ab_group, AbGroup::B);
        assert!((elems[0].panel.width_m - 1.0).abs() < 1e-12);
        assert!((elems[0].air_gap_m - 0.02).abs() < 1e-12);
        assert_eq!(elems[1].kind, ElementKind::AcousticBaffle);
        assert!((elems[1].panel.thickness_m - 0.1).abs() < 1e-12);
    }

    #[test]
    fn face_materials_apply_by_triangle_and_by_patch() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let json = r#"{
            "materials": {"carpet": {"alpha": [0.05,0.1,0.2,0.45,0.65,0.7], "scatter": [0.1,0.1,0.1,0.1,0.1,0.1]}},
            "overrides": [
                {"triangles": [0,1], "material": "carpet"},
                {"patch": 2, "material": "felt"}
            ]
        }"#;
        let s = apply_face_materials(&mut mesh, &mut mats, json, "test").unwrap();
        assert_eq!(s.num_overrides, 2);
        assert_eq!(s.triangles_changed, 4, "2 个三角形 + 2 号 patch 的 2 个三角形");
        // carpet 与 felt 都已注册
        assert!(mats.materials.contains_key("carpet"));
        assert!(mats.materials.contains_key("felt"));
        let carpet_id = mats.materials.keys().position(|k| k == "carpet").unwrap() as u32;
        let felt_id = mats.materials.keys().position(|k| k == "felt").unwrap() as u32;
        let wall_id = mats.materials.keys().position(|k| k == "wall").unwrap() as u32;
        assert_eq!(mesh.material_ids[0], carpet_id);
        assert_eq!(mesh.material_ids[1], carpet_id, "triangles:[0,1] 两个都要刷");
        // 2 号 patch = 三角形 4、5（每个 patch 2 个三角形）
        assert_eq!(mesh.material_ids[4], felt_id, "按 patch 整块刷");
        assert_eq!(mesh.material_ids[5], felt_id);
        // 未覆盖的三角形必须**保持 wall**（不是掉成 0 号 carpet —— 材质下标必须被重映射）
        assert_eq!(mesh.material_ids[2], wall_id, "未覆盖的三角形必须保持不变");
        assert_eq!(mesh.material_ids[3], wall_id);
        assert_eq!(mesh.material_ids[11], wall_id);
        // 两个覆盖都刷了整块 patch ⇒ 没有任何 patch 变混合、编号完全不动
        assert_eq!(s.mixed_patches, 0);
        assert_eq!(s.added_patches, 0);
        assert_eq!(mesh.num_patches(), 6);
        assert!(patches_are_homogeneous(&mesh));
    }

    /// **回归（`codex 复核`）**：逐面覆盖只刷到 patch 的**一部分**三角形时，旧实现留下
    /// "一个 patch 两种材质"的网格；`kernel::patch_materials_from_mesh` 只读首面
    /// （`kernel.rs:1028`）⇒ 整块 patch 按首面材质算（刷过的面 α 被静默换掉）。
    ///
    /// ⇒ 必须按 `(原 patch, 最终 material_id)` 稳定拆分，且**原有同质 patch 编号一个不动**。
    #[test]
    fn face_materials_split_mixed_patch_keeping_existing_numbering() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let wall = rank_of(&mats, "wall");
        set_all_materials(&mut mesh, wall);
        let before_patch_ids = mesh.patch_ids.clone();
        let before_triangles = mesh.triangles.clone();

        // 只刷 2 号 patch 的**第二个**三角形（tri 5），tri 4 仍是 wall
        let s = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"triangles":[5],"material":"felt"}]}"#,
            "test",
        )
        .unwrap();
        let felt = rank_of(&mats, "felt");
        let wall_now = rank_of(&mats, "wall");

        assert_eq!(s.mixed_patches, 1, "只有 2 号 patch 变成混合材质");
        assert_eq!(s.added_patches, 1, "2 个三角形拆成 2 块 ⇒ 新增 1 个 patch");
        assert_eq!(mesh.num_patches(), 7, "6 + 1");
        // 拆 patch 绝不许动拓扑：三角形数量、顶点索引、三角形顺序都不变
        assert_eq!(mesh.num_triangles(), 12);
        assert_eq!(mesh.triangles, before_triangles, "拆分不许重排三角形");

        // 首面（tri 4）所在的子块沿用原 patch 号；拆出去的子块排在原 patch 之后
        assert_eq!(mesh.patch_ids[4], 2, "首面子块必须沿用原 patch 号");
        assert_eq!(mesh.patch_ids[5], 6, "新 patch 号从原 patch 数之后连续分配");
        assert_eq!(mesh.material_ids[4], wall_now);
        assert_eq!(mesh.material_ids[5], felt, "刷过的面材质不许被首面覆盖");
        // 没被拆的 patch 编号一个都不许动
        for t in [0usize, 1, 2, 3, 6, 7, 8, 9, 10, 11] {
            assert_eq!(mesh.patch_ids[t], before_patch_ids[t], "tri {t} 的 patch 号不许动");
        }
        // 拆分后每个 patch 只有一种材质 ⇒ kernel「读首面」的判据才成立
        assert!(patches_are_homogeneous(&mesh), "patch_ids = {:?}", mesh.patch_ids);
        // kernel 的判据本身就是读首面：拆完之后它读到的必须是对的那个材质
        let per_patch = rart_core::art::kernel::patch_materials_from_mesh(&mesh);
        assert_eq!(per_patch[2], wall_now as usize, "2 号 patch 的首面还是 wall");
        assert_eq!(per_patch[6], felt as usize, "拆出去的 patch 材质必须是 felt");
        assert_eq!(per_patch.len(), 7);
        // patch 号必须连续（否则 kernel 的 `out[patch]` 数组会错位）
        let mut ids = mesh.patch_ids.clone();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids, (0..7u32).collect::<Vec<_>>(), "patch 号必须连续无空洞");
        assert!(
            s.warnings.iter().any(|w| w.contains("拆分为同质 patch")),
            "必须告警说明拆了 patch：{:?}",
            s.warnings
        );
    }

    /// 一个 patch 内 3 种材质：新编号只取决于 `(原 patch 号, 材质下标)` —— 原 patch 升序、
    /// patch 内材质下标升序，首面所在子块留原号。
    #[test]
    fn face_materials_split_order_is_deterministic_by_material_rank() {
        let mut mesh = single_patch_3_tris();
        let mut mats = mats6();
        let wall = rank_of(&mats, "wall");
        set_all_materials(&mut mesh, wall);
        let bands = |name: &str, a: f64| {
            format!(
                r#"{{"name":"{name}","alpha":[{a},{a},{a},{a},{a},{a}],
                     "scatter":[0.1,0.1,0.1,0.1,0.1,0.1]}}"#
            )
        };
        // 三条覆盖各自注册一个材质：`a_mat` < `b_mat` < `c_mat`（BTreeMap 键序）。
        // ⚠️ 故意让**首面**（tri 0）拿到下标最大的 `c_mat`：这样才能验证"首面留在原 patch 号，
        // 其余按材质下标升序拿新号"，而不是碰巧按顺序对上的。
        let json = format!(
            r#"{{"overrides":[{{"triangles":[0],"material":{}}},
                                {{"triangles":[1],"material":{}}},
                                {{"triangles":[2],"material":{}}}]}}"#,
            bands("c_mat", 0.33),
            bands("a_mat", 0.11),
            bands("b_mat", 0.22)
        );
        let s = apply_face_materials(&mut mesh, &mut mats, &json, "test").unwrap();

        let a = rank_of(&mats, "a_mat");
        let b = rank_of(&mats, "b_mat");
        let c = rank_of(&mats, "c_mat");
        assert!(a < b && b < c, "材质下标必须按表键序：{a} {b} {c}");
        assert_eq!(s.mixed_patches, 1);
        assert_eq!(s.added_patches, 2, "1 个 patch 拆成 3 块 ⇒ 新增 2 个");
        assert_eq!(mesh.num_patches(), 3);
        // 首面（tri 0）是 c_mat ⇒ 留在 0 号 patch；其余按材质下标升序拿 1、2
        assert_eq!(mesh.patch_ids[0], 0, "首面材质所在子块沿用原 patch 号");
        assert_eq!(mesh.patch_ids[1], 1, "a_mat 的下标最小 ⇒ 先拿新号");
        assert_eq!(mesh.patch_ids[2], 2);
        assert!(patches_are_homogeneous(&mesh));
        let per_patch = rart_core::art::kernel::patch_materials_from_mesh(&mesh);
        assert_eq!(
            per_patch,
            vec![c as usize, a as usize, b as usize],
            "每个 patch 的材质必须与它唯一的那种材质一致"
        );
    }

    /// 幂等：已经是同质 patch 的网格再走一次拆分不该改任何东西
    /// （`apply_face_materials` 每次都会调拆分，重复烘焙/多次覆盖不能越拆越乱）。
    #[test]
    fn patch_split_is_idempotent() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let wall = rank_of(&mats, "wall");
        set_all_materials(&mut mesh, wall);
        apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"triangles":[5],"material":"felt"}]}"#,
            "test",
        )
        .unwrap();
        let once = (mesh.patch_ids.clone(), mesh.num_patches());

        let s = apply_face_materials(&mut mesh, &mut mats, r#"{"overrides":[]}"#, "test")
            .unwrap();
        assert_eq!(s.mixed_patches, 0);
        assert_eq!(s.added_patches, 0);
        assert_eq!((mesh.patch_ids.clone(), mesh.num_patches()), once);
    }

    /// **后续构件必须一致**：拆出来的 patch 号接在房间 patch 之后，构件合并的 patch 号
    /// 从拆分后的总数继续追加（`merge_elements` 用 `mesh.num_patches()` 当起点），
    /// 且构件自己的 patch 仍然同质。
    #[test]
    fn face_materials_split_keeps_element_patch_numbering_consistent() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let wall = rank_of(&mats, "wall");
        set_all_materials(&mut mesh, wall);
        apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"triangles":[5],"material":"felt"}]}"#,
            "test",
        )
        .unwrap();
        let room_patches = mesh.num_patches();
        assert_eq!(room_patches, 7);

        let elems = parse_elements_json(&format!("[{}]", element_json("absorber_block", "A1")))
            .unwrap();
        let s = merge_elements(&mut mesh, &mut mats, &elems).unwrap();
        assert_eq!(s.added_patches, 6, "盒体 6 个面 6 个 patch");
        assert_eq!(mesh.num_patches(), room_patches + 6);
        let m = &s.elements[0];
        assert_eq!(m.first_triangle, 12, "构件三角形从房间的 12 个之后开始");
        for t in m.first_triangle..m.first_triangle + m.num_triangles {
            assert!(
                (mesh.patch_ids[t] as usize) >= room_patches,
                "构件 patch 号必须排在拆分后的房间 patch 之后：tri {t} ⇒ {}",
                mesh.patch_ids[t]
            );
        }
        assert!(
            patches_are_homogeneous(&mesh),
            "拆分 + 合并之后整网每个 patch 仍须同质：{:?}",
            mesh.patch_ids
        );
    }

    #[test]
    fn face_materials_reject_unknown_material() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"triangles":[0],"material":"unobtanium"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("unobtanium"), "{err}");
    }

    /// `[03]` 的复现：给有效映射追加 `999999` 之后，旧实现静默过滤仍然 `exit 0`。
    /// 现在必须**在应用前**报错，而且材质表与 `material_ids` 一个字节都不能动。
    #[test]
    fn face_materials_reject_out_of_range_index_before_touching_anything() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let before_ids = mesh.material_ids.clone();
        let before_keys: Vec<String> = mats.materials.keys().cloned().collect();

        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"materials":{"carpet":{"alpha":[0.1,0.1,0.1,0.1,0.1,0.1],
                                     "scatter":[0.1,0.1,0.1,0.1,0.1,0.1]}},
                "overrides":[{"triangles":[0,1,999999],"material":"carpet"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("越界"), "{err}");
        assert!(err.contains("999999"), "报错必须点名坏下标：{err}");
        assert!(err.contains("12"), "报错必须给出网格面数：{err}");
        assert_eq!(mesh.material_ids, before_ids, "失败不许改 material_ids");
        assert_eq!(
            mats.materials.keys().cloned().collect::<Vec<_>>(),
            before_keys,
            "失败不许改材质表"
        );
    }

    /// 不存在的 patch 过去是"静默落空"（返回空目标、`Ok(())`）。
    #[test]
    fn face_materials_reject_missing_patch() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let before_ids = mesh.material_ids.clone();
        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"patch":99,"material":"felt"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("patch 99"), "{err}");
        assert!(err.contains("不存在"), "{err}");
        assert_eq!(mesh.material_ids, before_ids);

        // 存在的 patch 必须照常生效（别把合法输入一起拒了）
        let s = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"patch":2,"material":"felt"}]}"#,
            "test",
        )
        .unwrap();
        assert_eq!(s.triangles_changed, 2, "patch 2 = 三角形 4、5");
        let felt = rank_of(&mats, "felt");
        assert_eq!(mesh.material_ids[4], felt);
        assert_eq!(mesh.material_ids[5], felt);
    }

    /// 非整数下标、空目标、空 `triangles` 都必须报错（旧实现静默丢面/静默落空）。
    #[test]
    fn face_materials_reject_malformed_indices_and_empty_targets() {
        let mut mesh = room_mesh();
        let mut mats = mats6();

        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"triangles":["3"],"material":"felt"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("不是非负整数"), "{err}");

        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"triangles":[],"material":"felt"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("空数组"), "{err}");

        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"material":"felt"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("既没有"), "{err}");

        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"patch":"3","material":"felt"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("patch"), "{err}");
    }

    /// **同名不同值必须能共存**：`materials.Carpet` 与表里已有的 `Carpet` 系数不同时，
    /// 旧实现直接覆盖表里的 `Carpet` ⇒ 所有引用它的面（用户没选中的墙/地）一起换 α。
    #[test]
    fn same_name_different_values_keeps_the_original_material() {
        let mut mesh = room_mesh();
        let mut mats = mats_with(&[("Carpet", [0.20; 6])]);
        let wall = rank_of(&mats, "wall");
        set_all_materials(&mut mesh, wall);

        let json = r#"{
            "materials": {"Carpet": {"alpha": [0.05,0.10,0.20,0.45,0.65,0.70],
                                     "scatter": [0.10,0.10,0.10,0.10,0.10,0.10]}},
            "overrides": [{"triangles": [0,1], "material": "Carpet"}]
        }"#;
        let s = apply_face_materials(&mut mesh, &mut mats, json, "test").unwrap();

        // 原 `Carpet` 一个字节都不许变（用户没选中的面靠它）
        assert_eq!(
            mats.materials["Carpet"].absorption,
            vec![0.20; 6],
            "覆盖同名材质时不许改原条目"
        );
        // 覆盖落在一个独立键上
        let unique = mats
            .materials
            .keys()
            .find(|k| k.starts_with("Carpet__"))
            .unwrap_or_else(|| panic!("必须新建独立键：{:?}", mats.materials.keys().collect::<Vec<_>>()))
            .clone();
        assert_eq!(mats.materials[&unique].absorption[3], 0.45);
        let uid = rank_of(&mats, &unique);
        assert_eq!(mesh.material_ids[0], uid);
        assert_eq!(mesh.material_ids[1], uid);
        // 没被选中的面必须还是 wall（插表后下标可能变，按当前表重算）
        let wall_now = rank_of(&mats, "wall");
        assert_eq!(mesh.material_ids[2], wall_now);
        assert_eq!(mesh.material_ids[11], wall_now);
        assert_eq!(
            mats.materials.keys().nth(wall_now as usize).map(String::as_str),
            Some("wall"),
            "material_ids 必须与键序一致（重映射不能错位）"
        );
        assert!(
            s.warnings.iter().any(|w| w.contains("独立键")),
            "必须告警说明改了独立键：{:?}",
            s.warnings
        );
    }

    /// 构件材质同名冲突时会加后缀 —— ③ 必须用**后缀后的键**取下标，
    /// 否则板的 front 面会用上用户那个同名材质的系数（旧实现的错）。
    #[test]
    fn element_face_material_collision_uses_the_suffixed_key() {
        let mut mesh = room_mesh();
        let mut mats = mats_with(&[("A1__front", [0.99; 6])]);
        let wall = rank_of(&mats, "wall");
        set_all_materials(&mut mesh, wall);
        let user_front = mats.materials["A1__front"].absorption.clone();

        let elems = parse_elements_json(&format!(
            "[{}]",
            element_json("absorber_block", "A1")
        ))
        .unwrap();
        let s = merge_elements(&mut mesh, &mut mats, &elems).unwrap();

        assert_eq!(
            mats.materials["A1__front"].absorption, user_front,
            "用户已有的同名材质不许被覆盖"
        );
        let m = &s.elements[0];
        assert_ne!(m.front_material, "A1__front", "必须换到独立键：{}", m.front_material);
        assert!(
            m.front_material.starts_with("A1__front__"),
            "独立键应带后缀：{}",
            m.front_material
        );
        // 盒面的第 3、4 个三角形 = front 面（PanelBox::FACES 的第 2 项）
        let front_id = rank_of(&mats, &m.front_material);
        assert_eq!(mesh.material_ids[m.first_triangle + 2], front_id);
        assert_eq!(mesh.material_ids[m.first_triangle + 3], front_id);
        assert_eq!(
            mats.materials[&m.front_material].absorption[3],
            BandMaterial::preset("mineral_wool_absorber").unwrap().alpha[3],
            "板的 front 面必须用构件自己的系数"
        );
        assert!(
            s.warnings.iter().any(|w| w.contains("独立键")),
            "必须告警说明改了独立键：{:?}",
            s.warnings
        );
    }

    /// 两个同名构件会让材质键与报表身份互相覆盖 ⇒ 合并前拒绝。
    #[test]
    fn duplicate_element_ids_are_rejected() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let json = format!(
            "[{},{}]",
            element_json_at("absorber_block", "A1", [1.0, 2.0, 1.5], [0.0, 0.0, 1.0]),
            element_json_at("absorber_block", "A1", [3.0, 2.0, 1.5], [0.0, 0.0, 1.0])
        );
        let elems = parse_elements_json(&json).unwrap();
        let err = merge_elements(&mut mesh, &mut mats, &elems).unwrap_err();
        assert!(err.contains("重复"), "{err}");
        assert!(err.contains("A1"), "{err}");
        assert_eq!(mesh.num_triangles(), 12, "拒绝时不许动几何");
    }

    /// `[cross-review M1]` 同一个三角形被两个覆盖项刷成**不同材质**时，旧实现是后写的赢
    /// （静默 last-write-wins：用户刷了两遍，报表只反映最后一次）⇒ 必须报错，
    /// 并且点名三角形下标与两种冲突材质，而且失败时网格/材质表一个字节都不许动。
    #[test]
    fn face_materials_reject_conflicting_overrides_on_the_same_triangle() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let before_ids = mesh.material_ids.clone();
        let before_keys: Vec<String> = mats.materials.keys().cloned().collect();
        let bands = |a: f64| {
            format!(
                r#"{{"alpha":[{a},{a},{a},{a},{a},{a}],
                     "scatter":[0.1,0.1,0.1,0.1,0.1,0.1]}}"#
            )
        };
        let json = format!(
            r#"{{"overrides":[{{"triangles":[7],"material":{}}},
                                {{"triangles":[7],"material":{}}}]}}"#,
            bands(0.11),
            bands(0.22)
        );
        let err = apply_face_materials(&mut mesh, &mut mats, &json, "test").unwrap_err();
        assert!(err.contains("三角形 7"), "报错必须点名三角形下标：{err}");
        assert!(err.contains("冲突"), "报错必须说清是两个覆盖项冲突：{err}");
        assert!(
            err.contains("overrides[0]") && err.contains("overrides[1]"),
            "报错必须点名两边的覆盖项：{err}"
        );
        assert!(
            err.contains("0.11") && err.contains("0.22"),
            "报错必须点名两种材质系数：{err}"
        );
        assert_eq!(mesh.material_ids, before_ids, "失败不许改 material_ids");
        assert_eq!(
            mats.materials.keys().cloned().collect::<Vec<_>>(),
            before_keys,
            "失败不许改材质表"
        );
    }

    /// 反面：同一个三角形被**同一材质**重复刷（含纯内联系数重复）不算冲突 ——
    /// 结果与只刷一次完全相同（不产生"后写的赢"这个说法）。
    #[test]
    fn face_materials_allow_identical_duplicate_overrides() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let json = r#"{"materials":{"dup_mat":{"alpha":[0.05,0.1,0.2,0.45,0.65,0.7],
                                                "scatter":[0.1,0.1,0.1,0.1,0.1,0.1]}},
            "overrides":[{"triangles":[7],"material":"dup_mat"},
                         {"triangles":[7],"material":"dup_mat"}]}"#;
        let s = apply_face_materials(&mut mesh, &mut mats, json, "test").unwrap();
        assert_eq!(s.triangles_changed, 1, "同一材质刷两遍只算一次变化");
        let dup = rank_of(&mats, "dup_mat");
        assert_eq!(mesh.material_ids[7], dup);
        assert!(patches_are_homogeneous(&mesh));

        // 纯内联系数（没有名字）重复刷同一个面：同一组系数 ⇒ 允许
        let bands = r#"{"alpha":[0.3,0.3,0.3,0.3,0.3,0.3],"scatter":[0.2,0.2,0.2,0.2,0.2,0.2]}"#;
        let json = format!(
            r#"{{"overrides":[{{"triangles":[9],"material":{bands}}},
                                {{"triangles":[9],"material":{bands}}}]}}"#
        );
        apply_face_materials(&mut mesh, &mut mats, &json, "test")
            .expect("同一组内联系数重复刷同一个面不算冲突");
    }

    /// `[cross-review M1]` patch 覆盖与三角形覆盖在同一条面上给出不同材质，同样必须拒绝
    /// （旧实现按顺序后写的赢，用户完全看不出那块面到底用了谁的 α）。
    #[test]
    fn face_materials_reject_conflicting_patch_and_triangle_override() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        // patch 2 = 三角形 4、5
        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"patch":2,"material":"felt"},
                              {"triangles":[5],"material":"carpet"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("三角形 5"), "报错必须点名被两边抢的面：{err}");
        assert!(err.contains("felt") && err.contains("carpet"), "{err}");
    }

    /// `[cross-review L1]` 同时给 `patch` 与 `triangles` 时按 patch 生效（已有告警），
    /// 但 `triangles` 里的**越界下标不许被跳过**：那是"面序已经对不上"的证据。
    #[test]
    fn face_materials_patch_override_still_validates_its_triangles() {
        let mut mesh = room_mesh();
        let mut mats = mats6();
        let before_ids = mesh.material_ids.clone();
        let err = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"patch":2,"triangles":[999999],"material":"felt"}]}"#,
            "test",
        )
        .unwrap_err();
        assert!(err.contains("越界"), "{err}");
        assert!(err.contains("999999"), "{err}");
        assert_eq!(mesh.material_ids, before_ids, "失败不许改 material_ids");

        // 合法组合照常：patch 生效、triangles 被忽略（但要有告警）
        let s = apply_face_materials(
            &mut mesh,
            &mut mats,
            r#"{"overrides":[{"patch":2,"triangles":[0],"material":"felt"}]}"#,
            "test",
        )
        .unwrap();
        assert_eq!(s.triangles_changed, 2, "只有 patch 2 的两个三角形被刷");
        assert!(
            s.warnings.iter().any(|w| w.contains("按 patch 生效")),
            "{:?}",
            s.warnings
        );
        let felt = rank_of(&mats, "felt");
        assert_eq!(mesh.material_ids[4], felt);
        assert_eq!(mesh.material_ids[5], felt);
        assert_eq!(
            mesh.material_ids[0],
            rank_of(&mats, "wall"),
            "triangles 被忽略 ⇒ tri 0 保持原材质"
        );
    }

    /// `[cross-review M3]` `--extra-elements` 顶层可选几何指纹 `obj_fnv1a64`
    /// （与 `--face-materials` 同款）：能读出来；缺失 = `None`（由调用方决定告警/报错）；
    /// 出现了但非法 ⇒ 解析失败（不能当成"没有指纹"放过）。
    #[test]
    fn elements_document_carries_optional_geometry_id() {
        let json = format!(
            r#"{{"obj_fnv1a64":"{:016x}","elements":[{}]}}"#,
            0x0123_4567_89ab_cdefu64,
            element_json("absorber_block", "A1")
        );
        let (elems, id) = parse_elements_document(&json).unwrap();
        assert_eq!(elems.len(), 1);
        assert_eq!(id.as_deref(), Some("0123456789abcdef"));
        assert_eq!(parse_elements_json(&json).unwrap().len(), 1, "旧入口不受影响");

        // 缺失（对象形态没这个字段 / 裸数组形态没有顶层）⇒ None
        let missing = format!(
            r#"{{"elements":[{}]}}"#,
            element_json("absorber_block", "A1")
        );
        assert_eq!(parse_elements_document(&missing).unwrap().1, None);
        let bare = format!("[{}]", element_json("absorber_block", "A1"));
        assert_eq!(parse_elements_document(&bare).unwrap().1, None);

        // 出现但非法 ⇒ 解析失败
        for bad in [
            r#"{"obj_fnv1a64":null,"elements":[]}"#,
            r#"{"obj_fnv1a64":" ","elements":[]}"#,
            r#"{"obj_fnv1a64":123,"elements":[]}"#,
        ] {
            let err = parse_elements_document(bad).unwrap_err();
            assert!(err.contains("obj_fnv1a64"), "{err}");
        }
    }
}
