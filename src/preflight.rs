//! **输入预检**：在花钱的 ART 之前，先判断"这份输入是否在工具的设计范围内"。
//!
//! # 为什么必须有这一层（`[实测]` 2026-12-11 的教训）
//!
//! 我们的工具链一直是"跑出个数字"，不区分"数字对"和"数字没意义"。
//! 一次真实事故：鞋盒**每面只有 1 个 patch**（6 patch）⇒ ART 的辐射度在整面墙上均匀化
//! ⇒ T60 对 Eyring **系统性低 11.8%**；同一几何切到 48 patch ⇒ **−0.6%**。
//! 期间**没有任何报错**，因为 0.444 s 是个合法数字。
//!
//! ⇒ 判据：**任何"超出设计范围"的输入，必须在 ART 之前给出可量化的警告**，
//! 并明确告诉用户"这次的结果可能不可信"，而不是静默地算。
//!
//! # 三档严重度
//!
//! | 级别 | 含义 | 行为 |
//! |---|---|---|
//! | `Error` | 物理上算不出有意义的结果（法向全朝外、α>1、体积 0）| **拒绝继续** |
//! | `Warn` | 算得出，但**结论不可信**（patch 太粗、采样太稀、网格有缺口）| 继续，但标红 |
//! | `Info` | 只是统计量，供人判断 | 打印 |

use rart_core::bundle::Materials;
use rart_core::room::absorption::N_BANDS;
use rart_core::room::prep::Mesh;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity { Error, Warn, Info }

#[derive(Debug, Clone)]
pub struct Finding {
    pub check: &'static str,
    pub severity: Severity,
    /// 实测到的量 + 门槛（**必须带数字**，否则没法判断"超了多少"）
    pub detail: String,
    /// 怎么修
    pub hint: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn errors(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.severity == Severity::Error)
    }
    pub fn warns(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.severity == Severity::Warn)
    }
    /// 能不能继续（有 Error 就不行）。
    pub fn can_proceed(&self) -> bool { self.errors().count() == 0 }
    pub fn push(&mut self, check: &'static str, severity: Severity, detail: String, hint: &'static str) {
        self.findings.push(Finding { check, severity, detail, hint });
    }
}

/// 预检参数（决定"设计范围"的几项）。
#[derive(Debug, Clone, Copy)]
pub struct Opts {
    /// ART 采样：点/m²
    pub points: f64,
    /// ART 采样：射线/半球
    pub rays: usize,
    /// 延迟量化采样率
    pub fs: f64,
}

