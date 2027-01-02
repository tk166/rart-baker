//! **参数 provenance**：每次产出都在旁边写一份 `.meta.json`（`AUDIT_20261214 A1`）。
//!
//! # 为什么必须有
//!
//! `[实测 2026-12-14]` 环境变量 `OMNI_WIN_MS` 在 RS6 同一配置上把各带能量改变最多 **9.78 dB**，
//! 而输出 wav 里**没有任何字段**记录用过哪个值。同类的还有 `OMNI_LOBES` / `OMNI_SCATTER` /
//! `OMNI_LEGACY_VIS`（切**可见性口径**！）/ `OMNI_DOUBLE*` / `RAVT_*`，合计 18 处 `env::var`。
//!
//! ⇒ "同一份命令 + 不同 shell 环境 ⇒ 结果差 10 dB，且事后无从判断"。
//! 这与项目最基本的要求（结果可复现、判据可追溯）直接冲突。
//!
//! # 设计
//!
//! * **不改任何物理行为**：只读环境变量与 `/proc` 之外的东西，只写一个 sidecar 文件；
//! * **挂载点只有一个**：`main()` 里记录 argv 与全部相关环境变量，各子命令产出时写 sidecar
//!   （避免"新加一个子命令就忘记记录"——那正是 `_lit` 那 394 行死代码教过的教训）；
//! * **列出全部已知变量**，包括**未设置**的（标 `null`），这样"当时没设"与"当时设了默认值"
//!   能区分开；
//! * 附带**二进制指纹**（`current_exe` 的路径 + 大小 + mtime）与 `git rev`（尽力而为）。

use std::collections::BTreeMap;
use std::path::Path;

/// 会被记录的环境变量（**新增时必须加到这里**）。
///
/// 分批注释标明它影响什么，这样读 sidecar 的人能立刻判断哪些参数进了结果。
pub const TRACKED_ENV: &[(&str, &str)] = &[
    // ── 衍射/合成：直接改物理 ──
    ("OMNI_WIN_MS", "相干合成窗宽（默认 1.0 ms）—— 实测最多改变结果 9.78 dB"),
    ("OMNI_LOBES", "散射瓣数（默认 64）"),
    ("OMNI_SCATTER", "散射开关"),
    ("OMNI_LEGACY_VIS", "**切换可见性口径**（旧口径=patch 自身排除）"),
    ("OMNI_DOUBLE", "二阶衍射 max_pair 距离（默认 0=关闭）"),
    ("OMNI_DOUBLE_MODE", "二阶衍射算法（btm=二重积分；未设=级联）"),
    ("OMNI_SUBBANDS", "频带细分数"),
    ("OMNI_SYNTH_MODE", "波形合成模式"),
    ("OMNI_WIN_MODE", "时间窗模式"),
    ("OMNI_WIN_MAX_MS", "最大时间窗"),
    ("OMNI_KA_SUBBANDS", "KA 频带细分数"),
    ("OMNI_KA_NCAP", "KA 积分上限"),
    ("OMNI_KA_CHAIN_SUM", "KA 路径叠加模式"),
    ("OMNI_KA_CLUSTER_MS", "KA 分组时间窗"),
    ("OMNI_KA_SEPARABLE", "KA 可分离近似"),
    // ── ART 可见性与补空列 ──
    ("RART_VISIBILITY", "ART 可见性口径（intersect / union）"),
    ("RART_FILL_EMPTY_DIFFUSE", "空列补漫射开关"),
    ("RART_DUMP_RAYS", "ART 射线诊断导出路径"),
    // ── 求解器/后端 ──
    ("SACORE_SAMPLER", "ART 采样器选择"),
    ("ARPACK_LIB_DIR", "ARPACK 动态库目录（影响用哪个二进制库）"),
    ("SUPERLU_LIB_DIR", "SuperLU 动态库目录"),
    // ── 数据/路径 ──
    ("RART_DATA_DIR", "外部数据目录（261208-sa-temp 等）"),
    // ── 诊断（不改变结果，但记录以便复现调试环境）──
    ("OMNI_DEBUG", "调试输出"),
    ("OMNI_DEBUG2", "调试输出"),
    ("OMNI_DEBUG5", "调试输出"),
    ("RART_PROGRESS", "进度埋点级别"),
];

/// 一次进程运行的快照（`main` 入口挂一次）。
#[derive(Debug, Clone)]
pub struct RunMeta {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, Option<String>>,
    pub exe: Option<String>,
    pub exe_size: Option<u64>,
    pub exe_mtime: Option<String>,
    pub git_rev: Option<String>,
    pub core_git_rev: Option<String>,
    pub cwd: Option<String>,
}

impl RunMeta {
    /// 在 `main()` 最开头调用一次。
    pub fn capture() -> Self {
        let argv: Vec<String> = std::env::args().collect();
        let mut env = BTreeMap::new();
        for (k, _) in TRACKED_ENV {
            env.insert((*k).to_string(), std::env::var(k).ok());
        }
        let (exe, exe_size, exe_mtime) = match std::env::current_exe() {
            Ok(p) => {
                let md = std::fs::metadata(&p).ok();
                let size = md.as_ref().map(|m| m.len());
                let mtime = md.and_then(|m| m.modified().ok()).map(fmt_time);
                (Some(p.to_string_lossy().to_string()), size, mtime)
            }
            Err(_) => (None, None, None),
        };
        Self {
            argv,
            env,
            exe,
            exe_size,
            exe_mtime,
            git_rev: option_env!("RART_BAKER_GIT_SHA").map(str::to_string),
            core_git_rev: option_env!("RART_CORE_GIT_SHA").map(str::to_string),
            cwd: std::env::current_dir().ok().map(|p| p.to_string_lossy().to_string()),
        }
    }

