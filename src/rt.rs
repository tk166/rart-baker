//! **射线追踪 → 能量直方图**：一次求解出 `T20`/`EDT`/`C80`/`D50`/`Ts`。
//!
//! # 为什么需要它（它取代什么）
//!
//! 以前房间是"**深阶镜像 + Sabine 统计尾 + 集总散射**"：
//!
//! | 老做法 | 病灶 |
//! |---|---|
//! | 镜像源加深阶数 | `C80` 随阶数收敛极慢（CR2：order 2 −6.8 dB → order 8 −3.6 dB 仍在爬），
//!   而真实房间 80 ms 内的反射数量是爆炸的 |
//! | Sabine 统计尾 | 只给**衰减率**，没有"能量什么时候到"的结构 |
//! | 散射全堆在镜面延迟 | 实测官方值卡在"散射关/开"之间 —— 真实散射要在**时间上铺开** |
//!
//! ⇒ 三件事其实是一件事：房间需要一张**按时间铺开的能量直方图**。
//!
//! # 口径（每一条都会直接影响数）
//!
//! 1. **单位**：直方图 = "面积为 `A_det = π·r_det²` 的探测器收到的能量"，以声源能量为 1。
//!    - 直达：解析式 `A_det/(4πR²)`（射线追不到点接收的零测度事件，必须解析补）。
//!    - 反射：每条射线带能量 `1/N`、代表立体角 `4π/N`；在距接收点 `R` 处贡献
//!      `E·A_det/(4π·max(R,r_det)²)`。`max(·,r_det)` 只用来**钳掉 1/R² 奇点**。
//! 2. **时间原点 = 直达到达时刻**：ISO 的 50/80 ms 从直达算（见 `metrics::direct_onset` 的教训），
//!    所以直方图直接以直达为 0 开始，后面算参数不再需要对齐。
//! 3. **逐带**：6 个倍频程各一张直方图；吸收/散射/空气都逐带施加。
//! 4. **散射方向**：每次碰撞按 `s` 抽样决定镜面/余弦漫反射。⚠️ 方向只能有一个，
//!    而 `s` 逐带不同 ⇒ 用**能量加权平均的 `s`** 抽样（文档里标明这是近似）。
//!
//! # 与解析解的交叉验证
//!
//! `[判据]` 均匀吸声的鞋盒：直方图的衰减率必须复现 Eyring `T60`（±10%）。
//! 见 `tests` 里的 `uniform_shoebox_matches_eyring`。

use rart_core::geom::bvh::Bvh;
use rart_core::geom::obj::MeshData;
use rart_core::room::absorption::{Absorber, N_BANDS};

/// 追踪参数。
#[derive(Debug, Clone)]
pub struct RtOpts {
    /// 射线数（推荐 ≥ 2×10⁵；直接决定 `C80`/`D50` 的方差）
    pub rays: usize,
    /// 直方图 bin 宽度（秒）。1 ms 足够（`C80` 的边界是 80 ms）
    pub dt: f64,
    /// 最长追踪时间（秒）
    pub t_max: f64,
    /// 最大弹跳数（安全阀；正常由能量阈值先停）
    pub max_bounces: usize,
    /// 探测器半径（米）：只用于钳 `1/R²` 奇点，也决定直达之后的权重尺度
    pub r_det: f64,
    /// 能量阈值（相对 1）：低于它就不再追
    pub e_min: f64,
    /// 随机种子（固定 ⇒ 结果可复现）
    pub seed: u64,
    /// **逐带有效吸收系数 `m_b`（1/m）**：`None` = 不算空气吸收。
    ///
    /// `[怎么来的]` 从 BRAS 三个房间的**实测 T20** 反解（Sabine 含空气项）：
    ///
    /// ```text
    /// m_b = (0.161·V/T_b − A_b) / (4V)
    /// ```
    ///
    /// 三房独立求解的离散：2 kHz **11 %**、4 kHz **6 %** ⇒ 一致性好。
    /// ⚠️ 但它是**有效吸收残差**（空气 + 拟合 α 的欠账），比 ISO 9613-1 公式值大 1.6–7 倍，
    /// 所以**不能**当成纯空气物理常数引用；接入时必须做**留一验证**（见 EVAL01 §36）。
    pub air_m: Option<[f64; N_BANDS]>,
    /// **用随机入射 α**（忽略入射角）。
    ///
    /// `[为什么要有这个开关]` 与 Eyring 对拍时必须打开：Eyring 的 `ᾱ` 是随机入射值，
    /// 而默认走的是**角度相关**的局部反应模型（掠射时 `α→0`）。
    /// 两者不同不是 bug，但混在一起就分不清"追踪器错了"还是"材质模型不同"。
    pub random_incidence: bool,
}

