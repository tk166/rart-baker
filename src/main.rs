//! `rart-baker` 生产烘焙入口（`PLAN22_6 Phase 3 / S1-C`）。
//!
//! 仅承载 12 条生产烘焙子命令；评测/仿真/科研子命令已拆分至独立二进制 `rart-eval`。

use std::path::Path;

const BAKER_LEGACY_CMDS: &[&str] = &[
    "art", "modart", "bake", "inspect", "repair", "dedupe", "cavity", "from-raves",
];

const EVAL_CMDS: &[&str] = &[
    "eval", "echo", "compare", "sim-rs", "sim-rt",
    "verify", "solve", "integrate", "t60", "bench-lu", "fem", "early", "latet60",
];

/// 本次运行的 provenance（`AUDIT_20261214 A1`）。
fn run_meta() -> &'static rart_baker::provenance::RunMeta {
    static META: std::sync::OnceLock<rart_baker::provenance::RunMeta> = std::sync::OnceLock::new();
    META.get_or_init(rart_baker::provenance::RunMeta::capture)
}

fn usage_text() -> &'static str {
    "rart-baker —— 空间音频离线生产烘焙 CLI\n\
     \n\
     用法:\n\
     \x20 rart-baker <子命令> [参数...]\n\
     \n\
     生产烘焙子命令（12）:\n\
     \x20 build       <mesh.obj> --materials <csv> -o <bundle_dir> [--fem]  一键流水线（预检→ART→MoD-ART→打包→门禁→报告）\n\
     \x20 art         <mesh.obj> --materials <csv> -o <out_dir>     自研 ART 形状因子与传递核积分\n\
     \x20 modart      <raves_dir> [--nev N]                         MoD-ART 模态求解（含延迟线）\n\
     \x20 bake        <raves_dir> -o <out.sabundle> [--nev N]       完整产物打包：ART→SSM→极点→残差→.sabundle\n\
     \x20 gate        <bundle_dir>                                  产物出库门禁检查\n\
     \x20 report      <bundle_dir> [--ir <samples.json>] [--fs Hz]  生成 ISO 3382-1 指标报告\n\
     \x20 stages                                                    列出烘焙流水线全部阶段\n\
     \x20 inspect     <mesh.obj>                                    几何健康检查（法向/开放边/分量）\n\
     \x20 repair      <mesh.obj> -o <out.obj>                       去重/焊接/共面聚类/翻转法向\n\
     \x20 dedupe      <mesh.obj> -o <out.obj>                       去除重复三角形\n\
     \x20 cavity      <mesh.obj> -o <out.obj>                       封闭腔体预处理\n\
     \x20 from-raves  <raves_dir> -o <out.sabundle>                 导入 raves 格式产物为 .sabundle\n\
     \n\
     说明:\n\
     \x20 评测、仿真与科研对比子命令已迁移至独立二进制 `rart-eval`（运行 `rart-eval --help` 查看）。\n"
}

fn main() {
    let _ = run_meta();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None => {
            eprint!("{}", usage_text());
            2
        }
        Some("-h" | "--help" | "help") => {
            print!("{}", usage_text());
            0
        }
        Some("build") => cmd_build(&args),
        Some("gate") => cmd_gate(&args),
        Some("report") => cmd_report(&args),
        Some("stages") => cmd_stages(),
        Some(cmd) if BAKER_LEGACY_CMDS.contains(&cmd) => {
            let cmd_name = cmd.to_string();
            let out_arg = args.iter().position(|a| a == "-o").and_then(|i| args.get(i + 1)).cloned();
            let code = rart_baker::legacy::run_baker(args);
            if code == 0 && (cmd_name == "art" || cmd_name == "bake") {
                if let Some(o) = out_arg {
                    let _ = run_meta().write_sidecar(
                        Path::new(&o),
                        &[("subcommand", cmd_name)],
                    );
                }
            }
            code
        }
        Some(cmd) if EVAL_CMDS.contains(&cmd) => {
            eprintln!("❌ 子命令 `{cmd}` 属于评测/仿真工具集，已拆分至 `rart-eval`。");
            eprintln!("   请改用：rart-eval {cmd} ...（或运行 `rart-eval --help`）");
            2
        }
        Some(other) => {
            eprintln!("❌ 未知子命令 `{other}`（运行 `rart-baker --help` 查看 12 条生产烘焙命令）");
            2
        }
    };
    std::process::exit(code);
}

fn cmd_stages() -> i32 {
    println!("流水线 8 个阶段（PLAN21 §3.1）：");
    for s in rart_baker::Stage::ALL {
        println!("  {s}");
    }
    println!("\n运行 `rart-baker --help` 查看 12 条生产烘焙子命令。");
    0
}

