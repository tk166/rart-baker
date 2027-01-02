//! **网格预检报告**（`MeshPreflightReport`）—— `rart-baker preflight --json` 的输出，
//! 也是 `rart-ar` 的 3D 预检叠加层（红=开放边、黄=非流形/退化）的**唯一数据源**（`PLAN22_6 Phase 3B`）。
//!
//! # 为什么这一层是"契约"而不是"日志"
//!
//! 导入一个外部网格后，用户必须先知道"这份几何能不能算"，再去花 ART 的那几十秒：
//!
//! | 缺陷 | 表现 | 若静默放行 |
//! |---|---|---|
//! | 开放边（`edges_used_once`）| 能量从缺口漏掉 ⇒ T60 偏短 | 一个"合法但错"的数字 |
//! | 非流形边（`edges_used_gt2`）| patch 归属二义 ⇒ 材质面积统计错 | 同上 |
//! | 退化三角形（面积 ≈ 0）| 法向/射线求交退化 | NaN 或极慢 |
//! | 单位错（mm/cm 当成 m）| 体积差 10⁹ 倍 ⇒ 一切声学量无意义 | 照样出数 |
//!
//! ⇒ 本模块把上述四类判据做成**纯函数 + 可序列化结构**，字段名与 `rart-core` 的
//! `MeshPreflightReport`（Workstream 3A）逐字对齐，以便两侧 JSON 互通（`rart-ar` 直接反序列化）。
//!
//! ⚠️ **本模块不依赖 `rart-core` 的预检实现**：Phase 3 并行期间 `rart-baker` 是拿
//! `Cargo.lock` 锁定的 `rart-core` 编译的（`--config 'paths=[]'`），3A 的新 API 还不在锁里。
//! 这里的实现是**等价的本地版本**，字段/语义与 3A 对齐；等锁升级后可以直接换成 3A 实现。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use rart_core::room::prep::Mesh;

/// 顶点焊接量化步长：**0.1 mm**。同一位置在三角汤里有多个副本时按此合并，
/// 否则闭合壳会被误判成"处处开放边"。
const WELD_QUANT_M: f64 = 1e-4;

/// 退化三角形判据：面积 < `1e-10 m²`（约 0.01 mm 见方的三角形）。
pub const DEGENERATE_AREA_M2: f64 = 1e-10;

/// 尺度警告上界：最大尺度 > 200 m 建议按 `mm`/`cm` 换算。
pub const SCALE_MAX_EXTENT_M: f64 = 200.0;
/// 尺度警告下界：最大尺度 < 1 m 建议按 `km` 或放大单位核对。
pub const SCALE_MIN_EXTENT_M: f64 = 1.0;

/// 网格预检报告（字段名与 `rart-core` Workstream 3A 的 `MeshPreflightReport` **逐字一致**）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshPreflightReport {
    pub num_vertices: usize,
    pub num_triangles: usize,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
    /// `bbox_max - bbox_min`（m）
    pub extents_m: [f64; 3],
    pub surface_area_m2: f64,
    /// 散度定理给出的**有符号**体积（m³）：房间法向朝内 ⇒ 负值。
    pub signed_volume_m3: f64,
    /// 只被用一次的边（成对端点坐标）⇒ 漏声缺口，UI 上标**红**。
    pub open_boundary_edges: Vec<[[f64; 3]; 2]>,
    /// 被用三次以上的边 ⇒ 非流形，UI 上标**黄**。
    pub non_manifold_edges: Vec<[[f64; 3]; 2]>,
    /// 面积 < `1e-10 m²` 的三角形下标。
    pub degenerate_triangles: Vec<usize>,
    /// 无开放边、无非流形边、无退化三角形 ⇒ 可直接 ART。
    pub is_watertight: bool,
    /// 单位可疑（`> 200 m` 或 `< 1 m`）时给出可执行的换算建议。
    pub scale_warning: Option<String>,
}

impl MeshPreflightReport {
    /// 最大尺度（m）。空网格为 0。
    pub fn max_extent_m(&self) -> f64 {
        self.extents_m.iter().fold(0.0f64, |a, &b| a.max(b.abs()))
    }

    /// 体积/表面积都给不出有意义结果（连预检都无从谈起）。
    pub fn is_degenerate_geometry(&self) -> bool {
        !(self.surface_area_m2 > 0.0) || !(self.signed_volume_m3.abs() > 0.0)
    }

