//! **有限板的 Kirchhoff（Fresnel 区）散射场** —— 用来替代"把 12 条棱当衍射体相加"。
//!
//! # 为什么需要（`EVAL05 §3.3`）
//!
//! BRAS RS2 的 `diff` 类配置（镜面点**落在板外** 0.16–0.5 m，接收点在**受照区**）：
//! 我们的逐棱 UTD 给出比实测**偏强 +10…+24 dB**。两条机制：
//!
//! 1. **多棱相干叠加**：闭合板有 12 条棱、我们收 8 条，每条都是"影界附近"的解，
//!    直接相加等于把同一份场算了 8 遍（≈ +9 dB）。
//! 2. **没有 GO+UTD 抵消**：接收点离反射边界只有 0.16 m 时 UTD 的 `cot` 项发散，
//!    物理上要靠几何反射项抵消；我们只有 UTD ⇒ 发散的分量全留下。
//!
//! 面元积分一次解决两件事：**一个积分**（不再逐棱相加），且积分本身自带
//! "第一 Fresnel 区被板缘截断"的权重（这就是 `W13` 要的东西）。
//!
//! # 公式与归一化
//!
//! Kirchhoff（Fresnel–Kirchhoff，带 obliquity 因子）：
//!
//! ```text
//! p_sc(P) = Σ_Q  R(θ_i) · (−j k / 2π) · (cos θ_i + cos θ_r)/2 · e^{−j k (s+r)} / (s·r) · dS
//! ```
//!
//! 其中 `s = |Q−S|`、`r = |Q−P|`、`θ_i/θ_r` 是入射/散射方向与**面法向**的夹角。
//!
//! `[归一化怎么钉死的]` 不靠猜：**无限面**时平稳相位给出 `R·e^{−jk(s₀+r₀)}/(s₀+r₀)`
//! —— 正好等于镜像源的反射振幅（判据 `infinite_plate_matches_mirror`）。
//! 然后**半平面影界**（棱正好在视线）必须给 `|U| = 0.5`（判据 `half_plane_shadow_boundary_is_half`，
//! 与 UTD 那条 `shadow_boundary_gives_half` 是同一个结构判据，但这里**不依赖任何 oracle**）。
//!
//! # 采样
//!
//! 平面上按 `λ₄ₖ / 6` 的间距撒点（4 kHz = 8.6 cm ⇒ 1.4 cm），保留落在组内的点；
//! 每带按 `Δt = 1/(4 f_b)` 分箱累积**复**振幅，最后取实部写回逐带 IR。
//! 落点数是 5k–2e4 级，毫秒量级。
//!
//! # ⛔ 一次**未完成**的尝试（记在这里，别重复走）
//!
//! 想用 Babinet「`p_总 = p_自由 − ∫∫_屏`」给**薄屏的影区**做 oracle（与 UTD 互校）。结果：
//! ① 前置系数在 `e^{−jkr}` 约定下应为 **`+jk/2π`（即 +j）**——我先后漏掉、又写成 `−j`，
//!    两者在**只比幅度**时都看不出来（无限板→镜像的判据照样过），但相干相减时全错；
//! ② 即使系数改对，2D 面元积分在"屏顶 + 硬地板 + 有限屏宽"的 RS5 几何上仍给不出与
//!    经典刀口一致的结果（`|总场| > |自由场|`），说明还有几何/边界条件的口径没对齐。
//! ⇒ **改用经典刀口 Fresnel 积分做 oracle**（`core` 的 `knife_edge_soft_matches_fresnel_oracle`
//! 已有），已与实测互校：实测落在刀口值 **±2.8 dB** 内（250 Hz–4 kHz）。
//! 该尝试的代码已删除，只留这条结论。

use rart_core::geom::early::PlaneGroup;
use rart_core::geom::obj::MeshData;
use rart_core::room::absorption::{Absorber, N_BANDS};
use std::f64::consts::PI;

/// 6 个倍频程中心（与 `rart-core` 一致）
pub const CENTERS: [f64; N_BANDS] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f64; 3]) -> f64 { dot(a, a).sqrt() }
fn unit(a: [f64; 3]) -> [f64; 3] { let n = norm(a).max(1e-12); [a[0] / n, a[1] / n, a[2] / n] }