/// 严格校验 CLI 参数：拒绝未知 `--flag` / `-x`、缺值选项与非法数值（退出码 2）。
fn validate_flags(args: &[String], value_flags: &[&str], bool_flags: &[&str]) -> Result<(), String> {
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].as_str();
        if value_flags.contains(&a) {
            if i + 1 >= args.len() {
                return Err(format!("参数 `{a}` 缺少取值"));
            }
            i += 2;
        } else if bool_flags.contains(&a) {
            i += 1;
        } else if a.starts_with('-') {
            return Err(format!("未知参数 `{a}`"));
        } else {
            i += 1;
        }
    }
    Ok(())
}

fn parse_opt<T: std::str::FromStr>(args: &[String], flag: &str, default: T) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    match args.iter().position(|a| a == flag) {
        None => Ok(default),
        Some(i) => {
            let v = args.get(i + 1).ok_or_else(|| format!("参数 `{flag}` 缺少取值"))?;
            v.parse::<T>().map_err(|e| format!("参数 `{flag}` 取值 `{v}` 非法: {e}"))
        }
    }
}

/// `rart-baker build <mesh.obj> --materials <csv> -o <bundle_dir>`：**一键烘焙**。
fn cmd_build(args: &[String]) -> i32 {
    if let Err(e) = validate_flags(
        args,
        &[
            "--materials", "-o", "--work", "--points", "--rays", "--nev", "--fs",
            "--short-delay", "--temperature", "--humidity", "--air-at",
        ],
        &["--fem"],
    ) {
        eprintln!("❌ {e}");
        return 2;
    }
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let (Some(mesh), Some(mats), Some(out)) = (args.get(1), get("--materials"), get("-o")) else {
        eprintln!("用法: rart-baker build <mesh.obj> --materials <materials.csv> -o <bundle_dir>");
        eprintln!("      [--work <dir>] [--points 20] [--rays 500] [--nev 6] [--fs 2000]");
        eprintln!("      [--fem] 额外写入低频声压模态（≤120 Hz，0.25 m 体素）");
        eprintln!("      [--short-delay error|clamp|drop] [--temperature 20] [--humidity 50] [--air-at center|lower]");
        return 2;
    };
    let points = match parse_opt::<f64>(args, "--points", 20.0) {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        Ok(v) => { eprintln!("❌ --points 必须为正有限数（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let rays = match parse_opt::<usize>(args, "--rays", 500) {
        Ok(v) if v > 0 => v,
        Ok(v) => { eprintln!("❌ --rays 必须 > 0（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let nev = match parse_opt::<usize>(args, "--nev", 6) {
        Ok(v) if v > 0 => v,
        Ok(v) => { eprintln!("❌ --nev 必须 > 0（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let fs = match parse_opt::<f64>(args, "--fs", 2000.0) {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        Ok(v) => { eprintln!("❌ --fs 必须为正有限数（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let temperature_c = match parse_opt::<f64>(args, "--temperature", 20.0) {
        Ok(v) if v.is_finite() => v,
        Ok(v) => { eprintln!("❌ --temperature 必须为有限数（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let relative_humidity_pct = match parse_opt::<f64>(args, "--humidity", 50.0) {
        Ok(v) if v.is_finite() && (0.0..=100.0).contains(&v) => v,
        Ok(v) => { eprintln!("❌ --humidity 必须在 0..=100（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let band_eval = match get("--air-at") {
        None | Some("center") => rart_core::phys::air::BandFreqEval::Center,
        Some("lower") => rart_core::phys::air::BandFreqEval::LowerBoundary,
        Some(other) => {
            eprintln!("❌ 未知 --air-at `{other}`（可选 center / lower）");
            return 2;
        }
    };
    let short_delay = match get("--short-delay") {
        None => String::new(),
        Some(s @ ("error" | "clamp" | "drop")) => s.to_string(),
        Some(other) => {
            eprintln!("❌ 未知 --short-delay `{other}`（可选 error / clamp / drop）");
            return 2;
        }
    };
    let out_path = std::path::PathBuf::from(out);
    let work = get("--work").map(std::path::PathBuf::from).unwrap_or_default();
    let opts = rart_baker::BuildOpts {
        mesh: mesh.into(), materials_csv: mats.into(),
        out: out_path.clone(), work,
        points,
        rays,
        nev,
        fs,
        short_delay,
        // `[S0-C]` 温湿度必须能传：BRAS 每个场景都有自己的实测值
        air: rart_core::phys::air::AirParams {
            temperature_c,
            relative_humidity_pct,
            pressure_kpa: 101.325,
            band_eval,
        },
    };
    println!("=== 一键烘焙 ===");
    let t0 = std::time::Instant::now();
    let result = if args.iter().any(|a| a == "--fem") {
        rart_baker::pipeline::build_with_fem(&opts)
    } else {
        rart_baker::build(&opts)
    };
    let o = match result {
        Ok(o) => o,
        Err(e) => { eprintln!("❌ {e}"); return 1 }
    };
    // ── 预检：**先告诉用户"这份输入是否在设计范围内"**，再给数字
    println!("\n=== 输入预检 ===");
    if o.preflight.findings.is_empty() { println!("（无）") }
    for f in &o.preflight.findings {
        let m = match f.severity {
            rart_baker::PreSeverity::Error => "❌",
            rart_baker::PreSeverity::Warn => "⚠️ ",
            rart_baker::PreSeverity::Info => "ℹ️ ",
        };
        println!("{m} {:<22} {}", f.check, f.detail);
        if !f.hint.is_empty() { println!("   → {}", f.hint) }
    }
    let nw = o.preflight.warns().count();
    if nw > 0 { println!("\n⚠️ {nw} 条警告：**这次的结果可能不可信**（不是失败，但要打折看待）") }

    println!("\n=== 门禁（{} 条警告）===", o.verdict.warnings().count());
    for g in &o.verdict.gates {
        if !g.ok { println!("⚠️  {:<22} {}", g.check, g.detail) }
    }
    println!("\n=== 逐带 T60：模态 vs Sabine vs Eyring（独立方法）===");
    println!("{:>8}{:>10}{:>10}{:>10}{:>12}", "band", "T30 模态 s", "Sabine s", "Eyring s", "偏差%");
    for r in &o.t60 {
        println!("{:>8.0}{:>10.3}{:>10.3}{:>10.3}{:>12.1}",
                 r.band_hz, r.t60_modal, r.t60_sabine, r.t60_eyring, r.err_vs_eyring_pct);
    }
    println!("\n=== 逐带电平倾斜：模态残差 vs 扩散场（PLAN18 §21.8）===");
    println!("{:>8}{:>12}{:>12}{:>12}", "band", "模态 dB", "扩散 dB", "差 dB");
    for r in &o.tilt {
        println!("{:>8.0}{:>12.2}{:>12.2}{:>12.2}", r.band_hz, r.modal_db, r.diffuse_db, r.diff_db);
    }
    let finite_t60: Vec<f64> = o
        .t60
        .iter()
        .filter_map(|r| r.err_vs_eyring_pct.is_finite().then_some(r.err_vs_eyring_pct.abs()))
        .collect();
    let worst_tilt = o.tilt.iter().skip(1).map(|r| r.diff_db.abs()).fold(0.0f64, f64::max);
    let (t60_ok, worst_t60) = if finite_t60.is_empty() {
        println!("\nM2 门禁 ① T60 vs Eyring：全部频带均为 NaN / 无有效对比项 ❌");
        (false, f64::NAN)
    } else {
        let w = finite_t60.into_iter().fold(0.0f64, f64::max);
        let ok = w < 15.0;
        println!(
            "\nM2 门禁 ① T60 vs Eyring：最差 {w:.1}%（判据 <15%）{}",
            if ok { " ✅" } else { " ❌" }
        );
        (ok, w)
    };
    println!("M2 门禁 ② 电平口径：标准参数是 **G（相对自由场 10 m）**，见 rart-core/doc/EVAL01 §4.2");
    println!("   理由：RAC 吃同一份残差给出 +15 dB 上升倾斜，而这个派生公式给出 −7 dB 下降 ⇒ 公式错。");
    println!("   复现：`oracle/rac` 的 rac-levels <bundle>，再跑 rart-spatial 的 tests/level_probe.rs");
    let _ = (worst_tilt, worst_t60);
    println!("用时 {:.1} s", t0.elapsed().as_secs_f64());
    // 报告落盘（使用统一 from_bundle 口径，写盘失败显式告警，不再静默吞错）
    let rep = rart_baker::BakeReport::from_bundle(&o.bundle);
    match serde_json::to_string_pretty(&rep) {
        Ok(j) => {
            let rep_path = out_path.join("report.json");
            if let Err(e) = std::fs::write(&rep_path, j) {
                eprintln!("⚠️ 写入 {} 失败: {e}", rep_path.display());
            }
        }
        Err(e) => eprintln!("⚠️ 序列化 report.json 失败: {e}"),
    }
    let _ = run_meta().write_sidecar(
        &out_path,
        &[
            ("subcommand", "build".into()),
            ("t60_gate_ok", t60_ok.to_string()),
            ("worst_t60_err_pct", if worst_t60.is_finite() { format!("{worst_t60:.2}") } else { "NaN".into() }),
        ],
    );
    if !t60_ok { println!("❌ M2 门禁 ① 未过"); 1 } else { println!("✅ M2 门禁 ① 通过（② 为开放项）"); 0 }
}

/// `rart-baker gate <bundle_dir>`：产物出库前的门禁。
fn cmd_gate(args: &[String]) -> i32 {
    if let Err(e) = validate_flags(args, &[], &[]) {
        eprintln!("❌ {e}");
        return 2;
    }
    let Some(dir) = args.get(1) else {
        eprintln!("用法: rart-baker gate <bundle_dir>");
        return 2;
    };
    let b = match rart_core::bundle::Bundle::read(Path::new(dir)) {
        Ok(b) => b,
        Err(e) => { eprintln!("❌ 读产物失败: {e}"); return 1 }
    };
    let v = rart_baker::check_bundle(&b);
    println!("=== 门禁：{dir} ===");
    for g in &v.gates {
        let mark = if g.ok { "✅" } else if g.severity == rart_baker::Severity::Error { "❌" } else { "⚠️ " };
        println!("{mark} {:<22} {:<26} {}", g.check, g.step.to_string(), g.detail);
    }
    let (e, w) = (v.errors().count(), v.warnings().count());
    if v.ok() { println!("\n通过（{w} 条警告）"); 0 } else { println!("\n不通过：{e} 条错误、{w} 条警告"); 1 }
}

/// `rart-baker report <bundle_dir> [--ir <ir.json>]`：指标报告。
fn cmd_report(args: &[String]) -> i32 {
    if let Err(e) = validate_flags(args, &["--ir", "--fs"], &[]) {
        eprintln!("❌ {e}");
        return 2;
    }
    let Some(dir) = args.get(1) else {
        eprintln!("用法: rart-baker report <bundle_dir> [--ir <samples.json>] [--fs Hz]");
        return 2;
    };
    let b = match rart_core::bundle::Bundle::read(Path::new(dir)) {
        Ok(b) => b,
        Err(e) => { eprintln!("❌ 读产物失败: {e}"); return 1 }
    };
    let centers: Vec<f64> = if b.materials.band_centers_hz.is_empty() {
        rart_baker::DEFAULT_BANDS_HZ.to_vec()
    } else { b.materials.band_centers_hz.clone() };

    let ir_path = args.iter().position(|a| a == "--ir").and_then(|i| args.get(i + 1));
    let fs = match parse_opt::<f64>(args, "--fs", 48000.0) {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        Ok(v) => { eprintln!("❌ --fs 必须为正有限数（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };

    let rep = match ir_path {
        Some(p) => {
            let txt = std::fs::read_to_string(p).unwrap_or_else(|e| { eprintln!("❌ 读 {p}: {e}"); std::process::exit(1) });
            let ir: Vec<f64> = match serde_json::from_str(&txt) {
                Ok(v) => v,
                Err(e) => { eprintln!("❌ 解析 IR（应为 f64 数组）: {e}"); return 1 }
            };
            rart_baker::BakeReport::from_ir(&ir, fs, &centers)
        }
        None => rart_baker::BakeReport::from_bundle(&b),
    };

    println!("=== 报告（{:?}）===", rep.source);
    println!("{:>8}{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}",
             "band", "T30 s", "EDT s", "C50 dB", "C80 dB", "D50", "ts ms");
    for m in &rep.bands {
        let f = |x: Option<f64>, w: usize, p: usize| -> String {
            match x { Some(v) => format!("{v:>w$.p$}"), None => format!("{:>w$}", "—") }
        };
        println!("{:>8.0}{}{}{}{}{}{}",
                 m.band_hz,
                 f(m.t30_s, 10, 3), f(m.edt_s, 10, 3),
                 f(m.c50_db, 10, 1), f(m.c80_db, 10, 1),
                 f(m.d50, 10, 3), f(m.ts_ms, 10, 1));
    }
    println!("\n口径: {}", rep.note);
    match serde_json::to_string_pretty(&rep) {
        Ok(j) => {
            let out = Path::new(dir).join("report.json");
            if let Err(e) = std::fs::write(&out, j) { eprintln!("⚠️ 写 {} 失败: {e}", out.display()) }
            else { println!("已写入 {}", out.display()) }
        }
        Err(e) => eprintln!("⚠️ 序列化失败: {e}"),
    }
    0
}
