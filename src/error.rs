//! 错误：**必须带阶段归属**。
//!
//! # 为什么
//!
//! 老 CLI（`sabake`）的立身之本是"错在哪一步立刻可见"（它刻意不给一键到底）。
//! 这条纪律要延续：任何错误都要能回答"卡在流水线第几步"，
//! 否则又回到"跑一小时才发现某个系数是 0"的时代。

use std::fmt;

/// 流水线的 8 个阶段（`PLAN21 §3.1`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// ① 载入网格
    Load,
    /// ② 预处理（焊接 / CSG 去重 / 体素腔体）
    Prep,
    /// ③ 材质映射（逐面 α / 散射）
    Materials,
    /// ④ ART 形状因子积分
    Integrate,
    /// ⑤ MoD-ART 模态分解
    Modal,
    /// ⑥ 早期路径（镜像 + 衍射）
    EarlyPaths,
    /// ⑦ 指标（ISO 3382-1）
    Metrics,
    /// ⑧ 打包 `.sabundle`
    Package,
}

impl Stage {
    pub const ALL: [Stage; 8] = [
        Stage::Load, Stage::Prep, Stage::Materials, Stage::Integrate,
        Stage::Modal, Stage::EarlyPaths, Stage::Metrics, Stage::Package,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Stage::Load => "① 载入",
            Stage::Prep => "② 预处理",
            Stage::Materials => "③ 材质",
            Stage::Integrate => "④ ART 积分",
            Stage::Modal => "⑤ MoD-ART",
            Stage::EarlyPaths => "⑥ 早期路径",
            Stage::Metrics => "⑦ 指标",
            Stage::Package => "⑧ 打包",
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.label()) }
}

#[derive(Debug, Clone)]
pub struct BakerError {
    pub stage: Stage,
    pub detail: String,
}

impl BakerError {
    pub fn new(stage: Stage, detail: impl Into<String>) -> Self {
        Self { stage, detail: detail.into() }
    }
}

impl fmt::Display for BakerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.stage, self.detail)
    }
}

impl std::error::Error for BakerError {}

impl From<(Stage, String)> for BakerError {
    fn from((stage, detail): (Stage, String)) -> Self { Self { stage, detail } }
}