/// 点 `p` 是否在组的三角形内（面内重心坐标 + 面内距离容差）。
fn inside(mesh: &MeshData, g: &PlaneGroup, p: [f64; 3], tol: f64) -> bool {
    for &ti in &g.tris {
        let t = mesh.tri(ti as usize);
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let nl = norm(n);
        if nl <= 1e-12 { continue }
        let n = [n[0] / nl, n[1] / nl, n[2] / nl];
        if dot(sub(p, t[0]), n).abs() > tol { continue }
        let area = nl * 0.5;
        let a1 = norm(cross(sub(t[1], p), sub(t[2], p))) * 0.5;
        let a2 = norm(cross(sub(t[2], p), sub(t[0], p))) * 0.5;
        let a3 = norm(cross(sub(t[0], p), sub(t[1], p))) * 0.5;
        let slack = tol * (norm(sub(t[1], t[0])) + norm(sub(t[2], t[0])) * 0.5).max(1e-9);
        if a1 + a2 + a3 <= area + slack { return true }
    }
    false
}

/// 面元积分的采样点（面内坐标 → 世界点）与面元面积。
fn sample_points(mesh: &MeshData, g: &PlaneGroup, h: f64) -> Vec<([f64; 3], f64)> {
    let n = unit(g.normal);
    // 面内正交基
    let pick = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let e1 = unit(cross(n, pick));
    let e2 = cross(n, e1);
    // 组内三角形在 (e1,e2) 上的包围盒
    let (mut lo1, mut hi1, mut lo2, mut hi2) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for &ti in &g.tris {
        for p in mesh.tri(ti as usize) {
            let a = dot(p, e1); let b = dot(p, e2);
            lo1 = lo1.min(a); hi1 = hi1.max(a); lo2 = lo2.min(b); hi2 = hi2.max(b);
        }
    }
    if !(lo1.is_finite() && lo2.is_finite()) { return Vec::new() }
    let n1 = (((hi1 - lo1) / h).ceil() as usize).max(1);
    let n2 = (((hi2 - lo2) / h).ceil() as usize).max(1);
    let d1 = (hi1 - lo1) / n1 as f64;
    let d2 = (hi2 - lo2) / n2 as f64;
    let d_a = d1 * d2;
    let mut out = Vec::with_capacity(n1 * n2);
    for i in 0..n1 {
        let a = lo1 + (i as f64 + 0.5) * d1;
        for j in 0..n2 {
            let b = lo2 + (j as f64 + 0.5) * d2;
            let p = [e1[0] * a + e2[0] * b, e1[1] * a + e2[1] * b, e1[2] * a + e2[2] * b];
            // 把点投到该组平面上（去掉法向误差）
            let d = dot(n, p) - g.offset;
            let q = [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]];
            if inside(mesh, g, q, 1e-6) { out.push((q, d_a)) }
        }
    }
    out
}

/// 一个平面组对 `src→rcv` 的 Kirchhoff 散射场，返回**逐带复数和** `Σ amp·e^{−jk(s+r)}`。
///
/// 这是最"裸"的量：`|Σ|` 与解析解直接可比（无限面 → `R/(s₀+r₀)`；
/// 半平面影界 → 与入射项复数相加后 `|1+Σ/(自由场)| = 0.5`）。
/// 流水线要的是带延迟分布的 IR，用 [`plate_ka_bands`]。
#[allow(clippy::too_many_arguments)]
pub fn plate_ka_field(
    mesh: &MeshData, g: &PlaneGroup, src: [f64; 3], rcv: [f64; 3], absorber: &Absorber, c: f64,
) -> Option<(Vec<(f64, f64)>, usize)> {
    let pts = sample_points(mesh, g, (c / CENTERS[N_BANDS - 1]) / 6.0);
    if pts.is_empty() { return None }
    let n = unit(g.normal);
    let mat = absorber.index_of(&g.material);
    let mut acc = vec![(0.0f64, 0.0f64); N_BANDS];
    for &(q, d_a) in &pts {
        let vs = sub(q, src); let vr = sub(q, rcv);
        let s = norm(vs); let r = norm(vr);
        if s < 1e-9 || r < 1e-9 { continue }
        let cos_i = (dot(vs, n) / s).abs().clamp(0.0, 1.0);
        let cos_r = (dot(vr, n) / r).abs().clamp(0.0, 1.0);
        let theta = cos_i.acos();
        let obl = 0.5 * (cos_i + cos_r) / (s * r) * d_a;
        for b in 0..N_BANDS {
            let k = 2.0 * PI * CENTERS[b] / c;
            let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
            let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
            let refl = ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt();
            // Rayleigh–Sommerfeld 前置系数：在 `e^{−jkr}` 约定下是 **+jk/2π**（即 +j 的 90° 相位）。
            //
            // 推导（慢度积分自检）：`∫∫ (j/λ)(1/sr) e^{−jk(s+r)} dS`
            //   = `(j/λ)(1/sr)·2π sr/(jk(s+r))` = `2π/(kλ(s+r))` = `1/(s+r)` = 自由场 ✓
            // ⚠️ `[踩过两次]` ① 第一版完全漏了这 90°；② 第二版写成 `−j`。两者在
            //    **只比幅度**时都看不出来（无限板→镜像的判据照样过），但一旦要与入射场
            //    **相干相加**（Babinet：总场 = 自由场 − 屏面积分）就会给出"屏几乎不挡"
            //    甚至 `|总场| > |自由场|`（比值 1.19/1.81，物理上不可能）。
            let amp = refl * k / (2.0 * PI) * obl;
            let ph = -k * (s + r);
            let (er, ei) = (amp * ph.cos(), amp * ph.sin());
            // +j · (er + j·ei) = −ei + j·er
            acc[b].0 -= ei;
            acc[b].1 += er;
        }
    }
    Some((acc, pts.len()))
}

