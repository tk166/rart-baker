//! **几何泄漏探针**：`escaped_rays` 的**定义**在这里（`PLAN22_6 Phase 3B` 的 Gate 2 判据）。
//!
//! # 为什么不能直接用 ART 的 `raw_escaped`
//!
//! `rart-core` 的 `ArtModel::raw_escaped` 数的是"射线什么都没打到"，看起来正是"几何漏声"的判据。
//! `[实测 2027-01-01，本仓]` **它对几何根本不敏感**：
//!
//! | 房间 | 点/m² | 射线/半球 | `raw_escaped` |
//! |---|---|---|---|
//! | 3 × 3 × 3 m | 8 | 256 | **4596** |
//! | 6 × 5 × 3 m | 8 | 256 | **4596** |
//! | 20 × 15 × 8 m | 8 | 256 | **4596** |
//! | 6 × 5 × 3 m | 2 | 256 | **4596** |
//! | 6 × 5 × 3 m | 8 | 64 / 512 | 1144 / 9204 |
//!
//! 全部完全闭合的鞋盒给出**同一个常数**，而且只随 `rays_per_hemisphere` 线性变化
//! ⇒ 那是**掠射射线被共面/边沿判据拒掉**造成的采样底噪（`closest_hit` 里
//! `EPS_EDGE = 1e-5` 与"共面即不可见"规则），**不是几何开口**。
//! 把 4596 当成"漏了 4596 条射线"报给用户，HUD 会对着一个完美闭合的房间常年亮红灯。
//!
//! # 本探针的口径（**采样证据**，不是闭合证明）
//!
//! 从每个（抽样的）三角形的**质心沿法向内移 1 mm** 取一个**严格位于空气腔内**的起点；
//! 法向在 RART 的约定下永远指向空气腔（房间壳朝内、腔内实心构件朝外），
//! 所以起点一定在空气里。再从该点射出一个**确定性 Fibonacci 球面**方向集
//! （全向，不做半球/掠射筛选 —— 掠射筛选正是底噪的来源）。
//!
//! * 穿开口射出去的射线什么都没打到 ⇒ `escaped_rays > 0`，**证明确实有开口**
//!   （`escaped_origins` 指出"哪些三角形的对面漏了"）；
//! * `escaped_rays == 0` 只说明**这次采样没检出逃逸**，**不**等于闭合：射线是有限条、
//!   起点是有限个，小于采样步长的孔、恰好落在方向间隙里的孔都看不见。
//!   `[实测 2027-01-01]` 前墙留 2 cm 三角孔的 `hole.obj`：拓扑 3 条开放边，
//!   408 条探针射线零逃逸（`rs-review/audit-82beb0ff/hole.log`）—— 旧口径把它印成"闭合"。
//!
//! ⇒ 结论必须由**三项独立证据**合成，见 [`LeakVerdict`]：
//!
//! | 证据 | 字段 | 含义 |
//! |---|---|---|
//! | 拓扑 | [`TopologyReport`]（开放边/非流形边/退化三角形） | 壳体是否水密 |
//! | 采样覆盖率 | `coverage_pct`（面数）/ `area_coverage_pct`（面积） | 这次探了多大比例 |
//! | 采样结果 | `escaped_rays` / `escaped_origins` | **本次**有没有检出逃逸 |
//!
//! 只有"拓扑水密 + 全量采样 + 零逃逸"（[`LeakProbeReport::is_sealed`]）才允许下"闭合"结论；
//! 其余零逃逸情形一律报"本次未检出逃逸（不能证明闭合）"。
//!
//! 代价：`O(抽样三角形 × 方向数 × 三角形数)`，抽样上限 [`MAX_ORIGINS`] 保证 10k 三角形房间
//! 也在一次烘焙的零头里跑完；拓扑体检另加 `O(三角形数)`。

use rart_core::room::prep::Mesh;

/// 抽样起点上限（控制 O(N²) 代价）；超过则按等步长抽稀。
pub const MAX_ORIGINS: usize = 256;

/// 每个起点的方向数（Fibonacci 球面）。
pub const DIRECTIONS: usize = 24;

