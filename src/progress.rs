//! **机器可读进度流**（`--progress-jsonl`）—— `rart-ar` 后台烘焙的 HUD 进度条数据源。
//!
//! # 契约（`PLAN22_6 Phase 3B §3.2`）
//!
//! 一行一个 JSON 对象，`\n` 结尾，**单调不减的 `pct`**，以 `{"stage":"done",…}` 收尾：
//!
//! ```text
//! {"stage":"load_mesh","pct":5.0,"elapsed_ms":12,"detail":"Loaded 5136 tris"}
//! {"stage":"art_rays","pct":45.0,"elapsed_ms":840,"detail":"Traced 100000 rays"}
//! {"stage":"edc_fit","pct":80.0,"elapsed_ms":1450,"detail":"Fitted 6 bands"}
//! {"stage":"write_bundle","pct":98.0,"elapsed_ms":1620,"detail":"Writing .sabundle"}
//! {"stage":"done","pct":100.0,"elapsed_ms":1680,"bundle_path":"…","t20_s":[…],"d50":[…],"escaped_rays":0}
//! ```
//!
//! * 开了 `--progress-jsonl` 之后 **stdout 只允许出现 JSONL**：人读的表格/日志全部走 stderr
//!   （否则 `rart-ar` 的逐行解析会被中文字段打断）。这一点由 `main.rs` 保证。
//! * 失败时补一行 `{"stage":"error",…}`：**静默死掉**是后台烘焙最坏的表现（进度条永远停在 45 %）。
//! * `pct` 由本模块强制单调（内部 `max`），因为"进度倒退"在 UI 上等同于 bug。
//!
//! # 过滤规则（`rart-ar` 必须按这条解析，不要假设"每一行都是 JSON"）
//!
//! `rart-core` 的 ART 核在少数情况下会往 **stdout** 打一行中文诊断
//! （例如 `⚠️ 镜面子核有 N 列整列为零…`，见 `kernel.rs` 的 `println!`）。
//! 侧车无法屏蔽别人 crate 的 `println!`，所以契约是**前缀**而不是"整条流纯净"：
//!
//! > 只有**以 `{"stage":` 开头的行**是进度事件；其余行一律忽略。
//!
//! 这由 [`ProgressEvent`] 的字段声明顺序（`stage` 在最前）+ `serde_json` 的顺序输出保证，
//! 并由 `tests/phase3b_gate2.rs` 反向断言（每条事件的第一个键必须是 `stage`）。
//!
//! # 为什么 `pct` 是真实进度而不是猜的
//!
//! `escaped`/喂给 UI 的百分比不是拍脑袋定的常量：`pipeline` 在载入、ART 积分、逐带 EDC、
//! 写盘、门禁每个真实阶段之后回调 [`StageProgress`]，本模块只负责加时间戳与序列化。

use std::io::Write;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// 烘焙阶段（`done`／`error` 由 [`ProgressJsonl`] 直接写字符串，不进本枚举）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// 读网格 + 合并声学元件 + 预检
    LoadMesh,
    /// ART 形状因子/传递核积分（射线追踪）
    ArtRays,
    /// MoD-ART 模态分解 + 逐带 EDC 拟合
    EdcFit,
    /// 写 `.sabundle`（含门禁）
    WriteBundle,
}

impl Stage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Stage::LoadMesh => "load_mesh",
            Stage::ArtRays => "art_rays",
            Stage::EdcFit => "edc_fit",
            Stage::WriteBundle => "write_bundle",
        }
    }

    /// 全部阶段（按发生顺序）。
    pub fn all() -> &'static [Stage] {
        &[Stage::LoadMesh, Stage::ArtRays, Stage::EdcFit, Stage::WriteBundle]
    }
}

/// 流水线内部的**阶段进度回调**（不带时间戳；时间戳由 [`ProgressJsonl`] 加）。
#[derive(Debug, Clone, PartialEq)]
pub struct StageProgress {
    pub stage: Stage,
    /// 0–100
    pub pct: f64,
    pub detail: String,
}