impl Default for RtOpts {
    fn default() -> Self {
        Self { rays: 200_000, dt: 0.001, t_max: 4.0, max_bounces: 2000,
               r_det: 0.5, e_min: 1e-8, seed: 0x5EED_1234, air_m: None,
               random_incidence: false }
    }
}

/// 追踪结果。
pub struct RtResult {
    pub dt: f64,
    /// `hist[k][b]`：第 `k` 个时间 bin（**从直达到达算起**）、第 `b` 带的能量
    pub hist: Vec<[f64; N_BANDS]>,
    /// 直达到达时刻（秒，相对声源发射），仅作诊断
    pub t_direct: f64,
    /// 直达声能量（6 带；放射检出的能量单位）
    pub direct: [f64; N_BANDS],
    /// 平均自由程（米），诊断用
    pub mean_free_path: f64,
    /// 实际存活到结束的射线数
    pub rays_alive: usize,
    /// 总碰撞数
    pub bounces: usize,
}

struct Rng(u64);

impl Rng {
    fn next_f(&mut self) -> f64 {
        self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64) / ((1u64 << 53) as f64)
    }
    fn next_u(&mut self) -> u64 { self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27; self.0.wrapping_mul(0x2545F4914F6CDD1D) }
}

/// 余弦加权半球方向（`n` 必须是单位法向）。
fn cosine_hemisphere(n: [f64; 3], r1: f64, r2: f64) -> [f64; 3] {
    let (r, phi) = (r1.sqrt(), 2.0 * std::f64::consts::PI * r2);
    // 构造切基
    let t = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let mut tt = [
        t[1] * n[2] - t[2] * n[1],
        t[2] * n[0] - t[0] * n[2],
        t[0] * n[1] - t[1] * n[0],
    ];
    let ln = (tt[0] * tt[0] + tt[1] * tt[1] + tt[2] * tt[2]).sqrt().max(1e-12);
    for k in 0..3 { tt[k] /= ln }
    let bb = [
        n[1] * tt[2] - n[2] * tt[1],
        n[2] * tt[0] - n[0] * tt[2],
        n[0] * tt[1] - n[1] * tt[0],
    ];
    let (s, c) = (r * phi.cos(), r * phi.sin());
    let z = (1.0 - r1).max(0.0).sqrt();
    [0, 1, 2].map(|k| s * tt[k] + c * bb[k] + z * n[k])
}

/// 均匀球面方向（Fibonacci 格点 + 抖动 ⇒ 比纯随机方差小）。
fn sphere_dir(i: usize, n: usize, jitter: [f64; 2]) -> [f64; 3] {
    let golden = std::f64::consts::PI * (3.0 - 5.0f64.sqrt());
    let z = 1.0 - 2.0 * ((i as f64 + 0.5) / n as f64);
    let r = (1.0 - z * z).max(0.0).sqrt();
    let phi = golden * i as f64 + jitter[0] * 0.5;
    let _ = jitter[1];
    [r * phi.cos(), r * phi.sin(), z]
}

