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
//! p_sc(P) = Σ_Q  R(θ_i) · (+j k / 2π) · (cos θ_i + cos θ_r)/2 · e^{−j k (s+r)} / (s·r) · dS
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
//! 逐带等效脉冲采用五个对数等距子带中心，先对面积分复声压，再平均功率。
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
use std::collections::HashMap;
use std::f64::consts::PI;

/// 6 个倍频程中心（与 `rart-core` 一致）
pub const CENTERS: [f64; N_BANDS] = rart_core::room::absorption::OCTAVE_CENTERS_HZ;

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
/// 逐带等效脉冲，用 [`plate_ka_bands`]。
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

/// 全向源的逐带等效反射，见 [`plate_ka_bands_dir`]。
#[allow(clippy::too_many_arguments)]
pub fn plate_ka_bands(
    mesh: &MeshData, g: &PlaneGroup, src: [f64; 3], rcv: [f64; 3],
    absorber: &Absorber, c: f64, fs: f64, duration_s: f64,
) -> Option<Vec<Vec<f64>>> {
    plate_ka_bands_dir(mesh, g, src, rcv, absorber, c, fs, duration_s,
        &rart_core::render::directivity::Directivity::omni(), [1.0, 0.0, 0.0])
}

/// One positive equivalent pressure tap per band at the shortest sampled path.
/// Phase is retained across the entire aperture at each frequency, but not
/// between different plane groups or between incident and reflected fields.
/// Intended for level estimates only, not phase-sensitive impulse responses.
#[allow(clippy::too_many_arguments)]
pub fn plate_ka_bands_dir(
    mesh: &MeshData, g: &PlaneGroup, src: [f64; 3], rcv: [f64; 3],
    absorber: &Absorber, c: f64, fs: f64, duration_s: f64,
    dir: &rart_core::render::directivity::Directivity, aim: [f64; 3],
) -> Option<Vec<Vec<f64>>> {
    const NS: usize = 5;
    let len = (duration_s * fs) as usize;
    if len == 0 || !c.is_finite() || c <= 0.0 { return None }
    let pts = sample_points(mesh, g, c / (6.0 * CENTERS[N_BANDS - 1]));
    let n = unit(g.normal);
    let mat = absorber.index_of(&g.material);
    let freq = CENTERS.map(|fc| std::array::from_fn::<_, NS, _>(|j| {
        fc * 2.0_f64.powf((j as f64 + 0.5) / NS as f64 - 0.5)
    }));
    let mut field = [[(0.0_f64, 0.0_f64); NS]; N_BANDS];
    let mut first = f64::INFINITY;
    for (q, area) in pts {
        let vs = sub(q, src);
        let vr = sub(q, rcv);
        let (s, r) = (norm(vs), norm(vr));
        if s < 1e-9 || r < 1e-9 { continue }
        let ci = (dot(vs, n) / s).abs().min(1.0);
        let cr = (dot(vr, n) / r).abs().min(1.0);
        let theta = ci.acos();
        let emit_dir = unit(vs);
        let scale = 0.5 * (ci + cr) * area / (s * r * c);
        let time = (s + r) / c;
        first = first.min(time);
        if !dir.has_sub_bands() {
            // Fast hoisted 6-band path (1 lookup per point instead of 30; zero overhead on scalar JSON!)
            let em = dir.gain_complex(emit_dir, aim);
            for b in 0..N_BANDS {
                let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
                let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
                let refl_scale = scale * ((1.0 - alpha) * (1.0 - scat)).sqrt();
                let (dr, di) = (em[b].0 * refl_scale, em[b].1 * refl_scale);
                for (j, &f) in freq[b].iter().enumerate() {
                    let (sin, cos) = (2.0 * PI * f * time).sin_cos();
                    let (kr, ki) = (f * sin, f * cos);
                    field[b][j].0 += kr * dr - ki * di;
                    field[b][j].1 += kr * di + ki * dr;
                }
            }
        } else {
            let cell = dir.prepare_dir_cell(emit_dir, aim);
            for b in 0..N_BANDS {
                let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
                let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
                let refl_scale = scale * ((1.0 - alpha) * (1.0 - scat)).sqrt();
                for (j, &f) in freq[b].iter().enumerate() {
                    let (dr, di) = dir.sample_sub_band_cell(cell, b, f);
                    let (sin, cos) = (2.0 * PI * f * time).sin_cos();
                    let (kr, ki) = (refl_scale * f * sin, refl_scale * f * cos);
                    field[b][j].0 += kr * dr - ki * di;
                    field[b][j].1 += kr * di + ki * dr;
                }
            }
        }
    }
    let i = (first * fs).round() as usize;
    if i >= len { return None }
    let mut bands = vec![vec![0.0; len]; N_BANDS];
    for (ch, sub) in bands.iter_mut().zip(field) {
        let power = sub.iter().map(|(re, im)| re * re + im * im).sum::<f64>() / NS as f64;
        ch[i] = power.sqrt();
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

// ---------------------------------------------------------------------------
// General 3D Multi-Order Cascaded Kirchhoff Integral (`order >= 1`)
// ---------------------------------------------------------------------------

/// Exact n-point Gauss-Legendre quadrature nodes and weights on `[-1, 1]`.
pub fn gauss_legendre_1d(n: usize) -> Vec<(f64, f64)> {
    let n = n.max(1);
    let mut out = vec![(0.0_f64, 0.0_f64); n];
    let m = (n + 1) / 2;
    let nf = n as f64;
    for i in 0..m {
        let mut z = (PI * (i as f64 + 0.75) / (nf + 0.5)).cos();
        let mut pp = 1.0_f64;
        for _ in 0..32 {
            let mut p1 = 1.0_f64;
            let mut p2 = 0.0_f64;
            for j in 1..=n {
                let p3 = p2;
                p2 = p1;
                let jf = j as f64;
                p1 = ((2.0 * jf - 1.0) * z * p2 - (jf - 1.0) * p3) / jf;
            }
            pp = nf * (z * p1 - p2) / (z * z - 1.0);
            let dz = p1 / pp;
            z -= dz;
            if dz.abs() < 1e-15 { break }
        }
        let w = 2.0 / ((1.0 - z * z) * pp * pp);
        out[i] = (-z, w);
        out[n - 1 - i] = (z, w);
    }
    out
}

/// Local orthogonal frame `(e1, e2)` and bounding box `[lo1, hi1] x [lo2, hi2]` of `PlaneGroup`.
fn group_frame_bbox(mesh: &MeshData, g: &PlaneGroup) -> Option<([f64; 3], [f64; 3], [f64; 3], f64, f64, f64, f64)> {
    let n = unit(g.normal);
    let pick = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let e1 = unit(cross(n, pick));
    let e2 = cross(n, e1);
    let (mut lo1, mut hi1, mut lo2, mut hi2) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for &ti in &g.tris {
        for p in mesh.tri(ti as usize) {
            let a = dot(p, e1);
            let b = dot(p, e2);
            lo1 = lo1.min(a); hi1 = hi1.max(a);
            lo2 = lo2.min(b); hi2 = hi2.max(b);
        }
    }
    if !(lo1.is_finite() && lo2.is_finite()) { return None }
    Some((n, e1, e2, lo1, hi1, lo2, hi2))
}

/// 2D Gauss-Legendre quadrature nodes and weights on `PlaneGroup` `g`, filtered to interior triangles.
fn sample_points_gl(mesh: &MeshData, g: &PlaneGroup, n1: usize, n2: usize) -> Vec<([f64; 3], f64)> {
    let Some((n, e1, e2, lo1, hi1, lo2, hi2)) = group_frame_bbox(mesh, g) else { return Vec::new() };
    let q1 = gauss_legendre_1d(n1);
    let q2 = gauss_legendre_1d(n2);
    let h1 = 0.5 * (hi1 - lo1);
    let m1 = 0.5 * (hi1 + lo1);
    let h2 = 0.5 * (hi2 - lo2);
    let m2 = 0.5 * (hi2 + lo2);
    let mut out = Vec::with_capacity(n1 * n2);
    for &(x1, w1) in &q1 {
        let a = m1 + h1 * x1;
        let wa = h1 * w1;
        for &(x2, w2) in &q2 {
            let b = m2 + h2 * x2;
            let p = [e1[0] * a + e2[0] * b, e1[1] * a + e2[1] * b, e1[2] * a + e2[2] * b];
            let d = dot(n, p) - g.offset;
            let q = [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]];
            if inside(mesh, g, q, 1e-6) {
                out.push((q, wa * h2 * w2));
            }
        }
    }
    out
}

/// Compute centroid and half-extents of a `PlaneGroup` for Fresnel-slope adaptive sampling.
fn group_center_and_extents(mesh: &MeshData, g: &PlaneGroup) -> Option<([f64; 3], f64, f64)> {
    let (n, e1, e2, lo1, hi1, lo2, hi2) = group_frame_bbox(mesh, g)?;
    let m1 = 0.5 * (lo1 + hi1);
    let m2 = 0.5 * (lo2 + hi2);
    let p = [e1[0] * m1 + e2[0] * m2, e1[1] * m1 + e2[1] * m2, e1[2] * m1 + e2[2] * m2];
    let d = dot(n, p) - g.offset;
    let c = [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]];
    Some((c, 0.5 * (hi1 - lo1), 0.5 * (hi2 - lo2)))
}

/// Direction from `src` to the **actual first-hop point** of the specular chain.
///
/// Unfolds the receiver through the chain in reverse (reflect `rcv` across the last plate first,
/// then across the previous ones) and intersects the resulting straight `src → image_receiver`
/// path with the **first** plate. The geometric-optics fallback has to radiate along this
/// direction: for off-axis sources / tilted chains it differs from "towards plate 0's centroid" by
/// tens of degrees, which a directional source would weight wrongly.
///
/// Returns `None` for a degenerate (parallel / self-side) unfolding so callers can fall back.
fn first_hop_direction(
    groups: &[PlaneGroup], chain: &[(u32, f64)], src: [f64; 3], rcv: [f64; 3],
) -> Option<[f64; 3]> {
    if chain.is_empty() { return None }
    let mut img = rcv;
    for &(gi_u, _) in chain.iter().rev() {
        let g = &groups[gi_u as usize];
        let n = unit(g.normal);
        let d = dot(n, img) - g.offset;
        img = [img[0] - 2.0 * d * n[0], img[1] - 2.0 * d * n[1], img[2] - 2.0 * d * n[2]];
    }
    let g0 = &groups[chain[0].0 as usize];
    let n0 = unit(g0.normal);
    let den = dot(n0, sub(img, src));
    if den.abs() < 1e-12 { return None }
    let t = (g0.offset - dot(n0, src)) / den;
    if !(0.0..=1.0).contains(&t) { return None }
    let v = [
        t * (img[0] - src[0]),
        t * (img[1] - src[1]),
        t * (img[2] - src[2]),
    ];
    let l = norm(v);
    if l < 1e-12 { return None }
    Some([v[0] / l, v[1] / l, v[2] / l])
}

/// Fresnel-slope adaptive 1D Gauss-Legendre order along `(e1, e2)` for plate `g` at octave band `b`.
/// Returns `(n1_req, n2_req)` **uncapped** so callers can detect when a plate is so large relative
/// to wavelength (`max(n1_req, n2_req) > n_cap`) that geometric optics is already exact and
/// numerical quadrature at `n_cap` would suffer Nyquist aliasing.
fn adaptive_gl_orders_uncapped(
    mesh: &MeshData, g: &PlaneGroup, freq_hi_hz: f64, c: f64,
    prev_center: [f64; 3], prev_radius: f64,
    next_center: [f64; 3], next_radius: f64,
) -> (usize, usize) {
    let Some((n, e1, e2, lo1, hi1, lo2, hi2)) = group_frame_bbox(mesh, g) else { return (4, 4) };
    let lambda = (c / freq_hi_hz).max(1e-6);
    let w1 = (hi1 - lo1).max(1e-4);
    let w2 = (hi2 - lo2).max(1e-4);
    // Evaluate maximum tangential phase slope across the 4 corners of the bounding box.
    let mut s1_max = 0.0_f64;
    let mut s2_max = 0.0_f64;
    let mut d_prev_min = f64::INFINITY;
    let mut d_next_min = f64::INFINITY;
    for &a in &[lo1, hi1] {
        for &b in &[lo2, hi2] {
            let p = [e1[0] * a + e2[0] * b, e1[1] * a + e2[1] * b, e1[2] * a + e2[2] * b];
            let d = dot(n, p) - g.offset;
            let q = [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]];
            let vp = sub(q, prev_center);
            let vn = sub(q, next_center);
            let rp = norm(vp).max(1e-3);
            let rn = norm(vn).max(1e-3);
            d_prev_min = d_prev_min.min(rp);
            d_next_min = d_next_min.min(rn);
            let up = [vp[0] / rp, vp[1] / rp, vp[2] / rp];
            let un = [vn[0] / rn, vn[1] / rn, vn[2] / rn];
            s1_max = s1_max.max((dot(up, e1) + dot(un, e1)).abs());
            s2_max = s2_max.max((dot(up, e2) + dot(un, e2)).abs());
        }
    }
    let neighbor_ang = (prev_radius / d_prev_min.max(0.2)) + (next_radius / d_next_min.max(0.2));
    let slope1 = (s1_max + neighbor_ang).clamp(0.2, 2.0);
    let slope2 = (s2_max + neighbor_ang).clamp(0.2, 2.0);
    // ~3.0 Gauss-Legendre nodes per quadratic phase cycle across width W: N = ceil(1.5 * W * slope / lambda)
    // Cross-checked vs uniform λ/6 m=1 reference (< 0.1 dB) and N=28 multi-order reference (< 0.02 dB).
    let n1 = ((1.5 * w1 * slope1 / lambda).ceil() as usize).max(4);
    let n2 = ((1.5 * w2 * slope2 / lambda).ceil() as usize).max(4);
    (n1, n2)
}