impl StageProgress {
    pub fn new(stage: Stage, pct: f64, detail: impl Into<String>) -> Self {
        Self { stage, pct, detail: detail.into() }
    }
}

/// 逐行 JSONL 事件（`serde` 字段名即对 `rart-ar` 的契约）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressEvent {
    /// `load_mesh` / `art_rays` / `edc_fit` / `write_bundle` / `done` / `error`
    pub stage: String,
    pub pct: f64,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `done`：产物目录
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_path: Option<String>,
    /// `done`：6 个倍频程中心频率
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band_hz: Option<Vec<f64>>,
    /// `done`：6 带 T20（−5…−25 dB 斜率按 60 dB 外推），不可测的带为 `null`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t20_s: Option<Vec<Option<f64>>>,
    /// `done`：6 带 T30
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t30_s: Option<Vec<Option<f64>>>,
    /// `done`：6 带 D50（0–1）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d50: Option<Vec<Option<f64>>>,
    /// `done`：**几何泄漏探针**的逃逸射线数（闭合腔必须是 0；见 `crate::leak`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escaped_rays: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_evidence: Option<serde_json::Value>,
    /// `done`：ART 自己的 `raw_escaped`——**掠射采样底噪**，不是漏声判据（仅供诊断）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_escaped_rays: Option<usize>,
    /// `done`：ART 发射的射线总数
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_rays: Option<usize>,
    /// `done`：`fast` / `full`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_triangles: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_patches: Option<usize>,
    /// `done`：**M2 质量门禁 ①**（T60 vs Eyring `< 15%`）是否通过。
    ///
    /// ⚠️ 它是**质量**信号，不是成功/失败信号：`false` 表示"这次数字值得打折看待"，
    /// 而 `.sabundle` 已经完全写出、可用。侧车模式下它**不影响进程退出码**。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t60_gate_ok: Option<bool>,
    /// `done`：该判据的最差逐带偏差（%）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worst_t60_err_pct: Option<f64>,
    /// `error`：失败原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `done` 事件的业务载荷。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DonePayload {
    pub bundle_path: Option<String>,
    pub band_hz: Vec<f64>,
    pub t20_s: Vec<Option<f64>>,
    pub t30_s: Vec<Option<f64>>,
    pub d50: Vec<Option<f64>>,
    /// 几何泄漏探针：逃逸射线数（闭合腔 = 0）
    pub escaped_rays: Option<usize>,
    pub geometry_evidence: Option<serde_json::Value>,
    /// ART 的 `raw_escaped`（掠射底噪，诊断用）
    pub art_escaped_rays: Option<usize>,
    pub total_rays: Option<usize>,
    pub preset: Option<String>,
    pub num_triangles: Option<usize>,
    pub num_patches: Option<usize>,
    /// M2 质量门禁 ① 是否通过（质量信号，不影响退出码）
    pub t60_gate_ok: Option<bool>,
    pub worst_t60_err_pct: Option<f64>,
}

/// JSONL 进度发射器：一行一次 `flush`（`rart-ar` 逐行读，不能等缓冲满）。
#[derive(Debug)]
pub struct ProgressJsonl<W: Write> {
    out: W,
    enabled: bool,
    start: Instant,
    last_pct: f64,
    written: usize,
}

