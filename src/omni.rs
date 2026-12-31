//! **全向（omni）一阶镜像仿真**：把几何 + 材质 + 声源/接收点变成逐带 IR。
//!
//! # 为什么要单独一个"全向"路
//!
//! BRAS 的 RS 场景（单次反射、反射阵列）是**自由场 + 刚性板**，测的是**全向接收**，
//! 不是双耳。用 `rart-spatial` 的 HRTF 渲染去比会把两件事混在一起
//! （`PLAN21 §4.6` 的教训）。这里只做：直达 + 一阶镜像反射，逐带增益，全向求和。
//!
//! # 与实测对比的口径
//!
//! 逐带各生成一条 IR（该带的反射系数），在其中算 T30/C80/D50/Ts —— 这些量对**整体电平不敏感**
//! ⇒ 不需要声源标定即可与实测比（`G` 才需要标定，这里不比）。
//!
//! ⚠️ `[已知近似]` 严格做法是先宽带合成再逐带滤波；这里按 GA 常规做法**逐带用该带系数**合成，
//! 省掉一次滤波。对"脉冲序列的时域参数"影响可忽略，但**不是**数学等价。

use rart_core::geom::bvh::Occluder;
use rart_core::geom::early::{self, EarlyOpts};
use rart_core::geom::edges;
use rart_core::render::directivity::Directivity;
use rart_core::geom::obj::MeshData;
use rart_core::room::absorption::{Absorber, N_BANDS};

/// 一条 IR（逐带）。
pub struct OmniIr {
    pub fs: f64,
    /// 逐带的脉冲序列（长度相同）
    pub bands: Vec<Vec<f64>>,
    /// 诊断：一阶反射条数、直达延迟
    pub n_early: usize,
    pub direct_s: f64,
    /// 一阶衍射条数（0 = 没算）
    pub n_diffr: usize,
    /// 多阶镜像探索过的候选数
    pub nodes: usize,
    /// 是否因节点预算被截断（**截断就不是完整结果**）
    pub truncated: bool,
}

/// 用一阶镜像源生成逐带 IR。
///
/// `absorber` 提供逐材质逐带反射系数；`duration_s` 决定 IR 长度。
pub fn simulate(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64,
) -> OmniIr {
    simulate_dir(mesh, absorber, src, rcv, fs, duration_s, &Directivity::omni(), [1.0, 0.0, 0.0])
}

/// 带**声源指向性**的版本。
///
/// ⭐ 关键：每个 tap 的增益要按**声源发出该声音时所指的方向**取指向性，
/// 而不是按"到达接收点的方向"：
/// - 直达 tap：声源→接收点；
/// - 一阶反射 tap：声源→**反射点**（`EarlyTap::point`）。
///
/// 这正是 RS4 实测"反射比直达强"的物理原因：Genelec 被瞄准反射板，
/// 反射那条路走在声源正轴上，直达反而在离轴。
pub fn simulate_dir(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
) -> OmniIr {
    simulate_dir_order(mesh, absorber, src, rcv, fs, duration_s, dir, aim, 1, 0)
}

/// 带**多阶镜像**的版本。`order` = 最大反射次数；`node_budget = 0` 用默认值。
pub fn simulate_dir_order(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    order: u8, node_budget: usize,
) -> OmniIr {
    simulate_dir_order_ex(mesh, absorber, src, rcv, fs, duration_s, dir, aim, order, node_budget, true)
}

/// 同 [`simulate_dir_order`]，但可**关掉"面内镜面点 + \|F(v)\|/√2"的补丁**。
///
/// `[为什么要能关]` 那个补丁是"有限板部分照明"的**近似**（`W13`）。改用
/// [`crate::plate_ka`] 的 Kirchhoff 面元积分后，同一份场会被算两遍
/// （实测 RS2：2 条 Fresnel 补丁 tap + 面元积分 ⇒ 偏强 +10…+24 dB 的一部分就是它）。
/// ⇒ `fresnel_edge = false` 时那些候选一条都不加，由面元积分负责。
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_order_ex(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    order: u8, node_budget: usize, fresnel_edge: bool,
) -> OmniIr {
    simulate_dir_order_skip(mesh, absorber, src, rcv, fs, duration_s, dir, aim, order, node_budget,
                            fresnel_edge, &[])
}

/// 同 [`simulate_dir_order_ex`]，但把 `skip_groups` 里的平面组**交给 Kirchhoff 面元积分**
/// （调用方负责积分并把结果加回 IR）。
///
/// `[为什么需要]` 有限板即使**镜面点落在板内**，只要板小于第一 Fresnel 区，
/// 几何光学的 `1/(d₁+d₂)·|R|` 就**高估**（实测 RS4：0.68 m 板在 500 Hz 偏高 +6.7 dB，
/// 而该带的第一 Fresnel 半径是 1.14 m）。正确做法是面积分——`plate_ka` 在大板时
/// 自动回到镜像值（判据 `infinite_plate_matches_mirror`），所以这是"一个方法覆盖两种情形"。
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_order_skip(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    order: u8, node_budget: usize, fresnel_edge: bool, skip_groups: &[usize],
) -> OmniIr {
    simulate_dir_order_at_speed(mesh, absorber, src, rcv, fs, duration_s, dir, aim,
        order, node_budget, fresnel_edge, skip_groups, 343.0)
}

/// Precomputed mesh acceleration structures reused across batch positions (`sim-rs-batch`).
///
/// Building `plane_groups`, BVH `Occluder`, `extract_edges_indexed`, and `triangle_components`
/// once per mesh instead of once per `(src, rcv)` job eliminates ~45–115 ms/pos on complex halls
/// (`CR3`/`CR4`) with zero change to simulation outputs.
pub struct SceneAccel<'a> {
    pub groups: Vec<early::PlaneGroup>,
    pub occ: Occluder<'a>,
    pub edges: Option<Vec<edges::Edge>>,
    pub comp: Option<Vec<u32>>,
}

impl<'a> SceneAccel<'a> {
    pub fn new(mesh: &'a MeshData, with_edges: bool) -> Self {
        let groups = early::plane_groups(mesh, 0.5, 1e-3);
        let occ = Occluder::new(mesh);
        let (edges, comp) = if with_edges {
            let e = edges::extract_edges_indexed(mesh, 20.0, occ.bvh(), 1e-3);
            let c = edges::triangle_components(mesh);
            (Some(e), Some(c))
        } else {
            (None, None)
        };
        Self { groups, occ, edges, comp }
    }
}

/// Specular and Fresnel paths with a common, positive sound speed in m/s.
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_order_at_speed(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    order: u8, node_budget: usize, fresnel_edge: bool, skip_groups: &[usize], c: f64,
) -> OmniIr {
    let accel = SceneAccel::new(mesh, false);
    simulate_dir_order_at_speed_with(
        mesh, &accel, absorber, src, rcv, fs, duration_s, dir, aim,
        order, node_budget, fresnel_edge, skip_groups, c,
    )
}

/// Same as [`simulate_dir_order_at_speed`], reusing precomputed [`SceneAccel`].
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_order_at_speed_with(
    mesh: &MeshData, accel: &SceneAccel<'_>, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    order: u8, node_budget: usize, fresnel_edge: bool, skip_groups: &[usize], c: f64,
) -> OmniIr {
    assert!(c.is_finite() && c > 0.0);
    let _n_lobes: usize = std::env::var("OMNI_LOBES").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let groups = &accel.groups;
    let opts = EarlyOpts { c, tau_max: duration_s, tol: 1e-3 };
    let occ = &accel.occ;
    let is = early::image_sources(occ, mesh, groups, src, rcv, &opts, order.max(1),
                                  if node_budget == 0 { 200_000 } else { node_budget });
    // 一阶：用带 Fresnel 修正的候选（高阶仍由 image_sources 给）
    // Higher orders must not remove first-order edge paths, nor duplicate
    // a first-order mirror contribution already owned by a KA aperture.
    let (taps, fzs): (Vec<_>, Vec<_>) = augment_reflections(
        mesh, groups, occ, src, rcv, duration_s, opts.tol, fresnel_edge,
        skip_groups, c, is.taps,
    ).into_iter().unzip();
    let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0f64; n]; N_BANDS];

    // 直达：振幅 ∝ 1/r（单极子），逐带系数 1
    let d = sub(rcv, src);                       // ⚠️ 方向必须是 **源 → 听点**
    let r = norm(d);
    let dly = r / c;
    let amp = 1.0 / r.max(1e-6);
    // ⚠️ `[踩过]` 这里原来写的是 `unit(sub(src, rcv))`（指向**声源**的反方向），
    // 于是直达查 DAF 查到的是正后方 ⇒ RS1 里多出 −5.7 dB 的假衰减。
    // RS4 没暴露是因为它的路径都在水平面、水平面前后大致对称；只有直达这一路受影响。
    let g_dir = dir.gain(unit(d), aim);          // 直达：**声源 → 接收点**
    // ⚠️ `[必须]` 直达被遮挡时**不能**再发直达 tap。BRAS RS5（衍射场景）里
    // 源/收分处隔板两侧、直达完全被挡；不判这一下会把一条"本不该存在的直达"混进去。
    let blocked = occ.blocked_ray(src, unit(d), 1e-9, r - 1e-3, None);
    if !blocked {
        splat(&mut bands, fs, dly, g_dir.map(|v| v * amp), n);
    }

    for (ti, t) in taps.iter().enumerate() {
        // 逐跳镜面系数连乘（多阶时每跳用自己的材质与入射角）
        let spec = if t.path.len() > 1 {
            absorber.specular_path(&t.path, &groups)
        } else {
            absorber.reflect(t).specular
        };
        // 几何扩散：`image_gain = 1/总路径`（一阶与多阶同口径）
        let a = t.image_gain;
        let g_emit = dir.gain(unit(sub(t.point, src)), aim); // 发射方向：声源→**首跳反射点**
        let fz = fzs.get(ti).copied().unwrap_or([1.0; N_BANDS]);
        let mut gain = [0.0f64; N_BANDS];
        for b in 0..N_BANDS { gain[b] = spec[b] * a * g_emit[b] * fz[b] }
        splat(&mut bands, fs, t.delay, gain, n);
    }

    // ── **散射（档 2）**：Lambert 子 tap，按**功率**叠加（散射相位随机，不相干）
    // `[口径]` `specular² + scattered = (1−α)` ⇒ 与镜面部分合起来能量守恒。
    // ⚠️ `[口径未统一]` `diffuse_taps` 的增益是 `ω/(4π)·1/√(d₁d₂)`（面元/辐射度口径），
    // 与本文件的点源 `1/r` 口径不同，直接混用会差 ~20 倍（实测振幅 16.2 vs 直达 0.085）。
    // ⇒ **默认关闭**，只保留实现；要用必须先把口径换算写清（`OMNI_SCATTER=1` 可临时打开）。
    if std::env::var("OMNI_SCATTER").is_ok() {
        let mut pw = vec![vec![0.0f64; n]; N_BANDS];
        // ⚠️ `[口径 2026-12-12，二次修正]` `DiffuseTap` 是**方向性**概念：
        // n_lobes 条 lobe 把**同一份**散射能量按立体角分配，`delay_s` 全部相同。
        // 直接当 n 条独立脉冲叠加会**相干放大 n 倍**（实测 4.71 vs 直达 0.085 = +35 dB）。
        //
        // 而这里是**全向接收**：全向麦克风收到的散射能量 = 该反射的散射总量 `scattered`
        // （乘点源几何扩散 1/(d₁+d₂)）⇒ **只加一条到达**，方向性留给带 HRTF 的渲染器。
        for t in &taps {
            let refl = absorber.reflect(t);
            let g_emit = dir.gain(unit(sub(t.point, src)), aim);
            let a = 1.0 / (t.d1 + t.d2).max(1e-12);
            let pos = t.delay * fs;
            let i0 = pos.floor() as isize;
            let f = pos - i0 as f64;
            for b in 0..N_BANDS {
                let amp = a * refl.scattered[b].max(0.0).sqrt() * g_emit[b];
                for (off, w) in [(0isize, 1.0 - f), (1, f)] {
                    let i = i0 + off;
                    if i >= 0 && (i as usize) < n { pw[b][i as usize] += amp * amp * w }
                }
            }
        }
        for b in 0..N_BANDS { for i in 0..n { if pw[b][i] > 0.0 { bands[b][i] = bands[b][i].hypot(pw[b][i].sqrt()).copysign(bands[b][i]) } } }
    }
    OmniIr { fs, bands, n_early: taps.len(), direct_s: dly, n_diffr: 0, nodes: is.nodes, truncated: is.truncated }
}