    /// 一行摘要（给 CLI 的人读输出用）。
    pub fn summary_line(&self) -> String {
        let (lo, hi) = (self.bbox_min, self.bbox_max);
        format!(
            "{} 顶点 / {} 三角形；包围盒 [{:.3}, {:.3}, {:.3}] – [{:.3}, {:.3}, {:.3}]（{:.2} × {:.2} × {:.2} m）；\
             表面积 {:.3} m²；有符号体积 {:.4} m³；开放边 {}、非流形边 {}、退化三角形 {}；水密 = {}",
            self.num_vertices,
            self.num_triangles,
            lo[0], lo[1], lo[2],
            hi[0], hi[1], hi[2],
            self.extents_m[0], self.extents_m[1], self.extents_m[2],
            self.surface_area_m2,
            self.signed_volume_m3,
            self.open_boundary_edges.len(),
            self.non_manifold_edges.len(),
            self.degenerate_triangles.len(),
            if self.is_watertight { "是" } else { "否" },
        )
    }
}

/// **跑一遍全部预检**（纯函数：`verts`/`tris` 不被修改）。
///
/// `verts` 是 `[x, y, z]`（m），`tris` 是三角形顶点下标（0 起）。
pub fn analyze_mesh_preflight(verts: &[[f64; 3]], tris: &[[usize; 3]]) -> MeshPreflightReport {
    let mut bbox_min = [f64::INFINITY; 3];
    let mut bbox_max = [f64::NEG_INFINITY; 3];
    for p in verts {
        for k in 0..3 {
            if p[k].is_finite() {
                bbox_min[k] = bbox_min[k].min(p[k]);
                bbox_max[k] = bbox_max[k].max(p[k]);
            }
        }
    }
    if verts.is_empty() {
        bbox_min = [0.0; 3];
        bbox_max = [0.0; 3];
    }
    // 只含 NaN 的网格：把无穷替换成 0，避免 JSON 里出现非有限数
    for k in 0..3 {
        if !bbox_min[k].is_finite() {
            bbox_min[k] = 0.0;
        }
        if !bbox_max[k].is_finite() {
            bbox_max[k] = 0.0;
        }
    }
    let extents_m = [
        bbox_max[0] - bbox_min[0],
        bbox_max[1] - bbox_min[1],
        bbox_max[2] - bbox_min[2],
    ];

    // ── 顶点焊接（0.1 mm 量化）：三角汤里的同一位置必须视作同一顶点
    let weld = |p: [f64; 3]| -> (i64, i64, i64) {
        (
            (p[0] / WELD_QUANT_M).round() as i64,
            (p[1] / WELD_QUANT_M).round() as i64,
            (p[2] / WELD_QUANT_M).round() as i64,
        )
    };
    let mut canon_of_key: BTreeMap<(i64, i64, i64), u32> = BTreeMap::new();
    let mut canon: Vec<u32> = Vec::with_capacity(verts.len());
    for &p in verts {
        let key = weld(p);
        let next = canon_of_key.len() as u32;
        let id = *canon_of_key.entry(key).or_insert(next);
        canon.push(id);
    }

    let mut surface_area_m2 = 0.0f64;
    let mut six_v = 0.0f64;
    let mut degenerate_triangles: Vec<usize> = Vec::new();

    // 边 → (使用次数, 代表端点)
    let mut edges: BTreeMap<(u32, u32), (u32, [[f64; 3]; 2])> = BTreeMap::new();

    for (ti, tri) in tris.iter().enumerate() {
        let (i0, i1, i2) = (tri[0], tri[1], tri[2]);
        if i0 >= verts.len() || i1 >= verts.len() || i2 >= verts.len() {
            // 越界下标：不是几何缺陷而是输入损坏，记成退化（CLI 侧会先校验并报错）
            degenerate_triangles.push(ti);
            continue;
        }
        let (a, b, c) = (verts[i0], verts[i1], verts[i2]);

        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cr = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let area = 0.5 * (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt();
        surface_area_m2 += area;
        if !(area >= DEGENERATE_AREA_M2) {
            degenerate_triangles.push(ti);
        }
        six_v += a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);

        let (c0, c1, c2) = (canon[i0], canon[i1], canon[i2]);
        for (u_id, v_id, pu, pv) in [(c0, c1, a, b), (c1, c2, b, c), (c2, c0, c, a)] {
            if u_id == v_id {
                // 焊接后两端重合：这条"边"没有几何意义，不计入流形统计
                continue;
            }
            let key = if u_id < v_id { (u_id, v_id) } else { (v_id, u_id) };
            let slot = edges.entry(key).or_insert((0, [pu, pv]));
            slot.0 += 1;
        }
    }

    let mut open_boundary_edges = Vec::new();
    let mut non_manifold_edges = Vec::new();
    for (count, endpoints) in edges.values() {
        match *count {
            1 => open_boundary_edges.push(*endpoints),
            2 => {}
            _ => non_manifold_edges.push(*endpoints),
        }
    }

    let is_watertight = !tris.is_empty()
        && open_boundary_edges.is_empty()
        && non_manifold_edges.is_empty()
        && degenerate_triangles.is_empty();

    let max_extent = extents_m.iter().fold(0.0f64, |a, &b| a.max(b.abs()));
    let scale_warning = if tris.is_empty() {
        Some("网格里没有三角形：OBJ/GLB 是否只导出了顶点？".to_string())
    } else if max_extent > SCALE_MAX_EXTENT_M {
        Some(format!(
            "最大尺度 {max_extent:.1} m > {SCALE_MAX_EXTENT_M:.0} m：疑似把 mm/cm 当成 m 导入，\
             建议 `--scale 0.001`（mm）或 `--scale 0.01`（cm）"
        ))
    } else if max_extent < SCALE_MIN_EXTENT_M {
        Some(format!(
            "最大尺度 {max_extent:.3} m < {SCALE_MIN_EXTENT_M:.0} m：疑似单位换算过头（或模型过小），\
             建议核对 `--scale`（例如放大 1000 倍后重新预检）"
        ))
    } else {
        None
    };

    MeshPreflightReport {
        num_vertices: verts.len(),
        num_triangles: tris.len(),
        bbox_min,
        bbox_max,
        extents_m,
        surface_area_m2,
        signed_volume_m3: six_v / 6.0,
        open_boundary_edges,
        non_manifold_edges,
        degenerate_triangles,
        is_watertight,
        scale_warning,
    }
}