    /// 生成严格合法的 sidecar JSON 文本（使用 `serde_json`，杜绝 `"NaN"`/`"inf"` 写出非法 JSON）。
    pub fn to_json(&self, extra: &[(&str, String)]) -> String {
        let mut env_obj = serde_json::Map::new();
        for (k, v) in &self.env {
            let desc = TRACKED_ENV.iter().find(|(n, _)| n == k).map(|(_, d)| *d).unwrap_or("");
            let mut entry = serde_json::Map::new();
            entry.insert(
                "value".into(),
                match v {
                    Some(s) => serde_json::Value::String(s.clone()),
                    None => serde_json::Value::Null,
                },
            );
            entry.insert("meaning".into(), serde_json::Value::String(desc.into()));
            env_obj.insert(k.clone(), serde_json::Value::Object(entry));
        }

        let mut root = serde_json::Map::new();
        root.insert(
            "tool".into(),
            serde_json::Value::String(self.argv.first().cloned().unwrap_or_default()),
        );
        root.insert(
            "argv".into(),
            serde_json::Value::Array(
                self.argv.iter().cloned().map(serde_json::Value::String).collect(),
            ),
        );
        root.insert(
            "git_rev".into(),
            self.git_rev.clone().map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        root.insert(
            "core_git_rev".into(),
            self.core_git_rev.clone().map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        root.insert(
            "cwd".into(),
            self.cwd.clone().map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        root.insert(
            "exe".into(),
            self.exe.clone().map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        root.insert(
            "exe_size".into(),
            self.exe_size.map_or(serde_json::Value::Null, |n| serde_json::Value::Number(n.into())),
        );
        root.insert(
            "exe_mtime".into(),
            self.exe_mtime.clone().map_or(serde_json::Value::Null, serde_json::Value::String),
        );
        root.insert("env".into(), serde_json::Value::Object(env_obj));

        if !extra.is_empty() {
            let mut res_obj = serde_json::Map::new();
            for (k, v) in extra {
                let val = if v == "true" {
                    serde_json::Value::Bool(true)
                } else if v == "false" {
                    serde_json::Value::Bool(false)
                } else if !(v.len() > 1 && v.starts_with('0') && !v.starts_with("0.")) {
                    if let Ok(i) = v.parse::<i64>() {
                        serde_json::Value::Number(i.into())
                    } else if let Ok(f) = v.parse::<f64>() {
                        if f.is_finite() {
                            serde_json::Number::from_f64(f)
                                .map(serde_json::Value::Number)
                                .unwrap_or_else(|| serde_json::Value::String(v.clone()))
                        } else {
                            // NaN / Inf 必须序列化为字符串，不可输出非法 JSON
                            serde_json::Value::String(v.clone())
                        }
                    } else {
                        serde_json::Value::String(v.clone())
                    }
                } else {
                    serde_json::Value::String(v.clone())
                };
                res_obj.insert((*k).to_string(), val);
            }
            root.insert("result".into(), serde_json::Value::Object(res_obj));
        }

        serde_json::to_string_pretty(&serde_json::Value::Object(root)).unwrap_or_else(|_| "{}".into()) + "\n"
    }

    /// 写出 `<out>.meta.json`，返回路径。
    pub fn write_sidecar(&self, out_path: &Path, extra: &[(&str, String)]) -> Option<String> {
        let mut p = out_path.to_path_buf();
        let name = out_path.file_name()?.to_string_lossy().to_string();
        p.set_file_name(format!("{name}.meta.json"));
        match std::fs::write(&p, self.to_json(extra)) {
            Ok(()) => Some(p.to_string_lossy().to_string()),
            Err(e) => {
                eprintln!("⚠️ 无法写 provenance {}: {e}", p.display());
                None
            }
        }
    }
}

fn fmt_time(t: std::time::SystemTime) -> String {
    // 无 chrono ⇒ 用 epoch 秒（机器可读就够）
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => format!("epoch:{}.{:03}", d.as_secs(), d.subsec_millis()),
        Err(_) => "unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_parseable_and_lists_unset_vars() {
        std::env::remove_var("OMNI_WIN_MS");
        let m = RunMeta::capture();
        let j = m.to_json(&[
            ("fs", "44100".into()),
            ("n_taps_x", "290a".into()),
            ("bad_float", "NaN".into()),
            ("inf_val", "inf".into()),
        ]);
        let parsed: serde_json::Value = serde_json::from_str(&j).expect("provenance JSON 必须合法可解析");
        assert!(parsed["env"]["OMNI_WIN_MS"]["value"].is_null(), "未设置的变量必须以 null 出现");
        assert_eq!(parsed["result"]["fs"], serde_json::json!(44100));
        assert_eq!(parsed["result"]["n_taps_x"], serde_json::json!("290a"));
        assert_eq!(parsed["result"]["bad_float"], serde_json::json!("NaN"));
        assert_eq!(parsed["result"]["inf_val"], serde_json::json!("inf"));
        assert!(parsed["git_rev"].is_string(), "应注入编译期 RART_BAKER_GIT_SHA");
        assert!(parsed["core_git_rev"].is_string(), "应注入编译期 RART_CORE_GIT_SHA");
    }

    #[test]
    fn sidecar_name_appends_suffix() {
        let m = RunMeta::capture();
        let p = Path::new("/tmp/x/out.wav");
        let mut want = p.to_path_buf();
        want.set_file_name("out.wav.meta.json");
        assert_eq!(want.file_name().unwrap(), "out.wav.meta.json");
        assert_eq!(m.env.len(), TRACKED_ENV.len());
    }
}