/// 同 [`plate_ka_field`]，但输出**逐带实 IR**（与 `OmniIr::bands` 同布局）：
/// 按 `Δt = 1/(4 f_b)` 分箱累积复振幅，箱中心取实部。
#[allow(clippy::too_many_arguments)]
pub fn plate_ka_bands(
    mesh: &MeshData, g: &PlaneGroup, src: [f64; 3], rcv: [f64; 3],
    absorber: &Absorber, c: f64, fs: f64, duration_s: f64,
) -> Option<Vec<Vec<f64>>> {
    let n_samp = (duration_s * fs) as usize;
    if n_samp == 0 { return None }
    let pts = sample_points(mesh, g, (c / CENTERS[N_BANDS - 1]) / 6.0);
    if pts.is_empty() { return None }
    let n = unit(g.normal);
    let mat = absorber.index_of(&g.material);
    let mut bands: Vec<Vec<f64>> = (0..N_BANDS).map(|_| vec![0.0; n_samp]).collect();
    for b in 0..N_BANDS {
        let f = CENTERS[b];
        let k = 2.0 * PI * f / c;
        let dt = 1.0 / (4.0 * f);
        let nb = ((duration_s / dt).ceil() as usize).max(1);
        let mut acc = vec![(0.0f64, 0.0f64); nb];
        for &(q, d_a) in &pts {
            let vs = sub(q, src); let vr = sub(q, rcv);
            let s = norm(vs); let r = norm(vr);
            if s < 1e-9 || r < 1e-9 { continue }
            let t = (s + r) / c;
            if t > duration_s { continue }
            let cos_i = (dot(vs, n) / s).abs().clamp(0.0, 1.0);
            let cos_r = (dot(vr, n) / r).abs().clamp(0.0, 1.0);
            let theta = cos_i.acos();
            let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
            let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
            let refl = ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt();
            let amp = refl * k / (2.0 * PI) * 0.5 * (cos_i + cos_r) / (s * r) * d_a;
            let ph = -k * (s + r);
            let (er, ei) = (amp * ph.cos(), amp * ph.sin());
            let ib = ((t / dt) as usize).min(nb - 1);
            acc[ib].0 -= ei;          // 同样含 +j
            acc[ib].1 += er;
        }
        for (ib, (re, _im)) in acc.iter().enumerate() {
            let i = (((ib as f64 + 0.5) * dt) * fs) as usize;
            if i < n_samp { bands[b][i] += re }
        }
    }
    Some(bands)
}