/// Reuse sin/cos only for bit-identical distances. A dense prefix with few
/// repeats is typical of tilted plates, where the direct loop is cheaper.
/// Empty indices mean that distances are still in matrix order.
fn index_equal_distances(dist: &mut Vec<f64>) -> Vec<usize> {
    if dist.len() < 1024 {
        return Vec::new();
    }
    let mut ids = HashMap::new();
    let mut unique = Vec::new();
    let mut indices = Vec::new();
    for &r in dist.iter() {
        let index = ids.entry(r.to_bits()).or_insert_with(|| {
            unique.push(r);
            unique.len() - 1
        });
        indices.push(*index);
        if indices.len() == 1024 && unique.len() > 768 {
            return Vec::new();
        }
    }
    *dist = unique;
    indices
}

/// Distances may be indexed, but obliquity always stays in matrix order.
struct PairGeom {
    dist: Vec<f64>,
    phase_indices: Vec<usize>,
    obl_over_r: Vec<f64>,
}

/// Cache key for **one adaptive-order sampling of a plate**.
///
/// `(band, group)` alone is *not* a valid key: the Fresnel-slope order depends on the two
/// neighbours of that plate inside the chain (`n1 x n2` Gauss–Legendre nodes per band), so the
/// same plane group may legitimately need different orders in different chains — and even at two
/// positions of one chain (`A → B → A`). Keying without the orders let the first chain to touch a
/// plate decide the sampling of every later one (chain-order dependence): the next caller silently
/// reused a too-coarse grid (aliasing) or paid for one that was unnecessarily fine.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PlateSampleKey {
    band: usize,
    group: usize,
    n1: usize,
    n2: usize,
}

impl PlateSampleKey {
    fn new(band: usize, group: usize, n1: usize, n2: usize) -> Self {
        Self { band, group, n1, n2 }
    }

    /// Canonical side ordering (group first, then orders) for the symmetric pair tables.
    fn is_lower_side_of(&self, other: &Self) -> bool {
        (self.group, self.n1, self.n2) <= (other.group, other.n1, other.n2)
    }
}

/// Geometric pair-table key: band + the two *sampled* plates.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PairGeomKey {
    band: usize,
    lo: PlateSampleKey,
    hi: PlateSampleKey,
}

/// Complex propagator key: geometric table + sub-band index (frequency).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PairMatKey {
    band: usize,
    sub: usize,
    lo: PlateSampleKey,
    hi: PlateSampleKey,
}

/// Canonical `(lo, hi)` side order of a pair, so `(A, B)` and `(B, A)` hit the same table.
fn ordered_pair_sides(a: PlateSampleKey, b: PlateSampleKey) -> (PlateSampleKey, PlateSampleKey) {
    if a.is_lower_side_of(&b) { (a, b) } else { (b, a) }
}

/// Reusable cache for multi-order cascaded Kirchhoff chains within one `(mesh, c, ns)` evaluation.
/// Shares sampled plate nodes AND symmetric `(A <-> B)` complex propagator matrices across all chains!
///
/// Every entry is keyed by the **adaptive orders it was sampled with**, so results cannot depend on
/// the order in which chains are evaluated (see [`PlateSampleKey`]).
pub struct KaChainCache {
    // Only enabled inside one job with fixed source, aim and directivity.
    prefixes: Option<HashMap<(usize, Vec<(PlateSampleKey, u64)>), Vec<(f64, f64)>>>,
    shared_orders: HashMap<(usize, usize), (usize, usize)>,
    ns: usize,
    n_cap: usize,
    /// Sampled nodes `(q, weight)` per adaptive sampling key `(band, group, n1, n2)`.
    plates: HashMap<PlateSampleKey, Vec<([f64; 3], f64)>>,
    /// Symmetric geometric table per `(band, lo, hi)` sampling pair.
    pair_geom: HashMap<PairGeomKey, PairGeom>,
    /// Complex propagator `(+j k / 2pi) * sqrt(cos_out * cos_in) * exp(-j k d) / d`
    /// stored as flat `[re, im]` pairs for `(band, sub_idx, lo, hi)`, layout `[i_hi * n_lo + i_lo]`.
    pair_mat: HashMap<PairMatKey, Vec<(f64, f64)>>,
    pub n_pairs_built: usize,
}


#[allow(clippy::too_many_arguments)]
fn sample_orders(
    mesh: &MeshData, groups: &[PlaneGroup], chain: &[(u32, f64)], src: [f64; 3],
    rcv: [f64; 3], c: f64, b: usize, f_hi: f64, cap: usize,
    pos_keys: &mut Vec<PlateSampleKey>,
) -> Option<bool> {
    let m = chain.len();
    // Precompute plate centers/radii once for adaptive Gauss-Legendre sizing.
    let mut centers = Vec::with_capacity(m);
    let mut radii = Vec::with_capacity(m);
    for &(gi_u, _) in chain {
        let (ctr, hw1, hw2) = group_center_and_extents(mesh, &groups[gi_u as usize])?;
        centers.push(ctr);
        radii.push(hw1.max(hw2));
    }

    pos_keys.clear();
    for j in 0..m {
        let gi = chain[j].0 as usize;
        let (p_prev, r_prev) = if j == 0 { (src, 0.0) } else { (centers[j - 1], radii[j - 1]) };
        let (p_next, r_next) = if j + 1 == m { (rcv, 0.0) } else { (centers[j + 1], radii[j + 1]) };
        let (n1, n2) = adaptive_gl_orders_uncapped(mesh, &groups[gi], f_hi, c, p_prev, r_prev, p_next, r_next);
        if n1 > cap || n2 > cap {
            return Some(false);
        }
        pos_keys.push(PlateSampleKey::new(b, gi, n1, n2));
    }
    Some(true)
}

impl KaChainCache {
    // All chains in a job share the finest required grid for each plate and band.
    // Exclude bands that fall back to geometric optics before computing the maxima.
    fn plan_chain(&mut self, mesh: &MeshData, groups: &[PlaneGroup], chain: &[(u32, f64)],
                  src: [f64; 3], rcv: [f64; 3], c: f64) {
        let mut keys = Vec::with_capacity(chain.len());
        for b in 0..N_BANDS {
            let f_hi = *self.subband_freqs(b).last().unwrap();
            if sample_orders(mesh, groups, chain, src, rcv, c, b, f_hi, self.n_cap, &mut keys) != Some(true) {
                continue;
            }
            for k in &keys {
                let order = self.shared_orders.entry((b, k.group)).or_default();
                order.0 = order.0.max(k.n1);
                order.1 = order.1.max(k.n2);
            }
        }
    }

    pub fn new(ns: usize, n_cap: usize) -> Self {
        Self {
            ns: ns.max(1),
            n_cap: n_cap.max(4),
            prefixes: None,
            shared_orders: HashMap::new(),
            plates: HashMap::new(),
            pair_geom: HashMap::new(),
            pair_mat: HashMap::new(),
            n_pairs_built: 0,
        }
    }

    fn subband_freqs(&self, band: usize) -> Vec<f64> {
        let fc = CENTERS[band];
        if self.ns == 1 {
            vec![fc]
        } else {
            (0..self.ns)
                .map(|j| fc * 2.0_f64.powf((j as f64 + 0.5) / self.ns as f64 - 0.5))
                .collect()
        }
    }

    /// Ensure `key.group` is sampled at exactly the adaptive orders `key.n1 x key.n2`.
    ///
    /// The orders are part of the key (see [`PlateSampleKey`]): an earlier chain that only needed a
    /// coarser grid must never decide the sampling of a later chain that needs a finer one — and the
    /// same plate may appear at two positions of one chain with two different orders.
    /// Returns the number of sampled nodes (`0` = the group has no sampled point).
    fn ensure_plate(&mut self, mesh: &MeshData, groups: &[PlaneGroup], key: PlateSampleKey) -> usize {
        let g = &groups[key.group];
        self.plates
            .entry(key)
            .or_insert_with(|| sample_points_gl(mesh, g, key.n1, key.n2))
            .len()
    }

    /// Build the complex propagator for the sampling pair `(key.lo, key.hi)`.
    ///
    /// The key carries both plates' **sampling orders**: the propagator rows/columns are indexed by
    /// the actual nodes, so a table built from one sampling must never be reused by another.
    /// `(A, B)` and `(B, A)` canonicalize to the same table (`lo.group <= hi.group`).
    fn ensure_pair_mat(
        &mut self, groups: &[PlaneGroup], key: PairMatKey, freq_hz: f64, c: f64,
    ) {
        let (lo, hi) = ordered_pair_sides(key.lo, key.hi);
        let key = PairMatKey { band: key.band, sub: key.sub, lo, hi };
        let geom_key = PairGeomKey { band: key.band, lo, hi };
        if self.pair_mat.contains_key(&key) {
            return;
        }
        if !self.pair_geom.contains_key(&geom_key) {
            let pts_lo = &self.plates[&lo];
            let pts_hi = &self.plates[&hi];
            let n_lo_v = unit(groups[lo.group].normal);
            let n_hi_v = unit(groups[hi.group].normal);
            let n_lo = pts_lo.len();
            let n_hi = pts_hi.len();
            let mut dist = vec![0.0_f64; n_hi * n_lo];
            let mut obl_over_r = vec![0.0_f64; n_hi * n_lo];
            for (ih, &(qh, _)) in pts_hi.iter().enumerate() {
                let row = ih * n_lo;
                for (il, &(ql, _)) in pts_lo.iter().enumerate() {
                    let v = sub(qh, ql);
                    let r = norm(v);
                    if r < 1e-9 { continue }
                    let ci = (dot(v, n_lo_v) / r).abs().min(1.0);
                    let co = (dot(v, n_hi_v) / r).abs().min(1.0);
                    dist[row + il] = r;
                    obl_over_r[row + il] = (ci * co).sqrt() / r;
                }
            }
            let phase_indices = if self.ns > 1 {
                index_equal_distances(&mut dist)
            } else {
                Vec::new()
            };
            self.pair_geom.insert(geom_key, PairGeom { dist, phase_indices, obl_over_r });
            self.n_pairs_built += 1;
        }
        let pg = &self.pair_geom[&geom_key];
        let k = 2.0 * PI * freq_hz / c;
        let pref = k / (2.0 * PI);
        if !pg.phase_indices.is_empty() {
            let phases: Vec<_> = pg.dist.iter().map(|&r| (k * r).sin_cos()).collect();
            let mat = pg.phase_indices.iter().zip(&pg.obl_over_r).map(|(&i, &obr)| {
                let (sin, cos) = phases[i];
                let amp = pref * obr;
                (amp * sin, amp * cos)
            }).collect();
            self.pair_mat.insert(key, mat);
            return;
        }
        let mut mat = Vec::with_capacity(pg.dist.len());
        for (&r, &obr) in pg.dist.iter().zip(&pg.obl_over_r) {
            if r < 1e-9 {
                mat.push((0.0, 0.0));
            } else {
                let amp = pref * obr;
                let (sin, cos) = (k * r).sin_cos();
                // (+j) * exp(-j k r) = (+j) * (cos - j sin) = sin + j cos
                mat.push((amp * sin, amp * cos));
            }
        }
        self.pair_mat.insert(key, mat);
    }
}

