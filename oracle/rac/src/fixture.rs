//! 从 raves 的真实产物（`modart_rac.json`）构造 [`MoDartData`]。
//!
//! # 为什么要这一层
//!
//! `MoDartData` 的每个字段都有 RAC 侧的**隐含契约**，而这些契约不做校验
//! （`RACInitMoDART` 全程只按 `num_*` 索引裸指针）。本模块把契约写成断言。
//!
//! # 实测确认的契约（见 `tools/raves_fixture/export_rac_modart.py`）
//!
//! | 字段 | 契约 | 违反后果 |
//! |---|---|---|
//! | `indexing` | `num_nodes²`，**0 起**，`-1` = 无路径 | 越界读 / 静默算错 |
//! | `num_nodes` | = **patch 数**（raves 的 `path_indexing` 是 num_patches 方阵）| 矩阵大小错 |
//! | `num_paths` | = `path_lengths.csv` 行数 | 特征向量错位 |
//! | 特征向量 | 每个 FDN 连续 `num_paths` 个，**FDN 顺序 = t60s 顺序** | 模态错配 |
//! | `frequency_indexing` | 1 起（raves 的 band_idx 原样传入）| 频段错配 |
//!
//! ⚠️ **`num_nodes` 是 patch 数，不是三角形数**。
//! 本轮 fixture 有 12 个三角形但只有 6 个 patch，`path_indexing` 是 6×6。

use crate::MoDartData;
use std::path::Path;

/// 真实 ART 产物的载荷（与 `export_rac_modart.py` 的 JSON 一一对应）。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RacModartPayload {
    #[serde(rename = "numFDNs")]
    pub num_fdns: usize,
    #[serde(rename = "numNodes")]
    pub num_nodes: usize,
    #[serde(rename = "numPaths")]
    pub num_paths: usize,
    #[serde(rename = "frequencyIndexing")]
    pub frequency_indexing: Vec<i32>,
    #[serde(rename = "t60s")]
    pub t60s: Vec<f32>,
    #[serde(rename = "leftEigenvectors")]
    pub left_eigenvectors: Vec<f32>,
    #[serde(rename = "rightEigenvectors")]
    pub right_eigenvectors: Vec<f32>,
    #[serde(rename = "indexing")]
    pub indexing: Vec<i32>,
}

impl RacModartPayload {
    pub fn from_json_file(p: impl AsRef<Path>) -> Result<Self, String> {
        let txt = std::fs::read_to_string(p.as_ref())
            .map_err(|e| format!("读 {} 失败: {e}", p.as_ref().display()))?;
        // 不引入 serde_json 时给一条清楚的提示，而不是让类型错误冒出来
        serde_json::from_str(&txt).map_err(|e| format!("解析 JSON 失败: {e}"))
    }

    /// 转成 RAC 的入参，并把所有隐含契约检查一遍。
    pub fn to_modart(&self, num_rays: i32, delay: f32, min_t60: f32) -> Result<MoDartData, String> {
        self.validate()?;
        Ok(MoDartData {
            enabled: true,
            num_rays,
            matrix_id: 0,
            delay,
            min_t60,
            indexing: self.indexing.clone(),
            frequency_indexing: self.frequency_indexing.clone(),
            t60s: self.t60s.clone(),
            left_eigenvectors: self.left_eigenvectors.clone(),
            right_eigenvectors: self.right_eigenvectors.clone(),
            num_fdns: self.num_fdns,
            num_nodes: self.num_nodes,
            num_paths: self.num_paths,
        })
    }

    /// 逐条检查上游不校验的契约。
    pub fn validate(&self) -> Result<(), String> {
        let n2 = self.num_nodes * self.num_nodes;
        if self.indexing.len() != n2 {
            return Err(format!(
                "indexing 长度 {} ≠ numNodes² = {}（numNodes={}）",
                self.indexing.len(), n2, self.num_nodes
            ));
        }
        // 路径编号必须落在 [-1, numPaths)
        for (i, &v) in self.indexing.iter().enumerate() {
            if v < -1 || v >= self.num_paths as i32 {
                return Err(format!(
                    "indexing[{i}] = {v} 越界（合法范围 -1..{}；-1 表示无路径）",
                    self.num_paths as i32 - 1
                ));
            }
        }
        if self.frequency_indexing.len() < self.num_fdns {
            return Err(format!(
                "frequencyIndexing 长度 {} < numFDNs {}",
                self.frequency_indexing.len(), self.num_fdns
            ));
        }
        if self.t60s.len() < self.num_fdns {
            return Err(format!("t60s 长度 {} < numFDNs {}", self.t60s.len(), self.num_fdns));
        }
        let ev = self.num_fdns * self.num_paths;
        for (name, len) in [
            ("leftEigenvectors", self.left_eigenvectors.len()),
            ("rightEigenvectors", self.right_eigenvectors.len()),
        ] {
            if len != ev {
                return Err(format!("{name} 长度 {len} ≠ numFDNs×numPaths = {ev}"));
            }
        }
        Ok(())
    }
}