/// 对 `rart-core` 的 [`Mesh`] 跑预检（烘焙链路里"合并声学元件之后"的那一次）。
pub fn from_core_mesh(mesh: &Mesh) -> MeshPreflightReport {
    let verts: Vec<[f64; 3]> = (0..mesh.num_vertices())
        .map(|i| {
            let p = mesh.vertex(i);
            [p[0] as f64, p[1] as f64, p[2] as f64]
        })
        .collect();
    let tris: Vec<[usize; 3]> = (0..mesh.num_triangles())
        .map(|t| {
            [
                mesh.triangles[t * 3] as usize,
                mesh.triangles[t * 3 + 1] as usize,
                mesh.triangles[t * 3 + 2] as usize,
            ]
        })
        .collect();
    analyze_mesh_preflight(&verts, &tris)
}

/// 顶点变换：`--scale` × 可选的 `Y-up → Z-up`（`rart-ar` 的导入开关）。
///
/// `Y-up → Z-up` 的映射是 `(x, y, z) → (x, −z, y)`：**纯旋转**（行列式 +1），
/// 所以三角形绕序不变，法向朝向的判定不受影响。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshTransform {
    pub scale: f64,
    pub y_up_to_z_up: bool,
}

impl Default for MeshTransform {
    fn default() -> Self {
        Self { scale: 1.0, y_up_to_z_up: false }
    }
}

impl MeshTransform {
    pub fn new(scale: f64, y_up_to_z_up: bool) -> Self {
        Self { scale, y_up_to_z_up }
    }

    pub fn is_identity(&self) -> bool {
        (self.scale - 1.0).abs() <= f64::EPSILON && !self.y_up_to_z_up
    }

    /// 单点变换（先按 `scale` 缩放，再做轴向旋转）。
    pub fn map(&self, p: [f64; 3]) -> [f64; 3] {
        let s = self.scale;
        if self.y_up_to_z_up {
            [p[0] * s, -p[2] * s, p[1] * s]
        } else {
            [p[0] * s, p[1] * s, p[2] * s]
        }
    }
}