/// Evaluate exact general 3D multi-order cascaded Kirchhoff complex field `field[band][sub]`
/// for reflection chain `chain = [(group_idx, specular_incidence_rad), ...]` (`order >= 1`).
///
/// Guarantees:
/// - Exact reciprocity under `src <-> rcv` + reversed `chain` (for omni source);
/// - Exact convergence to mirror `∏ R_j · exp(-j k d_total) / d_total` in the infinite-plate limit
///   for any order `m >= 1` and any oblique/tilted 3D plate orientation.
#[allow(clippy::too_many_arguments)]
pub fn plate_ka_chain_subbands(
    mesh: &MeshData, groups: &[PlaneGroup], chain: &[(u32, f64)],
    src: [f64; 3], rcv: [f64; 3], absorber: &Absorber, c: f64,
    dir: &rart_core::render::directivity::Directivity, aim: [f64; 3],
    cache: &mut KaChainCache,
) -> Option<[Vec<(f64, f64)>; N_BANDS]> {
    if chain.is_empty() || !c.is_finite() || c <= 0.0 { return None }
    let m = chain.len();
    let ns = cache.ns;

    // For single-bounce (m = 1) chains:
    // - Solid rectangular plates (fill >= 0.98) use fast O(N_gl^2) Gauss-Legendre (~0.3 ms) with
    //   automatic per-band GO mirror handoff when `max(n1, n2) > n_cap`.
    // - Non-rectangular / skewed / cutout / multi-island PlaneGroups (fill < 0.98):
    //   * Large architectural walls/floors/ceilings (`area > 12 m²`) whose Fresnel order exceeds `n_cap`
    //     for band `b` cleanly hand off to the exact phase-coherent geometric mirror (zero aliasing,
    //     eliminates 100k–500k uniform points on enclosed room walls);
    //   * Small finite reflectors & perforated canopies (`area <= 12 m²`, e.g., RS2/RS3/RS4) and
    //     low-frequency bands (`max(n1, n2) <= n_cap`) run exact per-band `λ/6` uniform KA with
    //     hoisted directivity lookup (zero gap-aliasing, 4–20x faster than global 4 kHz grid!).
    let mut out: [Vec<(f64, f64)>; N_BANDS] = std::array::from_fn(|_| vec![(0.0, 0.0); ns]);
    let mut uniform_band = [false; N_BANDS];
    if m == 1 {
        let (gi_u, theta_spec) = chain[0];
        let g = &groups[gi_u as usize];
        let use_uniform = if let Some((_, _, _, lo1, hi1, lo2, hi2)) = group_frame_bbox(mesh, g) {
            let bbox_area = ((hi1 - lo1) * (hi2 - lo2)).max(1e-9);
            (g.area / bbox_area) < 0.98
        } else {
            true
        };
        // Outside a finite plate there is no geometric mirror. Integrate only
        // the overflowing bands on the uniform grid, keeping GL for the rest.
        let sph_opt = specular_point(g, src, rcv);
        let sph_in = sph_opt.and_then(|p|
            rart_core::geom::early::point_in_group_tri(mesh, g, p, 1e-3)).is_some();
        if use_uniform || !sph_in {
            let n_v = unit(g.normal);
            let mat = absorber.index_of(&g.material);
            let has_sub = dir.has_sub_bands();

            let d_s_m = dot(g.normal, src) - g.offset;
            let img_m = [
                src[0] - 2.0 * d_s_m * g.normal[0],
                src[1] - 2.0 * d_s_m * g.normal[1],
                src[2] - 2.0 * d_s_m * g.normal[2],
            ];
            let d_tot_m = norm(sub(rcv, img_m)).max(1e-9);
            let launch_dir_m = sph_opt
                .map(|sph| unit(sub(sph, src)))
                .unwrap_or_else(|| unit(sub(rcv, img_m)));


            let mut any_hit = false;
            for b in 0..N_BANDS {
                let freqs = cache.subband_freqs(b);
                let f_hi = *freqs.last().unwrap_or(&CENTERS[b]);
                let (n1_req, n2_req) = adaptive_gl_orders_uncapped(mesh, g, f_hi, c, src, 0.0, rcv, 0.0);
                if !use_uniform && n1_req.max(n2_req) <= cache.n_cap { continue; }
                uniform_band[b] = true;
                // Large architectural surface in high-Fresnel regime: hand off cleanly to exact GO mirror.
                if g.area > 12.0 && (n1_req > cache.n_cap || n2_req > cache.n_cap) {
                    if sph_in {
                        any_hit = true;
                        let alpha = absorber.alpha_banded(mat, b, theta_spec).clamp(0.0, 1.0);
                        let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
                        let r_spec = ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt();
                        let amp_base = r_spec / d_tot_m;
                        for (si, &f) in freqs.iter().enumerate() {
                            let (dr, di) = dir.gain_complex_at_freq(launch_dir_m, aim, b, f);
                            let (sin, cos) = (2.0 * PI * f * d_tot_m / c).sin_cos();
                            let (er, ei) = (amp_base * cos, -amp_base * sin);
                            out[b][si] = (er * dr - ei * di, er * di + ei * dr);
                        }
                    }
                    continue;
                }
                // Exact Nyquist-safe λ/6 uniform KA for band `b` (`h_b = c / (6 * f_hi)`).
                let pts = sample_points(mesh, g, c / (6.0 * f_hi));
                if pts.is_empty() { continue }
                any_hit = true;
                for &(q, area) in &pts {
                    let vs = sub(q, src);
                    let vr = sub(q, rcv);
                    let (s, r) = (norm(vs), norm(vr));
                    if s < 1e-9 || r < 1e-9 { continue }
                    let ci = (dot(vs, n_v) / s).abs().min(1.0);
                    let cr = (dot(vr, n_v) / r).abs().min(1.0);
                    let theta = ci.acos();
                    let emit_dir = [vs[0] / s, vs[1] / s, vs[2] / s];
                    let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
                    let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
                    let refl_scale = 0.5 * (ci + cr) * area / (s * r * c) * ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt();
                    let time = (s + r) / c;
                    if !has_sub {
                        let (dr, di) = dir.gain_complex(emit_dir, aim)[b];
                        let (dr, di) = (dr * refl_scale, di * refl_scale);
                        for (si, &f) in freqs.iter().enumerate() {
                            let (sin, cos) = (2.0 * PI * f * time).sin_cos();
                            let (kr, ki) = (f * sin, f * cos);
                            out[b][si].0 += kr * dr - ki * di;
                            out[b][si].1 += kr * di + ki * dr;
                        }
                    } else {
                        let cell = dir.prepare_dir_cell(emit_dir, aim);
                        for (si, &f) in freqs.iter().enumerate() {
                            let (dr, di) = dir.sample_sub_band_cell(cell, b, f);
                            let (sin, cos) = (2.0 * PI * f * time).sin_cos();
                            let (kr, ki) = (refl_scale * f * sin, refl_scale * f * cos);
                            out[b][si].0 += kr * dr - ki * di;
                            out[b][si].1 += kr * di + ki * dr;
                        }
                    }
                }
            }
            if use_uniform { return any_hit.then_some(out); }
        }
    }

    // Optional separable 1D x 1D Fresnel fast path for aligned parallel solid rectangular chains (m >= 2)
    // in the paraxial regime (separation >= 2.5 * max_half_extent), enabled when `OMNI_KA_SEPARABLE=1`.
    // Reduces O(N^4) per hop to O(2 * N^2) (~30-40x speedup on parallel plates like RS3!).
    if m >= 2 && std::env::var("OMNI_KA_SEPARABLE").ok().as_deref() == Some("1") {
        if let Some(sep_out) = try_separable_parallel_rect_chain(mesh, groups, chain, src, rcv, absorber, c, dir, aim, cache) {
            return Some(sep_out);
        }
    }

    // Per-bounce specular reflection magnitude (symmetric under src <-> rcv!).
    let mut bounce_refl = vec![[1.0_f64; N_BANDS]; m];
    for (j, &(gi_u, theta)) in chain.iter().enumerate() {
        let mat = absorber.index_of(&groups[gi_u as usize].material);
        for b in 0..N_BANDS {
            let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
            let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
            bounce_refl[j][b] = ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt();
        }
    }


    // Adaptive sampling key **per chain position** (not per group): the required order of a plate
    // depends on its two neighbours, so `A → B → A` needs two different samplings of `A`, and two
    // chains through `A` with different neighbours need different ones too.
    let mut pos_keys: Vec<PlateSampleKey> = Vec::with_capacity(m);

    for b in 0..N_BANDS {
        if uniform_band[b] { continue; }
        let freqs = cache.subband_freqs(b);
        let f_hi = *freqs.last().unwrap_or(&CENTERS[b]);

        // Size the quadrature of every plate in this chain for band `b` without aliasing.
        // If any plate is so large relative to wavelength that `max(n1, n2) > n_cap` (> ~15 Fresnel cycles),
        // hand off cleanly for band `b` to the exact phase-coherent geometric mirror limit (zero aliasing!).
        let exceeds_cap = !sample_orders(mesh, groups, chain, src, rcv, c, b, f_hi,
            cache.n_cap, &mut pos_keys)?;
        if m > 1 {
            for key in &mut pos_keys {
                if let Some(&(x, y)) = cache.shared_orders.get(&(b, key.group)) {
                    key.n1 = key.n1.max(x);
                    key.n2 = key.n2.max(y);
                }
            }
        }
        if exceeds_cap {
            // Exact geometric-optics mirror fallback for this band (exact in the large-plate / high-Fresnel limit).
            let mut img = src;
            for &(gi_u, _) in chain {
                let g = &groups[gi_u as usize];
                let d_s = dot(g.normal, img) - g.offset;
                img = [img[0] - 2.0 * d_s * g.normal[0], img[1] - 2.0 * d_s * g.normal[1], img[2] - 2.0 * d_s * g.normal[2]];
            }
            let d_tot = norm(sub(rcv, img)).max(1e-9);
            let r_prod: f64 = bounce_refl.iter().map(|br| br[b]).product();
            // Radiate along the **real first hop** of the specular chain, not towards plate 0's
            // centroid: with an off-axis source the two directions differ by tens of degrees.
            let launch_dir = match first_hop_direction(groups, chain, src, rcv) {
                Some(direction) => direction,
                None => unit(sub(group_center_and_extents(mesh, &groups[chain[0].0 as usize])?.0, src)),
            };
            let amp_base = r_prod / d_tot;
            for (si, &f) in freqs.iter().enumerate() {
                let (dr, di) = dir.gain_complex_at_freq(launch_dir, aim, b, f);
                let (sin, cos) = (2.0 * PI * f * d_tot / c).sin_cos();
                let (er, ei) = (amp_base * cos, -amp_base * sin);
                out[b][si] = (er * dr - ei * di, er * di + ei * dr);
            }
            continue;
        }
        for &pk in &pos_keys {
            if cache.ensure_plate(mesh, groups, pk) == 0 { return None }
        }
        let key0 = pos_keys[0];
        let keym = pos_keys[m - 1];

        // Precompute source -> plate 0 geometry + directivity cell ONCE per point!
        let g0 = chain[0].0 as usize;
        let n0_v = unit(groups[g0].normal);
        let pts0 = &cache.plates[&key0];
        let mut r0_vec = Vec::with_capacity(pts0.len());
        let mut a0_vec = Vec::with_capacity(pts0.len());
        let mut cell0_vec = Vec::with_capacity(pts0.len());
        let mut em6_vec = Vec::with_capacity(pts0.len());
        let has_sub = dir.has_sub_bands();
        for &(q0, _) in pts0 {
            let v0 = sub(q0, src);
            let r0 = norm(v0);
            if r0 < 1e-9 {
                r0_vec.push(0.0);
                a0_vec.push(0.0);
                cell0_vec.push((0, 0, 0.0, 0, 0, 0.0));
                em6_vec.push((0.0, 0.0));
            } else {
                let ci0 = (dot(v0, n0_v) / r0).abs().min(1.0);
                let d_unit = [v0[0] / r0, v0[1] / r0, v0[2] / r0];
                r0_vec.push(r0);
                a0_vec.push(ci0.sqrt() / r0);
                if has_sub {
                    cell0_vec.push(dir.prepare_dir_cell(d_unit, aim));
                } else {
                    em6_vec.push(dir.gain_complex(d_unit, aim)[b]);
                }
            }
        }

        // Precompute plate (m-1) -> receiver geometry (reused across all subbands!).
        let gm = chain[m - 1].0 as usize;
        let nm_v = unit(groups[gm].normal);
        let ptsm = &cache.plates[&keym];
        let mut rm_vec = Vec::with_capacity(ptsm.len());
        let mut am_vec = Vec::with_capacity(ptsm.len());
        for &(qm, wm) in ptsm {
            let vm = sub(rcv, qm);
            let rm = norm(vm);
            if rm < 1e-9 {
                rm_vec.push(0.0);
                am_vec.push(0.0);
            } else {
                let com = (dot(vm, nm_v) / rm).abs().min(1.0);
                rm_vec.push(rm);
                am_vec.push(bounce_refl[m - 1][b] * com.sqrt() * wm / rm);
            }
        }

        for (si, &f) in freqs.iter().enumerate() {
            let k = 2.0 * PI * f / c;
            // Step 0: u = a0 * D_complex(dir0, f) * exp(-j k r0)
            let mut u: Vec<(f64, f64)> = (0..r0_vec.len()).map(|idx| {
                let a = a0_vec[idx];
                if a == 0.0 { (0.0, 0.0) } else {
                    let (dr, di) = if has_sub {
                        dir.sample_sub_band_cell(cell0_vec[idx], b, f)
                    } else {
                        em6_vec[idx]
                    };
                    let (sin, cos) = (k * r0_vec[idx]).sin_cos();
                    let (er, ei) = (a * cos, -a * sin);
                    (er * dr - ei * di, er * di + ei * dr)
                }
            }).collect();

            // Step 1..m-1: propagate plate j -> plate j+1 using cached symmetric T_{g_lo <-> g_hi}
            for j in 0..(m - 1) {
                // Per-position samplings: a chain may revisit a group (`A → B → A`) with different orders.
                let ka = pos_keys[j];
                let kb = pos_keys[j + 1];
                let (lo, hi) = ordered_pair_sides(ka, kb);
                let mkey = PairMatKey { band: b, sub: si, lo, hi };
                // Incident field excludes the destination reflection.
                let prefix = cache.prefixes.as_ref().map(|_| (si, pos_keys[..=j + 1].iter()
                    .enumerate().map(|(i, &key)| (key, if i <= j { bounce_refl[i][b].to_bits() } else { 0 }))
                    .collect::<Vec<_>>()));
                if let (Some(key), Some(map)) = (&prefix, &cache.prefixes) {
                    if let Some(field) = map.get(key) {
                        u.clone_from(field);
                        continue;
                    }
                }
                cache.ensure_pair_mat(groups, mkey, f, c);
                let refl_j = bounce_refl[j][b];
                let pts_a = &cache.plates[&ka];
                let n_a = pts_a.len();
                let n_b = cache.plates[&kb].len();
                // Scale input u by R_j * w_a
                let u_w: Vec<(f64, f64)> = u.iter().zip(pts_a).map(|(&(ur, ui), &(_, wa))| {
                    let s = refl_j * wa;
                    (ur * s, ui * s)
                }).collect();
                let mat = &cache.pair_mat[&mkey];
                let mut u_next = vec![(0.0_f64, 0.0_f64); n_b];
                if ka.is_lower_side_of(&kb) {
                    // Forward layout: mat[ib * n_a + ia]
                    for ib in 0..n_b {
                        let row = ib * n_a;
                        let (mut sr, mut si_acc) = (0.0_f64, 0.0_f64);
                        for ia in 0..n_a {
                            let (mr, mi) = mat[row + ia];
                            let (xr, xi) = u_w[ia];
                            sr += mr * xr - mi * xi;
                            si_acc += mr * xi + mi * xr;
                        }
                        u_next[ib] = (sr, si_acc);
                    }
                } else {
                    // Exact transpose layout: T_{gb->ga} = T_{ga->gb}^T -> mat[ia * n_b + ib]
                    for ia in 0..n_a {
                        let row = ia * n_b;
                        let (xr, xi) = u_w[ia];
                        for ib in 0..n_b {
                            let (mr, mi) = mat[row + ib];
                            u_next[ib].0 += mr * xr - mi * xi;
                            u_next[ib].1 += mr * xi + mi * xr;
                        }
                    }
                }
                if let (Some(key), Some(map)) = (prefix, &mut cache.prefixes) {
                    if map.len() < 512 && n_b <= 1024 {
                        map.insert(key, u_next.clone());
                    }
                }
                u = u_next;
            }

            // Final step: plate m-1 -> receiver
            let pref = k / (2.0 * PI);
            let (mut acc_r, mut acc_i) = (0.0_f64, 0.0_f64);
            for ((&(ur, ui), &rm), &am) in u.iter().zip(&rm_vec).zip(&am_vec) {
                if am == 0.0 { continue }
                let (sin, cos) = (k * rm).sin_cos();
                // (+j k / 2pi) * exp(-j k rm) * am = (pref * am) * (sin + j cos)
                let scale = pref * am;
                let (lr, li) = (scale * sin, scale * cos);
                acc_r += lr * ur - li * ui;
                acc_i += lr * ui + li * ur;
            }
            out[b][si] = (acc_r, acc_i);
        }
    }
    Some(out)
}