/// 总求交次数预算上限（`起点 × 方向 × 三角形`）。
///
/// 探针是 O(N²) 的：10 万三角形的房间按默认预算要 6 亿次求交（分钟级）。
/// 超过预算就**先减方向、再减起点**（覆盖变稀但仍然确定性、仍然 0 逃逸 ⇒ 判据不变）。
pub const MAX_INTERSECTIONS: usize = 20_000_000;

/// 方向数下限（再少就测不到小开口了）。
pub const MIN_DIRECTIONS: usize = 4;

/// 起点数下限。
pub const MIN_ORIGINS: usize = 16;

/// 起点沿法向的内移量（m）：远大于 f32 精度，又小于 2 mm 的离墙净空。
pub const ORIGIN_OFFSET_M: f64 = 1e-3;

/// 射线求交的最小 t（避免起点自身所在平面造成的自交）。
const TMIN: f64 = 1e-6;

/// **拓扑体检**：与采样探针**互相独立**的一项证据。
///
/// 采样探针只能回答"这次射出去的有限条射线有没有漏"，**不能**回答"壳是不是水密的"：
/// 小于采样步长的孔可以同时骗过有限条射线和覆盖率统计。拓扑这一侧是**确定性**的
/// —— 每条无向边被几个三角形共用是可数的，`开放边 > 0` 就说明壳体有开口，
/// 不取决于探了多少条射线。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct TopologyReport {
    /// 三角形总数
    pub num_triangles: usize,
    /// 只被 1 个三角形使用的无向边（= 壳体开口的边界）
    pub open_edges: usize,
    /// 被 3 个及以上三角形使用的无向边（patch 归属二义）
    pub non_manifold_edges: usize,
    /// 法向不可用的退化三角形（面积≈0）
    pub degenerate_triangles: usize,
}

impl TopologyReport {
    /// 水密：非空、无开放边、无非流形边、无退化三角形。
    ///
    /// ⚠️ 这是**拓扑**判据，和"探针零逃逸"是两件事（两者都满足才算闭合）。
    pub fn is_watertight(&self) -> bool {
        self.num_triangles > 0
            && self.open_edges == 0
            && self.non_manifold_edges == 0
            && self.degenerate_triangles == 0
    }
}

/// **泄漏结论**：由拓扑 + 采样覆盖率 + 采样结果三项合成。
///
/// 存在的意义是把"本次没检出"和"已经证明闭合"彻底分开：
/// 旧实现把 `escaped_rays == 0` 直接印成"闭合"，于是带 3 条开放边的 `hole.obj`
/// 也能显示闭合（见模块文档的实测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeakVerdict {
    /// 没有三角形可探 ⇒ 未知（**不是**闭合）
    NoGeometry,
    /// 检出逃逸 ⇒ 确实有开口
    Leaks,
    /// 拓扑水密 **且** 全量采样 **且** 零逃逸 ⇒ 允许下"闭合"结论
    Sealed,
    /// 零逃逸，但采样不完整或拓扑不水密 ⇒ 只能报"本次未检出逃逸"
    NoEscapeDetected,
}

impl LeakVerdict {
    /// 一句话结论（给人读）。
    pub fn label(&self) -> &'static str {
        match self {
            LeakVerdict::NoGeometry => "无几何可探（未知，不能判闭合）",
            LeakVerdict::Leaks => "有开口",
            LeakVerdict::Sealed => "闭合（拓扑水密 + 全量采样 + 零逃逸）",
            LeakVerdict::NoEscapeDetected => "本次未检出逃逸（不能证明闭合）",
        }
    }
}

/// 拓扑体检（`O(三角形数)`，按顶点下标统计无向边）。
pub fn analyze_topology(mesh: &Mesh) -> TopologyReport {
    use std::collections::HashMap;

    let n = mesh.num_triangles();
    let mut rep = TopologyReport {
        num_triangles: n,
        ..Default::default()
    };
    if n == 0 {
        return rep;
    }
    // 每条无向边被几个三角形共用；顶点下标本身够用（不去重 f32 坐标：重合但未焊接的
    // 顶点本来就是"两个面没接上"，属于非流形/开口，不该被静默焊成水密）
    let mut edges: HashMap<(u32, u32), u32> = HashMap::with_capacity(n * 3);
    for t in 0..n {
        let v = [
            mesh.triangles[t * 3],
            mesh.triangles[t * 3 + 1],
            mesh.triangles[t * 3 + 2],
        ];
        if mesh.tri_normal(t).is_none() {
            rep.degenerate_triangles += 1;
        }
        for k in 0..3 {
            let (a, b) = (v[k], v[(k + 1) % 3]);
            if a == b {
                // 退化边（同一顶点的自环）不计入边表，退化三角形已单独计数
                continue;
            }
            let key = if a < b { (a, b) } else { (b, a) };
            *edges.entry(key).or_insert(0) += 1;
        }
    }
    for uses in edges.values() {
        match *uses {
            1 => rep.open_edges += 1,
            2 => {}
            _ => rep.non_manifold_edges += 1,
        }
    }
    rep
}