/// 把一个（逐带增益的）脉冲写进各带 IR，带线性插值（分数延迟）。
/// 带**一阶衍射（UTD）**的版本：在上面的基础上追加经板边的绕射 tap。
///
/// # 为什么需要（`[实测]` 依据）
///
/// BRAS RS4 的 LS3→MP3 实测 IR 在 **23.95 ms** 有一个 −17 dB 的峰，
/// 而"直达(19.18) + 一次镜面反射(22.16)"模型里**没有对应物**。
/// BRAS 把 RS4 归为"单次反射"是指主现象；9 块板有真实的边，边绕射照样存在。
///
/// `[口径]` UTD 的幅度是**相对自由场**的（`diffracted_over_free`），
/// 所以这里把每带的增益写成 `D · e^{-jk·excess}` 的幅值 × 1/(总路径) 的几何扩散。
pub fn simulate_dir_diff(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    min_excess_m: f64,
) -> OmniIr {
    simulate_dir_diff_full(mesh, absorber, src, rcv, fs, duration_s, dir, aim, min_excess_m, true)
}
// ⚠️ `[删除 2026-12-14，AUDIT A2]` 这里曾有一个 `simulate_dir_diff_lit`（394 行）。
//
// 它 2026-12-14 之后**零调用**（只在注释里被提到），而 `doc/EVAL09` 却写明
// "`simulate_dir_diff_general` 是**唯一入口**" —— 文档与代码矛盾。
//
// 后果已经在真实工作中出现过：本轮加进度埋点时只加进了 `general`，`_lit` 那份自然没有；
// 若将来在 `general` 里修物理 bug，`_lit` 会静默地保持错误。
//
// `--diff-lit`（"受照区也算衍射"）的行为**已被 `general` 完整覆盖**：
// 它把 `lit_ok` 作为参数传下去（`simulate_dir_diff_general(..., lit_ok=true)`）。
// ⇒ 现在"受照区衍射"只有**一条**实现路径。


#[allow(clippy::too_many_arguments)]
fn simulate_dir_diff_full(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    min_excess_m: f64, require_shadow: bool,
) -> OmniIr {
    // ⚠️ `[2026-12-14]` UTD 的**复振幅必须带相位**：旧实现只取模再 `splat`，
    // 同一时刻附近的多条棱（RS5 有 4 条：顶棱 + 两侧棱）会**同相叠加**，
    // 实测比经典刀口参考偏强 4–8 dB（低频率最差）。相位取 `diffracted_over_free` 的辐角，
    // 由 `synth_coherent` 在窗内做**复数**求和。
    let groups = early::plane_groups(mesh, 0.5, 1e-3);
    let occ = Occluder::new(mesh);
    // `EVAL13 §11`：junction 候选表用 BVH 预计算（broad phase），窄相位代码不变
    let ed = edges::extract_edges_indexed(mesh, 20.0, occ.bvh(), 1e-3);
    let tol = 1e-3;
    let mut arrivals: Vec<Arrival> = Vec::new();
    let zero = [0.0f64; N_BANDS];

    let d0 = sub(rcv, src);
    let r0 = norm(d0);
    if !occ.blocked_ray(src, unit(d0), 1e-9, r0 - tol, None) {
        let g = dir.gain(unit(d0), aim);
        arrivals.push(Arrival {
            d: r0 / 343.0, amp: std::array::from_fn(|b| g[b] / r0.max(1e-6)), ph: zero, coherent: true,
        });
    }
    let pure = reflective_taps(mesh, &groups, &occ, src, rcv, duration_s, tol, true, &[], 343.0);
    let n_early = pure.len();
    for (t, fz) in &pure {
        let spec = absorber.specular_path(&t.path, &groups);
        let g = dir.gain(unit(sub(t.point, src)), aim);
        let a = t.image_gain;
        arrivals.push(Arrival {
            d: t.delay,
            amp: std::array::from_fn(|b| spec[b] * a * g[b] * fz[b]),
            ph: zero, coherent: true,
        });
    }

    let mut n_diff = 0usize;
    let paths = edges::diffraction_paths_checked(&occ, &ed, src, rcv, min_excess_m, &[], require_shadow, &|_| true);
    for pth in &paths {
        let geo = rart_core::render::diffraction::WedgeGeom {
            n: pth.wedge_n, s: pth.s, r: pth.r, phi_s: pth.phi_s, phi_r: pth.phi_r,
            sin2_beta0: pth.sin2_beta0,
            // 生产默认：声学**硬**面（MDF / 混凝土 / 瓷砖）。Kirchhoff 参照解对应 −1（软边界），
            // 两者差 0.4–2.3 dB 是**物理差异**，见 EVAL01 §34。
            reflection_sign: 1.0,
        };
        let g_emit = dir.gain(unit(sub(pth.point, src)), aim);
        let mut amp = [0.0f64; N_BANDS];
        let mut ph = [0.0f64; N_BANDS];
        for b in 0..N_BANDS {
            let k = 2.0 * std::f64::consts::PI * CENTERS[b] / 343.0;
            let (re, im) = geo.diffracted_over_free(k);
            amp[b] = (re * re + im * im).sqrt() / pth.length.max(1e-6) * g_emit[b];
            ph[b] = im.atan2(re);
        }
        arrivals.push(Arrival { d: pth.length / 343.0, amp, ph, coherent: true });
        n_diff += 1;
    }

    let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0f64; n]; N_BANDS];
    let win_ms: f64 = std::env::var("OMNI_WIN_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    synth_coherent(&arrivals, &mut bands, fs, n, win_ms * 1e-3);
    OmniIr { fs, bands, n_early, direct_s: r0 / 343.0, n_diffr: n_diff, nodes: 0, truncated: false }
}

// Both WedgeGeom::bare and the BTM integral return Cartesian components.
fn cascade(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

// Arrival carries the residual phase. The synthesizer supplies -omega * delay.
fn residual_phase(field_phase: f64, frequency: f64, delay: f64) -> f64 {
    field_phase + std::f64::consts::TAU * frequency * delay
}

// Unfolded ray runs from the final source image to the edge. Undo the
// reflections in reverse order to recover the actual launch direction.
fn launch_direction(mut ray: [f64; 3], chain: &[u32], groups: &[early::PlaneGroup]) -> [f64; 3] {
    for &i in chain.iter().rev() {
        let n = groups[i as usize].normal;
        let dot = ray[0]*n[0] + ray[1]*n[1] + ray[2]*n[2];
        for j in 0..3 { ray[j] -= 2.0 * dot * n[j]; }
    }
    unit(ray)
}

/// 二次衍射中一段的 UTD 系数 (Re D, Im D)。
/// 用 `WedgeGeom` 的角度约定：以棱为参考，算 ps/q 与 q/pr 在垂直棱平面内的极角。
fn double_edge_d(mesh: &MeshData, e: &edges::Edge, a: [f64; 3], q: [f64; 3], c: [f64; 3],
                  k: f64, s_eff: f64) -> (f64, f64) {
    // ⚠️ `[2026-12-14 重写，见 EVAL13 §3/§4.2]`
    // 关键：角度参考**必须与单棱路径同一口径**（`edges::edge_frame`：棱中点→相邻三角质心）。
    // UTD 同时用 `φ−φ'` 与 `φ+φ'`，**对整体平移不为零** ⇒ 随手挑 `+x` 当 t1 会让双棱错而单棱"看起来对"。
    // 第一次实现就是挑了 `proj(+x)`，缝的对拍因此差 3.6 dB。
    let (phi_s, phi_r) = edges::double_angles(mesh, e, a, c);
    let g = rart_core::render::diffraction::WedgeGeom {
        n: e.wedge_n,
        s: s_eff, r: norm(sub(c, q)),
        phi_s, phi_r,
        sin2_beta0: 1.0, reflection_sign: 1.0,
    };
    let _ = q;
    g.bare(k)
}

/// 把一个点对**所有平面组**做至多 `max_k` 次镜像，返回 `(镜像点, 经过的组序列)`。
///
/// `[通用性]` 不假设"只有一个地面"：RS5 是 2 组（地面+薄屏），房间是 6~28 组，
/// 这里全部一视同仁。同位置的镜像会去重（单平面的 x2 等于 x0 那种）。
pub fn images_of(
    p: [f64; 3], groups: &[early::PlaneGroup], max_k: u8,
) -> Vec<([f64; 3], Vec<u32>)> {
    let mut out: Vec<([f64; 3], Vec<u32>)> = vec![(p, Vec::new())];
    let mut frontier: Vec<([f64; 3], Vec<u32>)> = vec![(p, Vec::new())];
    for _ in 0..max_k {
        let mut next = Vec::new();
        for (q, path) in &frontier {
            for (gi, g) in groups.iter().enumerate() {
                if path.last() == Some(&(gi as u32)) { continue }  // 同面不连续
                let d = g.normal[0] * q[0] + g.normal[1] * q[1] + g.normal[2] * q[2] - g.offset;
                let m = [q[0] - 2.0 * d * g.normal[0],
                         q[1] - 2.0 * d * g.normal[1],
                         q[2] - 2.0 * d * g.normal[2]];
                // 去重（同位置 + 同路径长度意义下视为同一个）
                if out.iter().any(|(o, _)| (o[0]-m[0]).abs() < 1e-6
                    && (o[1]-m[1]).abs() < 1e-6 && (o[2]-m[2]).abs() < 1e-6) { continue }
                let mut np = path.clone();
                np.push(gi as u32);
                next.push((m, np));
            }
        }
        out.extend(next.iter().cloned());
        frontier = next;
    }
    out
}

/// 点到三角形的最近距离（用于有限反射面的边缘距离）。
fn dist_point_seg(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = sub(b, a);
    let ap = sub(p, a);
    let d = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if d < 1e-18 { 0.0 } else {
        ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / d).clamp(0.0, 1.0)
    };
    norm(sub(p, [a[0] + t * ab[0], a[1] + t * ab[1], a[2] + t * ab[2]]))
}

/// 反射点到该平面组**边界**的距离；点在面内则为 0。
pub fn distance_to_group(mesh: &MeshData, g: &early::PlaneGroup, p: [f64; 3]) -> f64 {
    if early::point_in_group_tri(mesh, g, p, 1e-9).is_some() { return 0.0 }
    let mut best = f64::INFINITY;
    for &ti in &g.tris {
        let t = mesh.tri(ti as usize);
        for k in 0..3 { best = best.min(dist_point_seg(p, t[k], t[(k + 1) % 3])) }
    }
    best
}

/// **有限反射面的 Fresnel 区修正**（`[实测]` 依据：BRAS RS4 offCenter 的 LS4 = −6.0 dB）
///
/// # 物理
///
/// 无限面时反射振幅 = 1（相对自由场镜像）。面在**第一 Fresnel 区**里被截断时，
/// 反射振幅降为 `|F(v)|/√2`，其中
/// `v = √(2/λ·(1/d₁ + 1/d₂))·Δ`、`Δ` = 反射点到面边缘的距离（面内为 0）。
///
/// - `v = 0`（反射点正好在边上）⇒ `|F|/√2 = 0.5` ⇒ **−6.02 dB**
///   `[实测]` RS4 offCenter LS4 正是 **−6.0 dB**（反射点落在板边 y=−0.340）
/// - `v ≳ 1.5`（远离边缘）⇒ ≈ 1（无衰减）
///
/// ⇒ 这比"把 108 条板边全部当作衍射体"正确得多，而且**50 行就够**。
fn fresnel_edge_factor(v: f64) -> f64 {
    let (s_, c_) = rart_core::render::diffraction::fresnel_s_c(v);
    let re = 0.5 - s_;
    let im = 0.5 - c_;
    ((re * re + im * im) / 2.0).sqrt()
}

/// 一阶反射候选（**含有限面 Fresnel 修正**），逐带返回 (tap, Fresnel 因子)。
///
/// `[为什么不用 image_sources 的返回值就够了]` 它要求反射点严格落在面内；
/// 而 RS4 offCenter 的反射点**正好落在板边**（y=−0.340 = 板与缝的分界），
/// 于是被整条丢弃、实测却是 −6.0 dB（= 0.5 振幅 = Fresnel 第一区边界值）。
/// ⇒ 这里把"落在面外但离边不远"的候选也收进来，用 Fresnel 因子连续过渡。
fn reflective_taps(
    mesh: &MeshData, groups: &[early::PlaneGroup], occ: &Occluder<'_>,
    src: [f64; 3], rcv: [f64; 3], duration_s: f64, tol: f64, fresnel_edge: bool,
    skip_groups: &[usize], c: f64,
) -> Vec<(early::EarlyTap, [f64; N_BANDS])> {
    let opts = EarlyOpts { c, tau_max: duration_s, tol };
    let taps = early::image_sources(occ, mesh, groups, src, rcv, &opts, 1, 0).taps;
    augment_reflections(mesh, groups, occ, src, rcv, duration_s, tol, fresnel_edge,
        skip_groups, c, taps)
}