/// Separable 1D x 1D Gauss-Legendre Fresnel propagator for aligned parallel solid rectangular chains (`m >= 2`).
/// Returns `None` if plates are tilted, non-rectangular (`fill < 0.98`), or outside the paraxial regime,
/// cleanly falling back to the general 3D non-paraxial propagator.
#[allow(clippy::too_many_arguments)]
fn try_separable_parallel_rect_chain(
    mesh: &MeshData, groups: &[PlaneGroup], chain: &[(u32, f64)],
    src: [f64; 3], rcv: [f64; 3], absorber: &Absorber, c: f64,
    dir: &rart_core::render::directivity::Directivity, aim: [f64; 3],
    cache: &KaChainCache,
) -> Option<[Vec<(f64, f64)>; N_BANDS]> {
    let m = chain.len();
    let g0 = &groups[chain[0].0 as usize];
    let n0 = unit(g0.normal);
    let pick = if n0[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let e1 = unit(cross(n0, pick));
    let e2 = cross(n0, e1);

    // Verify all plates are parallel solid rectangles and extract (x_plane, lo1, hi1, lo2, hi2) in shared (n0, e1, e2) frame.
    let mut rects: Vec<(f64, f64, f64, f64, f64)> = Vec::with_capacity(m);
    let mut max_hw = 0.0_f64;
    for &(gi_u, _) in chain {
        let g = &groups[gi_u as usize];
        let ng = unit(g.normal);
        if dot(ng, n0).abs() < 0.9999 { return None }
        let (mut lo1, mut hi1, mut lo2, mut hi2) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        let mut x_acc = 0.0_f64;
        let mut v_cnt = 0usize;
        for &ti in &g.tris {
            for p in mesh.tri(ti as usize) {
                let a = dot(p, e1); let b = dot(p, e2);
                lo1 = lo1.min(a); hi1 = hi1.max(a);
                lo2 = lo2.min(b); hi2 = hi2.max(b);
                x_acc += dot(p, n0);
                v_cnt += 1;
            }
        }
        if v_cnt == 0 || !lo1.is_finite() { return None }
        let bbox_area = (hi1 - lo1) * (hi2 - lo2);
        if bbox_area < 1e-9 || (g.area / bbox_area) < 0.98 { return None }
        max_hw = max_hw.max(0.5 * (hi1 - lo1)).max(0.5 * (hi2 - lo2));
        rects.push((x_acc / v_cnt as f64, lo1, hi1, lo2, hi2));
    }

    // Check paraxial regime on every leg: axial distance >= 2.0 * max_hw and near-normal lateral offset.
    let (xs, s1, s2) = (dot(src, n0), dot(src, e1), dot(src, e2));
    let (xr, r1, r2) = (dot(rcv, n0), dot(rcv, e1), dot(rcv, e2));
    let d_first = (rects[0].0 - xs).abs();
    let d_last = (xr - rects[m - 1].0).abs();
    if d_first < 2.0 * max_hw || d_last < 2.0 * max_hw { return None }
    let c0_1 = 0.5 * (rects[0].1 + rects[0].2);
    let c0_2 = 0.5 * (rects[0].3 + rects[0].4);
    if (s1 - c0_1).hypot(s2 - c0_2) > 0.35 * d_first { return None }
    let cm_1 = 0.5 * (rects[m - 1].1 + rects[m - 1].2);
    let cm_2 = 0.5 * (rects[m - 1].3 + rects[m - 1].4);
    if (r1 - cm_1).hypot(r2 - cm_2) > 0.35 * d_last { return None }

    let mut d_hops = Vec::with_capacity(m - 1);
    let mut d_axial_total = d_first + d_last;
    for j in 0..(m - 1) {
        let dh = (rects[j + 1].0 - rects[j].0).abs();
        if dh < 2.0 * max_hw { return None }
        let ca1 = 0.5 * (rects[j].1 + rects[j].2);
        let ca2 = 0.5 * (rects[j].3 + rects[j].4);
        let cb1 = 0.5 * (rects[j + 1].1 + rects[j + 1].2);
        let cb2 = 0.5 * (rects[j + 1].3 + rects[j + 1].4);
        if (cb1 - ca1).hypot(cb2 - ca2) > 0.35 * dh { return None }
        d_hops.push(dh);
        d_axial_total += dh;
    }

    // Specular emission direction for complex directivity (plate 0 center relative to src)
    let p0_ctr = [
        n0[0] * rects[0].0 + e1[0] * c0_1 + e2[0] * c0_2,
        n0[1] * rects[0].0 + e1[1] * c0_1 + e2[1] * c0_2,
        n0[2] * rects[0].0 + e1[2] * c0_1 + e2[2] * c0_2,
    ];
    let emit_dir = unit(sub(p0_ctr, src));

    // Per-bounce specular reflection magnitude product
    let mut r_prod = [1.0_f64; N_BANDS];
    for &(gi_u, theta) in chain {
        let mat = absorber.index_of(&groups[gi_u as usize].material);
        for b in 0..N_BANDS {
            let alpha = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
            let scat = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
            r_prod[b] *= ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt();
        }
    }

    // Helper: exact 1D cascaded Gauss-Legendre Fresnel propagation along one axis.
    let prop_1d = |k: f64, s_coord: f64, r_coord: f64, bounds: &[(f64, f64)], n1d: usize| -> (f64, f64) {
        let gl = gauss_legendre_1d(n1d);
        let nodes = |lo: f64, hi: f64| -> Vec<(f64, f64)> {
            let h = 0.5 * (hi - lo);
            let mid = 0.5 * (hi + lo);
            gl.iter().map(|&(x, w)| (mid + h * x, h * w)).collect()
        };
        let p0 = nodes(bounds[0].0, bounds[0].1);
        let inv_sd0 = 1.0 / d_first.sqrt();
        let mut u: Vec<(f64, f64)> = p0.iter().map(|&(y, _)| {
            let ph = 0.5 * k * (y - s_coord).powi(2) / d_first;
            let (sin, cos) = ph.sin_cos();
            (inv_sd0 * cos, -inv_sd0 * sin)
        }).collect();
        let mut prev_nodes = p0;
        let c45 = std::f64::consts::FRAC_1_SQRT_2; // cos(pi/4) = sin(pi/4)
        for j in 0..(m - 1) {
            let dh = d_hops[j];
            let next_nodes = nodes(bounds[j + 1].0, bounds[j + 1].1);
            let pref = (k / (2.0 * PI * dh)).sqrt();
            let mut u_next = vec![(0.0_f64, 0.0_f64); n1d];
            for (ib, &(yb, _)) in next_nodes.iter().enumerate() {
                let (mut sr, mut si) = (0.0_f64, 0.0_f64);
                for (ia, &(ya, wa)) in prev_nodes.iter().enumerate() {
                    let ph = 0.5 * k * (yb - ya).powi(2) / dh;
                    // e^{+j pi/4} * e^{-j ph} = cos(pi/4 - ph) + j sin(pi/4 - ph)
                    let (s, c) = ph.sin_cos();
                    let kr = pref * wa * (c45 * c + c45 * s);
                    let ki = pref * wa * (c45 * c - c45 * s);
                    let (xr, xi) = u[ia];
                    sr += kr * xr - ki * xi;
                    si += kr * xi + ki * xr;
                }
                u_next[ib] = (sr, si);
            }
            u = u_next;
            prev_nodes = next_nodes;
        }
        // Final leg to receiver
        let pref_r = (k / (2.0 * PI * d_last)).sqrt();
        let (mut ar, mut ai) = (0.0_f64, 0.0_f64);
        for (ia, &(ya, wa)) in prev_nodes.iter().enumerate() {
            let ph = 0.5 * k * (r_coord - ya).powi(2) / d_last;
            let (s, c) = ph.sin_cos();
            let kr = pref_r * wa * (c45 * c + c45 * s);
            let ki = pref_r * wa * (c45 * c - c45 * s);
            let (xr, xi) = u[ia];
            ar += kr * xr - ki * xi;
            ai += kr * xi + ki * xr;
        }
        (ar, ai)
    };

    let b1: Vec<(f64, f64)> = rects.iter().map(|r| (r.1, r.2)).collect();
    let b2: Vec<(f64, f64)> = rects.iter().map(|r| (r.3, r.4)).collect();
    let ns = cache.ns;
    let mut out: [Vec<(f64, f64)>; N_BANDS] = std::array::from_fn(|_| vec![(0.0, 0.0); ns]);

    for b in 0..N_BANDS {
        let freqs = cache.subband_freqs(b);
        let f_hi = *freqs.last().unwrap_or(&CENTERS[b]);
        let lambda = (c / f_hi).max(1e-6);
        let d_min = d_first.min(d_last).min(d_hops.iter().copied().fold(f64::INFINITY, f64::min));
        // 1D is O(N^2) so we can afford generous N up to 40 in < 0.1 ms!
        let n1d = ((3.0 * (2.0 * max_hw).powi(2) / (lambda * d_min)).ceil() as usize).clamp(8, 40);
        let scale = r_prod[b];
        for (si, &f) in freqs.iter().enumerate() {
            let k = 2.0 * PI * f / c;
            let (u1r, u1i) = prop_1d(k, s1, r1, &b1, n1d);
            let (u2r, u2i) = prop_1d(k, s2, r2, &b2, n1d);
            let (dr, di) = dir.gain_complex_at_freq(emit_dir, aim, b, f);
            // 2D field = u1 * u2 * exp(-j k d_axial_total) * D_complex(emit_dir, f) * r_prod
            let (pr, pi) = (u1r * u2r - u1i * u2i, u1r * u2i + u1i * u2r);
            let (s_ax, c_ax) = (k * d_axial_total).sin_cos();
            let (ar, ai) = (scale * (pr * c_ax + pi * s_ax), scale * (pi * c_ax - pr * s_ax));
            out[b][si] = (ar * dr - ai * di, ar * di + ai * dr);
        }
    }
    Some(out)
}

/// Timing & coverage summary for [`simulate_dir_order_multi_ka`].
#[derive(Debug, Clone)]
pub struct MultiKaStats {
    pub n_ka_chains: usize,
    pub n_geom_taps: usize,
    pub n_pairs_cached: usize,
    pub ka_ms: f64,
    pub n_clusters: usize,
}

/// Analytical shortest path delay `(min_{q in g} |q - src| + |rcv - q|) / c` on `PlaneGroup` `g`.
/// Avoids building a 1.4 cm uniform mesh grid (`sample_points`) just to find the first arrival time!
fn min_path_delay_on_group(
    mesh: &MeshData, g: &PlaneGroup, src: [f64; 3], rcv: [f64; 3],
    sph: [f64; 3], is_in: bool, c: f64,
) -> f64 {
    if is_in {
        return (norm(sub(sph, src)) + norm(sub(rcv, sph))) / c;
    }
    let mut best_len = f64::INFINITY;
    for &ti in &g.tris {
        let t = mesh.tri(ti as usize);
        for k in 0..3 {
            let a = t[k];
            let b = t[(k + 1) % 3];
            best_len = best_len.min(norm(sub(a, src)) + norm(sub(rcv, a)));
            let ab = sub(b, a);
            let d2 = dot(ab, ab);
            if d2 > 1e-18 {
                let u = (dot(sub(sph, a), ab) / d2).clamp(0.0, 1.0);
                let q = [a[0] + u * ab[0], a[1] + u * ab[1], a[2] + u * ab[2]];
                best_len = best_len.min(norm(sub(q, src)) + norm(sub(rcv, q)));
            }
        }
    }
    if best_len.is_finite() { best_len / c } else { f64::INFINITY }
}

/// Full multi-order reflection simulation replacing finite-plate chains (`order 1..=order`, all plates `area <= 900 m²`)
/// with the general 3D cascaded Kirchhoff integral [`plate_ka_chain_subbands`].
///
/// When `ka_margin_m` is `Some(margin)`, also includes 1st-order finite-plate candidates whose infinite-plane
/// specular point falls outside the plate within `margin` (unifying RS2/RS4 grazing/off-plate KA with RS3 multi-order KA).
/// Degenerate chains arriving within `cluster_win_s` (default `0.5 ms`) are combined coherently in complex
/// subband space (or incoherently if `OMNI_KA_CHAIN_SUM=incoherent`), preserving exact cross-group phase!
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_order_multi_ka(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &rart_core::render::directivity::Directivity, aim: [f64; 3],
    order: u8, node_budget: usize, c: f64, ka_margin_m: Option<f64>,
) -> (crate::omni::OmniIr, MultiKaStats) {
    let accel = crate::omni::SceneAccel::new(mesh, false);
    simulate_dir_order_multi_ka_with(
        mesh, &accel, absorber, src, rcv, fs, duration_s, dir, aim, order, node_budget, c, ka_margin_m,
    )
}

/// Same as [`simulate_dir_order_multi_ka`], reusing precomputed [`crate::omni::SceneAccel`].
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_order_multi_ka_with(
    mesh: &MeshData, accel: &crate::omni::SceneAccel<'_>,
    absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &rart_core::render::directivity::Directivity, aim: [f64; 3],
    order: u8, node_budget: usize, c: f64, ka_margin_m: Option<f64>,
) -> (crate::omni::OmniIr, MultiKaStats) {
    use rart_core::geom::early::{self, EarlyOpts};
    assert!(c.is_finite() && c > 0.0);

    let ns: usize = std::env::var("OMNI_KA_SUBBANDS").ok().and_then(|v| v.parse().ok()).unwrap_or(5).clamp(1, 31);
    let n_cap: usize = std::env::var("OMNI_KA_NCAP").ok().and_then(|v| v.parse().ok()).unwrap_or(24).clamp(6, 48);
    let incoherent = std::env::var("OMNI_KA_CHAIN_SUM").ok().as_deref() == Some("incoherent");
    let cluster_win_s: f64 = std::env::var("OMNI_KA_CLUSTER_MS").ok()
        .and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.5) * 1e-3;

    let groups = &accel.groups;
    let opts = EarlyOpts { c, tau_max: duration_s, tol: 1e-3 };
    let occ = &accel.occ;
    let is = early::image_sources(occ, mesh, groups, src, rcv, &opts, order.max(1),
                                  if node_budget == 0 { 200_000 } else { node_budget });

    let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0_f64; n]; N_BANDS];
    let splat_tap = |bands: &mut [Vec<f64>], delay_s: f64, gain: [f64; N_BANDS]| {
        let pos = delay_s * fs;
        if pos < 0.0 || pos >= (n.saturating_sub(1)) as f64 { return }
        let i0 = pos.floor() as usize;
        let frac = pos - i0 as f64;
        for b in 0..N_BANDS {
            bands[b][i0] += gain[b] * (1.0 - frac);
            if i0 + 1 < n { bands[b][i0 + 1] += gain[b] * frac; }
        }
    };

    // Direct arrival
    let d_vec = sub(rcv, src);
    let r_dir = norm(d_vec);
    let dly_dir = r_dir / c;
    let g_dir = dir.gain(unit(d_vec), aim);
    if !occ.blocked_ray(src, unit(d_vec), 1e-9, r_dir - 1e-3, None) {
        splat_tap(&mut bands, dly_dir, g_dir.map(|v| v / r_dir.max(1e-6)));
    }

    // Partition valid specular taps into finite-plate KA chains vs large-surface geometric taps.
    let t_ka0 = std::time::Instant::now();
    let mut cache = KaChainCache::new(ns, n_cap);
    if order > 1 {
        if order >= 3 { cache.prefixes = Some(HashMap::new()); }
        for t in &is.taps {
            if t.path.len() > 1 && t.path.iter().all(|&(i, _)| groups[i as usize].area <= 900.0) {
                cache.plan_chain(mesh, groups, &t.path, src, rcv, c);
            }
        }
    }
    let mut ka_items: Vec<(f64, [Vec<(f64, f64)>; N_BANDS])> = Vec::new();
    let mut n_geom = 0usize;
    let mut seen_ord1: std::collections::HashSet<usize> = std::collections::HashSet::new();

    for t in &is.taps {
        if t.path.len() == 1 { seen_ord1.insert(t.path[0].0 as usize); }
        let all_finite = !t.path.is_empty() && t.path.iter().all(|&(gi, _)| groups[gi as usize].area <= 900.0);
        if all_finite {
            if let Some(fields) = plate_ka_chain_subbands(mesh, groups, &t.path, src, rcv, absorber, c, dir, aim, &mut cache) {
                ka_items.push((t.delay, fields));
                continue;
            }
        }
        // Fallback for infinite/large planes (> 900 m²)
        let spec = if t.path.len() > 1 { absorber.specular_path(&t.path, groups) } else { absorber.reflect(t).specular };
        let g_emit = dir.gain(unit(sub(t.point, src)), aim);
        let gain = std::array::from_fn(|b| spec[b] * t.image_gain * g_emit[b]);
        splat_tap(&mut bands, t.delay, gain);
        n_geom += 1;
    }

    // Optional 1st-order grazing/off-plate KA candidates (e.g., RS4 offCenter panel gaps, RS2 boundary).
    if let Some(margin) = ka_margin_m {
        let policies = early::plane_group_side_policies(occ, mesh, groups, src);
        for (gi, g) in groups.iter().enumerate() {
            if seen_ord1.contains(&gi) || g.area > 900.0 { continue }
            let Some(sph) = specular_point(g, src, rcv) else { continue };
            let is_in = early::point_in_group_tri(mesh, g, sph, 1e-3).is_some();
            if !is_in && crate::omni::distance_to_group(mesh, g, sph) > margin { continue }
            let ds = dot(g.normal, src) - g.offset;
            if policies[gi].rejects_signed_dist(ds) { continue }
            let d_s = norm(sub(sph, src));
            let d_r = norm(sub(rcv, sph));
            if d_s < 1e-9 || d_r < 1e-9 { continue }
            if occ.blocked_ray(src, unit(sub(sph, src)), 1e-9, d_s - 1e-3, None)
                || occ.blocked_ray(sph, unit(sub(rcv, sph)), 1e-9, d_r - 1e-3, None) { continue }
            let n_v = unit(g.normal);
            let cos_i = (dot(sub(sph, src), n_v) / d_s).abs().min(1.0);
            let theta = cos_i.acos();
            let delay = min_path_delay_on_group(mesh, g, src, rcv, sph, is_in, c);
            if !delay.is_finite() { continue }
            if let Some(fields) = plate_ka_chain_subbands(mesh, groups, &[(gi as u32, theta)], src, rcv, absorber, c, dir, aim, &mut cache) {
                ka_items.push((delay, fields));
            }
        }
    }

    // Sort KA chains by arrival delay and group degenerate arrivals (e.g., 10 m A+B, 30 m ABA+BAB).
    ka_items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut n_clusters = 0usize;
    let mut i = 0usize;
    while i < ka_items.len() {
        let t_start = ka_items[i].0;
        let mut j = i + 1;
        while j < ka_items.len() && (ka_items[j].0 - t_start) <= cluster_win_s {
            j += 1;
        }
        // Representative delay: first (shortest) arrival in the cluster
        let t_rep = ka_items[i].0;
        let mut gain = [0.0_f64; N_BANDS];
        for b in 0..N_BANDS {
            if incoherent {
                let mut p_sum = 0.0_f64;
                for item in &ka_items[i..j] {
                    let p_chain: f64 = item.1[b].iter().map(|(re, im)| re * re + im * im).sum::<f64>() / ns as f64;
                    p_sum += p_chain;
                }
                gain[b] = p_sum.sqrt();
            } else {
                let mut p_coh = 0.0_f64;
                for si in 0..ns {
                    let (mut sr, mut si_acc) = (0.0_f64, 0.0_f64);
                    for item in &ka_items[i..j] {
                        sr += item.1[b][si].0;
                        si_acc += item.1[b][si].1;
                    }
                    p_coh += sr * sr + si_acc * si_acc;
                }
                gain[b] = (p_coh / ns as f64).sqrt();
            }
        }
        splat_tap(&mut bands, t_rep, gain);
        n_clusters += 1;
        i = j;
    }

    let ka_ms = t_ka0.elapsed().as_secs_f64() * 1e3;
    let stats = MultiKaStats {
        n_ka_chains: ka_items.len(),
        n_geom_taps: n_geom,
        n_pairs_cached: cache.n_pairs_built,
        ka_ms,
        n_clusters,
    };
    let ir = crate::omni::OmniIr {
        fs, bands, n_early: is.taps.len(), direct_s: dly_dir,
        n_diffr: 0, nodes: is.nodes, truncated: is.truncated,
    };
    (ir, stats)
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

    /// Parallel vertical (`x = const`) square plates of half-extent `hw`, one `PlaneGroup` each.
    fn parallel_plates(xs: &[f64], hw: f64) -> MeshData {
        let mut m = MeshData::default();
        for &x in xs {
            let b = m.verts.len() as u32;
            m.verts.extend_from_slice(&[
                [x, -hw, -hw], [x, hw, -hw], [x, hw, hw], [x, -hw, hw],
            ]);
            m.faces.push([b, b + 1, b + 2]);
            m.faces.push([b, b + 2, b + 3]);
        }
        m.mats = vec!["mdf".into(); m.faces.len()];
        m.patches = (0..m.faces.len() as u32).collect();
        m
    }

    /// Highest sub-band frequency a `ns = 5` cache evaluates for octave band `b`.
    fn band_f_hi(b: usize) -> f64 {
        CENTERS[b] * 2.0_f64.powf(0.4)
    }

    /// The per-position adaptive `(n1, n2)` that [`plate_ka_chain_subbands`] sizes for `chain`.
    fn chain_pos_orders(
        mesh: &MeshData, groups: &[PlaneGroup], chain: &[(u32, f64)],
        src: [f64; 3], rcv: [f64; 3], f_hi: f64, c: f64,
    ) -> Vec<(usize, usize)> {
        let m = chain.len();
        let mut centers = Vec::with_capacity(m);
        let mut radii = Vec::with_capacity(m);
        for &(gi, _) in chain {
            let (ctr, hw1, hw2) = group_center_and_extents(mesh, &groups[gi as usize]).expect("plate bbox");
            centers.push(ctr);
            radii.push(hw1.max(hw2));
        }
        (0..m).map(|j| {
            let (p_prev, r_prev) = if j == 0 { (src, 0.0) } else { (centers[j - 1], radii[j - 1]) };
            let (p_next, r_next) = if j + 1 == m { (rcv, 0.0) } else { (centers[j + 1], radii[j + 1]) };
            adaptive_gl_orders_uncapped(mesh, &groups[chain[j].0 as usize], f_hi, c, p_prev, r_prev, p_next, r_next)
        }).collect()
    }

    /// Bit-level equality of two cascaded-KA fields (same inputs ⇒ same operations ⇒ same bits).
    fn assert_fields_match(ctx: &str, got: &[Vec<(f64, f64)>; N_BANDS], want: &[Vec<(f64, f64)>; N_BANDS]) {
        for b in 0..N_BANDS {
            for (si, (g, w)) in got[b].iter().zip(want[b].iter()).enumerate() {
                let rel = ((g.0 - w.0).hypot(g.1 - w.1)) / (w.0.hypot(w.1)).max(1e-30);
                assert!(rel < 1e-12, "{ctx}: band {b} sub {si}: rel={rel:.3e} got={g:?} want={w:?}");
            }
        }
    }

    /// **无限面极限**：面积够大（覆盖几十个 Fresnel 区）时，`|Σ|` 必须回到镜像源的
    /// 反射振幅 `R/(s₀+r₀)` —— 这就是 Kirchhoff 归一化的钉子（不靠拟合）。
    #[test]
    fn infinite_plate_matches_mirror() {
        let c = 343.0;
        let (src, rcv) = ([0.0, 0.0, 2.0], [0.0, 0.0, 3.0]);   // 正入射，总路程 5 m
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.02; N_BANDS]]);
        let m = plate_mesh(30.0, 30.0, 0.0);               // 60 m × 60 m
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
        let t = tap.iter().min_by(|a, b| a.delay.total_cmp(&b.delay)).unwrap();
        let d = ((t.point[0] - sph[0]).powi(2) + (t.point[1] - sph[1]).powi(2) + (t.point[2] - sph[2]).powi(2)).sqrt();
        println!("镜面点一致性：|KA 点 − first_order 点| = {d:.3e}");
        assert!(d < 1e-6);
    }

    #[test]
    fn broadband_tap_is_reciprocal_and_respects_record_end() {
        let m = plate_mesh(0.4, 0.4, 0.0);
        let gs = plane_groups(&m, 0.5, 1e-3);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]);
        let (s, r) = ([0.0, 0.0, 2.0], [0.2, 0.0, 3.0]);
        let run = |x, y, d| plate_ka_bands(&m, &gs[0], x, y, &ab, 343.0, 44100.0, d);
        assert!(run(s, r, 0.01).is_none());
        for (a, b) in run(s, r, 0.03).unwrap().iter().zip(run(r, s, 0.03).unwrap()) {
            assert_eq!(a.iter().filter(|&&v| v > 0.0).count(), 1);
            assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-10));
        }
    }

    #[test]
    fn small_aperture_far_field_matches_area_law() {
        // At normal incidence with aperture << Fresnel radius the integral
        // reduces to gain * area * f / (c * s * r) at each subfrequency.
        let m = plate_mesh(0.05, 0.05, 0.0);
        let gs = plane_groups(&m, 0.5, 1e-3);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]);
        let mut dir = rart_core::render::directivity::Directivity::omni();
        dir.source = "constant".into();
        dir.gains = vec![vec![vec![0.5; N_BANDS]; 2]; 2];
        let ir = plate_ka_bands_dir(&m, &gs[0], [0.,0.,40.], [0.,0.,60.],
            &ab, 343.0, 44100.0, 0.31, &dir, [1.,0.,0.]).unwrap();
        let rms = ([-0.4_f64, -0.2, 0., 0.2, 0.4].iter()
            .map(|&x| 2.0_f64.powf(2.0 * x)).sum::<f64>() / 5.0).sqrt();
        for (b, ch) in ir.iter().enumerate() {
            let expected = 0.5 * 0.01 * CENTERS[b] * rms / (343.0 * 40.0 * 60.0);
            let actual = ch.iter().sum::<f64>();
            assert!((actual / expected - 1.0).abs() < 1e-4);
        }
    }

    /// Iter2 P1.3: Verify broadband `plate_ka_bands_dir` matches infinite-plate mirror `1/(s+r)`
    /// and half-plane edge `0.5/(s+r)` limits, and explicitly documents cross-group phase behavior.
    #[test]
    fn broadband_ka_infinite_half_plane_and_cross_group_phase_reference() {
        let c = 343.0;
        let fs = 44100.0;
        let dur = 0.05;
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();

        // 1. Infinite-plate limit (16 m x 16 m, s=2 m, r=3 m -> mirror 1/5 = 0.2)
        let m_inf = plate_mesh(8.0, 8.0, 0.0);
        let gs_inf = plane_groups(&m_inf, 0.5, 1e-3);
        let ir_inf = plate_ka_bands_dir(&m_inf, &gs_inf[0], [0.0, 0.0, 2.0], [0.0, 0.0, 3.0],
            &ab, c, fs, dur, &omni, [1.0, 0.0, 0.0]).expect("infinite plate KA");
        for b in 1..N_BANDS {
            let got = ir_inf[b].iter().sum::<f64>();
            let err_db = (20.0 * (got / 0.2).log10()).abs();
            assert!(err_db < 0.8, "infinite plate broadband KA band {b}: got={got:.5}, want=0.2, err={err_db:.3} dB");
        }

        // 2. Half-plane limit (x in [0, 6], y in [-3, 3], S=(0,-1,1), R=(0,1,1) -> mirror 0.5/(2*sqrt(2)))
        let mut m_half = MeshData::default();
        m_half.verts = vec![[0.0, -3.0, 0.0], [6.0, -3.0, 0.0], [6.0, 3.0, 0.0], [0.0, 3.0, 0.0]];
        m_half.faces = vec![[0, 1, 2], [0, 2, 3]];
        m_half.mats = vec!["mdf".into(); 2];
        m_half.patches = vec![0, 1];
        let gs_half = plane_groups(&m_half, 0.5, 1e-3);
        let ir_half = plate_ka_bands_dir(&m_half, &gs_half[0], [0.0, -1.0, 1.0], [0.0, 1.0, 1.0],
            &ab, c, fs, dur, &omni, [1.0, 0.0, 0.0]).expect("half-plane KA");
        let want_half = 0.5 / (2.0 * 2.0_f64.sqrt());
        for b in 1..N_BANDS {
            let got = ir_half[b].iter().sum::<f64>();
            let err_db = (20.0 * (got / want_half).log10()).abs();
            assert!(err_db < 1.2, "half-plane broadband KA band {b}: got={got:.5}, want={want_half:.5}, err={err_db:.3} dB");
        }

        // 3. Cross-group phase reference: two small panels offset by lambda/4 in z (round-trip lambda/2 at 1 kHz).
        //    Exact complex field sum (plate_ka_field) cancels destructively at 1 kHz, whereas summing
        //    positive equivalent taps from plate_ka_bands_dir across separate groups cannot cancel phase!
        let dz = (c / 1000.0) * 0.25; // lambda/4 at 1 kHz -> 2*dz = lambda/2 destructive phase!
        let mut m_two = MeshData::default();
        // Group 0 at z = 0, Group 1 at z = dz (different planes -> two separate PlaneGroups)
        m_two.verts = vec![
            [-0.1, -0.1, 0.0], [0.1, -0.1, 0.0], [0.1, 0.1, 0.0], [-0.1, 0.1, 0.0],
            [0.15, -0.1, dz], [0.35, -0.1, dz], [0.35, 0.1, dz], [0.15, 0.1, dz],
        ];
        m_two.faces = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        m_two.mats = vec!["mdf".into(); 4];
        m_two.patches = vec![0, 1, 2, 3];
        let gs_two = plane_groups(&m_two, 0.5, 1e-3);
        assert_eq!(gs_two.len(), 2, "two offset panels must form 2 distinct plane groups");
        let (s, r) = ([0.125, 0.0, 5.0], [0.125, 0.0, 5.0]);
        let (f0, _) = plate_ka_field(&m_two, &gs_two[0], s, r, &ab, c).unwrap();
        let (f1, _) = plate_ka_field(&m_two, &gs_two[1], s, r, &ab, c).unwrap();
        let coh_1k = (f0[3].0 + f1[3].0).hypot(f0[3].1 + f1[3].1);
        let single_1k = f0[3].0.hypot(f0[3].1);
        // Coherent complex sum across groups cancels strongly (< 10% of single panel)
        assert!(coh_1k < 0.10 * single_1k, "coherent cross-group field should cancel: coh={coh_1k:.4e} single={single_1k:.4e}");
        // Positive equivalent taps from plate_ka_bands_dir are unsigned -> summing them yields ~2x energy (documents current API limitation)
        let b0 = plate_ka_bands_dir(&m_two, &gs_two[0], s, r, &ab, c, fs, dur, &omni, [1.0, 0.0, 0.0]).unwrap();
        let b1 = plate_ka_bands_dir(&m_two, &gs_two[1], s, r, &ab, c, fs, dur, &omni, [1.0, 0.0, 0.0]).unwrap();
        let e_pos_sum: f64 = b0[3].iter().zip(&b1[3]).map(|(x, y)| (x + y).powi(2)).sum::<f64>().sqrt();
        assert!(e_pos_sum > 1.2 * single_1k, "separate-group positive KA taps do not carry cross-group phase cancellation");
    }

    #[test]
    fn gauss_legendre_integrates_polynomials_exactly() {
        // n=5 Gauss-Legendre integrates degree <= 9 exactly: \int_{-1}^1 x^8 dx = 2/9
        let q = gauss_legendre_1d(5);
        let sum_w: f64 = q.iter().map(|&(_, w)| w).sum();
        assert!((sum_w - 2.0).abs() < 1e-13);
        let int_x8: f64 = q.iter().map(|&(x, w)| w * x.powi(8)).sum();
        assert!((int_x8 - 2.0 / 9.0).abs() < 1e-13, "int_x8={int_x8}");
    }

    #[test]
    fn multi_order_ka_is_exactly_reciprocal_on_tilted_3d_plates() {
        // Two asymmetric tilted 3D plates (35 deg in XY and -25 deg in XZ)
        let make_quad = |c: [f64; 3], e1: [f64; 3], e2: [f64; 3], hw1: f64, hw2: f64| -> [[f64; 3]; 4] {
            let pt = |s1: f64, s2: f64| [
                c[0] + s1 * hw1 * e1[0] + s2 * hw2 * e2[0],
                c[1] + s1 * hw1 * e1[1] + s2 * hw2 * e2[1],
                c[2] + s1 * hw1 * e1[2] + s2 * hw2 * e2[2],
            ];
            [pt(-1.0, -1.0), pt(1.0, -1.0), pt(1.0, 1.0), pt(-1.0, 1.0)]
        };
        let th0 = 35.0_f64.to_radians();
        let n0 = [th0.cos(), th0.sin(), 0.0];
        let e0_1 = [-n0[1], n0[0], 0.0];
        let e0_2 = [0.0, 0.0, 1.0];
        let th1 = 25.0_f64.to_radians();
        let n1 = [-th1.cos(), 0.0, th1.sin()];
        let e1_1 = [0.0, 1.0, 0.0];
        let e1_2 = cross(n1, e1_1);

        let q0 = make_quad([0.0, 0.2, 1.1], e0_1, e0_2, 1.1, 0.9);
        let q1 = make_quad([6.0, -0.3, 1.4], e1_1, e1_2, 1.0, 1.1);
        let mut m = MeshData::default();
        m.verts.extend_from_slice(&q0);
        m.verts.extend_from_slice(&q1);
        m.faces = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        m.mats = vec!["mdf".into(); 4];
        m.patches = vec![0, 1, 2, 3];
        let gs = plane_groups(&m, 0.5, 1e-3);
        assert_eq!(gs.len(), 2);

        let ab = Absorber::new(vec!["mdf".into()], vec![[0.05; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();
        let src = [2.1, 0.7, 0.8];
        let rcv = [4.2, -0.5, 1.9];
        let mut cache_f = KaChainCache::new(5, 20);
        let mut cache_r = KaChainCache::new(5, 20);
        let f_fwd = plate_ka_chain_subbands(&m, &gs, &[(0, 0.3), (1, 0.2)], src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut cache_f).unwrap();
        let f_rev = plate_ka_chain_subbands(&m, &gs, &[(1, 0.2), (0, 0.3)], rcv, src, &ab, 343.0, &omni, [1., 0., 0.], &mut cache_r).unwrap();

        for b in 0..N_BANDS {
            for si in 0..5 {
                let (fr, fi) = f_fwd[b][si];
                let (rr, ri) = f_rev[b][si];
                let mf = fr.hypot(fi);
                let mr = rr.hypot(ri);
                let db = (20.0 * (mf / mr).log10()).abs();
                let diff_c = (fr - rr).hypot(fi - ri);
                assert!(db < 1e-10 && diff_c < 1e-12 * mf.max(1e-12),
                    "reciprocity violated band {b} sub {si}: db={db:.3e}, diff_c={diff_c:.3e}");
            }
        }
    }

    #[test]
    fn off_plate_overflow_uses_finite_aperture_only_in_affected_bands() {
        let mesh = plate_mesh(1.0, 1.0, 0.0);
        let gs = plane_groups(&mesh, 0.5, 1e-3);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();
        let solve = |cap, x| {
            let mut cache = KaChainCache::new(1, cap);
            plate_ka_chain_subbands(&mesh, &gs, &[(0, 0.0)], [x, 0., 3.], [x, 0., 3.],
                &ab, 343., &omni, [1., 0., 0.], &mut cache).unwrap()
        };
        let off = solve(24, 1.46);
        let fine = solve(128, 1.46);
        assert_eq!(off[0], fine[0]);
        let amplitude = |p: (f64, f64)| p.0.hypot(p.1);
        let ratio = amplitude(off[5][0]) / amplitude(fine[5][0]);
        assert!((20.0 * ratio.log10()).abs() < 0.5, "ratio={ratio}");
        assert!(amplitude(off[5][0]) < 0.5 / 6.0);
        assert!((amplitude(solve(4, 0.0)[5][0]) - 1.0 / 6.0).abs() < 1e-8);
    }

    #[test]
    fn cached_prefix_matches_fresh_fields_across_chain_lengths() {
        let mesh = parallel_plates(&[0., 10.], 0.5);
        let gs = plane_groups(&mesh, 0.5, 1e-3);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.13; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();
        let solve = |n, cache: &mut KaChainCache| {
            let path = [(0, 0.), (1, 0.), (0, 0.), (1, 0.)];
            plate_ka_chain_subbands(&mesh, &gs, &path[..n], [3., 0.4, 0.], [7., 0., 0.],
                &ab, 343., &omni, [1., 0., 0.], cache).unwrap()
        };
        let mut cache = KaChainCache::new(2, 16);
        cache.prefixes = Some(HashMap::new());
        for n in [2, 3, 4, 3] {
            assert_eq!(solve(n, &mut cache), solve(n, &mut KaChainCache::new(2, 16)));
        }
        assert!(!cache.prefixes.unwrap().is_empty());
    }

    #[test]
    fn multi_order_ka_matches_single_order_ka_for_m1() {
        let m = plate_mesh(1.0, 1.0, 0.0);
        let gs = plane_groups(&m, 0.5, 1e-3);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.03; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();
        let (src, rcv) = ([0.0, 0.0, 3.0], [0.0, 0.0, 7.0]);
        let ir1 = plate_ka_bands_dir(&m, &gs[0], src, rcv, &ab, 341.63, 44100.0, 0.06, &omni, [1., 0., 0.]).unwrap();
        let mut cache = KaChainCache::new(5, 24);
        let f1 = plate_ka_chain_subbands(&m, &gs, &[(0, 0.0)], src, rcv, &ab, 341.63, &omni, [1., 0., 0.], &mut cache).unwrap();
        for b in 0..N_BANDS {
            let ref_amp = ir1[b].iter().sum::<f64>();
            let got_amp = (f1[b].iter().map(|(r, i)| r * r + i * i).sum::<f64>() / 5.0).sqrt();
            let err_db = (20.0 * (got_amp / ref_amp).log10()).abs();
            assert!(err_db < 0.25, "m=1 band {b}: ref={ref_amp:.6}, got={got_amp:.6}, err={err_db:.3} dB");
        }
    }

    #[test]
    fn multi_order_ka_converges_to_mirror_for_large_plates_order2() {
        // Case A: Medium-large 5m x 5m plates at x=0 and x=6; S=(2,0,0), R=(4,0,0) -> mirror amp = 0.1.
        // At 500 Hz (b=2), genuine numerical multi-order KA (no GO fallback) covers ~3.6 Fresnel zones.
        let make_parallel = |hw: f64| -> MeshData {
            let mut m = MeshData::default();
            m.verts = vec![
                [0.0, -hw, -hw], [0.0, hw, -hw], [0.0, hw, hw], [0.0, -hw, hw],
                [6.0, -hw, -hw], [6.0, -hw, hw], [6.0, hw, hw], [6.0, hw, -hw],
            ];
            m.faces = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
            m.mats = vec!["mdf".into(); 4];
            m.patches = vec![0, 1, 2, 3];
            m
        };
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.0; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();

        let m5 = make_parallel(2.5);
        let gs5 = plane_groups(&m5, 0.5, 1e-3);
        let mut cache5 = KaChainCache::new(5, 28);
        let f5 = plate_ka_chain_subbands(&m5, &gs5, &[(0, 0.0), (1, 0.0)], [2.0, 0.0, 0.0], [4.0, 0.0, 0.0],
            &ab, 343.0, &omni, [1., 0., 0.], &mut cache5).unwrap();
        let amp500 = (f5[2].iter().map(|(r, i)| r * r + i * i).sum::<f64>() / 5.0).sqrt();
        let err500_db = (20.0 * (amp500 / 0.1).log10()).abs();
        assert!(err500_db < 1.5, "5m order-2 KA @ 500 Hz: amp={amp500:.5}, want=0.1, err={err500_db:.3} dB");
        assert!(cache5.n_pairs_built >= 1, "5m @ 500 Hz must execute genuine KA quadrature, not fallback");

        // Case B: Huge 10m x 10m plates at 1-4 kHz -> automatic aliasing-safe GO mirror handoff (0.000 dB error, no aliasing!).
        let m10 = make_parallel(5.0);
        let gs10 = plane_groups(&m10, 0.5, 1e-3);
        let mut cache10 = KaChainCache::new(5, 24);
        let f10 = plate_ka_chain_subbands(&m10, &gs10, &[(0, 0.0), (1, 0.0)], [2.0, 0.0, 0.0], [4.0, 0.0, 0.0],
            &ab, 343.0, &omni, [1., 0., 0.], &mut cache10).unwrap();
        for b in [3usize, 4, 5] {
            let amp = (f10[b].iter().map(|(r, i)| r * r + i * i).sum::<f64>() / 5.0).sqrt();
            let err_db = (20.0 * (amp / 0.1).log10()).abs();
            assert!(err_db < 1e-6, "10m order-2 aliasing-safe GO handoff band {b}: amp={amp:.5}, err={err_db:.3e} dB");
        }
    }

    #[test]
    fn multi_order_ka_reproduces_rs3_poisson_peak_and_lf_rolloff() {
        // RS3 parallel 2m x 2m plates at x=0 and x=10, S=(3,0,1.02), R=(7,0,1.02).
        // Group 4 (BA, order 2, 24 m): geometric 1/r relative to direct (4 m) is -15.56 dB.
        // Physical 2x2 m square plate MUST show:
        //   (1) strong LF diffraction rolloff at 125 Hz (< -28 dB rel direct), AND
        //   (2) strong constructive Poisson/Fresnel peak at 1000 Hz (> -10 dB rel direct, i.e. > +5.5 dB above 1/r!).
        let mut m = MeshData::default();
        m.verts = vec![
            [0.0, -1.0, 0.02], [0.0, 1.0, 0.02], [0.0, 1.0, 2.02], [0.0, -1.0, 2.02],
            [10.0, -1.0, 0.02], [10.0, -1.0, 2.02], [10.0, 1.0, 2.02], [10.0, 1.0, 0.02],
        ];
        m.faces = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        m.mats = vec!["mdf".into(); 4];
        m.patches = vec![0, 1, 2, 3];
        let gs = plane_groups(&m, 0.5, 1e-3);
        // Find which group is x=0 (A) and which is x=10 (B)
        let ga = gs.iter().position(|g| (g.offset.abs()) < 0.1).unwrap() as u32;
        let gb = 1 - ga;
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.02; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();
        let mut cache = KaChainCache::new(5, 24);
        let f_ba = plate_ka_chain_subbands(&m, &gs, &[(gb, 0.0), (ga, 0.0)],
            [3.0, 0.0, 1.02], [7.0, 0.0, 1.02], &ab, 341.63, &omni, [1., 0., 0.], &mut cache).unwrap();
        let rel_db = |b: usize| {
            let amp = (f_ba[b].iter().map(|(r, i)| r * r + i * i).sum::<f64>() / 5.0).sqrt();
            20.0 * (amp / 0.25).log10() // direct amp = 1/4 = 0.25
        };
        let db125 = rel_db(0);
        let db1k = rel_db(3);
        assert!(db125 < -28.0, "RS3 BA 125 Hz should show strong LF rolloff, got {db125:.2} dB");
        assert!(db1k > -10.0 && db1k < -6.5, "RS3 BA 1 kHz should show +7 dB Poisson peak (~ -8 dB rel dir), got {db1k:.2} dB");
    }

    #[test]
    fn phase_reuse_preserves_distinct_distances_and_dense_fallback() {
        let near = f64::from_bits(1.0f64.to_bits() + 1);
        let mut repeated = [1.0, near, 0.0, 1.0].repeat(256);
        let original = repeated.clone();
        let indices = index_equal_distances(&mut repeated);
        assert_eq!(repeated.len(), 3);
        assert_eq!(indices.iter().map(|&i| repeated[i]).collect::<Vec<_>>(), original);

        let mut dense: Vec<_> = (0..2048).map(|i| i as f64).collect();
        let original = dense.clone();
        assert!(index_equal_distances(&mut dense).is_empty());
        assert_eq!(dense, original);
    }

    /// Cache keys must carry the **adaptive orders**: the same `(band, group)` sampled at `4x5`
    /// and at `9x7` are two different samplings, and their pair tables must not be shared.
    #[test]
    fn ka_cache_keys_include_adaptive_sampling_orders() {
        let mesh = parallel_plates(&[0.0, 1.2], 0.5);
        let gs = plane_groups(&mesh, 0.5, 1e-3);
        assert_eq!(gs.len(), 2);
        let mut cache = KaChainCache::new(5, 32);
        let a45 = PlateSampleKey::new(2, 0, 4, 5);
        let a97 = PlateSampleKey::new(2, 0, 9, 7);
        let b63 = PlateSampleKey::new(2, 1, 6, 3);
        assert_eq!(cache.ensure_plate(&mesh, &gs, a45), 4 * 5);
        assert_eq!(cache.ensure_plate(&mesh, &gs, a97), 9 * 7);
        assert_eq!(cache.ensure_plate(&mesh, &gs, b63), 6 * 3);
        assert_eq!(cache.plates.len(), 3, "each (band, group, n1, n2) must be a separate entry");
        // Reuse of an existing key must not resample.
        assert_eq!(cache.ensure_plate(&mesh, &gs, a45), 4 * 5);
        assert_eq!(cache.plates.len(), 3);
        // Same (band, group) at different orders must not alias: each equals a fresh sampling.
        assert_eq!(cache.plates[&a45], sample_points_gl(&mesh, &gs[0], 4, 5));
        assert_eq!(cache.plates[&a97], sample_points_gl(&mesh, &gs[0], 9, 7));
        assert_ne!(cache.plates[&a45].len(), cache.plates[&a97].len());

        // Pair tables follow the per-side samplings (layout `[i_hi * n_lo + i_lo]`).
        let (lo45, hi45) = ordered_pair_sides(a45, b63);
        let (lo97, hi97) = ordered_pair_sides(a97, b63);
        let k45 = PairMatKey { band: 2, sub: 0, lo: lo45, hi: hi45 };
        let k97 = PairMatKey { band: 2, sub: 0, lo: lo97, hi: hi97 };
        cache.ensure_pair_mat(&gs, k45, 1000.0, 343.0);
        cache.ensure_pair_mat(&gs, k97, 1000.0, 343.0);
        assert_eq!(cache.n_pairs_built, 2,
            "different samplings of the same plate need separate pair tables (no chain-order dependence)");
        assert_eq!(cache.pair_mat[&k45].len(), 6 * 3 * 4 * 5);
        assert_eq!(cache.pair_mat[&k97].len(), 6 * 3 * 9 * 7);
        assert_ne!(cache.pair_mat[&k45], cache.pair_mat[&k97]);
        // Same sampling again (and in swapped side order) reuses the very same table.
        let before = cache.pair_mat[&k45].clone();
        cache.ensure_pair_mat(&gs, PairMatKey { band: 2, sub: 0, lo: hi45, hi: lo45 }, 1000.0, 343.0);
        assert_eq!(cache.n_pairs_built, 2);
        assert_eq!(cache.pair_mat[&k45], before);
    }

    /// Two chains through the same first plate, whose adaptive orders legitimately differ (close
    /// next plate vs far one). A shared cache must reproduce the fresh-cache result **in both
    /// evaluation orders**; the old `(band, group)` key let the first chain size the second one.
    #[test]
    fn ka_chain_results_are_independent_of_chain_order() {
        let mesh = parallel_plates(&[0.0, 0.6, 6.0], 0.4);
        let gs = plane_groups(&mesh, 0.5, 1e-3);
        assert_eq!(gs.len(), 3);
        let gi_at = |x: f64| -> u32 {
            gs.iter().position(|g| (g.offset - x).abs() < 1e-9)
                .unwrap_or_else(|| panic!("no plate at x={x}")) as u32
        };
        let (ga, gb, gc) = (gi_at(0.0), gi_at(0.6), gi_at(6.0));
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.02; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();
        let (src, rcv) = ([2.0, 0.0, 0.0], [3.0, 0.0, 0.0]);
        let chain_ab = [(ga, 0.0), (gb, 0.0)];
        let chain_ac = [(ga, 0.0), (gc, 0.0)];

        // Premise: plate A needs different orders through the close plate B and the far plate C.
        let o_ab = chain_pos_orders(&mesh, &gs, &chain_ab, src, rcv, band_f_hi(5), 343.0);
        let o_ac = chain_pos_orders(&mesh, &gs, &chain_ac, src, rcv, band_f_hi(5), 343.0);
        assert_ne!(o_ab[0], o_ac[0],
            "test premise: plate A must need different orders (close {:?} vs far {:?})", o_ab[0], o_ac[0]);
        let n_cap = 48;
        for o in o_ab.iter().chain(o_ac.iter()) {
            assert!(o.0 < n_cap && o.1 < n_cap, "premise: {o:?} must stay in the quadrature regime (< {n_cap})");
        }

        let mut forward = KaChainCache::new(5, n_cap);
        let mut reverse = KaChainCache::new(5, n_cap);
        for chain in [&chain_ab, &chain_ac] {
            forward.plan_chain(&mesh, &gs, chain, src, rcv, 343.0);
        }
        for chain in [&chain_ac, &chain_ab] {
            reverse.plan_chain(&mesh, &gs, chain, src, rcv, 343.0);
        }
        assert_eq!(forward.shared_orders, reverse.shared_orders);
        assert_eq!(forward.shared_orders[&(5, ga as usize)],
            (o_ab[0].0.max(o_ac[0].0), o_ab[0].1.max(o_ac[0].1)));

        // Reference: one fresh cache per chain.
        let mut c_ab = KaChainCache::new(5, n_cap);
        let mut c_ac = KaChainCache::new(5, n_cap);
        let ref_ab = plate_ka_chain_subbands(&mesh, &gs, &chain_ab, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut c_ab).unwrap();
        let ref_ac = plate_ka_chain_subbands(&mesh, &gs, &chain_ac, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut c_ac).unwrap();

        // Shared cache, AB first.
        let mut shared = KaChainCache::new(5, n_cap);
        let ab_first = plate_ka_chain_subbands(&mesh, &gs, &chain_ab, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut shared).unwrap();
        let ac_second = plate_ka_chain_subbands(&mesh, &gs, &chain_ac, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut shared).unwrap();
        assert!(shared.n_pairs_built > 0, "must exercise the cascaded quadrature (not the separable / GO path)");
        assert_fields_match("shared AB->AC, AB", &ab_first, &ref_ab);
        assert_fields_match("shared AB->AC, AC", &ac_second, &ref_ac);

        // Shared cache, AC first (the order that used to alias A onto the coarse far-chain grid).
        let mut shared_rev = KaChainCache::new(5, n_cap);
        let ac_first = plate_ka_chain_subbands(&mesh, &gs, &chain_ac, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut shared_rev).unwrap();
        let ab_second = plate_ka_chain_subbands(&mesh, &gs, &chain_ab, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut shared_rev).unwrap();
        assert_fields_match("shared AC->AB, AC", &ac_first, &ref_ac);
        assert_fields_match("shared AC->AB, AB", &ab_second, &ref_ab);
    }

    /// `A → B → A` revisits the *same* plate at two positions with different neighbours, hence
    /// different adaptive orders: one sampling per position must be cached, not one per group.
    #[test]
    fn repeated_plate_in_one_chain_gets_one_sampling_per_position() {
        let mesh = parallel_plates(&[0.0, 0.6], 0.4);
        let gs = plane_groups(&mesh, 0.5, 1e-3);
        assert_eq!(gs.len(), 2);
        let gi_at = |x: f64| -> u32 {
            gs.iter().position(|g| (g.offset - x).abs() < 1e-9)
                .unwrap_or_else(|| panic!("no plate at x={x}")) as u32
        };
        let (ga, gb) = (gi_at(0.0), gi_at(0.6));
        let chain = [(ga, 0.0), (gb, 0.0), (ga, 0.0)];
        let (src, rcv) = ([0.35, 0.0, 0.0], [40.0, 0.0, 0.0]);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.02; N_BANDS]]);
        let omni = rart_core::render::directivity::Directivity::omni();

        let orders = chain_pos_orders(&mesh, &gs, &chain, src, rcv, band_f_hi(5), 343.0);
        assert_ne!(orders[0], orders[2],
            "test premise: A next to the close plate B and A facing the far receiver must need different orders ({:?} vs {:?})",
            orders[0], orders[2]);
        let n_cap = 48;
        for o in &orders {
            assert!(o.0 < n_cap && o.1 < n_cap, "premise: {o:?} must stay in the quadrature regime (< {n_cap})");
        }

        let mut cache = KaChainCache::new(5, n_cap);
        let field = plate_ka_chain_subbands(&mesh, &gs, &chain, src, rcv, &ab, 343.0, &omni, [1., 0., 0.], &mut cache).unwrap();
        assert!(cache.n_pairs_built > 0, "must exercise the cascaded quadrature");

        // The revisited group must be cached twice, once per position's adaptive orders.
        let mut got: Vec<(usize, usize)> = cache.plates.keys()
            .filter(|k| k.band == 5 && k.group == ga as usize)
            .map(|k| (k.n1, k.n2))
            .collect();
        got.sort_unstable();
        let mut want = vec![orders[0], orders[2]];
        want.sort_unstable();
        assert_eq!(got, want, "group A sits at two chain positions and needs two samplings");

        let amp5 = (field[5].iter().map(|(re, im)| re * re + im * im).sum::<f64>() / 5.0).sqrt();
        assert!(amp5.is_finite() && amp5 > 0.0, "band 5 amplitude {amp5}");
    }

    /// The GO (geometric-optics) fallback must radiate along the **real first hop** of the chain,
    /// not towards plate 0's centroid. A directional source whose gain differs by ~20 dB between
    /// the two candidate directions makes the wrong launch direction unmissable.
    #[test]
    fn go_fallback_uses_real_first_hop_launch_direction() {
        let c = 343.0;
        let mesh = parallel_plates(&[0.0, 6.0], 5.0);
        let gs = plane_groups(&mesh, 0.5, 1e-3);
        assert_eq!(gs.len(), 2);
        let ga = gs.iter().position(|g| g.offset.abs() < 1e-9).unwrap() as u32;
        let gb = gs.iter().position(|g| (g.offset - 6.0).abs() < 1e-9).unwrap() as u32;
        let (src, rcv) = ([2.0, 0.8, 0.3], [4.0, -0.5, 0.2]);
        let ab = Absorber::new(vec!["mdf".into()], vec![[0.02; N_BANDS]]);
        let chain = [(ga, 0.0), (gb, 0.0)];

        // Independent geometry: unfold the receiver across B (x = 6) then A (x = 0) and intersect
        // the straight source → image path with the first plate (x = 0).
        let img = [12.0 - rcv[0], rcv[1], rcv[2]];
        let img = [-img[0], img[1], img[2]];
        let t = (0.0 - src[0]) / (img[0] - src[0]);
        assert!(t > 0.0 && t < 1.0, "unfolded first hop must lie between src and image (t={t})");
        let hit = [
            src[0] + t * (img[0] - src[0]),
            src[1] + t * (img[1] - src[1]),
            src[2] + t * (img[2] - src[2]),
        ];
        let v = sub(hit, src);
        let l = norm(v);
        let first_hop = [v[0] / l, v[1] / l, v[2] / l];
        // The old rule: towards plate A's centroid (the origin here).
        let w = sub([0.0, 0.0, 0.0], src);
        let lw = norm(w);
        let centroid_dir = [w[0] / lw, w[1] / lw, w[2] / lw];
        assert!(dot(first_hop, centroid_dir) < 0.99,
            "premise: first hop and centroid must differ (cos={})", dot(first_hop, centroid_dir));

        // Directional source: narrow on-axis lobe (`az = 0`), −20 dB everywhere else.
        let mut dir = rart_core::render::directivity::Directivity::omni();
        dir.source = "test-lobe".into();
        dir.az_deg = vec![-180.0, -10.0, 0.0, 10.0, 180.0];
        dir.el_deg = vec![-90.0, 90.0];
        dir.gains = vec![vec![vec![0.1_f64; N_BANDS]; 5]; 2];
        for el_row in dir.gains.iter_mut() {
            for b in 0..N_BANDS { el_row[2][b] = 1.0; }
        }
        // Premise: the lobe must actually discriminate the two candidate directions.
        let (g_first, _) = dir.gain_complex_at_freq(first_hop, first_hop, 3, CENTERS[3]);
        let (g_centroid, _) = dir.gain_complex_at_freq(centroid_dir, first_hop, 3, CENTERS[3]);
        assert!((g_first - 1.0).abs() < 1e-12, "aim maps the first hop to az = 0 (gain {g_first})");
        assert!((g_centroid - g_first).abs() > 0.5,
            "premise: centroid gain {g_centroid} must differ from lobe gain {g_first}");

        // Geometric-optics mirror path (image of the source through A then B).
        let img_src = {
            let mut p = src;
            for &(gi_u, _) in chain.iter() {
                let g = &gs[gi_u as usize];
                let d = dot(g.normal, p) - g.offset;
                p = [p[0] - 2.0 * d * g.normal[0], p[1] - 2.0 * d * g.normal[1], p[2] - 2.0 * d * g.normal[2]];
            }
            p
        };
        let d_tot = norm(sub(rcv, img_src));
        let refl = |b: usize| -> f64 {
            let alpha = ab.alpha_banded(Some(0), b, 0.0).clamp(0.0, 1.0);
            let scat = ab.scatter_band(Some(0), b).clamp(0.0, 1.0);
            ((1.0 - alpha) * (1.0 - scat)).max(0.0).sqrt()
        };

        let n_cap = 24;
        let mut cache = KaChainCache::new(5, n_cap);
        let field = plate_ka_chain_subbands(&mesh, &gs, &chain, src, rcv, &ab, c, &dir, first_hop, &mut cache).unwrap();

        let (mut n_go, mut n_other) = (0, 0);
        for b in 0..N_BANDS {
            let orders = chain_pos_orders(&mesh, &gs, &chain, src, rcv, band_f_hi(b), c);
            if !orders.iter().any(|&(n1, n2)| n1 > n_cap || n2 > n_cap) {
                n_other += 1;
                continue;
            }
            n_go += 1;
            let amp_base = refl(b) * refl(b) / d_tot;
            for si in 0..5 {
                let f = CENTERS[b] * 2.0_f64.powf((si as f64 + 0.5) / 5.0 - 0.5);
                let (dr, di) = dir.gain_complex_at_freq(first_hop, first_hop, b, f);
                let (sin, cos) = (2.0 * PI * f * d_tot / c).sin_cos();
                let (er, ei) = (amp_base * cos, -amp_base * sin);
                let want = (er * dr - ei * di, er * di + ei * dr);
                let (gr, gi_) = field[b][si];
                let rel = (gr - want.0).hypot(gi_ - want.1) / want.0.hypot(want.1).max(1e-30);
                assert!(rel < 1e-6,
                    "band {b} sub {si}: GO fallback must launch along the real first hop (rel={rel:.3e})");
                // The old centroid rule must not reproduce it (regression teeth).
                let (cdr, cdi) = dir.gain_complex_at_freq(centroid_dir, first_hop, b, f);
                let wrong = (er * cdr - ei * cdi, er * cdi + ei * cdr);
                let diff = (gr - wrong.0).hypot(gi_ - wrong.1) / gr.hypot(gi_).max(1e-30);
                assert!(diff > 0.5, "band {b} sub {si}: centroid-launched field must differ visibly ({diff:.3})");
            }
        }
        assert!(n_go >= 4, "premise: at least 4 bands must take the GO fallback ({n_go} did, {n_other} quadrature)");
    }
}