/// 泄漏探针结果。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LeakProbeReport {
    /// 实际用了多少个起点（三角形质心）
    pub num_origins: usize,
    /// 每个起点的方向数
    pub rays_per_origin: usize,
    /// 总射线数
    pub total_rays: usize,
    /// **逃逸射线数**（= 什么都没打到的射线）。
    ///
    /// `> 0` ⇒ 壳体确实有开口（肯定证据）；`== 0` 只表示"本次采样没检出逃逸"，
    /// 要闭合结论还得看 [`Self::topology`] 与 [`Self::exhaustive`]（见 [`Self::verdict`]）。
    pub escaped_rays: usize,
    /// 至少有一条射线逃逸的起点数（定位漏点在哪个三角形对面）
    pub escaped_origins: usize,
    /// 起点内移量（m）
    pub offset_m: f64,
    /// 三角形太多、被抽稀过（结果仍然有效，只是覆盖变稀）
    pub subsampled: bool,
    /// 网格三角形总数（覆盖率的**分母**）
    pub num_triangles: usize,
    /// 起点覆盖的三角形占比（%，按面数）
    pub coverage_pct: f64,
    /// 起点覆盖的表面积占比（%，按面积；`num_triangles > 0` 且总面积为 0 时为 0）
    pub area_coverage_pct: f64,
    /// **全量采样**：每个三角形都取了起点，且方向数没有被预算削减
    pub exhaustive: bool,
    /// 与采样独立的拓扑证据
    pub topology: TopologyReport,
}

impl LeakProbeReport {
    /// **本次采样是否零逃逸**（= 没检出漏声）。
    ///
    /// ⚠️ 这只是"没查到"，**不是**"证明闭合"；要闭合结论用 [`Self::is_sealed`]。
    pub fn no_escape_detected(&self) -> bool {
        self.escaped_rays == 0
    }

    /// 是否**可以下闭合结论**：拓扑水密 + 全量采样 + 零逃逸，三条缺一不可。
    ///
    /// 旧实现在这里只判 `escaped_rays == 0`，于是"408 条射线没检出"被当成"闭合"，
    /// 带 3 条开放边的 `hole.obj` 也能显示绿色。
    pub fn is_sealed(&self) -> bool {
        self.verdict() == LeakVerdict::Sealed
    }

    /// 结论（拓扑 + 覆盖率 + 采样结果合成）。
    pub fn verdict(&self) -> LeakVerdict {
        if self.escaped_rays > 0 {
            return LeakVerdict::Leaks;
        }
        if self.num_triangles == 0 {
            return LeakVerdict::NoGeometry;
        }
        if self.exhaustive && self.topology.is_watertight() {
            LeakVerdict::Sealed
        } else {
            LeakVerdict::NoEscapeDetected
        }
    }

    /// 结论的一行文字（不依赖 [`LeakVerdict`] 类型，方便跨 crate 直接用）。
    pub fn verdict_label(&self) -> &'static str {
        self.verdict().label()
    }

    /// 一行摘要：**分别**给出拓扑、采样覆盖率与"本次未检出逃逸"。
    pub fn summary_line(&self) -> String {
        let t = &self.topology;
        format!(
            "泄漏探针：{} 个起点 / {} 个三角形（覆盖面数 {:.1}%、面积 {:.1}%）× {} 方向 = {} 条射线，\
             逃逸 {} 条（{} 个起点有逃逸）⇒ {}；拓扑：开放边 {}、非流形边 {}、退化三角形 {} ⇒ {}",
            self.num_origins,
            self.num_triangles,
            self.coverage_pct,
            self.area_coverage_pct,
            self.rays_per_origin,
            self.total_rays,
            self.escaped_rays,
            self.escaped_origins,
            self.verdict_label(),
            t.open_edges,
            t.non_manifold_edges,
            t.degenerate_triangles,
            if t.is_watertight() { "水密" } else { "不水密" }
        )
    }
}