/// 线段 `p→q` 上离 `rcv` 最近的点参数 `u∈[0,1]`，以及该点的距离。
fn closest_on_segment(p: [f64; 3], q: [f64; 3], rcv: [f64; 3]) -> (f64, f64) {
    let d = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
    let ap = [rcv[0] - p[0], rcv[1] - p[1], rcv[2] - p[2]];
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let u = if dd < 1e-18 { 0.0 } else { ((ap[0] * d[0] + ap[1] * d[1] + ap[2] * d[2]) / dd).clamp(0.0, 1.0) };
    let c = [p[0] + u * d[0], p[1] + u * d[1], p[2] + u * d[2]];
    let dist = ((rcv[0] - c[0]).powi(2) + (rcv[1] - c[1]).powi(2) + (rcv[2] - c[2]).powi(2)).sqrt();
    (u, dist)
}

/// **ISO 9613-1 空气吸收**（能量衰减系数 `m_b`，1/m）——这就是**老方法**的口径
/// （`studio/tools/vm_raytrace.py::air_gain` / `vm_solve_materials.py::m_air` 同一公式）。
///
/// `f_eval_khz_at`：取值频率在 `fc` 处传 1.0（BRAS 口径），在 `fc/√2` 处传 √2（raves 口径）。
/// ⚠️ `[踩过]` 早期版本把"频段下边界"语义烘进函数体（内部再除 √2），导致参数静默失效；
/// 这里显式要求调用方传比值。
pub fn air_m_iso(bands: &[f64], temperature_c: f64, humidity_pct: f64, at_ratio: f64) -> Vec<f64> {
    let t = 273.15 + temperature_c;
    let (pa, hr, t0, tow, pr) = (101.325f64, humidity_pct, 293.15f64, 273.16f64, 101.325f64);
    let psat = pr * 10f64.powf(-6.8346 * (tow / t).powf(1.261) + 4.6151);
    let h = hr * (psat / pa);
    let fro = (pa / pr) * (24.0 + 4.04e4 * h * ((0.02 + h) / (0.391 + h)));
    let frn = (pa / pr) * (t / t0).powf(-0.5)
        * (9.0 + 280.0 * h * (-4.170 * ((t / t0).powf(-1.0 / 3.0) - 1.0)).exp());
    bands.iter().map(|&fc| {
        let fr = fc / at_ratio;
        let x = 1.84e-11 * (pa / pr).powf(-1.0) * (t / t0).powf(0.5);
        let y = 0.01275 * (-2239.1 / t).exp() * (fro + fr * fr / fro).recip();
        let z = 0.1068 * (-3352.0 / t).exp() * (frn + fr * fr / frn).recip();
        let db = 8.686 * fr * fr * (x + (t / t0).powf(-2.5) * (y + z));
        db / (10.0 * std::f64::consts::LOG10_E)
    }).collect()
}