/// 镜像候选：无限平面上的镜面点（**不判断是否在组内**，由调用方判）。
pub fn specular_point(g: &PlaneGroup, src: [f64; 3], rcv: [f64; 3]) -> Option<[f64; 3]> {
    let n = g.normal;
    let ds = dot(n, src) - g.offset;
    let dr = dot(n, rcv) - g.offset;
    if ds * dr <= 0.0 { return None }
    let img = [src[0] - 2.0 * ds * n[0], src[1] - 2.0 * ds * n[1], src[2] - 2.0 * ds * n[2]];
    let den = dot(n, sub(rcv, img));
    if den.abs() < 1e-12 { return None }
    let t = (g.offset - dot(n, img)) / den;
    if !(0.0..=1.0).contains(&t) { return None }
    Some([img[0] + t * (rcv[0] - img[0]), img[1] + t * (rcv[1] - img[1]), img[2] + t * (rcv[2] - img[2])])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rart_core::geom::early::{first_order, plane_groups, EarlyOpts};

    fn plate_mesh(half_w: f64, half_h: f64, z: f64) -> MeshData {
        let mut m = MeshData::default();
        m.verts.push([-half_w, -half_h, z]);
        m.verts.push([half_w, -half_h, z]);
        m.verts.push([half_w, half_h, z]);
        m.verts.push([-half_w, half_h, z]);
        m.faces.push([0, 1, 2]);
        m.faces.push([0, 2, 3]);
        m.mats = vec!["mdf".into(); 2];
        m.patches = vec![0, 1];
        m
    }

    /// **无限面极限**：面积够大（覆盖几十个 Fresnel 区）时，`|Σ|` 必须回到镜像源的
    /// 反射振幅 `R/(s₀+r₀)` —— 这就是 Kirchhoff 归一化的钉子（不靠拟合）。
    #[test]
    fn infinite_plate_matches_mirror() {
        let c = 343.0;
        let (src, rcv) = ([0.0, 0.0, 2.0], [0.0, 0.0, 3.0]);   // 正入射，总路程 5 m
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.02; N_BANDS]]);
        let mut m = plate_mesh(30.0, 30.0, 0.0);               // 60 m × 60 m
        let gs = plane_groups(&m, 0.5, 1e-3);
        let (acc, np) = plate_ka_field(&m, &gs[0], src, rcv, &ab, c).expect("KA 应有结果");
        println!("无限板：{np} 个采样点");
        for b in 0..N_BANDS {
            let got = (acc[b].0 * acc[b].0 + acc[b].1 * acc[b].1).sqrt();
            let alpha = ab.alpha_banded(Some(0), b, 0.0);
            let want = ((1.0 - alpha) * (1.0 - ab.scatter_band(Some(0), b))).max(0.0).sqrt() / 5.0;
            let err = (got - want).abs() / want;
            println!("  {} Hz: |Σ| {:.6} 参照 {:.6} 误差 {:.2}%", CENTERS[b], got, want, err * 100.0);
            assert!(err < 0.05, "{} Hz 相对误差 {:.1}% 应 <5%", CENTERS[b], err * 100.0);
        }
    }

    /// **反射几何的"半平面 = 半个镜像"结构判据（不依赖任何 oracle）**：
    /// 镜面点正好落在板**边缘**上时，反射振幅必须恰好是无限面镜像值的一半（−6.02 dB）。
    ///
    /// 这与房间侧的 `fresnel_edge_factor(v=0) = 0.5`、以及 `EVAL05 §3.3` 里
    /// "接收点离反射边界 0.16 m 就发散"是同一个物理量，但这里由**面元积分**给出，
    /// 不需要靠 `cot` 项的极限。
    ///
    /// 几何：板 = 半平面 `{z = 0, x ≥ 0}`（棱 = y 轴）；`S=(0,−1,1)`、`P=(0,1,1)`
    /// ⇒ 镜面点 (0,0,0) 正在棱上，总路程 `2√2`。
    #[test]
    fn specular_point_on_edge_gives_half_the_mirror() {
        let c = 343.0;
        // 板只取 6 m × 6 m（够覆盖 4 个 Fresnel 区半径，尾项按 1/√ 收敛）
        let mut m = MeshData::default();
        m.verts.push([0.0, -3.0, 0.0]);
        m.verts.push([6.0, -3.0, 0.0]);
        m.verts.push([6.0, 3.0, 0.0]);
        m.verts.push([0.0, 3.0, 0.0]);
        m.faces.push([0, 1, 2]);
        m.faces.push([0, 2, 3]);
        m.mats = vec!["mdf".into(); 2];
        m.patches = vec![0, 1];
        let gs = plane_groups(&m, 0.5, 1e-3);
        // 棱点必须在组内（自检）
        assert!(inside(&m, &gs[0], [0.0, 0.0, 0.0], 1e-6), "棱点应算在板内（边界）");
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]); // 完全刚性
        let (src, rcv) = ([0.0, -1.0, 1.0], [0.0, 1.0, 1.0]);
        let sph = specular_point(&gs[0], src, rcv).expect("应有镜面点");
        println!("镜面点 {:?}（应 (0,0,0) = 棱）", sph);
        assert!(sph[1].abs() < 1e-9 && sph[2].abs() < 1e-9, "镜面点不在棱上: {sph:?}");
        let (acc, np) = plate_ka_field(&m, &gs[0], src, rcv, &ab, c).expect("KA 应有结果");
        let path = 2.0 * (2.0f64).sqrt();     // 2√2 m
        let mirror = 1.0 / path;               // R=1 时的无限面镜像振幅
        println!("半平面（镜面点在棱上）：{np} 个采样点，镜像参照 {mirror:.5}");
        let mut worst = 0.0f64;
        for b in 0..N_BANDS {
            let got = (acc[b].0 * acc[b].0 + acc[b].1 * acc[b].1).sqrt();
            let half = got / mirror;
            worst = worst.max((half - 0.5).abs());
            println!("  {} Hz: |Σ| {:.5} ⇒ |Σ|/镜像 = {:.3}（应 0.500；−6.02 dB）",
                     CENTERS[b], got, half);
        }
        assert!(worst < 0.10, "偏离 0.5 最大 {:.3}（应 <0.10）", worst);
    }

    /// **互换源/收必须给出同一个场**。⚠️ 只在 `R` 与角度无关时严格成立
    /// （Kirchhoff 近似用入射角的 `R`，非镜面几何下本身不严格互易）⇒ 这里取 α=0。
    #[test]
    fn plate_ka_is_reciprocal_for_rigid_surface() {
        let c = 343.0;
        let m = plate_mesh(0.5, 0.5, 0.0);
        let gs = plane_groups(&m, 0.5, 1e-3);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]);
        let (s, p) = ([2.0, 0.3, 1.0], [-1.0, -0.2, 0.6]);
        let (a, _) = plate_ka_field(&m, &gs[0], s, p, &ab, c).unwrap();
        let (b, _) = plate_ka_field(&m, &gs[0], p, s, &ab, c).unwrap();
        for bi in 0..N_BANDS {
            let (ar, ai) = a[bi];
            let (br, bi_) = b[bi];
            let d = ((ar - br).powi(2) + (ai - bi_).powi(2)).sqrt();
            let mag = (ar * ar + ai * ai).sqrt().max(1e-30);
            println!("  {} Hz: |Σ| {:.6e}，互换后差 {:.3e}（相对 {:.2e}）", CENTERS[bi], mag, d, d / mag);
            assert!(d / mag < 1e-10, "互易性破坏（相对 {:.2e}）", d / mag);
        }
    }

    /// 面元积分的采样点必须落在组内（自检，防"积分到板外去"）。
    #[test]
    fn sample_points_stay_inside_the_plate() {
        let m = plate_mesh(0.5, 0.5, 0.0);
        let gs = plane_groups(&m, 0.5, 1e-3);
        let pts = sample_points(&m, &gs[0], 0.05);
        assert!(!pts.is_empty());
        for &(q, d_a) in &pts {
            assert!(q[0].abs() <= 0.5 + 1e-9 && q[1].abs() <= 0.5 + 1e-9, "出界 {q:?}");
            assert!(q[2].abs() < 1e-9, "不在平面内 {q:?}");
            assert!((d_a - 0.0025).abs() < 1e-12);
        }
        let cover: f64 = pts.iter().map(|(_, a)| *a).sum();
        println!("覆盖面积 {cover:.3} m²（板 1 m²）");
        assert!((cover - 1.0).abs() < 0.05, "覆盖 {cover:.3} 应 ≈1");
        // 与 `first_order` 的镜面点一致
        let o = EarlyOpts { c: 343.0, tau_max: 0.1, tol: 1e-3 };
        let tap = first_order(&m, &gs, [2.0, 0.3, 1.0], [-1.0, -0.2, 0.6], &o);
        let sph = specular_point(&gs[0], [2.0, 0.3, 1.0], [-1.0, -0.2, 0.6]).expect("应有镜面点");
        let t = tap.iter().min_by(|a, b| a.delay.partial_cmp(&b.delay).unwrap()).unwrap();
        let d = ((t.point[0] - sph[0]).powi(2) + (t.point[1] - sph[1]).powi(2) + (t.point[2] - sph[2]).powi(2)).sqrt();
        println!("镜面点一致性：|KA 点 − first_order 点| = {d:.3e}");
        assert!(d < 1e-6);
    }
}