#[allow(clippy::too_many_arguments)]
fn augment_reflections(
    mesh: &MeshData, groups: &[early::PlaneGroup], occ: &Occluder<'_>,
    src: [f64; 3], rcv: [f64; 3], duration_s: f64, tol: f64, fresnel_edge: bool,
    skip_groups: &[usize], c: f64, taps: Vec<early::EarlyTap>,
) -> Vec<(early::EarlyTap, [f64; N_BANDS])> {
    let mut out: Vec<_> = taps
        .into_iter()
        .filter(|t| t.order > 1 || !skip_groups.contains(&t.group))
        .map(|t| (t, [1.0; N_BANDS])).collect();
    if !fresnel_edge { return out }
    let policies = early::plane_group_side_policies(occ, mesh, groups, src);
    for (gi, g) in groups.iter().enumerate() {
        if skip_groups.contains(&gi) { continue }
        let n = g.normal;
        // ⚠️ 必须用**源镜像**与收点的连线求交（源/收都在面同侧时直连线不过平面）
        let ds = n[0] * src[0] + n[1] * src[1] + n[2] * src[2] - g.offset;
        let dr = n[0] * rcv[0] + n[1] * rcv[1] + n[2] * rcv[2] - g.offset;
        if ds * dr <= 0.0 || policies[gi].rejects_signed_dist(ds)
            || policies[gi].rejects_signed_dist(dr) { continue }
        let s_img = [src[0] - 2.0 * ds * n[0], src[1] - 2.0 * ds * n[1], src[2] - 2.0 * ds * n[2]];
        let den = n[0] * (rcv[0] - s_img[0]) + n[1] * (rcv[1] - s_img[1]) + n[2] * (rcv[2] - s_img[2]);
        if den.abs() < 1e-12 { continue }
        let tpar = (g.offset - (n[0] * s_img[0] + n[1] * s_img[1] + n[2] * s_img[2])) / den;
        if !(tpar > 1e-9 && tpar < 1.0 - 1e-9) { continue }
        let x = [s_img[0] + tpar * (rcv[0] - s_img[0]),
                 s_img[1] + tpar * (rcv[1] - s_img[1]),
                 s_img[2] + tpar * (rcv[2] - s_img[2])];
        let d1 = norm(sub(x, src)); let d2 = norm(sub(rcv, x));
        let tau = (d1 + d2) / c;
        if tau > duration_s || d1 <= tol || d2 <= tol { continue }
        let incidence = (ds.abs() / d1).clamp(0.0, 1.0).acos();
        if out.iter().any(|(t, _)| t.order == 1 && t.group == gi) { continue }  // 只排除同一组已有的镜面路径
        if occ.blocked_ray(src, unit(sub(x, src)), 1e-9, d1 - tol, None) { continue }
        if occ.blocked_ray(x, unit(sub(rcv, x)), 1e-9, d2 - tol, None) { continue }
        // Seam guard: prevent Fresnel-edge fallback from re-injecting a specular reflection blocked by a partition at `x`
        let step_a = (tol * 1.5).min(0.25 * d1);
        let step_b = (tol * 1.5).min(0.25 * d2);
        let u_in = unit(sub(src, x));
        let u_out = unit(sub(rcv, x));
        let p_in = [x[0] + step_a * u_in[0], x[1] + step_a * u_in[1], x[2] + step_a * u_in[2]];
        let p_out = [x[0] + step_b * u_out[0], x[1] + step_b * u_out[1], x[2] + step_b * u_out[2]];
        if occ.blocked_excluding(p_in, p_out, None, &g.tris) { continue }
        let gap = distance_to_group(mesh, g, x);
        // ⚠️ 只有"反射点落在该面**附近**"才有 Fresnel 截断意义：
        // 用面的自身尺度 √area 做门槛（薄板的 25 mm 侧面 √area≈0.13 ⇒ 门槛 0.065，
        // 那些"几乎与直达重合"的伪候选会被挡掉；0.68 m 的板面门槛 0.34，offCenter 的边上反射点通过）。
        let scale = g.area.max(1e-9).sqrt();
        if gap > 0.5 * scale { continue }
        let fz: [f64; N_BANDS] = std::array::from_fn(|b| {
            if gap <= 0.0 { return 1.0 }
            let lam = c / CENTERS[b];
            let v = (2.0 / lam * (1.0 / d1.max(1e-6) + 1.0 / d2.max(1e-6))).sqrt() * gap;
            fresnel_edge_factor(v)
        });
        out.push((early::EarlyTap {
            delay: tau, direction: unit(sub(rcv, x)),
            spread_gain: 1.0 / (d1 * d2).sqrt(), image_gain: 1.0 / (d1 + d2).max(1e-12),
            d1, d2, point: x, group: gi, incidence,
            material: g.material.clone(), path: vec![(gi as u32, incidence)], order: 1,
            edge_gap_m: gap,
        }, fz));
    }
    out
}

/// 校验一条镜像链是否**物理可行**：每个反射点必须落在该平面组的**有限多边形内**。
///
/// `[为什么必须]` `[实测]` RS5 里源与收**分处薄屏两侧**，把源镜像过薄屏后得到的点
/// 与收点几乎重合、且连线**根本不穿过薄屏平面** ⇒ "反射后再衍射"这条链不存在。
/// 不校验就会给同一个到达（18.22 ms）叠加多条假 tap，把第一个峰抬高 16 dB。
///
/// `[通用性]` 与场景无关：任何有限面（板、阵列、墙）都适用；大平面（地面）恒为真。
fn chain_feasible(
    groups: &[early::PlaneGroup], mesh: &MeshData, occ: &Occluder<'_>, chain: &[u32],
    start: [f64; 3], end: [f64; 3], tol: f64,
) -> bool {
    // `end` 必须是**真实路径的下一个点**（衍射点 q，或对侧端点）。
    // `[踩过]` 传镜像点本身会让 den = 0，所有链都被判不可行。
    if chain.is_empty() { return true }
    let mut imgs = Vec::with_capacity(chain.len() + 1);
    imgs.push(start);
    for gi in chain {
        let g = &groups[*gi as usize];
        let p = *imgs.last().unwrap();
        let d = g.normal[0] * p[0] + g.normal[1] * p[1] + g.normal[2] * p[2] - g.offset;
        imgs.push([p[0] - 2.0 * d * g.normal[0],
                   p[1] - 2.0 * d * g.normal[1],
                   p[2] - 2.0 * d * g.normal[2]]);
    }
    let mut pts = vec![[0.0f64; 3]; chain.len()];
    let mut cur = end;
    for i in (0..chain.len()).rev() {
        let g = &groups[chain[i] as usize];
        let a = imgs[i + 1];
        let den = g.normal[0] * (cur[0] - a[0]) + g.normal[1] * (cur[1] - a[1]) + g.normal[2] * (cur[2] - a[2]);
        if den.abs() < 1e-12 { return false }
        let t = (g.offset - (g.normal[0] * a[0] + g.normal[1] * a[1] + g.normal[2] * a[2])) / den;
        if !(0.0..=1.0).contains(&t) { return false }
        let p = [a[0] + t * (cur[0] - a[0]), a[1] + t * (cur[1] - a[1]), a[2] + t * (cur[2] - a[2])];
        // ⚠️ `[2026-12-14]` 反射点必须在**严格内部**（离组边界 ≥1 mm），不接受边界点。
        //    否则"镜像薄屏自己的平面"会给出反射点==衍射点的**退化路径**：路程相同、`φ` 翻到材料侧、
        //    UTD 支路变号 ⇒ 与直射衍射**相干抵消**（实测 RS5 把 18.22 ms 从 −3.9 dB 打到 −48.1 dB）。
        if !early::strict_inside_group(mesh, g, p, tol, 1e-3) { return false }
        // 另外：反射点不得与链的下一个路点重合（同一件事的廉价兜底）
        if norm(sub(p, cur)) < 1e-6 { return false }
        pts[i] = p;
        cur = p;
    }
    // ⛔ **R5（`EVAL11 §3`）：真实折线的每一段都必须无遮挡。**
    //
    // `[实测 RS6，2026-12-14]` 之前这里只验"点在面内"、**不做遮挡**，而调用方的遮挡检查用的是
    // **镜像点**（位于物体另一侧）⇒ "真实折线被物体挡住"永远查不出来。后果：
    // RS6 的「源 → 箱顶反射点」被箱体挡住（1 个交点）却仍被当成合法路径，在 19.18 ms 造出一条
    // **−10.6 dB** 的假到达（只比首达弱 1.1 dB），压过真实的透射，把首达判据推错 1.45 ms。
    //
    // 口径：逐段 `(prev → pts[i])` 用**全网格**判遮挡，只排除**本链用到的反射面**
    // （否则"贴着反射面出射"那一段会被自己挡住）；与 `EVAL09 §2.1` 的两集分离一致。
    let mut exclude: Vec<u32> = Vec::new();
    for gi in chain {
        if let Some(g) = groups.get(*gi as usize) { exclude.extend_from_slice(&g.tris) }
    }
    let mut prev = start;
    for p in pts.iter() {
        if occ.blocked_excluding(prev, *p, None, &exclude) { return false }
        prev = *p;
    }
    if occ.blocked_excluding(prev, end, None, &exclude) { return false }
    true
}

/// 一个"待叠加"的到达：延迟 + 逐带（幅值, 相位）。
#[derive(Clone, Copy)]
pub struct Arrival {
    d: f64,
    amp: [f64; N_BANDS],
    ph: [f64; N_BANDS],
    /// `true` = 相位确定（直达/镜面/衍射）→ 相干求和；
    /// `false` = 散射（Lambert 子 tap）→ **按功率相加**（散射相位随机）。
    coherent: bool,
}

const CENTERS: [f64; N_BANDS] = rart_core::room::absorption::OCTAVE_CENTERS_HZ;