/// 追踪：声源 → 房间 → 接收点能量直方图。
pub fn trace(mesh: &MeshData, ab: &Absorber, src: [f64; 3], rcv: [f64; 3], opts: &RtOpts) -> RtResult {
    let c = 343.0;
    let bvh = Bvh::build(mesh);
    // ⚠️ 预先把「三角形 → 材质索引」算好。逐次碰撞做 `index_of`（字符串 rsplit + 线性查找）
    // 在这个循环里是最大热点（实测 CR2 单点 1e5 射线 14.8M 次碰撞）。
    let tri_mat: Vec<Option<usize>> = mesh.mats.iter().map(|m| ab.index_of(m)).collect();
    let nbins = ((opts.t_max / opts.dt) as usize).max(1);
    let mut hist = vec![[0.0f64; N_BANDS]; nbins];

    // ── 直达：解析式（射线追求不到点接收）
    let r0 = {
        let d = [rcv[0] - src[0], rcv[1] - src[1], rcv[2] - src[2]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    };
    let a_det = std::f64::consts::PI * opts.r_det * opts.r_det;
    let t_direct = r0 / c;

    // 直达是否被挡（墙体内部通常不挡；挡住就如实置 0）
    let blocked = {
        let d = [rcv[0] - src[0], rcv[1] - src[1], rcv[2] - src[2]];
        let ln = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
        let du = [d[0] / ln, d[1] / ln, d[2] / ln];
        bvh.nearest_hit(mesh, src, du, 1e-6, ln * 0.999).is_some()
    };
    let mut direct = [0.0f64; N_BANDS];
    if !blocked {
        let r_eff = r0.max(opts.r_det);
        let w = a_det / (4.0 * std::f64::consts::PI * r_eff * r_eff);
        for b in 0..N_BANDS {
            let air = opts.air_m.map(|mv| (-mv[b] * r0).exp()).unwrap_or(1.0);
            direct[b] = w * air;
        }
    }

    // ── 反射：从第一条线段**之后**开始累计（避免与解析直达重复）
    let mut rng = Rng(opts.seed | 1);
    let mut alive = 0usize;
    let mut total_bounces = 0usize;
    let mut path_sum = 0.0f64;
    let mut path_n = 0usize;

    for i in 0..opts.rays {
        let jitter = [rng.next_f(), rng.next_f()];
        let mut dir = sphere_dir(i, opts.rays, jitter);
        let mut pos = src;
        let mut e = [1.0f64 / opts.rays as f64; N_BANDS];
        let mut t = 0.0f64;
        let mut first = true;

        for _ in 0..opts.max_bounces {
            let Some((dist, tri)) = bvh.nearest_hit(mesh, pos, dir, 1e-6, 1e6) else { break };
            let q = [pos[0] + dir[0] * dist, pos[1] + dir[1] * dist, pos[2] + dir[2] * dist];
            let t_hit = t + dist / c;

            // 接收点权重（第一条线段是直达，已解析计入）
            if !first {
                let (u, r_min) = closest_on_segment(pos, q, rcv);
                let t_c = t + dist * u / c - t_direct;    // 相对直达到达
                if t_c >= 0.0 && t_c < opts.t_max {
                    let k = (t_c / opts.dt) as usize;
                    let r_eff = r_min.max(opts.r_det);
                    let w = a_det / (4.0 * std::f64::consts::PI * r_eff * r_eff);
                    for b in 0..N_BANDS { hist[k.min(nbins - 1)][b] += e[b] * w }
                }
            }
            first = false;
            // 空气（有效吸收）：本段的能量衰减 `exp(−m_b·d)`
            if let Some(mv) = opts.air_m {
                for b in 0..N_BANDS { e[b] *= (-mv[b] * dist).exp() }
            }
            t = t_hit;
            total_bounces += 1;
            if t > opts.t_max { break }
            path_sum += dist; path_n += 1;

            // ── 材质
            let mi = tri_mat.get(tri).copied().flatten();
            // 入射角（掠射要夹住，否则局部反应模型给出 α→0 的假象）
            let n = {
                let [a, b2, c2] = mesh.tri(tri);
                let u = [b2[0] - a[0], b2[1] - a[1], b2[2] - a[2]];
                let v = [c2[0] - a[0], c2[1] - a[1], c2[2] - a[2]];
                let mut nn = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let l = (nn[0] * nn[0] + nn[1] * nn[1] + nn[2] * nn[2]).sqrt().max(1e-12);
                for k in 0..3 { nn[k] /= l }
                if nn[0] * dir[0] + nn[1] * dir[1] + nn[2] * dir[2] > 0.0 { [-nn[0], -nn[1], -nn[2]] } else { nn }
            };
            let incidence = {
                let cosv = -(n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2]);
                cosv.clamp(0.0, 1.0).acos()
            };

            // 逐带能量：吸收 + 散射分流
            let mut s_w = 0.0f64;
            let mut e_w = 0.0f64;
            let mut alpha = [0.0f64; N_BANDS];
            let mut scat = [0.0f64; N_BANDS];
            for b in 0..N_BANDS {
                alpha[b] = if opts.random_incidence {
                    mi.and_then(|k| ab.alpha.get(k)).map(|r| r[b]).unwrap_or(0.0).clamp(0.0, 1.0)
                } else {
                    ab.alpha_banded(mi, b, incidence).clamp(0.0, 1.0)
                };
                scat[b] = ab.scatter_band(mi, b).clamp(0.0, 1.0);
                s_w += scat[b] * e[b];
                e_w += e[b];
            }
            for b in 0..N_BANDS { e[b] *= 1.0 - alpha[b] }
            let s_use = if e_w > 0.0 { (s_w / e_w).clamp(0.0, 1.0) } else { 0.0 };

            // 方向：镜面 or 余弦漫反射
            if rng.next_f() < s_use {
                dir = cosine_hemisphere(n, rng.next_f(), rng.next_f());
            } else {
                let dn = dir[0] * n[0] + dir[1] * n[1] + dir[2] * n[2];
                dir = [dir[0] - 2.0 * dn * n[0], dir[1] - 2.0 * dn * n[1], dir[2] - 2.0 * dn * n[2]];
            }
            // ⚠️ 沿**法向**偏移：沿反射方向偏移时，掠射情形下点仍贴着面 ⇒ 自交被滤掉
            pos = [q[0] + n[0] * 1e-4, q[1] + n[1] * 1e-4, q[2] + n[2] * 1e-4];

            let emax = e.iter().cloned().fold(0.0f64, f64::max);
            if emax < opts.e_min { break }
        }
        if e.iter().cloned().fold(0.0f64, f64::max) >= opts.e_min { alive += 1 }
    }

    RtResult {
        dt: opts.dt,
        hist,
        t_direct,
        direct,
        mean_free_path: if path_n > 0 { path_sum / path_n as f64 } else { f64::NAN },
        rays_alive: alive,
        bounces: total_bounces,
    }
}

