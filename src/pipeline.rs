//! 流水线的**门禁**：只靠一份 `Bundle` 就能查的那些判据。
//!
//! # 设计取舍
//!
//! 真正的烘焙步骤（ART 积分、特征分解）需要几何与材质输入，没法从产物反推；
//! 但**产物自身的自洽性**可以查，而且这正是发出去之前必须有的一道门：
//! 一旦坏产物流到运行时，表现是"声音不对"而不是"报错"，极难定位。
//!
//! ⇒ 本模块只做"读进来的产物可信吗"这一件事，覆盖 `PLAN21 §3.4` 的第 1/3/4 条。

use rart_core::bundle::{Bundle, FORMAT_VERSION};
use rart_core::room::absorption::N_BANDS;

use crate::error::{BakerError, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// 不通过 ⇒ 不许出产物
    Error,
    /// 可疑但已知可接受（打印出来让人判断）
    Warn,
}

#[derive(Debug, Clone)]
pub struct Gate {
    pub step: Stage,
    pub check: &'static str,
    pub severity: Severity,
    pub detail: String,
    pub ok: bool,
}

impl Gate {
    fn pass(step: Stage, check: &'static str, detail: impl Into<String>) -> Self {
        Self { step, check, severity: Severity::Error, detail: detail.into(), ok: true }
    }
    fn fail(step: Stage, check: &'static str, detail: impl Into<String>) -> Self {
        Self { step, check, severity: Severity::Error, detail: detail.into(), ok: false }
    }
    fn warn(step: Stage, check: &'static str, detail: impl Into<String>) -> Self {
        Self { step, check, severity: Severity::Warn, detail: detail.into(), ok: false }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Verdict {
    pub gates: Vec<Gate>,
}

impl Verdict {
    /// 全部 `Error` 级门都过了吗。
    pub fn ok(&self) -> bool {
        !self.gates.iter().any(|g| !g.ok && g.severity == Severity::Error)
    }
    pub fn errors(&self) -> impl Iterator<Item = &Gate> {
        self.gates.iter().filter(|g| !g.ok && g.severity == Severity::Error)
    }
    pub fn warnings(&self) -> impl Iterator<Item = &Gate> {
        self.gates.iter().filter(|g| !g.ok && g.severity == Severity::Warn)
    }
}

/// 对一份产物跑全部门禁。
pub fn check_bundle(b: &Bundle) -> Verdict {
    let mut v = Verdict::default();

    // ① 版本：major 不一致直接拒（与 `Bundle::read` 同一口径，但这里给出可读原因）
    if b.manifest.version.major != FORMAT_VERSION.major {
        v.gates.push(Gate::fail(
            Stage::Package, "format-major",
            format!("产物 major={}，本工具支持 major={}", b.manifest.version.major, FORMAT_VERSION.major),
        ));
    } else {
        v.gates.push(Gate::pass(Stage::Package, "format-major", format!("v{}", b.manifest.version)));
    }

    // ② 几何：非空、索引都在范围、法向朝内（朝外会让 T60 差几个数量级，是 REF01 的著名坑）
    let n_tri = b.geometry.num_triangles();
    let n_mat = b.materials.materials.len() as u32;
    let n_patch = b.geometry.num_patches() as u32;
    if n_tri == 0 {
        v.gates.push(Gate::fail(Stage::Load, "geometry-nonempty", "三角形数为 0"));
    } else {
        v.gates.push(Gate::pass(Stage::Load, "geometry-nonempty", format!("{n_tri} 三角形 / {n_patch} patch")));
    }
    match b.geometry.material_ids.iter().copied().max() {
        Some(m) if m >= n_mat => v.gates.push(Gate::fail(
            Stage::Materials, "material-index",
            format!("material_ids 最大 {m} 越界（材质只有 {n_mat} 个）"),
        )),
        _ => v.gates.push(Gate::pass(Stage::Materials, "material-index", format!("{n_mat} 个材质"))),
    }
    if !b.topology.normals_inward {
        // ⚠️ 只警告不拦：法向判定是"指向质心投票"，对非凸房间会误判
        v.gates.push(Gate::warn(
            Stage::Prep, "normals-inward",
            "法向可能朝外（REF01：朝外会让 T60 从 282 s 掉到 0.085 s）——请人工确认",
        ));
    } else {
        v.gates.push(Gate::pass(Stage::Prep, "normals-inward", "法向朝内"));
    }
    if b.topology.open_edges > 0 {
        v.gates.push(Gate::warn(
            Stage::Prep, "mesh-closed",
            format!("{} 条开放边（房间应是闭合网格；开放边会漏能量）", b.topology.open_edges),
        ));
    }

    // ③ 材质系数范围：α / s 必须在 [0,1]
    let mut bad = Vec::new();
    for (name, m) in &b.materials.materials {
        for (i, &a) in m.absorption.iter().enumerate() {
            if !(0.0..=1.0).contains(&a) { bad.push(format!("{name}.α[{i}]={a}")) }
        }
        for (i, &s) in m.scattering.iter().enumerate() {
            if !(0.0..=1.0).contains(&s) { bad.push(format!("{name}.s[{i}]={s}")) }
        }
    }
    if bad.is_empty() {
        v.gates.push(Gate::pass(Stage::Materials, "coefficients-in-range",
                                 format!("{} 个材质全部在 [0,1]", b.materials.materials.len())));
    } else {
        v.gates.push(Gate::fail(Stage::Materials, "coefficients-in-range", bad.join(", ")));
    }

    // ④ 极点：`\lambda < 1` ⟺ `t60 > 0`（`t60 = −6/(log10|λ|·fs)`），与 fs 无关
    let mut bad_t60 = Vec::new();
    for (i, m) in b.poles.modes.iter().enumerate() {
        if !m.t60.is_finite() || m.t60 <= 0.0 { bad_t60.push(format!("mode[{i}] b={} t60={}", m.band, m.t60)) }
    }
    if b.poles.modes.is_empty() {
        v.gates.push(Gate::fail(Stage::Modal, "poles-on-unit-circle", "没有极点"));
    } else if !bad_t60.is_empty() {
        v.gates.push(Gate::fail(
            Stage::Modal, "poles-on-unit-circle",
            format!("{} 个极点不衰减（|λ|≥1 ⇒ 能量不灭），前 3 个：{}",
                    bad_t60.len(), bad_t60.iter().take(3).cloned().collect::<Vec<_>>().join("; ")),
        ));
    } else {
        v.gates.push(Gate::pass(Stage::Modal, "poles-on-unit-circle",
                                 format!("{} 个极点全部 |λ|<1", b.poles.modes.len())));
    }

    // ⑤ 特征向量等长（RAC 直接按等长下标取值，不等长是静默算错）
    let np = b.poles.modes.first().map_or(0, |m| m.left.len());
    match b.poles.validate(np) {
        Ok(()) => v.gates.push(Gate::pass(Stage::Modal, "eigenvector-shape", format!("长度一致 = {np}"))),
        Err(e) => v.gates.push(Gate::fail(Stage::Modal, "eigenvector-shape", e)),
    }

    // ⑥ 逐带覆盖：有极点的带数 vs 频段数
    let covered = (1..=N_BANDS as u32)
        .filter(|b_| b.poles.modes.iter().any(|m| m.band == *b_)).count();
    v.gates.push(Gate::pass(Stage::Modal, "band-coverage",
                             format!("{covered}/{} 个带有极点", N_BANDS)));

    // ⑦ 路径表：v1.1 起应有（缺了表示旧产物，运行时按"槽位 = 路径号"退让）
    match &b.poles.paths {
        Some(_) => v.gates.push(Gate::pass(Stage::Package, "path-table", "有路径表")),
        None => v.gates.push(Gate::warn(Stage::Package, "path-table",
                                        "无路径表（旧产物）；运行时按「槽位 = 路径号」处理")),
    }

    v
}

/// 门禁不通过 ⇒ 转成带阶段的错误（给 `?` 用）。
pub fn require_ok(b: &Bundle) -> Result<Verdict, BakerError> {
    let v = check_bundle(b);
    if let Some(g) = v.errors().next() {
        return Err(BakerError::new(g.step, format!("门禁 `{}` 不通过：{}", g.check, g.detail)));
    }
    Ok(v)
}