/// **相干叠加**：把落在同一时间窗内的到达按复数相加，再取模。
///
/// # 为什么要相干（用户定的方向，物理依据明确）
///
/// 人耳对**绝对相位**不敏感，但对**相位差造成的幅值变化**（干涉、梳状滤波）极其敏感。
/// `[实测]` RS5 里 18.22 ms 那一族有 6 条同时到达的路径，非相干相加会把它抬高十几 dB；
/// 而真实的多路径是相干的——可能相长、也可能相消。
///
/// 口径：在第 b 带的中心频率上，把每个到达看成复数 `a·e^{j(φ−ω_c τ)}`；
/// 时间窗内求和得 `S`，只输出 `|S|`（放在能量重心处）。不同窗之间互不相干
/// —— 因为它们在带内已被时间分辨，相对相位不再影响可闻结果。
pub fn synth_coherent(
    arrivals: &[Arrival], bands: &mut [Vec<f64>], fs: f64, n: usize, window_s: f64,
) {
    let synth_mode = std::env::var("OMNI_SYNTH_MODE").unwrap_or_default();
    if synth_mode.eq_ignore_ascii_case("bandpass") || synth_mode.eq_ignore_ascii_case("fft") {
        synth_bandpass_fft(arrivals, bands, fs, n);
        return;
    }
    let win_mode = std::env::var("OMNI_WIN_MODE").unwrap_or_default();
    let band_windows = if win_mode.eq_ignore_ascii_case("band") || win_mode.eq_ignore_ascii_case("octave") {
        // Physical octave coherence time T_coh(f_c) = 1 / Delta_f = sqrt(2) / f_c.
        // If OMNI_WIN_MS is explicitly set, scale from that 1 kHz base; else use 1.414 ms at 1 kHz.
        let base_1k = if std::env::var("OMNI_WIN_MS").is_ok() { window_s } else { std::f64::consts::SQRT_2 * 1e-3 };
        let max_win_s = std::env::var("OMNI_WIN_MAX_MS")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(3.5) * 1e-3;
        std::array::from_fn(|b| (base_1k * 1000.0 / CENTERS[b]).clamp(0.35e-3, max_win_s))
    } else {
        [window_s; N_BANDS]
    };
    let default_sub = if win_mode.eq_ignore_ascii_case("band") || win_mode.eq_ignore_ascii_case("octave") { 9 } else { 1 };
    let n_sub: usize = std::env::var("OMNI_SUBBANDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&k| (1..=65).contains(&k))
        .unwrap_or(default_sub);
    synth_coherent_band_windows(arrivals, bands, fs, n, band_windows, n_sub);
}

/// Coherent synthesis with `n_sub` log-spaced sub-frequencies per octave band (`n_sub = 1` = center frequency)
/// and a uniform cluster window `window_s`.
pub fn synth_coherent_subbands(
    arrivals: &[Arrival], bands: &mut [Vec<f64>], fs: f64, n: usize, window_s: f64, n_sub: usize,
) {
    synth_coherent_band_windows(arrivals, bands, fs, n, [window_s; N_BANDS], n_sub);
}

/// Coherent synthesis with per-band cluster windows `window_s[b]` and `n_sub` log-spaced sub-frequencies
/// per octave band. Each arrival carries its propagation-phase-free residual phase `ph[b]`, so the
/// propagation phase `-2π f_{b,j} d` is counted strictly once per sub-frequency.
pub fn synth_coherent_band_windows(
    arrivals: &[Arrival], bands: &mut [Vec<f64>], fs: f64, n: usize, window_s: [f64; N_BANDS], n_sub: usize,
) {
    let ns = n_sub.max(1);
    let mut sub_mul = Vec::with_capacity(ns);
    for j in 0..ns {
        let u = if ns == 1 { 0.0 } else { (j as f64 + 0.5) / ns as f64 - 0.5 };
        sub_mul.push(2.0_f64.powf(u));
    }
    // ── 先处理**相干**（直达/镜面/衍射）：窗内逐子频点复数求和，带内按功率平均
    for b in 0..N_BANDS {
        let win_b = window_s[b];
        let mut v: Vec<(f64, f64, f64)> = arrivals.iter()
            .filter(|a| a.coherent)
            .map(|a| (a.d, a.amp[b], a.ph[b]))
            .filter(|(_, a, _)| *a > 0.0)
            .collect();
        v.sort_by(|x, y| x.0.total_cmp(&y.0));
        let w0 = 2.0 * std::f64::consts::PI * CENTERS[b];
        let mut k = 0usize;
        while k < v.len() {
            let mut m = k;
            while m + 1 < v.len() && v[m + 1].0 - v[k].0 <= win_b { m += 1 }
            let (mut esum, mut wsum) = (0.0f64, 0.0f64);
            for &(d, a, _) in &v[k..=m] {
                let e = a * a;
                esum += e;
                wsum += e * d;
            }
            let mag = if ns == 1 {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for &(d, a, ph) in &v[k..=m] {
                    let ang = ph - w0 * d;
                    re += a * ang.cos();
                    im += a * ang.sin();
                }
                (re * re + im * im).sqrt()
            } else {
                let mut p_acc = 0.0f64;
                for &mul in &sub_mul {
                    let w = w0 * mul;
                    let (mut re, mut im) = (0.0f64, 0.0f64);
                    for &(d, a, ph) in &v[k..=m] {
                        let ang = ph - w * d;
                        re += a * ang.cos();
                        im += a * ang.sin();
                    }
                    p_acc += re * re + im * im;
                }
                (p_acc / ns as f64).sqrt()
            };
            let dmean = if esum > 0.0 { wsum / esum } else { v[k].0 };
            if mag > 0.0 { splat(bands, fs, dmean, { let mut g = [0.0; N_BANDS]; g[b] = mag; g }, n) }
            k = m + 1;
        }
    }
    // ── 再做**不相干**（散射）：按功率逐样本累加，最后开方
    add_incoherent_scatter(arrivals, bands, fs, n);
}

fn add_incoherent_scatter(arrivals: &[Arrival], bands: &mut [Vec<f64>], fs: f64, n: usize) {
    for b in 0..N_BANDS {
        let mut pw = vec![0.0f64; n];
        for a in arrivals.iter().filter(|a| !a.coherent) {
            let amp = a.amp[b];
            if amp <= 0.0 { continue }
            let pos = a.d * fs;
            let i0 = pos.floor() as isize;
            let f = pos - i0 as f64;
            for (off, w) in [(0isize, 1.0 - f), (1, f)] {
                let i = i0 + off;
                if i >= 0 && (i as usize) < n { pw[i as usize] += amp * amp * w }
            }
        }
        for i in 0..n { if pw[i] > 0.0 { bands[b][i] = bands[b][i].hypot(pw[i].sqrt()).copysign(bands[b][i]) } }
    }
}

/// Exact radix-2 in-place inverse FFT: `x[t] = (1/N) * sum_k X[k] * exp(+j 2*pi k t / N)`.
fn ifft_radix2_inplace(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= n {
        let ang = std::f64::consts::TAU / len as f64; // +2pi/len for IFFT
        let (wlen_im, wlen_re) = ang.sin_cos();
        let half = len >> 1;
        let mut i = 0;
        while i < n {
            let (mut wr, mut wi) = (1.0f64, 0.0f64);
            for k in 0..half {
                let u_r = re[i + k];
                let u_i = im[i + k];
                let v_r = re[i + k + half] * wr - im[i + k + half] * wi;
                let v_i = re[i + k + half] * wi + im[i + k + half] * wr;
                re[i + k] = u_r + v_r;
                im[i + k] = u_i + v_i;
                re[i + k + half] = u_r - v_r;
                im[i + k + half] = u_i - v_i;
                let nwr = wr * wlen_re - wi * wlen_im;
                wi = wr * wlen_im + wi * wlen_re;
                wr = nwr;
            }
            i += len;
        }
        len <<= 1;
    }
    let inv_n = 1.0 / n as f64;
    for x in re.iter_mut() { *x *= inv_n; }
    for x in im.iter_mut() { *x *= inv_n; }
}

/// Exact Fourier octave-band coherent waveform synthesis (`OMNI_SYNTH_MODE=bandpass`).
///
/// For each octave band `b` (`[f_c/sqrt(2), f_c*sqrt(2)]`), synthesizes the exact frequency-domain
/// coherent sum `H_b(f_k) = sum_m a_m[b] * exp(j * (ph_m[b] - 2*pi*f_k*d_m))` across all FFT bins
/// in band `b` and transforms back to time domain via radix-2 IFFT.
///
/// Advantages over fixed-window sparse clustering:
/// - No arbitrary clustering window: coherence time `T_coh = sqrt(2)/f_c` emerges naturally
///   (125 Hz wavelets interfere coherently over ~8-11 ms while 4 kHz retains ~0.35 ms time resolution).
/// - Exact continuous fractional delay (`exp(-j 2*pi f d)`): eliminates 2-point linear `splat` bias.
/// - Single propagation phase per frequency bin; exact Parseval band-energy equivalence.
pub fn synth_bandpass_fft(arrivals: &[Arrival], bands: &mut [Vec<f64>], fs: f64, n: usize) {
    if n == 0 || fs <= 0.0 { return; }
    let nfft = (n * 2).next_power_of_two().max(4096);
    let df = fs / nfft as f64;
    let sqrt2 = std::f64::consts::SQRT_2;

    let mut re = vec![0.0f64; nfft];
    let mut im = vec![0.0f64; nfft];

    for b in 0..N_BANDS {
        let coh: Vec<(f64, f64, f64)> = arrivals.iter()
            .filter(|a| a.coherent && a.amp[b] > 0.0)
            .map(|a| (a.d, a.amp[b], a.ph[b]))
            .collect();
        if coh.is_empty() { continue; }
        re.fill(0.0);
        im.fill(0.0);
        let f_lo = CENTERS[b] / sqrt2;
        let f_hi = CENTERS[b] * sqrt2;
        // Flat passband across [f_lo, f_hi] with smooth raised-cosine skirts (+/-25% of band edge)
        // so time-domain wavelet tails decay as 1/t^3 (no brick-wall ringing or truncation loss).
        let f_lo_s = f_lo * 0.75;
        let f_hi_s = (f_hi * 1.25).min(0.49 * fs);
        let k_lo = ((f_lo_s / df).ceil() as usize).max(1);
        let k_hi = ((f_hi_s / df).floor() as usize).min(nfft / 2 - 1);
        for k in k_lo..=k_hi {
            let f = k as f64 * df;
            let taper = if f < f_lo {
                let u = ((f - f_lo_s) / (f_lo - f_lo_s).max(1e-9)).clamp(0.0, 1.0);
                0.5 - 0.5 * (std::f64::consts::PI * u).cos()
            } else if f > f_hi {
                let u = ((f_hi_s - f) / (f_hi_s - f_hi).max(1e-9)).clamp(0.0, 1.0);
                0.5 - 0.5 * (std::f64::consts::PI * u).cos()
            } else {
                1.0
            };
            if taper <= 0.0 { continue; }
            let w = std::f64::consts::TAU * f;
            let (mut sr, mut si) = (0.0f64, 0.0f64);
            for &(d, a, ph) in &coh {
                let (s, c) = (ph - w * d).sin_cos();
                sr += a * c;
                si += a * s;
            }
            sr *= taper;
            si *= taper;
            re[k] = sr;
            im[k] = si;
            // Conjugate symmetry for real time-domain impulse response
            re[nfft - k] = sr;
            im[nfft - k] = -si;
        }
        ifft_radix2_inplace(&mut re, &mut im);
        for i in 0..n {
            bands[b][i] += re[i];
        }
    }
    add_incoherent_scatter(arrivals, bands, fs, n);
}

/// **通用便宜解 + 相干叠加**：镜像展开 → 单次衍射（复数 UTD）→ 相干求和。
///
/// 覆盖 `反射^k → 衍射` 与 `衍射 → 反射^k`；不覆盖交替路径（需束追踪，EVAL01 §18.2）。
/// 给已算好的逐带 IR 施加**空气吸收**（逐带 `exp(−m_b·d)`，`d` 为该 tap 的路程）。
///
/// 用于自由场/板阵列类场景（`sim-rs`）：`m_b` 与房间侧用**同一个** ISO 9613-1 公式，
/// 这样"统一口径"不是靠人肉约定。
pub fn apply_air(ir: &mut OmniIr, m: &[f64; N_BANDS]) {
    apply_air_at_speed(ir, m, 343.0)
}

/// Convert sample time back to distance using the simulation speed.
pub fn apply_air_at_speed(ir: &mut OmniIr, m: &[f64; N_BANDS], c: f64) {
    let n = ir.bands.first().map(|b| b.len()).unwrap_or(0);
    for b in 0..N_BANDS {
        let mb = m[b];
        if mb <= 0.0 { continue }
        // 逐样本按"该样本对应的时间 × c"近似路程：自由场里 t·c 即路程
        for i in 0..n {
            let dist = i as f64 / ir.fs * c;
            ir.bands[b][i] *= (-mb * dist).exp();
        }
    }
}

/// **厚体版**衍射仿真：与 [`simulate_dir_diff`] 相同，但逐棱可见性排除物件自身的面。
///
/// `[实测 RS6]` 用于"厚物件挡视线"（0.72 m 厚 MDF 矮墙）：不做自排除时两条轮廓棱都被
/// 自己挡住，首达会晚 3.5 ms（21.5 而非 17.95 ms）。`min_excess` 必须 > 0（建议 0.01 m）。
pub fn simulate_dir_diff_patch_self(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    min_excess_m: f64,
) -> OmniIr {
    // ⚠️ `[2026-12-14]` UTD 的**复振幅必须带相位**：旧实现只取模再 `splat`，
    // 同一时刻附近的多条棱（RS5 有 4 条：顶棱 + 两侧棱）会**同相叠加**，
    // 实测比经典刀口参考偏强 4–8 dB（低频率最差）。相位取 `diffracted_over_free` 的辐角，
    // 由 `synth_coherent` 在窗内做**复数**求和。
    let groups = early::plane_groups(mesh, 0.5, 1e-3);
    let occ = Occluder::new(mesh);
    // `EVAL13 §11`：junction 候选表用 BVH 预计算（broad phase），窄相位代码不变
    let ed = edges::extract_edges_indexed(mesh, 20.0, occ.bvh(), 1e-3);
    let tol = 1e-3;
    let mut arrivals: Vec<Arrival> = Vec::new();
    let zero = [0.0f64; N_BANDS];

    let d0 = sub(rcv, src);
    let r0 = norm(d0);
    if !occ.blocked_ray(src, unit(d0), 1e-9, r0 - tol, None) {
        let g = dir.gain(unit(d0), aim);
        arrivals.push(Arrival {
            d: r0 / 343.0, amp: std::array::from_fn(|b| g[b] / r0.max(1e-6)), ph: zero, coherent: true,
        });
    }
    let pure = reflective_taps(mesh, &groups, &occ, src, rcv, duration_s, tol, true, &[], 343.0);
    let n_early = pure.len();
    for (t, fz) in &pure {
        let spec = absorber.specular_path(&t.path, &groups);
        let g = dir.gain(unit(sub(t.point, src)), aim);
        let a = t.image_gain;
        arrivals.push(Arrival {
            d: t.delay,
            amp: std::array::from_fn(|b| spec[b] * a * g[b] * fz[b]),
            ph: zero, coherent: true,
        });
    }

    let mut n_diff = 0usize;
    let paths = edges::diffraction_paths_patch_self(&occ, &ed, src, rcv, min_excess_m, &[], true, &|_| true);
    for pth in &paths {
        let geo = rart_core::render::diffraction::WedgeGeom {
            n: pth.wedge_n, s: pth.s, r: pth.r, phi_s: pth.phi_s, phi_r: pth.phi_r,
            sin2_beta0: pth.sin2_beta0, reflection_sign: 1.0,
        };
        let g_emit = dir.gain(unit(sub(pth.point, src)), aim);
        let mut amp = [0.0f64; N_BANDS];
        let mut ph = [0.0f64; N_BANDS];
        for b in 0..N_BANDS {
            let k = 2.0 * std::f64::consts::PI * CENTERS[b] / 343.0;
            let (re, im) = geo.diffracted_over_free(k);
            amp[b] = (re * re + im * im).sqrt() / pth.length.max(1e-6) * g_emit[b];
            ph[b] = im.atan2(re);
        }
        arrivals.push(Arrival { d: pth.length / 343.0, amp, ph, coherent: true });
        n_diff += 1;
    }

    let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0f64; n]; N_BANDS];
    let win_ms: f64 = std::env::var("OMNI_WIN_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    synth_coherent(&arrivals, &mut bands, fs, n, win_ms * 1e-3);
    OmniIr { fs, bands, n_early, direct_s: r0 / 343.0, n_diffr: n_diff, nodes: 0, truncated: false }
}