/// 就地变换一组点。
pub fn transform_points(pts: &mut [[f64; 3]], t: MeshTransform) {
    if t.is_identity() {
        return;
    }
    for p in pts.iter_mut() {
        *p = t.map(*p);
    }
}

/// 就地变换 `rart-core` 网格的顶点（索引/材质/patch 全部不动）。
pub fn transform_core_mesh(mesh: &mut Mesh, t: MeshTransform) {
    if t.is_identity() {
        return;
    }
    for i in 0..mesh.num_vertices() {
        let p = mesh.vertex(i);
        let q = t.map([p[0] as f64, p[1] as f64, p[2] as f64]);
        mesh.vertices[i * 3] = q[0] as f32;
        mesh.vertices[i * 3 + 1] = q[1] as f32;
        mesh.vertices[i * 3 + 2] = q[2] as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 轴对齐盒子（`outward = true` 时为正体积/外向绕序）。
    fn box_verts(lo: [f64; 3], hi: [f64; 3]) -> Vec<[f64; 3]> {
        let [x0, y0, z0] = lo;
        let [x1, y1, z1] = hi;
        vec![
            [x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0],
            [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1],
        ]
    }

    fn box_tris(outward: bool) -> Vec<[usize; 3]> {
        let t: [[usize; 3]; 12] = [
            [0, 2, 1], [0, 3, 2], // z0
            [4, 5, 6], [4, 6, 7], // z1
            [0, 1, 5], [0, 5, 4], // y0
            [3, 7, 6], [3, 6, 2], // y1
            [0, 4, 7], [0, 7, 3], // x0
            [1, 2, 6], [1, 6, 5], // x1
        ];
        t.iter()
            .map(|&[a, b, c]| if outward { [a, b, c] } else { [a, c, b] })
            .collect()
    }

    #[test]
    fn watertight_box_is_detected_with_correct_metrics() {
        // 4 × 3 × 2.5 m：V = 30 m³、S = 2·(12 + 10 + 7.5) = 59 m²
        let verts = box_verts([0.0, 0.0, 0.0], [4.0, 3.0, 2.5]);
        let rep = analyze_mesh_preflight(&verts, &box_tris(true));
        assert!(rep.is_watertight, "{rep:?}");
        assert_eq!(rep.num_triangles, 12);
        assert_eq!(rep.num_vertices, 8);
        assert_eq!(rep.open_boundary_edges.len(), 0);
        assert_eq!(rep.non_manifold_edges.len(), 0);
        assert!(rep.degenerate_triangles.is_empty());
        assert!((rep.surface_area_m2 - 59.0).abs() < 1e-9, "S = {}", rep.surface_area_m2);
        assert!((rep.signed_volume_m3 - 30.0).abs() < 1e-9, "V = {}", rep.signed_volume_m3);
        assert_eq!(rep.extents_m, [4.0, 3.0, 2.5]);
        assert!(rep.scale_warning.is_none(), "4×3×2.5 m 不应报单位可疑");
        assert!(!rep.is_degenerate_geometry());
    }

    #[test]
    fn inward_winding_gives_negative_signed_volume() {
        let verts = box_verts([0.0, 0.0, 0.0], [4.0, 3.0, 2.5]);
        let rep = analyze_mesh_preflight(&verts, &box_tris(false));
        assert!((rep.signed_volume_m3 + 30.0).abs() < 1e-9, "V = {}", rep.signed_volume_m3);
        assert!(rep.is_watertight, "朝内绕序仍然水密");
    }

    #[test]
    fn holed_box_reports_open_boundary_edges() {
        let verts = box_verts([0.0, 0.0, 0.0], [4.0, 3.0, 2.5]);
        let mut tris = box_tris(true);
        tris.remove(0); // 拿掉一个三角形 ⇒ 3 条边只被用一次
        let rep = analyze_mesh_preflight(&verts, &tris);
        assert!(!rep.is_watertight);
        assert_eq!(rep.open_boundary_edges.len(), 3, "{:?}", rep.open_boundary_edges);
        // 开放边的端点必须是原始坐标之一
        for [a, _b] in &rep.open_boundary_edges {
            assert!(a.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn non_manifold_t_junction_is_reported() {
        // 两个三角形共一条边，再加一个"鳍片"三角形也贴在这条边上 ⇒ 该边被用 3 次
        let verts = vec![
            [0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 3.0, 0.0],
            [0.0, 0.0, 2.5], [0.0, -2.0, 0.0],
        ];
        let tris = vec![[0, 1, 2], [0, 3, 1], [0, 1, 4]];
        let rep = analyze_mesh_preflight(&verts, &tris);
        assert_eq!(rep.non_manifold_edges.len(), 1, "{:?}", rep.non_manifold_edges);
        assert!(!rep.is_watertight);
    }

    #[test]
    fn degenerate_triangle_indices_are_listed() {
        let verts = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let tris = vec![[0, 1, 2]]; // 三点共线 ⇒ 面积 0
        let rep = analyze_mesh_preflight(&verts, &tris);
        assert_eq!(rep.degenerate_triangles, vec![0]);
        assert!(!rep.is_watertight);
    }

    #[test]
    fn unwelded_triangle_soup_is_still_watertight() {
        // 每个三角形复制自己的顶点（未焊接三角汤）：焊接后仍应判为闭合
        let verts = box_verts([0.0, 0.0, 0.0], [4.0, 3.0, 2.5]);
        let tris = box_tris(true);
        let mut soup_v = Vec::new();
        let mut soup_t = Vec::new();
        for t in &tris {
            let base = soup_v.len();
            for &i in t {
                soup_v.push(verts[i]);
            }
            soup_t.push([base, base + 1, base + 2]);
        }
        let rep = analyze_mesh_preflight(&soup_v, &soup_t);
        assert!(rep.is_watertight, "{rep:?}");
        assert_eq!(rep.num_vertices, 36);
    }

    #[test]
    fn scale_warnings_fire_on_both_sides() {
        // mm 当成 m：4000 × 3000 × 2500
        let big = analyze_mesh_preflight(
            &box_verts([0.0, 0.0, 0.0], [4000.0, 3000.0, 2500.0]),
            &box_tris(true),
        );
        let w = big.scale_warning.clone().expect("超 200 m 必须报单位可疑");
        assert!(w.contains("--scale 0.001"), "{w}");

        // 厘米被当成 km 之类：0.4 × 0.3 × 0.25
        let small = analyze_mesh_preflight(
            &box_verts([0.0, 0.0, 0.0], [0.4, 0.3, 0.25]),
            &box_tris(true),
        );
        let w = small.scale_warning.clone().expect("不足 1 m 必须报单位可疑");
        assert!(w.contains("--scale"), "{w}");
    }

    #[test]
    fn transform_scale_and_axis_swap_keep_winding_orientation() {
        let verts = box_verts([0.0, 0.0, 0.0], [4.0, 3.0, 2.5]);
        let mut moved = verts.clone();
        transform_points(&mut moved, MeshTransform::new(0.001, true));
        let rep = analyze_mesh_preflight(&moved, &box_tris(true));
        assert!(rep.is_watertight);
        // 缩放 1/1000：体积按 1e-9 缩放，符号不变（轴向轮换是纯旋转）
        assert!(
            (rep.signed_volume_m3 - 30.0 * 1e-9).abs() < 1e-15,
            "V = {}",
            rep.signed_volume_m3
        );
        // Y-up 的 3 m 高度变成 Z-up 的 3 m 高度
        assert!((rep.extents_m[2] - 3.0 * 1e-3).abs() < 1e-12, "{:?}", rep.extents_m);
    }

    #[test]
    fn core_mesh_roundtrip_matches_raw_analysis() {
        let mut mesh = Mesh::default();
        for v in box_verts([0.0, 0.0, 0.0], [4.0, 3.0, 2.5]) {
            mesh.vertices.extend([v[0] as f32, v[1] as f32, v[2] as f32]);
        }
        for t in box_tris(true) {
            mesh.triangles.extend([t[0] as u32, t[1] as u32, t[2] as u32]);
            mesh.patch_ids.push(0);
            mesh.material_ids.push(0);
        }
        let rep = from_core_mesh(&mesh);
        assert!(rep.is_watertight);
        assert!((rep.signed_volume_m3 - 30.0).abs() < 1e-4);
    }

    #[test]
    fn empty_mesh_is_not_watertight_and_warns() {
        let rep = analyze_mesh_preflight(&[], &[]);
        assert!(!rep.is_watertight);
        assert_eq!(rep.extents_m, [0.0, 0.0, 0.0]);
        assert!(rep.scale_warning.is_some());
        assert!(rep.is_degenerate_geometry());
    }
}