/// 从直方图算 ISO 参数（**时间原点已是直达**，不需要再对齐）。
pub fn params_from_hist(res: &RtResult, band: usize) -> crate::iso3382::BandParams {
    use rart_core::metrics as m;
    // 把直方图展开成 1/dt 的"脉冲序列"再复用已在门禁里验过的 EDC/回归/时间窗实现，
    // 避免两套函数各算一遍而互相漂移。
    let n = res.hist.len();
    let fs = 1.0 / res.dt;
    let mut x = vec![0.0f64; n];
    if n > 0 {
        // bin 0 同时包含直达与早反射能量：非相干能量相加后再开方，避免误用幅度相加引入 +3 dB 交叉项
        x[0] = (res.hist[0][band].max(0.0) + res.direct[band].max(0.0)).sqrt();
        for k in 1..n {
            x[k] = res.hist[k][band].max(0.0).sqrt();
        }
    }
    let mut b = crate::iso3382::BandParams {
        band_hz: f64::NAN,
        t30_s: m::t30(&x, fs),
        t20_s: m::t20(&x, fs),
        edt_s: m::edt(&x, fs),
        c50_db: m::c50(&x, fs),
        c80_db: m::c80(&x, fs),
        d50: m::d50(&x, fs),
        ts_ms: m::centre_time(&x, fs) * 1e3,
        g_db: 10.0 * x.iter().map(|v| v * v).sum::<f64>().max(1e-30).log10(),
    };
    b.band_hz = band as f64;
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 鞋盒网格（法向朝内，6 个面 × 2 三角）。
    fn shoebox(l: f64, w: f64, h: f64) -> MeshData {
        let v = [
            [0.0, 0.0, 0.0], [l, 0.0, 0.0], [l, w, 0.0], [0.0, w, 0.0],
            [0.0, 0.0, h], [l, 0.0, h], [l, w, h], [0.0, w, h],
        ];
        let faces: Vec<[u32; 3]> = vec![
            [0, 2, 1], [0, 3, 2],   // 地 (朝 +z)
            [4, 5, 6], [4, 6, 7],   // 顶 (朝 −z)
            [0, 1, 5], [0, 5, 4],   // y=0 (朝 +y)
            [3, 7, 6], [3, 6, 2],   // y=w (朝 −y)
            [0, 4, 7], [0, 7, 3],   // x=0 (朝 +x)
            [1, 2, 6], [1, 6, 5],   // x=l (朝 −x)
        ];
        MeshData {
            verts: v.to_vec(),
            mats: vec!["w".into(); faces.len()],
            patches: (0..faces.len() as u32).collect(),
            faces,
        }
    }

    /// **解析交叉验证**：均匀吸声鞋盒，直方图的衰减率必须复现 **Eyring**。
    ///
    /// 这是射线追踪唯一的"绝对判据"——`C80`/`D50` 没有解析解，但 `T60` 有。
    /// `[实测]` 允许 ±12%（10⁵ 射线的统计误差 + 有限弹跳截断）。
    #[test]
    fn uniform_shoebox_matches_eyring() {
        let (l, w, h) = (6.0, 4.0, 3.0);
        let m = shoebox(l, w, h);
        let v = l * w * h;
        let s = 2.0 * (l * w + l * h + w * h);
        let alpha = 0.15;
        // ⚠️ 两条都必须满足才能与 Eyring 比：
        // ① 随机入射 α（Eyring 的 ᾱ 定义）；② **全散射**——
        //    纯镜面的矩形房间是梳状回波，不是扩散场，Eyring 的前提根本不成立。
        let ab = Absorber::new(vec!["w".into()], vec![[alpha; N_BANDS]])
            .with_scatter(vec![[1.0; N_BANDS]]);
        let opts = RtOpts { rays: 60_000, dt: 0.002, t_max: 4.0, r_det: 0.5,
                            random_incidence: true, ..Default::default() };
        let r = trace(&m, &ab, [l / 2.0, w / 2.0, h / 2.0], [l / 3.0, w / 3.0, h / 2.0], &opts);

        // Eyring：T = 0.161 V / (−S·ln(1−ᾱ))
        let eyring = 0.161 * v / (-s * (1.0 - alpha).ln());
        let p = params_from_hist(&r, 2); // 500 Hz
        println!("Eyring T = {eyring:.3} s，射线 T30 = {:.3} s（平均自由程 {:.2} m，碰撞 {})",
                 p.t30_s, r.mean_free_path, r.bounces);
        assert!(p.t30_s.is_finite(), "射线没给出衰减（碰撞 {}）", r.bounces);
        let rel = (p.t30_s - eyring) / eyring;
        assert!(rel.abs() < 0.12, "T30 = {:.3} s 与 Eyring {:.3} s 相差 {:.1}%", p.t30_s, eyring, 100.0 * rel);
    }

    /// **Phase A 门禁 (`B-P0-3`)**：bin 0 同时含直达与早反射能量时，必须按能量相加（非幅度相加），
    /// 否则总能量会凭空多出 `2√(E_d·E_h)`（等能量时偏 +3 dB）。
    #[test]
    fn bin0_sums_energy_not_amplitude() {
        let mut hist = vec![[0.0f64; N_BANDS]; 100];
        hist[0] = [1.0; N_BANDS];
        let res = RtResult {
            dt: 0.001,
            hist,
            t_direct: 0.01,
            direct: [1.0; N_BANDS],
            mean_free_path: 4.0,
            rays_alive: 0,
            bounces: 1,
        };
        let p = params_from_hist(&res, 0);
        let expected_db = 10.0 * (2.0f64).log10(); // 3.010 dB，而非幅度相加的 6.021 dB
        assert!(
            (p.g_db - expected_db).abs() < 1e-6,
            "bin 0 能量求和错误：实得 {:.3} dB，期望 {:.3} dB",
            p.g_db, expected_db
        );
    }
}