pub fn simulate_dir_diff_image(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    max_k: u8, min_excess: f64,
) -> OmniIr {
    simulate_dir_diff_general(mesh, absorber, src, rcv, fs, duration_s, dir, aim, max_k, min_excess, false)
}

/// **通用**的一阶衍射 + 反射链（`EVAL09`）：`max_k` 跳反射（源侧/接收侧各自独立），
/// 可见性用**两集分离**（阴影门只看反射面；衍射段另外排除棱所属连通体）。
///
/// `lit_ok = true` ⇒ 关掉"受照区不算衍射"的门（有限板在受照区的边绕射，RS2 需要）。
///
/// ⛔ **不该再有"按场景选路由"的开关**：k=0 就是原来的"单阶衍射"，k≥1 覆盖"反射+衍射"。
/// 两者的差别只是枚举范围，物理口径完全相同。
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_diff_general(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    max_k: u8, min_excess: f64, lit_ok: bool,
) -> OmniIr {
    let accel = SceneAccel::new(mesh, true);
    simulate_dir_diff_general_with(
        mesh, &accel, absorber, src, rcv, fs, duration_s, dir, aim, max_k, min_excess, lit_ok,
    )
}

/// Same as [`simulate_dir_diff_general`], reusing precomputed [`SceneAccel`] (groups, BVH, edges, components).
#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_diff_general_with(
    mesh: &MeshData, accel: &SceneAccel<'_>, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    max_k: u8, min_excess: f64, lit_ok: bool,
) -> OmniIr {
    simulate_dir_diff_general_with_at_speed(
        mesh, accel, absorber, src, rcv, fs, duration_s, dir, aim, max_k, min_excess, lit_ok, 343.0,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn simulate_dir_diff_general_with_at_speed(
    mesh: &MeshData, accel: &SceneAccel<'_>, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    fs: f64, duration_s: f64, dir: &Directivity, aim: [f64; 3],
    max_k: u8, min_excess: f64, lit_ok: bool,
    speed: f64,
) -> OmniIr {
    let n_lobes: usize = std::env::var("OMNI_LOBES").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let dbg_omni = std::env::var("OMNI_DEBUG").is_ok();
    let dbg_omni2 = std::env::var("OMNI_DEBUG2").is_ok();
    let dbg_omni5 = std::env::var("OMNI_DEBUG5").is_ok();
    let legacy_vis = std::env::var("OMNI_LEGACY_VIS").is_ok();
    // ── 进度埋点（`EVAL14`）：默认静默，`RART_PROGRESS=1` 时每阶段打一行
    let mut rep = rart_core::progress::Reporter::new("sim");
    let groups = &accel.groups;
    let occ = &accel.occ;
    let owned_edges;
    let ed: &[edges::Edge] = match accel.edges.as_deref() {
        Some(e) => e,
        None => {
            owned_edges = edges::extract_edges_indexed(mesh, 20.0, occ.bvh(), 1e-3);
            &owned_edges
        }
    };
    let owned_comp;
    let comp: &[u32] = match accel.comp.as_deref() {
        Some(c) => c,
        None => {
            owned_comp = edges::triangle_components(mesh);
            &owned_comp
        }
    };
    rep.note("prepared", "ready");
    let tol = 1e-3;
    let max_len = duration_s * speed;
    let mut arrivals: Vec<Arrival> = Vec::new();
    let zero = [0.0f64; N_BANDS];

    // ── 直达（被遮挡则不发）
    let d0 = sub(rcv, src);
    let r0 = norm(d0);
    if !occ.blocked_ray(src, unit(d0), 1e-9, r0 - tol, None) {
        let gc = dir.gain_complex(unit(d0), aim);
        arrivals.push(Arrival {
            d: r0 / speed,
            amp: std::array::from_fn(|b| gc[b].0.hypot(gc[b].1) / r0.max(1e-6)),
            ph: std::array::from_fn(|b| gc[b].1.atan2(gc[b].0)),
            coherent: true,
        });
    }

    // ── 纯镜面反射（一阶）：**有限面 Fresnel 修正**（见 reflective_taps）
    let pure = reflective_taps(mesh, groups, occ, src, rcv, duration_s, tol, true, &[], speed);
    let mut n_early = pure.len();
    for (t, fz) in &pure {
        let spec = absorber.specular_path(&t.path, groups);
        let gc = dir.gain_complex(unit(sub(t.point, src)), aim);
        let g: [f64; N_BANDS] = std::array::from_fn(|b| gc[b].0.hypot(gc[b].1));
        let a = t.image_gain;

        arrivals.push(Arrival {
            d: t.delay,
            amp: std::array::from_fn(|b| spec[b] * a * g[b] * fz[b]),
            ph: std::array::from_fn(|b| gc[b].1.atan2(gc[b].0)),
            coherent: true,
        });
        // ── **散射（档 2）**：Lambert 子 tap，能量口径 = (1−α)·s，不相干
        //
        // `[口径]` `Absorber::reflect` 的 `specular = √((1−s)(1−α))`、`scattered = (1−α)s`，
        // 两者能量相加 = (1−α) ⇒ `specular² + scattered` 恰好守恒，不会凭空多/少能量。
        if t.order == 1 {
            let refl = absorber.reflect(t);
            let normal = groups.get(t.group).map(|g| g.normal).unwrap_or([0.0, 0.0, 1.0]);
            let lobes = rart_core::render::graph::diffuse_taps(t, &refl, normal, n_lobes, 0x5EED);
            for dt in &lobes {
                arrivals.push(Arrival {
                    d: dt.delay_s,
                    amp: std::array::from_fn(|b| dt.gain[b] * g[b]),
                    ph: zero, coherent: false,
                });
            }
        }
    }

    // ── 衍射（含镜像对）：复数 UTD 系数
    let srcs = images_of(src, groups, max_k);
    let rcvs = images_of(rcv, groups, max_k);
    let mut n_diff = 0usize;
    // ⭐ 真正的墙在这儿：`srcs × rcvs` 个组合，每个都要跑一遍全棱枚举
    let n_combos = (srcs.len() * rcvs.len()) as u64;
    // 工作量权重：一次组合的成本随"镜像链长度"增长（`chain_feasible` 与排除面都更多）
    // ⇒ 事先把总权重算好，ETA 才不偏乐观（`EVAL14 §3` 有实测对照）
    // `[决策 2026-12-14，用户定]` ETA **就是"已做比例 × 已耗时"**，不做成本学习：
    // 进度条只给主观反馈，成本在组合间不均匀（CR3 前 20 % 组合吃掉 80 % 时间）反而说明
    // 任何"聪明"的估计都会在中间跳来跳去 —— 均匀递增的百分比比"忽高忽低的精确值"更可接受。
    let mut combo_i: u64 = 0;
    {
    let mut st = rep.stage("diffraction", Some(n_combos));
    for (si, sg) in &srcs {
        for (ri, rg) in &rcvs {
            combo_i += 1;
            if norm(sub(*ri, *si)) > max_len { continue }
            let mut exclude: Vec<u32> = Vec::new();
            for gi in sg.iter().chain(rg.iter()) {
                if let Some(g) = groups.get(*gi as usize) { exclude.extend_from_slice(&g.tris) }
            }
            // 逐带反射系数乘积（这一对镜像经过的面）
            let mut refl = [1.0f64; N_BANDS];
            for gi in sg.iter().chain(rg.iter()) {
                let mat = groups.get(*gi as usize).map(|g| g.material.as_str()).unwrap_or("");
                let mi = absorber.index_of(mat);
                for b in 0..N_BANDS {
                    let a = absorber.alpha_banded(mi, b, 0.0);
                    refl[b] *= (1.0 - a).clamp(0.0, 1.0).sqrt();
                }
            }
            let require_shadow = !lit_ok && sg.is_empty() && rg.is_empty();
            let check = |q: [f64; 3]| -> bool {
                chain_feasible(groups, mesh, occ, sg, src, q, tol)
                    && chain_feasible(groups, mesh, occ, rg, rcv, q, tol)
            };
            // ⚠️ `[2026-12-14]` **统一可见性口径（两集分离）**：阴影门只排除"镜像链用到的反射面"，
            //    衍射段可见性额外排除**棱所属连通体**（否则箱体的另一半顶面三角会挡住它自己的棱）。
            //    这正是 `--diff-patch-self`（能找 RS6 顶棱、不能叠镜像链）与 `--diffraction`
            //    （能叠镜像链、丢顶棱）两套互斥口径的病根。见 `edges::diffraction_paths_unified`。
            let paths = if legacy_vis {
                edges::diffraction_paths_checked(occ, ed, *si, *ri, min_excess, &exclude, require_shadow, &check)
            } else {
                // Unified visibility rejects interior-penetration and junction paths via wedge sector
                // and real occlusion; keep shadow-boundary paths where excess -> 0.
                edges::diffraction_paths_unified_max_len(occ, ed, *si, *ri, 0.0, max_len, &exclude, require_shadow, comp, &check)
            };
            for pth in &paths {
                let e_edge = &ed[pth.edge];
                // Exact grazing shadow-boundary weight (0.5): when a ray grazes a convex wedge face
                // (phi ≈ 0 or nπ) AND shifting slightly into the face hits an upstream/downstream
                // occluding edge, the ray lies right on that edge's shadow boundary where BTM passes
                // through zero, so single-edge UTD must carry the 0.5 shadow-boundary limit.
                let mut sb_weight = 1.0f64;
                if !e_edge.boundary && e_edge.convex {
                    let max_phi = e_edge.wedge_n * std::f64::consts::PI;
                    let skip = Some((e_edge.t1, e_edge.t2));
                    let grazing_n = |phi: f64| -> Option<[f64; 3]> {
                        if phi <= 1e-5 { Some(e_edge.n1) }
                        else if (max_phi - phi).abs() <= 1e-5 { Some(e_edge.n2) }
                        else { None }
                    };
                    for (end_pt, phi) in [(*si, pth.phi_s), (*ri, pth.phi_r)] {
                        if let Some(ng) = grazing_n(phi) {
                            let seg_len = norm(sub(pth.point, end_pt));
                            let eps = 1e-5_f64.min(0.01 * seg_len);
                            let p_in = [end_pt[0] - eps * ng[0], end_pt[1] - eps * ng[1], end_pt[2] - eps * ng[2]];
                            let q_in = [pth.point[0] - eps * ng[0], pth.point[1] - eps * ng[1], pth.point[2] - eps * ng[2]];
                            if occ.blocked_excluding(p_in, q_in, skip, &exclude) {
                                sb_weight *= 0.5;
                            }
                        }
                    }
                }
                let geo = rart_core::render::diffraction::WedgeGeom {
                    n: pth.wedge_n, s: pth.s, r: pth.r, phi_s: pth.phi_s, phi_r: pth.phi_r,
                    sin2_beta0: pth.sin2_beta0,
                    // 生产默认：声学**硬**面（MDF / 混凝土 / 瓷砖）。
                    // ⚠️ 不是"随便定的"：Kirchhoff 参照解对应 `−1`（软边界），
                    // 两者差 0.4–2.3 dB 是**物理差异**，见 EVAL01 §34。
                    reflection_sign: 1.0,
                };
                let gc_emit = dir.gain_complex(launch_direction(sub(pth.point, *si), sg, &groups), aim);
                let mut amp = [0.0f64; N_BANDS];
                let mut ph = [0.0f64; N_BANDS];
                for b in 0..N_BANDS {
                    let k = 2.0 * std::f64::consts::PI * CENTERS[b] / speed;
                    let (re, im) = geo.diffracted_over_free(k);
                    let mag = (re * re + im * im).sqrt();
                    let g_mag = gc_emit[b].0.hypot(gc_emit[b].1);
                    let g_ph = gc_emit[b].1.atan2(gc_emit[b].0);
                    amp[b] = mag / pth.length.max(1e-6) * refl[b] * g_mag * sb_weight;
                    ph[b] = im.atan2(re) + g_ph;
                }
                if dbg_omni2 {
                    let p0 = sub(pth.point, src);
                    let p1 = sub(rcv, pth.point);
                    let ang = |a: [f64; 3], b: [f64; 3]| {
                        let d = a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
                        (d / (norm(a) * norm(b)).max(1e-12)).clamp(-1.0, 1.0).acos().to_degrees()
                    };
                    eprintln!("  [D] t={:7.3} ms sg={:?} rg={:?} L={:.4} n={:.2} φs={:6.2} φr={:6.2} deg(seg)=S{:.1}/R{:.1}",
                              pth.length/speed*1e3, sg, rg, pth.length, pth.wedge_n,
                              pth.phi_s.to_degrees(), pth.phi_r.to_degrees(),
                              ang(p0, p1), ang(p1, sub(pth.point, [rcv[0], rcv[1], rcv[2]])));
                }
                arrivals.push(Arrival { d: pth.length / speed, amp, ph, coherent: true });
                n_diff += 1;
            }
            // 进度：单调递增的组合计数（`done/total` 由 Reporter 换算成百分比与 ETA）
            st.done(combo_i, &format!("src_chain{}x{}", sg.len(), rg.len()));
        }
    }
    drop(st);   // 阶段完成行（不受节流）
    }

    if dbg_omni {
        eprintln!("[arrivals] {} 条（coherent {} / incoherent {}）",
            arrivals.len(),
            arrivals.iter().filter(|a| a.coherent).count(),
            arrivals.iter().filter(|a| !a.coherent).count());
        let mut v: Vec<_> = arrivals.iter().map(|a| (a.d * 1e3, a.amp[3], a.coherent)).collect();
        v.sort_by(|x, y| x.0.total_cmp(&y.0));
        for (t, amp, coh) in v.iter().take(14) {
            eprintln!("   {:7.2} ms  amp(1kHz)={:.3e}  {}", t, amp, if *coh { "相干" } else { "散射" });
        }
    }
        // ── **二次衍射（棱→棱）**：穿开口（缝/门洞/走廊）需要绕两条棱。
    //    `[EVAL12 §6]` 一阶衍射算不出 RS6 的 19.09–19.68 ms；"缝棱→缝棱"能。
    //    `OMNI_DOUBLE=<max_pair_dist>` 控制（默认 0 = 关闭 ⇒ 与之前逐位一致）。
    //
    //    ⛔ **当前状态：未定标，禁止用于判据**（`EVAL12 §8`）。
    //    几何已证实"缝棱→缝棱"能给出实测的 6.40–6.85 m（纯几何，无参数）；
    //    但**幅度/相位定标没解决**：725 条路径加上去后，18.5 ms 的强峰从 −1.7 掉到 −10.8 dB
    //    （相干抵消），19.0–19.5 ms 也没变强 ⇒ `amp = |D1|·|D2|/L` 这个归一化是错的。
    //    正确做法：先建"两条平行半平面构成的缝"的**经典解 oracle**，定标双重 UTD 的
    //    归一化常数与相位参考（就像此前用刀口 oracle 定标单棱那样）。在此之前不许启用。
    let dpair: f64 = std::env::var("OMNI_DOUBLE").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    // ── `OMNI_DOUBLE_MODE=btm`：用**二重积分**（uniform）代替级联式（`EVAL15 §11`）
    //
    // ⚠️ `[2026-12-14 状态]` 管线已通，但**判据未过**（C4 未达标，见 `EVAL15 §11`）：
    //    * 级联式在贴面方向恒 0（结构性失效）；
    //    * 二重积分与 FDTD 在交错双墙上仍差 18 dB，且该对被我自己的几何门禁判为"不成立"
    //      （第二条棱落在第一楔的材料扇区）⇒ 说明适用范围比原设想窄。
    // 因此**默认关闭**，只用于继续排查。开启：
    //   OMNI_DOUBLE=<max_pair_dist> OMNI_DOUBLE_MODE=btm
    let mode = std::env::var("OMNI_DOUBLE_MODE").unwrap_or_default();
    if dpair > 0.0 && matches!(mode.as_str(), "btm" | "btm-images") {
        // Optional single reflection on each side of the edge pair. Only
        // real (folded) segments are visibility tested for reflected paths.
        let depth = usize::from(mode == "btm-images");
        let mut nd = 0usize;
        let mut n_invalid = 0usize;
        let mut integrate_pair = |si: [f64; 3], sg: &[u32], ri: [f64; 3], rg: &[u32]| {
            let pairs = rart_core::geom::parallel2d::directed_parallel_pairs(mesh, &ed, si, ri, 1e-3);
            for p in &pairs {
                if !p.valid { n_invalid += 1; continue }
                if p.d0 > dpair { continue }
                let (e1, e2) = (&ed[p.e1], &ed[p.e2]);
                // This integral uses one common wedge exponent.
                if (e1.wedge_n - e2.wedge_n).abs() > 1e-6 { continue }
                let mut g = rart_core::render::double_diffraction::DoubleGeom::from_pair(p);
                // Unfold the three legs along the common edge axis. Visibility
                // is tested at the stationary ray, not at arbitrary midpoints.
                let span = p.r_s + p.d0 + p.r_r;
                let at = |s: f64, bounds: (f64, f64)| {
                    let z = (p.z_s + (p.z_r - p.z_s) * s / span).clamp(bounds.0, bounds.1);
                    std::array::from_fn(|i| e1.dir[i] * z)
                };
                let t1: [f64; 3] = at(p.r_s, p.z1);
                let t2: [f64; 3] = at(p.r_s + p.d0, p.z2);
                let z0: f64 = (0..3).map(|i| (e2.a[i] - e1.a[i]) * e1.dir[i]).sum();
                let q1 = std::array::from_fn(|i| e1.a[i] + t1[i]);
                let q2 = std::array::from_fn(|i| e2.a[i] + t2[i] - z0 * e1.dir[i]);
                let blocked = |a, b| {
                    let d = sub(b, a);
                    norm(d) <= 2.0 * tol || occ.blocked_ray(a, unit(d), tol, norm(d) - tol, None)
                };
                let on_face = |phi: f64| phi.abs() < 1e-6
                    || (phi - std::f64::consts::PI / p.nu).abs() < 1e-6;
                let grazing_link = e1.convex && e2.convex && comp[e1.t1] == comp[e2.t1]
                    && on_face(p.th_a1) && on_face(p.th_b2);
                let mid_blocked = if grazing_link {
                    let n_g = if p.th_a1.abs() < 1e-6 { e1.n1 } else { e1.n2 };
                    let eps = 1e-5_f64.min(0.01 * norm(sub(q2, q1)));
                    let q1n = [q1[0] + eps * n_g[0], q1[1] + eps * n_g[1], q1[2] + eps * n_g[2]];
                    let q2n = [q2[0] + eps * n_g[0], q2[1] + eps * n_g[1], q2[2] + eps * n_g[2]];
                    blocked(q1n, q2n)
                } else {
                    blocked(q1, q2)
                };
                if edges::junction_with_candidates(e1, mesh, q1, tol).is_some()
                    || edges::junction_with_candidates(e2, mesh, q2, tol).is_some()
                    || mid_blocked
                    || (if sg.is_empty() { blocked(src, q1) } else {
                        !chain_feasible(&groups, mesh, &occ, sg, src, q1, tol)
                    })
                    || (if rg.is_empty() { blocked(q2, rcv) } else {
                        !chain_feasible(&groups, mesh, &occ, rg, rcv, q2, tol)
                    }) {
                    n_invalid += 1;
                    continue;
                }
                // Half weight for a grazing link on the same connected rigid face.
                if grazing_link {
                    g.weight = 0.5;
                }
                // 网格步长：`[实测]` 薄屏要求 dz ≲ d0（EVAL15 §10.3）⇒ 取二者更细
                let dz = (speed / (8.5 * CENTERS[N_BANDS - 1]))
                    .min(p.d0.max(1e-4) / 4.0);
                let gc_emit = dir.gain_complex(launch_direction(sub(q1, si), sg, &groups), aim);
                let mut g_emit: [f64; N_BANDS] = std::array::from_fn(|b| gc_emit[b].0.hypot(gc_emit[b].1));
                let g_ph: [f64; N_BANDS] = std::array::from_fn(|b| gc_emit[b].1.atan2(gc_emit[b].0));
                for (chain, ray) in [(sg, unit(sub(q1, si))), (rg, unit(sub(q2, ri)))] {
                    for &gi in chain {
                        let group = &groups[gi as usize];
                        let cos = (0..3).map(|i| group.normal[i] * ray[i]).sum::<f64>();
                        let theta = cos.abs().min(1.0).acos();
                        let mat = absorber.index_of(&group.material);
                        for (b, gain) in g_emit.iter_mut().enumerate() {
                            let a = absorber.alpha_banded(mat, b, theta).clamp(0.0, 1.0);
                            let sc = absorber.scatter_band(mat, b).clamp(0.0, 1.0);
                            *gain *= ((1.0 - a) * (1.0 - sc)).sqrt();
                        }
                    }
                }
                let mut amp = [0.0f64; N_BANDS];
                let mut ph = [0.0f64; N_BANDS];
                let k0 = std::f64::consts::TAU * CENTERS[0] / speed;
                let fields = g.integrate_octaves::<N_BANDS>(k0, p.z1, p.z2, dz);
                for (b, (re, im)) in fields.into_iter().enumerate() {
                    amp[b] = (re * re + im * im).sqrt() * g_emit[b];
                    ph[b] = im.atan2(re) + g_ph[b];
                }
                let len = norm(sub(q1, si)) + norm(sub(q2, q1)) + norm(sub(ri, q2));
                let delay = len / speed;
                for b in 0..N_BANDS {
                    ph[b] = residual_phase(ph[b], CENTERS[b], delay);
                }
                arrivals.push(Arrival { d: delay, amp, ph, coherent: true });
                nd += 1;
            }
        };
        for (si, sg) in srcs.iter().filter(|(_, path)| path.len() <= depth) {
            for (ri, rg) in rcvs.iter().filter(|(_, path)| path.len() <= depth) {
                integrate_pair(*si, sg, *ri, rg);
            }
        }
        n_diff += nd;
        if std::env::var("OMNI_DEBUG").is_ok() {
            eprintln!("[双衍射·二重积分] {nd} 条（几何不成立 {} 条被跳过；max_pair={dpair} m）",
                      n_invalid);
        }
    } else if dpair > 0.0 {
        let dbl = edges::diffraction_paths_double(&occ, &ed, src, rcv, min_excess, dpair, &[], &comp);
        let mut nd = 0usize;
        for (i, j, q1, q2, total_len) in dbl {
            let g_emit = dir.gain(unit(sub(q1, src)), aim);
            let mut amp = [0.0f64; N_BANDS];
            let mut ph = [0.0f64; N_BANDS];
            for b in 0..N_BANDS {
                let k = 2.0 * std::f64::consts::PI * CENTERS[b] / speed;
                // 两个复系数相乘，再施加几何扩散。
                // s₁ = |src−q1|, s₂ = |q1−q2|, s₃ = |q2−rcv|
                let s1 = norm(sub(q1, src));
                let s2 = norm(sub(q2, q1));
                let s3 = norm(sub(rcv, q2));
                // spread 与 L₂ 的等效源距（棱 2 看到棱 1 的球面波）
                let spread = 1.0 / (s1 * s2 * s3 * (s1 + s2 + s3)).sqrt();
                let d1 = double_edge_d(mesh, &ed[i], src, q1, q2, k, s1);
                let d2 = double_edge_d(mesh, &ed[j], q1, q2, rcv, k, s1 + s2);
                if dbg_omni5 {
                    let (ps1, pr1) = edges::double_angles(mesh, &ed[i], src, q2);
                    let (ps2, pr2) = edges::double_angles(mesh, &ed[j], q1, rcv);
                    eprintln!("[DD] L={total_len:.4} n1={:.2} n2={:.2} φs1={:.3} φr1={:.3} φs2={:.3} φr2={:.3} |D1|=({:+.3e},{:+.3e}) |D2|=({:+.3e},{:+.3e}) spread={:.3e}",
                              ed[i].wedge_n, ed[j].wedge_n, ps1, pr1, ps2, pr2, d1.0, d1.1, d2.0, d2.1, spread);
                }
                let (re, im) = cascade(d1, d2);
                amp[b] = spread * re.hypot(im) * g_emit[b];
                ph[b] = im.atan2(re);
            }
            arrivals.push(Arrival { d: total_len / speed, amp, ph, coherent: true });
            nd += 1;
        }
        n_diff += nd;
        if std::env::var("OMNI_DEBUG").is_ok() {
            eprintln!("[双衍射] {nd} 条（max_pair={dpair} m）");
        }
    }

let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0f64; n]; N_BANDS];
    if dbg_omni {
        eprintln!("[arrivals] {} 条（coherent {} / incoherent {}）",
            arrivals.len(),
            arrivals.iter().filter(|a| a.coherent).count(),
            arrivals.iter().filter(|a| !a.coherent).count());
        let mut v: Vec<_> = arrivals.iter().map(|a| (a.d * 1e3, a.amp[3], a.coherent)).collect();
        v.sort_by(|x, y| x.0.total_cmp(&y.0));
        for (t, amp, coh) in v.iter().take(14) {
            eprintln!("   {:7.2} ms  amp(1kHz)={:.3e}  {}", t, amp, if *coh { "相干" } else { "散射" });
        }
    }
    // 窗宽：可用环境变量扫（倍频程带在 1 kHz 的相关时间约 1.4 ms）
    let win_ms: f64 = std::env::var("OMNI_WIN_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    {
        let mut st = rep.stage("synth", Some(arrivals.len() as u64));
        synth_coherent(&arrivals, &mut bands, fs, n, win_ms * 1e-3);
        st.done_force(arrivals.len() as u64, "taps");
    }
    rep.finish();
    n_early += 0;
    OmniIr { fs, bands, n_early, direct_s: r0 / speed, n_diffr: n_diff, nodes: 0, truncated: false }
}