/// 对网格跑泄漏探针（默认预算）。
pub fn probe_leaks(mesh: &Mesh) -> LeakProbeReport {
    probe_leaks_budgeted(mesh, MAX_INTERSECTIONS)
}

/// 带**总求交预算**的版本：按预算自动削减方向数/起点数（大网格不会被探针拖垮）。
pub fn probe_leaks_budgeted(mesh: &Mesh, max_intersections: usize) -> LeakProbeReport {
    let n = mesh.num_triangles().max(1);
    let cost = |origins: usize, dirs: usize| origins.min(n) * dirs * n;
    let mut dirs = DIRECTIONS;
    let mut origins = MAX_ORIGINS;
    while dirs > MIN_DIRECTIONS && cost(origins, dirs) > max_intersections {
        dirs /= 2;
    }
    while origins > MIN_ORIGINS && cost(origins, dirs) > max_intersections {
        origins /= 2;
    }
    probe_leaks_with(mesh, origins, dirs, ORIGIN_OFFSET_M)
}

/// 可指定预算的版本（测试与低配机器用）。
pub fn probe_leaks_with(
    mesh: &Mesh,
    max_origins: usize,
    dirs: usize,
    offset_m: f64,
) -> LeakProbeReport {
    let n_tris = mesh.num_triangles();
    let dirs = dirs.max(1);
    // 拓扑证据与采样独立：即使探针预算被削到 0 射线，开放边照样可数
    let topology = analyze_topology(mesh);
    if n_tris == 0 {
        return LeakProbeReport {
            num_origins: 0,
            rays_per_origin: dirs,
            total_rays: 0,
            escaped_rays: 0,
            escaped_origins: 0,
            offset_m,
            subsampled: false,
            num_triangles: 0,
            coverage_pct: 0.0,
            area_coverage_pct: 0.0,
            exhaustive: false,
            topology,
        };
    }
    let dir_set = fibonacci_sphere(dirs);

    // 起点抽样：等步长覆盖**所有真的能发探针射线的三角形**（不用随机数 ⇒ 结果可复现）。
    //
    // `[cross-review L3]` 退化三角形（`tri_normal` = `None`）在下面会被 `continue` 跳过，
    // 旧实现却把它们算进 `num_origins` / 采样覆盖率里 ⇒ "覆盖面数 100 %、零逃逸"可能只是
    // "有一批面根本没发过射线"。所以起点只在可采样面上取；覆盖率的分母仍是三角形总数
    // （退化面确实没被抽到，如实反映在 `coverage_pct` / `exhaustive` 上）。
    let sampleable: Vec<usize> = (0..n_tris)
        .filter(|&t| mesh.tri_normal(t).is_some())
        .collect();
    let cap = max_origins.max(1);
    let stride = if sampleable.len() > cap {
        (sampleable.len() + cap - 1) / cap
    } else {
        1
    };
    let origins: Vec<usize> = sampleable.iter().copied().step_by(stride).collect();
    let subsampled = stride > 1 || dirs < DIRECTIONS;

    // 三角形顶点缓存（f64）
    let tri = |t: usize| -> [[f64; 3]; 3] {
        let [a, b, c] = mesh.tri_vertices(t);
        [
            [a[0] as f64, a[1] as f64, a[2] as f64],
            [b[0] as f64, b[1] as f64, b[2] as f64],
            [c[0] as f64, c[1] as f64, c[2] as f64],
        ]
    };
    let all: Vec<[[f64; 3]; 3]> = (0..n_tris).map(tri).collect();

    let mut total_rays = 0usize;
    let mut escaped_rays = 0usize;
    let mut escaped_origins = 0usize;

    for &t in &origins {
        // 起点都取自可采样面（`sampleable`），这里的 `continue` 只是防御
        let Some(n) = mesh.tri_normal(t) else { continue };
        let [a, b, c] = all[t];
        let centroid = [
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ];
        // 法向在 RART 约定下永远指向空气腔 ⇒ 内移后起点在空气里
        let origin = [
            centroid[0] + n[0] as f64 * offset_m,
            centroid[1] + n[1] as f64 * offset_m,
            centroid[2] + n[2] as f64 * offset_m,
        ];
        let mut origin_escaped = 0usize;
        for d in &dir_set {
            total_rays += 1;
            if !any_hit(&all, origin, *d) {
                escaped_rays += 1;
                origin_escaped += 1;
            }
        }
        if origin_escaped > 0 {
            escaped_origins += 1;
        }
    }

    // ── 覆盖率：起点覆盖了多大比例的三角形 / 表面积（这两项是"结论能有多强"的量尺）
    let total_area: f64 = (0..n_tris).map(|t| mesh.tri_area(t) as f64).sum();
    let sampled_area: f64 = origins.iter().map(|&t| mesh.tri_area(t) as f64).sum();
    let coverage_pct = 100.0 * origins.len() as f64 / n_tris as f64;
    let area_coverage_pct = if total_area > 0.0 {
        100.0 * sampled_area / total_area
    } else {
        0.0
    };
    // 全量采样 = 每个三角形都是起点 + 方向数没被预算削减（否则零逃逸只描述这次采样）
    let exhaustive = origins.len() == n_tris && dirs >= DIRECTIONS;

    LeakProbeReport {
        num_origins: origins.len(),
        rays_per_origin: dirs,
        total_rays,
        escaped_rays,
        escaped_origins,
        offset_m,
        subsampled,
        num_triangles: n_tris,
        coverage_pct,
        area_coverage_pct,
        exhaustive,
        topology,
    }
}