/// 跑全部预检。
pub fn check(mesh: &Mesh, mats: &Materials, o: &Opts) -> Report {
    let mut r = Report::default();

    // ── ① 体积/表面积：算不出来一切免谈
    let (v, s) = (mesh.volume(), mesh.surface_area());
    if !(v > 1e-6) || !(s > 1e-6) {
        r.push("geometry-volume", Severity::Error,
               format!("体积 {v:.4} m³ / 表面积 {s:.3} m²（任一为 0 ⇒ 房间声学无意义）"),
               "检查网格是否闭合、单位是否是米");
        return r;
    }

    // ── ② 法向朝向：朝外时 ART 会算错（REF01：T60 从 282 s 掉到 0.085 s）
    // 采用逐连通分量拓扑判据（闭合壳有符号体积 + 射线奇偶嵌套深度 + 开放薄片免判，`REV-P1-5`）
    let rep = mesh.check_normals_inward_per_component();
    if !rep.is_inward() {
        r.push("normals-inward", Severity::Error,
               format!("法向多数朝外（朝内 {} / 朝外 {}）⇒ ART 的辐射度方向会反",
                       rep.inward, rep.outward),
               "翻转三角形绕序（房间应是法向朝内）");
    }

    // ── ③ ⭐ patch 粗细：**本轮事故的根因**
    //
    // 判据用"patch 特征尺寸 / 平均自由程"：
    //   `4V/S` 是房间的平均自由程（声波两次反射间的平均路程），
    //   `√(S/N)` 是 patch 的特征尺寸。
    // `[实测]` 同一鞋盒：比值 1.53（6 patch）⇒ T60 −11.8%；比值 0.54（48 patch）⇒ −0.6%。
    let n_patch = mesh.num_patches();
    if n_patch == 0 {
        r.push("patch-count", Severity::Error, "一个 patch 都没有".into(), "OBJ 用 `usemtl Patch_<k>_Mat_<name>` 命名");
    } else {
        let mfp = 4.0 * v / s;
        let patch_size = (s / n_patch as f64).sqrt();
        let ratio = patch_size / mfp;
        let detail = format!("{n_patch} patch、特征尺寸 {patch_size:.2} m、平均自由程 {mfp:.2} m ⇒ 比值 {ratio:.2}\
                              （`[实测]` 1.53 ⇒ T60 低 11.8%；0.54 ⇒ −0.6%）");
        if ratio > 1.2 {
            r.push("patch-too-coarse", Severity::Warn,
                   format!("{detail}；比值 >1.2 ⇒ **T60 会被显著低估**"),
                   "把大面切成更多 patch（每面 ≥2×2，目标比值 <0.8）");
        } else if ratio > 0.8 {
            r.push("patch-coarse", Severity::Warn,
                   format!("{detail}；比值 >0.8 ⇒ T60 可能偏低几个百分点"), "再细分一档");
        } else {
            r.push("patch-resolution", Severity::Info, detail, "");
        }
    }

    // ── ④ 网格完整性：开放边/非流形会让能量漏掉
    let open = rart_core::prep::repair::count_open_edges(mesh);
    let nonman = rart_core::prep::repair::count_nonmanifold_edges(mesh);
    if open > 0 {
        r.push("mesh-open", Severity::Warn,
               format!("{open} 条开放边 ⇒ 能量会漏（房间应是闭合网格）"),
               "先 `repair` 焊接/补洞；薄壳模型除外（此时可忽略）");
    }
    if nonman > 0 {
        r.push("mesh-nonmanifold", Severity::Warn,
               format!("{nonman} 条非流形边 ⇒ patch 归属可能错"), "去重/拆分非流形处");
    }

    // ── ⑤ 退化三角形：面积 0 会让法向/材质面积统计失效
    let mut degen = 0usize;
    for t in 0..mesh.triangles.len() / 3 {
        if (mesh.tri_area(t) as f64) < 1e-9 { degen += 1 }
    }
    if degen > 0 {
        r.push("degenerate-triangles", Severity::Warn,
               format!("{degen} 个面积≈0 的三角形（占 {:.1}%）",
                       100.0 * degen as f64 / (mesh.triangles.len() / 3).max(1) as f64),
               "跑 `repair` 去重/焊接");
    }

    // ── ⑥ 采样密度（设计范围：raves 默认 40 点/m²、2000 射线）
    if o.points < 10.0 {
        r.push("sampling-points", Severity::Warn,
               format!("{:.0} 点/m² < 10（raves 默认 40）⇒ 大房间里路径覆盖不足", o.points),
               "提高 `--points`");
    }
    if o.rays < 500 {
        r.push("sampling-rays", Severity::Warn,
               format!("{} 射线/半球 < 500（raves 默认 2000）⇒ 形状因子噪声大", o.rays),
               "提高 `--rays`");
    }

    // ── ⑦ 材质：频段数与取值范围
    let nb = mats.band_centers_hz.len();
    if nb != N_BANDS {
        r.push("band-count", Severity::Warn,
               format!("材质表给了 {nb} 个频段，引擎按 {N_BANDS} 个倍频程处理 ⇒ 会截断/补零"),
               "用 125…4000 Hz 六个倍频程");
    }
    let mut bad = Vec::new();
    for (name, m) in &mats.materials {
        for (i, a) in m.absorption.iter().enumerate() {
            if !(0.0..=1.0).contains(a) { bad.push(format!("{name}.α[{i}]={a}")) }
        }
        for (i, s_) in m.scattering.iter().enumerate() {
            if !(0.0..=1.0).contains(s_) { bad.push(format!("{name}.s[{i}]={s_}")) }
        }
    }
    if !bad.is_empty() {
        r.push("material-range", Severity::Error, bad.join(", "), "α / s 必须在 [0,1]");
    }
    if mats.materials.values().all(|m| m.scattering.iter().all(|&s| s == 0.0)) {
        r.push("material-scattering", Severity::Info,
               "所有材质的散射系数为 0（纯镜面）⇒ 扩散场会偏干".into(), "");
    }

    // ── ⑧ 短延迟风险：延迟量化 fs 必须能分辨最近的 patch 距离
    //
    // `[实测]` 48 patch 时相邻子 patch 的延迟 1.44 ms，fs=2000 ⇒ 2.9 样本 < 3 ⇒ modart 报错。
    let mfp = 4.0 * v / s;
    let min_delay_s = (mfp / 343.0) * 0.05; // 保守下界：平均自由程的 5%
    if o.fs * min_delay_s < 3.0 {
        r.push("delay-quantization", Severity::Warn,
               format!("fs={} 时最短路径 ≈{:.1} 样本 < 3 ⇒ 需要 `--short-delay clamp` 或提高 fs",
                       o.fs, o.fs * min_delay_s),
               "提高 `--fs`（建议 ≥5000）或用 `--short-delay clamp`");
    }

    r
}