fn splat(bands: &mut [Vec<f64>], fs: f64, t_s: f64, gain: [f64; N_BANDS], n: usize) {
    let pos = t_s * fs;
    let i0 = pos.floor() as isize;
    let f = pos - i0 as f64;
    if std::env::var("OMNI_DEBUG").is_ok() {
        eprintln!("[splat] t={:.4} ms  pos={:.3}  f={:.3}  1-f={:.3}  gain={:?}  样本数={}",
                  t_s * 1e3, pos, f, 1.0 - f,
                  gain.iter().map(|v| (*v * 1e4).round() / 1e4).collect::<Vec<_>>(), n);
        eprintln!("         → 写入 i={} (+{:.6}) 与 i={} (+{:.6})（band3 合计 {:.6}）",
                  i0, gain[3] * (1.0 - f), i0 + 1, gain[3] * f, gain[3]);
    }
    for (b, buf) in bands.iter_mut().enumerate() {
        for (off, w) in [(0isize, 1.0 - f), (1, f)] {
            let i = i0 + off;
            if i >= 0 && (i as usize) < n { buf[i as usize] += gain[b] * w }
        }
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn norm(a: [f64; 3]) -> f64 { (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt() }
fn unit(a: [f64; 3]) -> [f64; 3] {
    let n = norm(a);
    if n < 1e-12 { [1.0, 0.0, 0.0] } else { [a[0] / n, a[1] / n, a[2] / n] }
}

/// **统计晚场尾**：按 Sabine `T60_b` 生成指数衰减噪声，电平由**扩散场功率平衡**定。
///
/// # 为什么需要它
///
/// `omni` 只出早场（直达 + 多阶镜像 + 衍射 + 散射）。房间类场景的 `T20` / `EDT`
/// 由**衰减斜率**决定，而镜像源要覆盖 2 s 衰减需要 60+ 阶 ⇒ 不可能。
/// 混合做法（几何早场 + 统计晚场）是标准解，代价是**晚场不是逐条路径算出来的**。
///
/// # 电平口径（不是拍的）
///
/// 点声源在房间内的**直达**能量密度 `w_dir = W/(4πr²c)`；
/// 扩散场总能量密度 `w_diff = 4W/(A_b c)`（`A_b = Σ α_b S`）。
/// 两者之比
///
/// ```text
/// R_b = w_diff / w_dir = 16π r² / A_b
/// ```
///
/// ⇒ 晚场总能量 = 直达能量 × `R_b`。**这个比与声源绝对标定无关**，所以能直接比
/// `T20`/`C80`/`D50` 这类对整体电平不敏感的量。
///
/// # 与早场的衔接
///
/// 尾从 `tail_start` 起加（默认 0.12 s，> `C80` 的 80 ms），用 40 ms 升余弦渐入，
/// 最后**重新归一**到目标能量 ⇒ 渐入不会改变能量账。
/// 早场超过 `tail_start` 的部分**保留**（少算比重复算安全：镜像源在 0.12 s 后本来稀疏）。
///
/// 返回实际使用的 `(tail_start, T60_b)` 供打印。
pub fn append_statistical_tail(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    bands: &mut [Vec<f64>], fs: f64, tail_start: f64, t_direct: f64,
) -> (f64, [f64; N_BANDS]) {
    append_statistical_tail_t60(mesh, absorber, src, rcv, bands, fs, tail_start, t_direct, None)
}

/// 同 [`append_statistical_tail`]，但可用 `t60_override` **指定逐带衰减时间**。
///
/// # 为什么要能指定（这是"变体 B"）
///
/// 纯预测（Sabine）会把**材质管线的偏差**和**几何/能量分配**混在一起，分不清责任：
///
/// | 变体 | `T60_b` 来源 | 只该用来验 |
/// |---|---|---|
/// | **A 纯预测** | Sabine（fitted α）| `T20`/`EDT`（考材质与体积/面积） |
/// | **B 给定衰减** | **实测 `T20_b`** | `C80`/`D50`（考早场几何 + 晚场电平的功率平衡）|
///
/// 在 B 里 `T20` 是**给定的**，所以**不许**再用它当验证结论（否则就是自证）。
#[allow(clippy::too_many_arguments)]
pub fn append_statistical_tail_t60(
    mesh: &MeshData, absorber: &Absorber, src: [f64; 3], rcv: [f64; 3],
    bands: &mut [Vec<f64>], fs: f64, tail_start: f64, t_direct: f64,
    t60_override: Option<[f64; N_BANDS]>,
) -> (f64, [f64; N_BANDS]) {
    let n = bands.first().map_or(0, |b| b.len());
    if n == 0 { return (tail_start, [f64::NAN; N_BANDS]) }

    // ── ① 逐材质面积 → 等效吸声面积 A_b → Sabine T60_b
    let areas_map = rart_core::geom::csg::areas_by_material(mesh);
    let names = &absorber.names;
    let areas: Vec<f64> = names.iter().map(|m| areas_map.get(m).copied().unwrap_or(0.0)).collect();
    let surface: f64 = areas.iter().sum();
    if surface <= 0.0 { return (tail_start, [f64::NAN; N_BANDS]) }
    // 体积：闭合腔 = (1/3)∮ x·n dA
    let volume = mesh_volume(mesh).abs().max(1e-9);
    let late = rart_core::render::late::LateField::new(volume, surface, &areas, absorber, 343.0);

    // ── ② 逐带：直达能量 → 目标晚场总能量
    let dist = norm(sub(rcv, src)).max(1e-6);
    let i0 = (tail_start * fs) as usize;
    let mut t60 = [f64::NAN; N_BANDS];
    for b in 0..N_BANDS {
        let a_b = late.absorption_area[b];
        let t = t60_override.map(|v| v[b]).filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or_else(|| late.t60_band(b));
        t60[b] = t;
        if !(a_b > 0.0) || !(t > 0.0) || !t.is_finite() { continue }
        let r = 16.0 * std::f64::consts::PI * dist * dist / a_b; // 晚场/直达 能量比
        // 直达能量：**在直达到达时刻**取 ±0.5 ms 的能量（⚠️ 不能取 `[..1ms]`：
        // 直达在 5–13 ms 才到，前 1 ms 是静音 ⇒ 会算出 0 而整条尾被跳过）
        let c = (t_direct * fs) as usize;
        let w = ((0.0005 * fs) as usize).max(2);
        let lo = c.saturating_sub(w);
        let hi = (c + w).min(n);
        let e_dir: f64 = if hi > lo { bands[b][lo..hi].iter().map(|v| v * v).sum() } else { 0.0 };
        if !(e_dir > 0.0) { continue }
        let e_target = e_dir * r;

        // ── ③ 生成指数衰减噪声：每样本期望能量 = e0·exp(-2t/τ)
        let tau = t / (1e6f64).ln();
        let m = n - i0;
        if m < 8 { continue }
        // ⚠️ `env2` 是**能量**包络：`τ = T60/ln(1e6)` 已经是"能量降 60 dB"的时间常数，
        // 所以只能是 `exp(-t/τ)`。写成 `exp(-2t/τ)` 会让衰减**快一倍**（T60 减半）——
        // 实测过：设 2.07 s 量到 1.03 s。
        let mut env2 = Vec::with_capacity(m);
        let mut sum = 0.0;
        for k in 0..m {
            let tt = k as f64 / fs;
            let v = (-tt / tau).exp();
            env2.push(v);
            sum += v;
        }
        if sum <= 0.0 { continue }
        // 40 ms 升余弦渐入
        let ramp_n = ((0.040 * fs) as usize).min(m);
        let mut ramp = vec![1.0f64; m];
        for (k, rv) in ramp.iter_mut().enumerate().take(ramp_n) {
            let x = k as f64 / ramp_n as f64;
            *rv = 0.5 - 0.5 * (std::f64::consts::PI * x).cos();
        }
        // 渐入后重新归一（能量账不变）
        let sum_r: f64 = (0..m).map(|k| env2[k] * ramp[k] * ramp[k]).sum();
        let scale = if sum_r > 0.0 { (e_target / sum_r).sqrt() } else { 0.0 };

        // 固定种子 ⇒ 同一输入可复现（避免"每次跑出不同的 T20"）
        let mut s: u64 = 0x9E3779B97F4A7C15 ^ (b as u64 + 1).wrapping_mul(0x2545F4914F6CDD1D);
        for k in 0..m {
            s ^= s >> 12; s ^= s << 25; s ^= s >> 27;
            let u = ((s.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0;
            let v = u * scale * (env2[k] * ramp[k]).sqrt();
            bands[b][i0 + k] += v;
        }
    }
    (tail_start, t60)
}

/// 闭合网格体积：`(1/3)∮ x·n dA`（外向法向为正；取绝对值以容忍朝向反向）。
fn mesh_volume(m: &MeshData) -> f64 {
    let mut v = 0.0;
    for t in 0..m.faces.len() {
        let [a, b, c] = m.tri(t);
        let cr = [b[1] * c[2] - b[2] * c[1], b[2] * c[0] - b[0] * c[2], b[0] * c[1] - b[1] * c[0]];
        v += (a[0] * cr[0] + a[1] * cr[1] + a[2] * cr[2]) / 6.0;
    }
    v
}

/// **透射（穿过有限阻抗层）**——把"被挡住的直达"补成"穿板到达"。
///
/// # 设计红线（`EVAL10 §2`）
///
/// 是否透射**只看材料表有没有声明 `transmission_loss`**，不按厚度/面积猜。
/// 没有声明 ⇒ 本函数不产生任何到达 ⇒ 现有场景逐位不变。
///
/// # 三个必须做对的细节
///
/// 1. **按连通体去重**：一条直线穿过闭合板会与**两个面**相交（进面+出面），
///    但那是**一次**穿板 ⇒ TL 只施加一次。（实测：RS2 穿 2 面、RS5 穿 1 面、RS6 穿 2 面。）
/// 2. **复数相位**：`t = 1/(1 + jωm_s/2ρc)`，`arg t ≈ −90°`。当实数处理会与绕射在窗内相干叠加出错。
/// 3. **串联上限**：穿多个连通体时 TL 累乘；总 TL > 60 dB ⇒ 丢弃（能量已在数值噪声下）。
#[allow(clippy::too_many_arguments)]
pub fn simulate_transmission(
    mesh: &MeshData, _absorber: &Absorber, tl_per_mat: &std::collections::BTreeMap<String, Vec<f64>>,
    src: [f64; 3], rcv: [f64; 3], fs: f64, duration_s: f64,
    dir: &Directivity, aim: [f64; 3],
) -> (OmniIr, usize) {
    simulate_transmission_at_speed(
        mesh, _absorber, tl_per_mat, src, rcv, fs, duration_s, dir, aim, 343.0,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn simulate_transmission_at_speed(
    mesh: &MeshData, _absorber: &Absorber, tl_per_mat: &std::collections::BTreeMap<String, Vec<f64>>,
    src: [f64; 3], rcv: [f64; 3], fs: f64, duration_s: f64,
    dir: &Directivity, aim: [f64; 3],
    speed: f64,
) -> (OmniIr, usize) {
    let occ = Occluder::new(mesh);
    let comp = edges::triangle_components(mesh);
    let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0f64; n]; N_BANDS];
    let d0 = sub(rcv, src);
    let r = norm(d0);
    let hits = occ.all_hits(src, rcv);
    let mut groups_done: Vec<u32> = Vec::new();
    let mut n_tx = 0usize;
    for (_t, tri) in hits {
        let cid = comp.get(tri).copied().unwrap_or(u32::MAX);
        if groups_done.contains(&cid) {
            continue;      // 同一个连通体只算一次（进面 + 出面 = 一次穿板）
        }
        groups_done.push(cid);
        let mat = mesh.mats.get(tri).map(|s| s.rsplit("_Mat_").next().unwrap_or(s).trim().to_string())
            .unwrap_or_default();
        let Some(tl_db) = tl_per_mat.get(&mat) else { continue };   // ⛔ 没声明 ⇒ 不透
        if tl_db.len() != N_BANDS { continue }
        // TL(dB) → 能量 τ → 振幅，再配上质量定律的相位
        let ms = rart_core::room::transmission::fit_mass_from_tl(tl_db, speed).unwrap_or(0.0);
        let t_c = rart_core::room::transmission::transmission_coeff(ms, speed);
        let g = dir.gain(unit(d0), aim);
        if ms <= 0.0 { continue }
        let mut amp = [0.0f64; N_BANDS];
        let mut ph = [0.0f64; N_BANDS];
        for b in 0..N_BANDS {
            let mag = (t_c[b].0 * t_c[b].0 + t_c[b].1 * t_c[b].1).sqrt();
            amp[b] = mag / r.max(1e-6) * g[b];
            ph[b] = t_c[b].1.atan2(t_c[b].0);
        }
        let _ = &ph;   // 见下方"已知近似"说明
        // 单次穿板：逐带写一个实数 tap，幅度 = |t|/r。
        //
        // ⚠️ `[已知近似，必须写明]` 质量定律给的相位 `arg t ≈ −90°`（12 mm MDF：−83°…−90°），
        //    而 `sim-rs` 的逐带 IR 是**实数脉冲串**，单 tap 无法携带 −90°。
        //    `[踩过]` 我先写成 `amp·cos(arg t)`（把复数投影到实部）⇒ cos(−90°)≈0
        //    ⇒ **透射几乎完全消失**（RS6 首达毫无改善）。实测复现：修前 RS6 LS2_MP3 仍 +1.45 ms。
        //    ⇒ 改用 `|t|`（能量口径正确：τ=|t|²），相位差作为**已知近似**记录：
        //      对"窗内能量"判据影响小（能量由 |t|² 决定），只在严格相干细节上不精确。
        let _ = &ph;
        for b in 0..N_BANDS {
            let re = amp[b];
            let i0 = (r / speed) * fs;
            let i = i0.floor() as isize;
            let f = i0 - i as f64;
            for (o, w) in [(0isize, 1.0 - f), (1, f)] {
                let ii = i + o;
                if ii >= 0 && (ii as usize) < n { bands[b][ii as usize] += re * w }
            }
        }
        n_tx += 1;
        if std::env::var("OMNI_DEBUG").is_ok() {
            eprintln!("[tx] 穿 {}（连通体 {cid}），TL = {}", mat,
                      tl_db.iter().map(|v| format!("{v:.0}")).collect::<Vec<_>>().join("/"));
        }
    }
    (OmniIr { fs, bands, n_early: 0, direct_s: r / speed, n_diffr: 0, nodes: 0, truncated: false }, n_tx)
}

#[cfg(test)]
mod chain_occlusion_tests {
    //! **R5 判据（`EVAL11 §3`）**：镜像链的每一段**真实折线**都必须无遮挡。
    //!
    //! `[为什么必须钉死]` 修前这里只验"反射点落在面内"，遮挡检查用的是**镜像点**
    //! （位于物体另一侧）⇒ "真实折线被物体挡住"永远查不出来。
    //! 实测后果：RS6 假造出一条 −10.6 dB 的到达（19.18 ms），把首达判据推错 1.45 ms。
    use super::chain_feasible;
    use rart_core::geom::early::plane_groups;
    use rart_core::geom::obj::MeshData;

    /// 一个 `x∈[x0,x1] × y∈[-1,1] × z∈[0,0.5]` 的盒体；`walls=false` 时只留**顶面**（z=0.5）。
    fn box_mesh(x0: f64, x1: f64, walls: bool) -> MeshData {
        let mut m = MeshData::default();
        let z1 = 0.5;
        for v in [[x0, -1.0, 0.0], [x1, -1.0, 0.0], [x1, 1.0, 0.0], [x0, 1.0, 0.0],
                  [x0, -1.0, z1], [x1, -1.0, z1], [x1, 1.0, z1], [x0, 1.0, z1]] {
            m.verts.push(v);
        }
        // 顶面总是要（法向 +z）
        m.faces.push([4, 5, 6]); m.faces.push([4, 6, 7]);
        m.mats.push("top".into()); m.mats.push("top".into());
        m.patches.push(0); m.patches.push(0);
        if walls {
            for (i, f) in [[0u32, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5],
                           [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]].iter().enumerate() {
                m.faces.push([f[0], f[1], f[2]]);
                m.mats.push("wall".into());
                m.patches.push(if i < 4 { 1 } else { 1 });
            }
        }
        m
    }

    /// 找法向 ≈ +z 的平面组。
    fn top_group(m: &MeshData) -> (Vec<rart_core::geom::early::PlaneGroup>, u32) {
        let gs = plane_groups(m, 0.5, 1e-3);
        let (i, _) = gs.iter().enumerate()
            .max_by(|a, b| a.1.area.total_cmp(&b.1.area)).unwrap();
        // 顶面：法向 +z 且 offset ≈ 0.5
        let i2 = gs.iter().position(|g| g.normal[2] > 0.9 && (g.offset - 0.5).abs() < 1e-6)
            .unwrap_or(i);
        (gs, i2 as u32)
    }

    /// **R5a**：源被箱体挡住、但"镜像源 → 衍射点"连线不被挡 ⇒ **必须判不可行**。
    ///
    /// 几何：源 (-2,0,0.25)、q = (3,0,0.2)、反射面 = 箱顶 z=0.5。
    /// 反射点 ≈ (0.273,0,0.5)：真实段「源 → 反射点」在 x=0 处 z≈0.47 < 0.5 ⇒ 穿进箱体左壁。
    /// 而镜像源 (-2,0,0.75) → q 的连线在 x=0 处 z≈0.53 > 0.5 ⇒ 不穿。
    #[test]
    fn r5a_blocked_real_polyline_is_rejected() {
        let m = box_mesh(0.0, 1.0, true);
        let (gs, top) = top_group(&m);
        let src = [-2.0, 0.0, 0.25];
        let q = [3.0, 0.0, 0.2];
        let occ = super::Occluder::new(&m);
        let ok = chain_feasible(&gs, &m, &occ, &[top], src, q, 1e-3);
        println!("带侧壁：chain_feasible = {ok}（应 false —— 真实段被箱体挡住）");
        assert!(!ok, "真实折线被物体挡住时必须判不可行（R5a）");
    }

    /// **R5b**：同一反射点、同一 q，但**去掉侧壁**（只剩顶面）⇒ **必须判可行**。
    /// 这条防的是"一刀切禁掉所有反射链"式的过修。
    #[test]
    fn r5b_unblocked_real_polyline_is_accepted() {
        let m = box_mesh(0.0, 1.0, false);
        let (gs, top) = top_group(&m);
        let src = [-2.0, 0.0, 0.25];
        let q = [3.0, 0.0, 0.2];
        let occ = super::Occluder::new(&m);
        let ok = chain_feasible(&gs, &m, &occ, &[top], src, q, 1e-3);
        println!("只剩顶面：chain_feasible = {ok}（应 true）");
        assert!(ok, "无遮挡时必须判可行（R5b：防过修）");
    }
}

#[cfg(test)]
mod arrival_tests {
    use super::*;

    #[test]
    fn imaginary_coefficients_multiply_as_complex_numbers() {
        assert_eq!(cascade((0., 2.), (0., 3.)), (-6., 0.));
        assert_eq!(cascade((1., 2.), (3., -4.)), (11., 2.));
    }

    #[test]
    fn btm_phase_is_independent_of_delay_reference() {
        let mut bands = vec![vec![0.; 128]; N_BANDS];
        let taps = [0.001, 0.0014].map(|d| Arrival {
            d, amp: [1.; N_BANDS], coherent: true,
            ph: CENTERS.map(|f| residual_phase(-0.7, f, d)),
        });
        synth_coherent(&taps, &mut bands, 44100., 128, 0.001);
        for b in bands { assert!((b.iter().sum::<f64>() - 2.).abs() < 1e-10); }
    }

    #[test]
    fn fractional_scatter_conserves_power() {
        let mut bands = vec![vec![0.; 8]; N_BANDS];
        let tap = Arrival { d: 0.0025, amp: [2.; N_BANDS], coherent: false, ph: [0.; N_BANDS] };
        synth_coherent(&[tap], &mut bands, 1000., 8, 0.001);
        assert!((bands[0].iter().map(|x| x*x).sum::<f64>() - 4.).abs() < 1e-12);
    }

    #[test]
    fn incoherent_overlap_adds_power_without_a_cross_term() {
        let mut bands = vec![vec![0.; 8]; N_BANDS];
        let taps = [true, false].map(|coherent| Arrival {
            d: 0.002, amp: [2.; N_BANDS], coherent, ph: [0.; N_BANDS]
        });
        synth_coherent(&taps, &mut bands, 1000., 8, 0.001);
        assert!((bands[0][2].powi(2) - 8.).abs() < 1e-12);
    }

    #[test]
    fn floor_image_emits_downwards() {
        let floor = early::PlaneGroup { normal: [0.,0.,1.], offset: 0., tris: vec![], area: 1., material: String::new() };
        assert_eq!(launch_direction([3.,0.,4.], &[0], &[floor]), [0.6,0.,-0.8]);
    }

    #[test]
    fn bandpass_fft_fractional_delay_preserves_exact_band_power() {
        let fs = 44100.0;
        let n = (0.05 * fs) as usize;
        // Exact half-sample fractional delay (worst case for 2-pt linear splat: -3 dB loss)
        let d = (882.5) / fs;
        let tap = Arrival { d, amp: [1.0; N_BANDS], ph: [0.0; N_BANDS], coherent: true };
        let mut bands = vec![vec![0.0; n]; N_BANDS];
        synth_bandpass_fft(&[tap], &mut bands, fs, n);
        // Check DTFT magnitude at every octave center equals 1.0 within 0.05 dB
        for (b, &fc) in CENTERS.iter().enumerate() {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, &x) in bands[b].iter().enumerate() {
                let ang = -std::f64::consts::TAU * fc * (i as f64 / fs);
                re += x * ang.cos();
                im += x * ang.sin();
            }
            let mag_db = 20.0 * re.hypot(im).log10();
            assert!(mag_db.abs() < 0.05, "band {fc} Hz fractional-delay gain = {mag_db:+.4} dB (want 0 dB)");
        }
    }

    #[test]
    fn bandpass_fft_125hz_coherent_interference_across_4ms() {
        let fs = 44100.0;
        let n = (0.06 * fs) as usize;
        // Two arrivals 4.0 ms apart (= lambda/2 at 125 Hz) with opposite residual phase -> constructive at 125 Hz!
        let t1 = Arrival { d: 0.020, amp: [1.0; N_BANDS], ph: [0.0; N_BANDS], coherent: true };
        let t2 = Arrival { d: 0.024, amp: [1.0; N_BANDS], ph: [std::f64::consts::PI; N_BANDS], coherent: true };
        let mut b_fft = vec![vec![0.0; n]; N_BANDS];
        synth_bandpass_fft(&[t1, t2], &mut b_fft, fs, n);
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &x) in b_fft[0].iter().enumerate() {
            let ang = -std::f64::consts::TAU * 125.0 * (i as f64 / fs);
            re += x * ang.cos();
            im += x * ang.sin();
        }
        let mag_125 = re.hypot(im);
        assert!((mag_125 - 2.0).abs() < 0.05, "125 Hz coherent sum across 4 ms should be ~2.0, got {mag_125:.4}");
    }

    #[test]
    fn band_adaptive_window_merges_125hz_and_separates_4khz() {
        let fs = 44100.0;
        let n = (0.05 * fs) as usize;
        let t1 = Arrival { d: 0.020, amp: [1.0; N_BANDS], ph: [0.0; N_BANDS], coherent: true };
        let t2 = Arrival { d: 0.024, amp: [1.0; N_BANDS], ph: [std::f64::consts::PI; N_BANDS], coherent: true };
        let wins = std::array::from_fn(|b| (std::f64::consts::SQRT_2 * 1e-3 * 1000.0 / CENTERS[b]).clamp(0.35e-3, 12e-3));
        let mut bands = vec![vec![0.0; n]; N_BANDS];
        synth_coherent_band_windows(&[t1, t2], &mut bands, fs, n, wins, 9);
        // At 125 Hz (win=11.3 ms), 4 ms gap merges into 1 coherent cluster (> sqrt(2) because constructive)
        let nz0 = bands[0].iter().filter(|&&v| v.abs() > 1e-9).count();
        assert!(nz0 <= 2, "125 Hz should merge into 1 splatted cluster, got {nz0} nonzero samples");
        let amp0: f64 = bands[0].iter().sum();
        assert!(amp0 > 1.75, "125 Hz constructive coherent sum should exceed incoherent sqrt(2), got {amp0:.3}");
        // At 4000 Hz (win=0.35 ms), 4 ms gap remains 2 distinct clusters!
        let nz5 = bands[5].iter().filter(|&&v| v.abs() > 1e-9).count();
        assert!(nz5 >= 2 && bands[5][(0.020 * fs) as usize].abs() > 0.5 && bands[5][(0.024 * fs) as usize].abs() > 0.5,
            "4 kHz should preserve 2 separated arrivals");
    }
}
