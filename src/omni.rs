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
    let groups = early::plane_groups(mesh, 0.5, 1e-3);
    let taps = early::first_order(mesh, &groups, src, rcv, &EarlyOpts { c: 343.0, tau_max: duration_s, tol: 1e-3 });
    let n = (duration_s * fs) as usize;
    let mut bands = vec![vec![0.0f64; n]; N_BANDS];

    // 直达：振幅 ∝ 1/r（单极子），逐带系数 1
    let d = sub(src, rcv);
    let r = norm(d);
    let dly = r / 343.0;
    let amp = 1.0 / r.max(1e-6);
    let g_dir = dir.gain(unit(d), aim);          // 直达：声源→接收点
    splat(&mut bands, fs, dly, g_dir.map(|v| v * amp), n);

    for t in &taps {
        let refl = absorber.reflect(t);
        // 镜面口径：1/(d1+d2) × √((1−s)(1−α))
        let a = 1.0 / (t.d1 + t.d2).max(1e-6);
        let g_emit = dir.gain(unit(sub(t.point, src)), aim); // 反射：声源→**反射点**
        let gain = refl.specular.iter().zip(g_emit).map(|(v, g)| v * a * g).collect::<Vec<_>>();
        let mut gain = gain;
        gain.resize(N_BANDS, 0.0);
        let gain: [f64; N_BANDS] = gain.try_into().unwrap();
        splat(&mut bands, fs, t.delay, gain, n);
    }
    OmniIr { fs, bands, n_early: taps.len(), direct_s: dly, n_diffr: 0 }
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
    let mut base = simulate_dir(mesh, absorber, src, rcv, fs, duration_s, dir, aim);

    // 用 core 的 UTD 实现算一阶衍射（不重写公式）
    let occ = Occluder::new(mesh);
    let ed = edges::extract_edges(mesh, 20.0);
    let mut cfg = rart_core::render::graph::EngineConfig {
        direct: rart_core::render::graph::Tap::monopole_dir(0.0, 1.0, [1.0; 6], [1.0, 0.0, 0.0], "d"),
        early: Vec::new(),
        diffuse: Vec::new(),
        modal: None,
        crossfade_width_oct: 1.0 / 3.0,
        crossfade_power: true,
        tail: None,
        late_transition: None,
    };
    let n = rart_core::render::diffraction::append_diffraction_taps_with(
        &mut cfg, &occ, &ed, src, rcv, 343.0, 64, min_excess_m);
    let n_samples = (duration_s * fs) as usize;
    for t in &cfg.early {
        // 衍射 tap 的增益已经是"相对自由场 × 几何扩散"的振幅口径
        splat(&mut base.bands, fs, t.delay_s, t.gain, n_samples);
    }
    base.n_diffr = n;
    base
}

fn splat(bands: &mut [Vec<f64>], fs: f64, t_s: f64, gain: [f64; N_BANDS], n: usize) {
    let pos = t_s * fs;
    let i0 = pos.floor() as isize;
    let f = pos - i0 as f64;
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