impl<W: Write> ProgressJsonl<W> {
    pub fn new(out: W, enabled: bool) -> Self {
        Self { out, enabled, start: Instant::now(), last_pct: 0.0, written: 0 }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// 已写出的行数（测试与自检用）。
    pub fn written(&self) -> usize {
        self.written
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// 报告一个阶段进度。`pct` 被强制单调不减（进度倒退在 UI 上等同于 bug）。
    pub fn report(&mut self, p: &StageProgress) {
        if !self.enabled {
            return;
        }
        let pct = if p.pct.is_finite() { p.pct.clamp(0.0, 100.0) } else { self.last_pct };
        let pct = pct.max(self.last_pct);
        self.last_pct = pct;
        let ev = ProgressEvent {
            stage: p.stage.as_str().to_string(),
            pct,
            elapsed_ms: self.elapsed_ms(),
            detail: if p.detail.is_empty() { None } else { Some(p.detail.clone()) },
            bundle_path: None,
            band_hz: None,
            t20_s: None,
            t30_s: None,
            d50: None,
            escaped_rays: None,
            geometry_evidence: None,
            art_escaped_rays: None,
            total_rays: None,
            preset: None,
            num_triangles: None,
            num_patches: None,
            t60_gate_ok: None,
            worst_t60_err_pct: None,
            error: None,
        };
        self.write_line(&ev);
    }

    /// 收尾事件（`stage = "done"`，`pct = 100`）。
    pub fn done(&mut self, payload: DonePayload) {
        if !self.enabled {
            return;
        }
        self.last_pct = 100.0;
        let ev = ProgressEvent {
            stage: "done".to_string(),
            pct: 100.0,
            elapsed_ms: self.elapsed_ms(),
            detail: None,
            bundle_path: payload.bundle_path,
            band_hz: Some(payload.band_hz),
            t20_s: Some(payload.t20_s),
            t30_s: Some(payload.t30_s),
            d50: Some(payload.d50),
            escaped_rays: payload.escaped_rays,
            geometry_evidence: payload.geometry_evidence,
            art_escaped_rays: payload.art_escaped_rays,
            total_rays: payload.total_rays,
            preset: payload.preset,
            num_triangles: payload.num_triangles,
            num_patches: payload.num_patches,
            t60_gate_ok: payload.t60_gate_ok,
            worst_t60_err_pct: payload.worst_t60_err_pct,
            error: None,
        };
        self.write_line(&ev);
    }

    /// 失败收尾事件（`stage = "error"`）：**必须发**，否则调用方的进度条永远停在半路。
    pub fn error(&mut self, message: &str) {
        if !self.enabled {
            return;
        }
        let ev = ProgressEvent {
            stage: "error".to_string(),
            pct: self.last_pct,
            elapsed_ms: self.elapsed_ms(),
            detail: None,
            bundle_path: None,
            band_hz: None,
            t20_s: None,
            t30_s: None,
            d50: None,
            escaped_rays: None,
            geometry_evidence: None,
            art_escaped_rays: None,
            total_rays: None,
            preset: None,
            num_triangles: None,
            num_patches: None,
            t60_gate_ok: None,
            worst_t60_err_pct: None,
            error: Some(message.to_string()),
        };
        self.write_line(&ev);
    }

    fn write_line(&mut self, ev: &ProgressEvent) {
        // 序列化失败（理论上不可能：字段全是 f64/usize/String）时静默跳过，
        // 绝不让"进度打印"把烘焙本身搞失败。
        if let Ok(line) = serde_json::to_string(ev) {
            let _ = writeln!(self.out, "{line}");
            let _ = self.out.flush();
            self.written += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(buf: &[u8]) -> Vec<ProgressEvent> {
        String::from_utf8_lossy(buf)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<ProgressEvent>(l).expect("每行必须是合法 JSON"))
            .collect()
    }

    #[test]
    fn stage_names_are_the_documented_contract() {
        let names: Vec<&str> = Stage::all().iter().map(|s| s.as_str()).collect();
        assert_eq!(names, vec!["load_mesh", "art_rays", "edc_fit", "write_bundle"]);
        // serde 的 snake_case 名字必须与 as_str() 一致（rart-ar 只认字符串）
        for s in Stage::all() {
            let j = serde_json::to_string(s).unwrap();
            assert_eq!(j.trim_matches('"'), s.as_str());
        }
    }

    #[test]
    fn pct_is_forced_monotonic_and_done_is_last() {
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut p = ProgressJsonl::new(&mut buf, true);
            p.report(&StageProgress::new(Stage::LoadMesh, 5.0, "Loaded 12 tris"));
            p.report(&StageProgress::new(Stage::ArtRays, 3.0, "倒退的百分比")); // 必须被抬到 5
            p.report(&StageProgress::new(Stage::EdcFit, 80.0, "Fitted 6 bands"));
            p.done(DonePayload {
                bundle_path: Some("/tmp/x.sabundle".into()),
                band_hz: vec![125.0, 250.0],
                t20_s: vec![Some(0.5), None],
                t30_s: vec![Some(0.6), None],
                d50: vec![Some(0.4), None],
                escaped_rays: Some(0),
                geometry_evidence: None,
                art_escaped_rays: Some(4596),
                total_rays: Some(1000),
                preset: Some("fast".into()),
                num_triangles: Some(12),
                num_patches: Some(6),
                t60_gate_ok: Some(false),
                worst_t60_err_pct: Some(18.5),
            });
        }
        let evs = collect(&buf);
        assert_eq!(evs.len(), 4);
        let pcts: Vec<f64> = evs.iter().map(|e| e.pct).collect();
        assert!(pcts.windows(2).all(|w| w[1] >= w[0]), "pct 必须单调: {pcts:?}");
        assert_eq!(evs[1].pct, 5.0);
        assert_eq!(evs.last().unwrap().stage, "done");
        assert_eq!(evs.last().unwrap().pct, 100.0);
        let last = evs.last().unwrap();
        assert_eq!(last.escaped_rays, Some(0));
        assert_eq!(last.art_escaped_rays, Some(4596));
        // 质量门禁是 done 里的一个字段，**不是** exit code（见 `bake::exit_code`）
        assert_eq!(last.t60_gate_ok, Some(false));
        assert_eq!(last.worst_t60_err_pct, Some(18.5));
        assert_eq!(last.t20_s.as_ref().unwrap().len(), 2);
        assert_eq!(last.bundle_path.as_deref(), Some("/tmp/x.sabundle"));
    }

    #[test]
    fn disabled_reporter_writes_nothing() {
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut p = ProgressJsonl::new(&mut buf, false);
            p.report(&StageProgress::new(Stage::LoadMesh, 5.0, "x"));
            p.done(DonePayload::default());
            p.error("boom");
            assert_eq!(p.written(), 0);
        }
        assert!(buf.is_empty());
    }

    #[test]
    fn error_event_is_emitted_and_parseable() {
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut p = ProgressJsonl::new(&mut buf, true);
            p.report(&StageProgress::new(Stage::ArtRays, 45.0, "tracing"));
            p.error("ART 失败: 法向朝外");
        }
        let evs = collect(&buf);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[1].stage, "error");
        assert_eq!(evs[1].pct, 45.0, "error 不能把进度条重置");
        assert!(evs[1].error.as_deref().unwrap().contains("法向朝外"));
    }

    #[test]
    fn stage_events_omit_done_only_fields() {
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut p = ProgressJsonl::new(&mut buf, true);
            p.report(&StageProgress::new(Stage::WriteBundle, 98.0, "Writing .sabundle"));
        }
        let line = String::from_utf8(buf).unwrap();
        assert!(!line.contains("t20_s"), "阶段事件不应带 done 字段: {line}");
        assert!(!line.contains("bundle_path"), "{line}");
        assert!(line.contains("\"stage\":\"write_bundle\""), "{line}");
        assert!(line.trim_end().ends_with('}'));
    }

    /// 契约：**每条事件都必须以 `{"stage":` 开头**（`rart-ar` 靠这个前缀在混杂 stdout 里筛事件）。
    #[test]
    fn every_event_line_starts_with_the_stage_prefix() {
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut p = ProgressJsonl::new(&mut buf, true);
            p.report(&StageProgress::new(Stage::LoadMesh, 5.0, "Loaded 12 tris"));
            p.report(&StageProgress::new(Stage::ArtRays, 40.0, "Traced 1 rays"));
            p.report(&StageProgress::new(Stage::EdcFit, 80.0, "Fitted 6 bands"));
            p.report(&StageProgress::new(Stage::WriteBundle, 98.0, "Writing"));
            p.done(DonePayload { escaped_rays: Some(0), ..Default::default() });
            p.error("boom");
        }
        let text = String::from_utf8(buf).unwrap();
        assert_eq!(text.lines().count(), 6);
        for line in text.lines() {
            assert!(
                line.starts_with("{\"stage\":"),
                "事件必须以 `{{\"stage\":` 开头（rart-ar 的过滤规则）：{line}"
            );
        }
    }
}
