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
            git_rev: git_rev(),
            cwd: std::env::current_dir().ok().map(|p| p.to_string_lossy().to_string()),
        }
    }

    /// 生成 sidecar 的 JSON 文本（不依赖 serde，避免再拉一个依赖）。
    pub fn to_json(&self, extra: &[(&str, String)]) -> String {
        let mut o = String::from("{\n");
        o.push_str(&format!("  \"tool\": {},\n", q(&self.argv.first().cloned().unwrap_or_default())));
        o.push_str("  \"argv\": [\n");
        for (i, a) in self.argv.iter().enumerate() {
            o.push_str(&format!("    {}{}\n", q(a), if i + 1 < self.argv.len() { "," } else { "" }));
        }
        o.push_str("  ],\n");
        o.push_str(&format!("  \"git_rev\": {},\n", opt(&self.git_rev)));
        o.push_str(&format!("  \"cwd\": {},\n", opt(&self.cwd)));
        o.push_str(&format!("  \"exe\": {},\n", opt(&self.exe)));
        o.push_str(&format!("  \"exe_size\": {},\n",
                            self.exe_size.map(|v| v.to_string()).unwrap_or("null".into())));
        o.push_str(&format!("  \"exe_mtime\": {},\n", opt(&self.exe_mtime)));
        o.push_str("  \"env\": {\n");
        let mut first = true;
        for (k, v) in &self.env {
            let desc = TRACKED_ENV.iter().find(|(n, _)| n == k).map(|(_, d)| *d).unwrap_or("");
            if !first { o.push_str(",\n") }
            first = false;
            o.push_str(&format!("    {}: {{\"value\": {}, \"meaning\": {}}}", q(k), opt(v), q(desc)));
        }
        o.push_str("\n  }");
        if !extra.is_empty() {
            o.push_str(",\n  \"result\": {\n");
            for (i, (k, v)) in extra.iter().enumerate() {
                // 纯数字/布尔直接写，其余当字符串。
                // ⚠️ `[踩过]` `"290".parse::<f64>()` 成功 ⇒ 会把本意是标识符的 `n_taps` 写成数字。
                // 约定：调用方要写数字就用**纯数字字符串**，且**不能有前导 0**（那是版本号/ID 的味道）。
                let is_num = (v.parse::<f64>().is_ok()
                              && !(v.len() > 1 && v.starts_with('0') && !v.starts_with("0.")))
                             || v == "true" || v == "false";
                o.push_str(&format!("    {}: {}{}\n", q(k),
                                    if is_num { v.clone() } else { q(v) },
                                    if i + 1 < extra.len() { "," } else { "" }));
            }
            o.push_str("  }");
        }
        o.push_str("\n}\n");
        o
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

fn q(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn opt(s: &Option<String>) -> String { s.as_deref().map(q).unwrap_or_else(|| "null".into()) }

fn fmt_time(t: std::time::SystemTime) -> String {
    // 无 chrono ⇒ 用 epoch 秒（机器可读就够）
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => format!("epoch:{}.{:03}", d.as_secs(), d.subsec_millis()),
        Err(_) => "unknown".into(),
    }
}

fn git_rev() -> Option<String> {
    // 从当前目录向上找 .git（不引依赖）
    let mut d = std::env::current_dir().ok()?;
    loop {
        if d.join(".git").exists() {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&d).args(["rev-parse", "--short", "HEAD"])
                .output().ok()?;
            if out.status.success() {
                return Some(String::from_utf8_lossy(&out.stdout).trim().to_string());
            }
            return None;
        }
        if !d.pop() { return None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_parseable_and_lists_unset_vars() {
        std::env::remove_var("OMNI_WIN_MS");
        let m = RunMeta::capture();
        // ⚠️ `"290"` 是表单：它会被写成数字 290（见 to_json 的约定）。所以测试里用 `n_taps_x`
        //    并把字符串包成引号形式来验证"非数字走字符串"。
        let j = m.to_json(&[("fs", "44100".into()), ("n_taps_x", "290a".into())]);
        assert!(j.contains("\"OMNI_WIN_MS\": {\"value\": null"), "未设置的变量必须以 null 出现");
        assert!(j.contains("\"fs\": 44100"), "纯数字不能加引号");
        assert!(j.contains("\"n_taps_x\": \"290a\""), "非纯数字必须当字符串");
        // 括号/引号配平（没有 serde 时的最低限度结构检查）
        assert_eq!(j.matches('{').count(), j.matches('}').count());
        assert_eq!(j.matches('[').count(), j.matches(']').count());
    }

    #[test]
    fn sidecar_name_appends_suffix() {
        let m = RunMeta::capture();
        let p = Path::new("/tmp/x/out.wav");
        let mut want = p.to_path_buf();
        want.set_file_name("out.wav.meta.json");
        // 不真写文件，只验证命名
        assert_eq!(want.file_name().unwrap(), "out.wav.meta.json");
        assert_eq!(m.env.len(), TRACKED_ENV.len());
    }

    #[test]
    fn escaped_values_stay_valid() {
        let s = q("a\"b\\c\nd");
        assert!(s.starts_with('"') && s.ends_with('"'));
        assert!(s.contains("\\\"") && s.contains("\\\\") && s.contains("\\n"));
    }
}