/// 任何一条命中即返回 `true`（不做最近命中，只要"有没有打到"）。
fn any_hit(tris: &[[[f64; 3]; 3]], origin: [f64; 3], dir: [f64; 3]) -> bool {
    for t in tris {
        if ray_triangle(origin, dir, *t).is_some() {
            return true;
        }
    }
    false
}

/// Möller–Trumbore，返回正距离（无背面剔除：探针要的是"有没有面挡住"）。
fn ray_triangle(origin: [f64; 3], dir: [f64; 3], tri: [[f64; 3]; 3]) -> Option<f64> {
    let e1 = sub(tri[1], tri[0]);
    let e2 = sub(tri[2], tri[0]);
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-14 {
        return None; // 射线与三角形共面
    }
    let inv = 1.0 / det;
    let tv = sub(origin, tri[0]);
    let u = dot(tv, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(tv, e1);
    let v = dot(dir, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = dot(e2, q) * inv;
    if t > TMIN {
        Some(t)
    } else {
        None
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// 确定性 Fibonacci 球面方向集（无随机数 ⇒ 同一网格永远同一结果）。
pub fn fibonacci_sphere(n: usize) -> Vec<[f64; 3]> {
    let n = n.max(1);
    let golden = std::f64::consts::PI * (3.0 - 5.0f64.sqrt());
    (0..n)
        .map(|i| {
            let z = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let phi = golden * i as f64;
            [r * phi.cos(), r * phi.sin(), z]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_mesh(lo: [f32; 3], hi: [f32; 3], outward: bool) -> Mesh {
        let mut mesh = Mesh::default();
        let [x0, y0, z0] = lo;
        let [x1, y1, z1] = hi;
        mesh.vertices.extend_from_slice(&[
            x0, y0, z0, x1, y0, z0, x1, y1, z0, x0, y1, z0,
            x0, y0, z1, x1, y0, z1, x1, y1, z1, x0, y1, z1,
        ]);
        let tris: [[u32; 3]; 12] = [
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7],
            [0, 1, 5], [0, 5, 4], [3, 7, 6], [3, 6, 2],
            [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5],
        ];
        for [a, b, c] in tris {
            if outward {
                mesh.triangles.extend_from_slice(&[a, b, c]);
            } else {
                mesh.triangles.extend_from_slice(&[a, c, b]);
            }
            mesh.patch_ids.push(0);
            mesh.material_ids.push(0);
        }
        mesh
    }

    #[test]
    fn closed_room_shell_has_zero_escapes() {
        // 房间壳：朝内绕序（法向指向空气腔）
        let mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        let r = probe_leaks(&mesh);
        assert_eq!(r.escaped_rays, 0, "{}", r.summary_line());
        assert_eq!(r.escaped_origins, 0);
        assert!(r.is_sealed());
        assert_eq!(r.num_origins, 12);
        assert_eq!(r.total_rays, 12 * DIRECTIONS);
        assert!(!r.subsampled);
        // 闭合结论的另外两条腿必须同时成立：拓扑水密 + 全量采样
        assert_eq!(r.num_triangles, 12);
        assert!(r.exhaustive, "12 个三角形全部取样 ⇒ 全量采样");
        assert_eq!(r.coverage_pct, 100.0);
        assert_eq!(r.area_coverage_pct, 100.0);
        assert_eq!(r.topology.open_edges, 0);
        assert_eq!(r.topology.non_manifold_edges, 0);
        assert_eq!(r.topology.degenerate_triangles, 0);
        assert!(r.topology.is_watertight());
        assert_eq!(r.verdict(), LeakVerdict::Sealed);
        assert!(r.summary_line().contains("闭合"));
    }

    #[test]
    fn closed_shell_with_interior_solid_box_is_still_sealed() {
        // 朝内的房间壳 + 腔内朝外的实心盒（= 吸声板）：这是合并后的真实拓扑
        let mut mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        let mut solid = box_mesh([2.0, 2.0, 1.0], [3.0, 2.6, 2.0], true);
        let base = mesh.num_vertices() as u32;
        mesh.vertices.append(&mut solid.vertices);
        for t in solid.triangles.chunks(3) {
            mesh.triangles.extend_from_slice(&[base + t[0], base + t[1], base + t[2]]);
            mesh.patch_ids.push(0);
            mesh.material_ids.push(0);
        }
        let r = probe_leaks(&mesh);
        assert_eq!(r.escaped_rays, 0, "腔内有实心障碍物仍然闭合: {}", r.summary_line());
        assert_eq!(r.num_origins, 24);
        // 两个各自闭合的盒（房间壳 + 腔内实心板）拼起来仍然拓扑水密
        assert!(r.topology.is_watertight(), "{:?}", r.topology);
        assert_eq!(r.verdict(), LeakVerdict::Sealed);
    }

    #[test]
    fn missing_wall_triangle_is_detected() {
        let mut mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        mesh.triangles.drain(0..3); // 拿掉一个三角形 ⇒ 墙上有洞
        mesh.patch_ids.remove(0);
        mesh.material_ids.remove(0);
        let r = probe_leaks(&mesh);
        assert!(r.escaped_rays > 0, "少一个三角形必须被检出: {}", r.summary_line());
        assert!(r.escaped_origins > 0);
        assert!(!r.is_sealed());
        // 拿掉的那个三角形的 3 条边变成开放边（拓扑这一侧是确定性证据）
        assert_eq!(r.topology.open_edges, 3, "{:?}", r.topology);
        assert!(!r.topology.is_watertight());
        assert_eq!(r.verdict(), LeakVerdict::Leaks);
    }

    #[test]
    fn open_top_box_is_detected() {
        let mut mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        // 去掉 z=3 那面（索引 2、3 的两个三角形）⇒ 敞开一口
        for _ in 0..2 {
            let t = 2.min(mesh.num_triangles() - 1);
            mesh.triangles.drain(t * 3..t * 3 + 3);
            mesh.patch_ids.remove(t);
            mesh.material_ids.remove(t);
        }
        let r = probe_leaks(&mesh);
        assert!(r.escaped_rays > 0, "{}", r.summary_line());
        assert!(r.topology.open_edges > 0, "敞开一口必须体现在拓扑上");
        assert_eq!(r.verdict(), LeakVerdict::Leaks);
    }

    #[test]
    fn escpaed_ray_count_is_deterministic() {
        let mut mesh = box_mesh([0.0, 0.0, 0.0], [4.0, 3.0, 2.5], false);
        mesh.triangles.drain(0..3);
        mesh.patch_ids.remove(0);
        mesh.material_ids.remove(0);
        let a = probe_leaks(&mesh);
        let b = probe_leaks(&mesh);
        assert_eq!(a, b, "探针不允许用随机数");
    }

    #[test]
    fn subsampling_caps_the_origin_count() {
        // 把 12 个三角形复制 40 份 ⇒ 480 个三角形，超过 256 个起点就要抽稀
        let base = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        let mut mesh = Mesh::default();
        for _ in 0..40 {
            let off = mesh.num_vertices() as u32;
            mesh.vertices.extend_from_slice(&base.vertices);
            for t in base.triangles.chunks(3) {
                mesh.triangles.extend_from_slice(&[off + t[0], off + t[1], off + t[2]]);
                mesh.patch_ids.push(0);
                mesh.material_ids.push(0);
            }
        }
        let r = probe_leaks(&mesh);
        assert!(r.subsampled);
        assert!(r.num_origins <= MAX_ORIGINS + 1, "起点数 {}", r.num_origins);
        // 抽稀之后覆盖率必须如实报出来，且**不能**再声称全量采样
        assert!(!r.exhaustive, "抽稀过的探针不是全量采样");
        assert!(r.coverage_pct < 100.0, "覆盖率 {}", r.coverage_pct);
        assert_eq!(r.num_triangles, 480);
        assert_ne!(r.verdict(), LeakVerdict::Sealed);
        // 40 个互不相连的闭合壳：从任一壳内出发的射线可以打到别的壳……
        // 但每个壳内部是闭合的 ⇒ 逃逸可能只是"穿出壳又打进另一个壳"的极少方向，
        // 这里只校验探针不崩、计数自洽
        assert_eq!(r.total_rays, r.num_origins * r.rays_per_origin);
        assert!(r.escaped_rays <= r.total_rays);
    }

    /// `[cross-review L3]` 退化三角形（`tri_normal` = `None`）发不出探针射线 ⇒
    /// **不许**算进 `num_origins` / 采样覆盖率，否则"覆盖面数 100 %、零逃逸"会把
    /// "这批面根本没探过"说成"全量探过"。
    #[test]
    fn degenerate_triangles_are_not_counted_as_origins() {
        let mut mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        // 追加一个零面积三角形（索引重复 ⇒ `tri_normal` 为 `None`）
        mesh.triangles.extend_from_slice(&[0, 0, 1]);
        mesh.patch_ids.push(0);
        mesh.material_ids.push(0);
        assert_eq!(mesh.num_triangles(), 13);
        assert!(mesh.tri_normal(12).is_none(), "第 13 个面必须是退化面");

        let r = probe_leaks_with(&mesh, 64, DIRECTIONS, ORIGIN_OFFSET_M);
        assert_eq!(r.num_origins, 12, "退化面不许算作起点");
        assert_eq!(r.total_rays, 12 * DIRECTIONS, "射线数只来自真的发过射线的起点");
        assert!(
            !r.exhaustive,
            "有一个面没探过 ⇒ 不能声称全量采样（覆盖率 {}%）",
            r.coverage_pct
        );
        assert!(r.coverage_pct < 100.0, "覆盖率 {}", r.coverage_pct);
        assert!(r.coverage_pct > 1.0, "覆盖率 {}", r.coverage_pct);
        assert_eq!(r.num_triangles, 13, "覆盖率的分母仍是三角形总数");
    }

    #[test]
    fn tight_budget_keeps_zero_escapes_but_does_not_prove_sealed() {
        let mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        // 12 三角形 × 默认 256 起点 × 24 方向 = 7.4 万；预算给 1152 ⇒ 必须减方向
        let r = probe_leaks_budgeted(&mesh, 12 * 8 * 12);
        assert!(
            r.rays_per_origin < DIRECTIONS,
            "预算紧时必须减少方向数，实得 {}",
            r.rays_per_origin
        );
        assert!(r.rays_per_origin >= MIN_DIRECTIONS);
        assert!(r.subsampled, "被削减过必须标记 subsampled");
        assert_eq!(r.escaped_rays, 0, "{}", r.summary_line());
        // 方向被削减 ⇒ 即使拓扑水密、即使这个网格本来确实闭合，也**只能**报
        // "本次未检出逃逸"：削减后的采样不足以支撑"闭合"这个结论。
        assert!(r.no_escape_detected());
        assert!(!r.exhaustive);
        assert!(!r.is_sealed(), "削减过的探针不许下闭合结论");
        assert_eq!(r.verdict(), LeakVerdict::NoEscapeDetected);
        assert!(r.summary_line().contains("本次未检出逃逸"));
    }

    #[test]
    fn fibonacci_sphere_is_unit_and_deterministic() {
        let d = fibonacci_sphere(24);
        assert_eq!(d.len(), 24);
        for v in &d {
            let len = dot(*v, *v).sqrt();
            assert!((len - 1.0).abs() < 1e-12, "方向必须归一化: {len}");
        }
        assert_eq!(d, fibonacci_sphere(24));
        // 覆盖整个球面（不能退化成半球）
        assert!(d.iter().any(|v| v[2] > 0.5));
        assert!(d.iter().any(|v| v[2] < -0.5));
    }

    /// `[10]` 的**原型证据**：`escaped_rays == 0` 与"闭合"是两件事。
    ///
    /// 这份报告照抄 `rs-review/audit-82beb0ff/hole.log` 的组合：408 条射线零逃逸、
    /// 内部质量门禁通过，但拓扑有 3 条开放边。旧口径把这种情况印成"闭合"；
    /// 新口径必须只说"本次未检出逃逸"。
    #[test]
    fn zero_escapes_with_open_topology_is_not_a_sealed_room() {
        let r = LeakProbeReport {
            num_origins: 17,
            rays_per_origin: 24,
            total_rays: 408,
            escaped_rays: 0,
            escaped_origins: 0,
            offset_m: ORIGIN_OFFSET_M,
            subsampled: false,
            num_triangles: 17,
            coverage_pct: 100.0,
            area_coverage_pct: 100.0,
            exhaustive: true,
            topology: TopologyReport {
                num_triangles: 17,
                open_edges: 3,
                non_manifold_edges: 0,
                degenerate_triangles: 0,
            },
        };
        assert!(r.no_escape_detected(), "408 条射线确实没检出逃逸");
        assert!(!r.is_sealed(), "有开放边就不许下闭合结论");
        assert_eq!(r.verdict(), LeakVerdict::NoEscapeDetected);
        let line = r.summary_line();
        assert!(line.contains("本次未检出逃逸"), "{line}");
        assert!(line.contains("开放边 3"), "{line}");
        assert!(line.contains("不水密"), "{line}");
        assert!(!line.contains("闭合（"), "不许出现闭合结论：{line}");
    }

    /// 拓扑体检是**确定性**的：非流形边（被 3 个三角形共用）必须数出来。
    #[test]
    fn topology_counts_non_manifold_edges() {
        let mut mesh = box_mesh([0.0, 0.0, 0.0], [6.0, 5.0, 3.0], false);
        // 在已有的边 (0,1) 上再挂一个"鳍片"三角形 ⇒ 这条边被 3 个三角形共用
        mesh.triangles.extend([0u32, 1, 2]);
        mesh.patch_ids.push(0);
        mesh.material_ids.push(0);

        let t = analyze_topology(&mesh);
        assert_eq!(t.num_triangles, 13);
        // 鳍片的三条边都落在已有的墙上 ⇒ 那三条边各被 3 个三角形共用
        assert_eq!(t.non_manifold_edges, 3, "{t:?}");
        assert_eq!(t.open_edges, 0, "鳍片的三条边都落在已有的面上 ⇒ 不新增开放边");
        assert!(!t.is_watertight(), "非流形不是水密");

        let r = probe_leaks(&mesh);
        assert!(!r.is_sealed());
        assert_ne!(r.verdict(), LeakVerdict::Sealed);
    }

    #[test]
    fn empty_mesh_is_reported_without_panic() {
        let r = probe_leaks(&Mesh::default());
        assert_eq!(r.total_rays, 0);
        assert_eq!(r.escaped_rays, 0);
        // 空网格零逃逸，但**没有**任何覆盖率可言 ⇒ 未知，不是闭合
        assert!(r.no_escape_detected());
        assert_eq!(r.verdict(), LeakVerdict::NoGeometry);
        assert!(!r.is_sealed());
        assert!(r.summary_line().contains("未知"), "{}", r.summary_line());
    }
}
