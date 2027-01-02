//! `rart-baker` 生产烘焙入口（`PLAN22_6 Phase 3 / S1-C` + `Phase 3B` 侧车接口）。
//!
//! 承载 13 条生产烘焙/预检子命令；评测/仿真/科研子命令已拆分至独立二进制 `rart-eval`。
//!
//! # Phase 3B 新增（供 `rart-ar` 的 `baker_sidecar.rs` 调用）
//!
//! * `preflight --mesh <obj|glb|gltf> --json`：结构化 `MeshPreflightReport`；
//! * `build … --progress-jsonl`：stdout 纯 JSONL 进度流（人读报表自动改走 stderr）；
//! * `build … --preset fast|full`：Fast ART 预览 / Full ART + MoD-ART；
//! * `build … --extra-elements <json>` / `--face-materials <json>`：把水密声学构件
//!   （`AbsorberBlock` / `AcousticBaffle`）与逐面材质**在 ART 之前**合并进房间网格。
//! * `build … --require-geometry-id`：上面两份 JSON **必须**带 `obj_fnv1a64` 几何指纹，
//!   缺失即报错（默认只告警并按旧版兼容放行）。

use std::path::{Path, PathBuf};

use rart_baker::bake::{BakePreset, BakeRequest, BakeResult, BakeSummary};
use rart_baker::mesh_preflight::{analyze_mesh_preflight, transform_points, MeshTransform};
use rart_baker::model_io::load_any_mesh;
use rart_baker::pipeline::BuildOutcome;
use rart_baker::progress::{ProgressJsonl, StageProgress};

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
     生产烘焙子命令（13）:\n\
     \x20 build       <mesh.obj> --materials <csv> -o <bundle_dir> [--preset fast|full] [--extra-elements e.json] [--face-materials f.json] [--require-geometry-id] [--progress-jsonl] [--scale f] [--y-up-to-z-up] [--fem]  一键流水线\n\
     \x20 preflight   --mesh <obj|glb|gltf> [--scale f] [--y-up-to-z-up] [--json]   网格预检（水密/开放边/非流形/退化/体积/尺度）\n\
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
     \x20 评测、仿真与科研对比子命令已迁移至独立二进制 `rart-eval`（运行 `rart-eval --help` 查看）；build 加 `--progress-jsonl` 后 stdout 的事件行以 `{\"stage\":` 开头（人读报表改走 stderr），其余 stdout 行是 rart-core 诊断，须忽略。\n"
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
        Some("preflight") => cmd_preflight(&args),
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
            eprintln!("❌ 未知子命令 `{other}`（运行 `rart-baker --help` 查看 13 条生产烘焙/预检命令）");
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
    println!("\n运行 `rart-baker --help` 查看 13 条生产烘焙/预检子命令。");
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
    Ok(parse_opt_opt::<T>(args, flag)?.unwrap_or(default))
}

/// `None` = 该选项没出现（用在"预设给默认、显式覆盖优先"的场景）。
fn parse_opt_opt<T: std::str::FromStr>(args: &[String], flag: &str) -> Result<Option<T>, String>
where
    T::Err: std::fmt::Display,
{
    match args.iter().position(|a| a == flag) {
        None => Ok(None),
        Some(i) => {
            let v = args.get(i + 1).ok_or_else(|| format!("参数 `{flag}` 缺少取值"))?;
            v.parse::<T>()
                .map(Some)
                .map_err(|e| format!("参数 `{flag}` 取值 `{v}` 非法: {e}"))
        }
    }
}

/// `rart-baker build <mesh.obj> --materials <csv> -o <bundle_dir>`：**一键烘焙**。
///
/// Phase 3B：`--preset fast|full` / `--extra-elements` / `--face-materials` /
/// `--progress-jsonl` / `--scale` / `--y-up-to-z-up`。
fn cmd_build(args: &[String]) -> i32 {
    if let Err(e) = validate_flags(
        args,
        &[
            "--materials", "-o", "--work", "--points", "--rays", "--nev", "--fs",
            "--short-delay", "--temperature", "--humidity", "--air-at",
            "--preset", "--extra-elements", "--face-materials", "--scale",
        ],
        &[
            "--fem", "--progress-jsonl", "--y-up-to-z-up", "--require-geometry-id",
        ],
    ) {
        eprintln!("❌ {e}");
        return 2;
    }
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let (Some(mesh), Some(out)) = (args.get(1), get("-o")) else {
        eprintln!("用法: rart-baker build <mesh.obj> [--materials <materials.csv>] -o <bundle_dir>");
        eprintln!("      --materials 可省：省略时从 OBJ 的 `usemtl Patch_k_Mat_<name>` 名字反推材质表");
        eprintln!("                  （命中内置预设就用预设，否则用中性兜底 α 0.12–0.20 并在报表里告警）");
        eprintln!("      [--preset fast|full]   fast = Fast ART 预览（8 点/m²、256 射线、4 极点/带）");
        eprintln!("                             full = Full ART + MoD-ART（20 点/m²、500 射线、6 极点/带）");
        eprintln!("      [--extra-elements <elements.json>]  合并水密 AbsorberBlock / AcousticBaffle（离墙 2 mm）");
        eprintln!("      [--face-materials <faces.json>]      逐面 6 带 α/s 覆盖");
        eprintln!("      [--require-geometry-id]              --extra-elements / --face-materials 必须带 obj_fnv1a64");
        eprintln!("                                           几何指纹，缺失即报错（默认只告警并按旧版兼容放行）");
        eprintln!("      [--progress-jsonl]     stdout 输出 JSONL 进度事件（人读输出改走 stderr）");
        eprintln!("      [--scale <f>] [--y-up-to-z-up]        网格单位换算 / 轴向切换");
        eprintln!("      [--work <dir>] [--points 20] [--rays 500] [--nev 6] [--fs 2000]");
        eprintln!("      [--fem] 额外写入低频声压模态（≤120 Hz，0.25 m 体素）");
        eprintln!("      [--short-delay error|clamp|drop] [--temperature 20] [--humidity 50] [--air-at center|lower]");
        return 2;
    };

    // ── 采样参数：预设给默认，显式 flag 优先
    let points = match parse_opt_opt::<f64>(args, "--points") {
        Ok(v) if v.map_or(true, |v| v.is_finite() && v > 0.0) => v,
        Ok(v) => { eprintln!("❌ --points 必须为正有限数（实际 {:?}）", v.unwrap()); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let rays = match parse_opt_opt::<usize>(args, "--rays") {
        Ok(v) if v.map_or(true, |v| v > 0) => v,
        Ok(v) => { eprintln!("❌ --rays 必须 > 0（实际 {:?}）", v.unwrap()); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let nev = match parse_opt_opt::<usize>(args, "--nev") {
        Ok(v) if v.map_or(true, |v| v > 0) => v,
        Ok(v) => { eprintln!("❌ --nev 必须 > 0（实际 {:?}）", v.unwrap()); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let fs = match parse_opt_opt::<f64>(args, "--fs") {
        Ok(v) if v.map_or(true, |v| v.is_finite() && v > 0.0) => v,
        Ok(v) => { eprintln!("❌ --fs 必须为正有限数（实际 {:?}）", v.unwrap()); return 2 }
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
    let preset = match get("--preset") {
        None => BakePreset::Full,
        Some(s) => match BakePreset::parse(s) {
            Ok(p) => p,
            Err(e) => { eprintln!("❌ {e}"); return 2 }
        },
    };
    let scale = match parse_opt::<f64>(args, "--scale", 1.0) {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        Ok(v) => { eprintln!("❌ --scale 必须为正有限数（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };

    let mut request = BakeRequest::new(mesh, out);
    request.materials_csv = get("--materials").map(PathBuf::from);
    request.preset = preset;
    request.work = get("--work").map(PathBuf::from).unwrap_or_default();
    request.points = points;
    request.rays = rays;
    request.nev = nev;
    request.fs = fs;
    request.short_delay = short_delay;
    request.with_fem = args.iter().any(|a| a == "--fem");
    request.transform = MeshTransform::new(scale, args.iter().any(|a| a == "--y-up-to-z-up"));
    request.extra_elements = get("--extra-elements").map(PathBuf::from);
    request.face_materials = get("--face-materials").map(PathBuf::from);
    request.require_geometry_id = args.iter().any(|a| a == "--require-geometry-id");
    // `[S0-C]` 温湿度必须能传：BRAS 每个场景都有自己的实测值
    request.air = rart_core::phys::air::AirParams {
        temperature_c,
        relative_humidity_pct,
        pressure_kpa: 101.325,
        band_eval,
    };

    // ── 跑烘焙：`--progress-jsonl` 时 stdout 只留 JSONL
    let progress_enabled = args.iter().any(|a| a == "--progress-jsonl");
    let mut jsonl = ProgressJsonl::new(std::io::stdout(), progress_enabled);
    let t0 = std::time::Instant::now();
    let result: Result<BakeResult, _> = {
        let mut sink = |p: &StageProgress| jsonl.report(p);
        rart_baker::bake::bake(&request, &mut sink)
    };
    let result = match result {
        Ok(r) => r,
        Err(e) => {
            jsonl.error(&e.to_string());
            eprintln!("❌ {e}");
            return 1;
        }
    };
    jsonl.done(result.summary.done_payload());

    // ── 人读报表（JSONL 模式下整体走 stderr，绝不污染 stdout）
    let text = build_report_text(&result.summary, &result.outcome, t0.elapsed().as_secs_f64());
    if progress_enabled {
        eprint!("{text}");
    } else {
        print!("{text}");
    }

    // ── 报告落盘（统一 from_bundle 口径，写盘失败显式告警，不再静默吞错）
    let rep = rart_baker::BakeReport::from_bundle(&result.outcome.bundle);
    let out_path = request.out.clone();
    match serde_json::to_string_pretty(&rep) {
        Ok(j) => {
            let rep_path = out_path.join("report.json");
            if let Err(e) = std::fs::write(&rep_path, j) {
                eprintln!("⚠️ 写入 {} 失败: {e}", rep_path.display());
            }
        }
        Err(e) => eprintln!("⚠️ 序列化 report.json 失败: {e}"),
    }

    let t60_ok = result.summary.t60_gate_ok;
    let worst_t60 = result.summary.worst_t60_err_pct.unwrap_or(f64::NAN);
    let _ = run_meta().write_sidecar(
        &out_path,
        &[
            ("subcommand", "build".into()),
            ("preset", request.preset.as_str().to_string()),
            ("t60_gate_ok", t60_ok.to_string()),
            ("escaped_rays", result.summary.escaped_rays.to_string()),
            ("worst_t60_err_pct", if worst_t60.is_finite() { format!("{worst_t60:.2}") } else { "NaN".into() }),
        ],
    );
    // ── 退出码（`[cross-review M2]`）：侧车模式只回答"产物写成没有"，
    //    M2 质量门禁走 `done` 事件的 `t60_gate_ok` 字段；legacy `build` 保持旧 CI 语义。
    let sidecar_mode = progress_enabled || request.extra_elements.is_some()
        || request.preset == BakePreset::Fast;
    let code = rart_baker::bake::exit_code(t60_ok, sidecar_mode);
    if !t60_ok {
        if sidecar_mode {
            let msg = format!(
                "⚠️ M2 质量门禁 ① 未过（最差 {:.1}% ≥ 15%）：产物已写出并可用，\
                 侧车模式按约定返回 0（质量信号见 done 事件 t60_gate_ok=false）",
                worst_t60
            );
            if progress_enabled { eprintln!("{msg}") } else { println!("{msg}") }
        } else {
            println!("❌ M2 门禁 ① 未过");
        }
    }
    code
}

/// 人读报表（全部写进一个 `String`，方便 JSONL 模式下改道 stderr）。
fn build_report_text(summary: &BakeSummary, o: &BuildOutcome, elapsed_s: f64) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "=== 一键烘焙（预设 {}：{:.0} 点/m²、{} 射线/半球、{} 极点/带{}）===",
        summary.preset,
        summary.points_per_sqm,
        summary.rays_per_hemisphere,
        summary.nev,
        if summary.with_fem { "、FEM" } else { "" }
    );
    for w in &summary.warnings {
        let _ = writeln!(s, "⚠️ {w}");
    }
    match &summary.materials_csv {
        Some(p) => {
            let _ = writeln!(s, "材质表：{p}");
        }
        None => {
            let _ = writeln!(s, "材质表：未提供（从 OBJ 的 usemtl 名字反推，见上方告警）");
        }
    }

    let _ = writeln!(s, "\n=== 输入预检 ===");
    if o.preflight.findings.is_empty() {
        let _ = writeln!(s, "（无）");
    }
    for f in &o.preflight.findings {
        let m = match f.severity {
            rart_baker::PreSeverity::Error => "❌",
            rart_baker::PreSeverity::Warn => "⚠️ ",
            rart_baker::PreSeverity::Info => "ℹ️ ",
        };
        let _ = writeln!(s, "{m} {:<22} {}", f.check, f.detail);
        if !f.hint.is_empty() {
            let _ = writeln!(s, "   → {}", f.hint);
        }
    }
    let nw = o.preflight.warns().count();
    if nw > 0 {
        let _ = writeln!(s, "\n⚠️ {nw} 条警告：**这次的结果可能不可信**（不是失败，但要打折看待）");
    }

    if let Some(e) = &summary.elements {
        let _ = writeln!(
            s,
            "\n=== 声学构件合并（离墙净空 {:.0} mm）===",
            e.wall_clearance_m * 1000.0
        );
        let _ = writeln!(
            s,
            "{} 个构件（AbsorberBlock {} / AcousticBaffle {}，禁用 {}）⇒ +{} 三角形、+{} patch、+{} 材质",
            e.num_elements,
            e.num_absorber_blocks,
            e.num_acoustic_baffles,
            e.num_disabled,
            e.added_triangles,
            e.added_patches,
            e.added_materials
        );
        for m in &e.elements {
            let _ = writeln!(
                s,
                "  · {:<10} {:<16} 组 {} 中心 [{:.2}, {:.2}, {:.2}] 面积 {:.3} m²  patch #{}+{}",
                m.id, m.kind, m.ab_group, m.center[0], m.center[1], m.center[2],
                m.surface_area_m2, m.first_triangle, m.num_patches
            );
        }
        for w in &e.warnings {
            let _ = writeln!(s, "  ⚠️ {w}");
        }
    }
    if let Some(f) = &summary.face_materials {
        let _ = writeln!(
            s,
            "\n=== 逐面材质覆盖 ===\n{} 项覆盖、{} 个三角形改材质、+{} 材质",
            f.num_overrides, f.triangles_changed, f.added_materials
        );
        for w in &f.warnings {
            let _ = writeln!(s, "  ⚠️ {w}");
        }
    }

    let pf = &summary.mesh_preflight;
    let _ = writeln!(
        s,
        "\n=== 几何预检（合并后）===\n{} 顶点 / {} 三角形 / {} patch；开放边 {}、非流形边 {}、退化三角形 {}；水密 = {}",
        pf.num_vertices,
        pf.num_triangles,
        summary.num_patches,
        pf.open_boundary_edges.len(),
        pf.non_manifold_edges.len(),
        pf.degenerate_triangles.len(),
        if pf.is_watertight { "是" } else { "否" }
    );
    if let Some(w) = &pf.scale_warning {
        let _ = writeln!(s, "⚠️ 尺度：{w}");
    }
    let _ = writeln!(
        s,
        "{}",
        summary.leak_probe.summary_line()
    );
    let _ = writeln!(
        s,
        "ART 射线：发射 {} 条；ART 自报逃逸 {} 条（掠射采样底噪，与几何无关，见 `src/leak.rs`）",
        summary.total_rays, summary.art_escaped_rays
    );

    let _ = writeln!(s, "\n=== 门禁（{} 条警告）===", o.verdict.warnings().count());
    for g in &o.verdict.gates {
        if !g.ok {
            let _ = writeln!(s, "⚠️  {:<22} {}", g.check, g.detail);
        }
    }

    let _ = writeln!(s, "\n=== 逐带 T60：模态 vs Sabine vs Eyring（独立方法）===");
    let _ = writeln!(s, "{:>8}{:>10}{:>10}{:>10}{:>12}", "band", "T30 模态 s", "Sabine s", "Eyring s", "偏差%");
    for r in &o.t60 {
        let _ = writeln!(
            s,
            "{:>8.0}{:>10.3}{:>10.3}{:>10.3}{:>12.1}",
            r.band_hz, r.t60_modal, r.t60_sabine, r.t60_eyring, r.err_vs_eyring_pct
        );
    }

    let _ = writeln!(s, "\n=== 逐带 T20 / T30 / D50（EDC 同源）===");
    let _ = writeln!(s, "{:>8}{:>12}{:>12}{:>10}", "band", "T20 s", "T30 s", "D50");
    let fmt_opt = |x: Option<f64>| match x {
        Some(v) => format!("{v:.3}"),
        None => "—".to_string(),
    };
    for (i, fc) in summary.band_hz.iter().enumerate() {
        let _ = writeln!(
            s,
            "{:>8.0}{:>12}{:>12}{:>10}",
            fc,
            fmt_opt(summary.t20_s.get(i).copied().flatten()),
            fmt_opt(summary.t30_s.get(i).copied().flatten()),
            fmt_opt(summary.d50.get(i).copied().flatten())
        );
    }

    let _ = writeln!(s, "\n=== 逐带电平倾斜：模态残差 vs 扩散场（PLAN18 §21.8）===");
    let _ = writeln!(s, "{:>8}{:>12}{:>12}{:>12}", "band", "模态 dB", "扩散 dB", "差 dB");
    for r in &o.tilt {
        let _ = writeln!(s, "{:>8.0}{:>12.2}{:>12.2}{:>12.2}", r.band_hz, r.modal_db, r.diffuse_db, r.diff_db);
    }

    let finite_t60: Vec<f64> = o
        .t60
        .iter()
        .filter_map(|r| r.err_vs_eyring_pct.is_finite().then_some(r.err_vs_eyring_pct.abs()))
        .collect();
    let worst_tilt = o.tilt.iter().skip(1).map(|r| r.diff_db.abs()).fold(0.0f64, f64::max);
    if finite_t60.is_empty() {
        let _ = writeln!(s, "\nM2 门禁 ① T60 vs Eyring：全部频带均为 NaN / 无有效对比项 ❌");
    } else {
        let w = finite_t60.iter().fold(0.0f64, |a, &b| a.max(b));
        let _ = writeln!(
            s,
            "\nM2 门禁 ① T60 vs Eyring：最差 {w:.1}%（判据 <15%）{}",
            if w < 15.0 { " ✅" } else { " ❌" }
        );
    }
    let _ = writeln!(s, "M2 门禁 ② 电平口径：标准参数是 **G（相对自由场 10 m）**，见 rart-core/doc/EVAL01 §4.2");
    let _ = writeln!(s, "   理由：RAC 吃同一份残差给出 +15 dB 上升倾斜，而这个派生公式给出 −7 dB 下降 ⇒ 公式错。");
    let _ = writeln!(s, "   复现：`oracle/rac` 的 rac-levels <bundle>，再跑 rart-spatial 的 tests/level_probe.rs");
    let _ = worst_tilt;
    let _ = writeln!(s, "用时 {elapsed_s:.1} s");
    s
}

/// `rart-baker preflight --mesh <obj|glb|gltf> [--scale f] [--y-up-to-z-up] [--json]`
///
/// 输出 `MeshPreflightReport`（字段名与 `rart-core` Workstream 3A 逐字一致）。
/// 退出码 0 = 预检跑完（**不**代表模型合格：缺陷在报告里）；1 = 读不了文件。
fn cmd_preflight(args: &[String]) -> i32 {
    if let Err(e) = validate_flags(args, &["--mesh", "--scale"], &["--json", "--y-up-to-z-up"]) {
        eprintln!("❌ {e}");
        return 2;
    }
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    // `--mesh <path>` 或第一个位置参数
    let mesh = match (get("--mesh"), args.get(1).filter(|a| !a.starts_with('-'))) {
        (Some(m), _) => m.to_string(),
        (None, Some(m)) => m.clone(),
        (None, None) => {
            eprintln!("用法: rart-baker preflight --mesh <mesh.obj|mesh.glb|mesh.gltf> [--scale 1.0] [--y-up-to-z-up] [--json]");
            eprintln!("      报告包含：包围盒/尺度、表面积、有符号体积、开放边、非流形边、退化三角形、是否水密");
            return 2;
        }
    };
    let json_only = args.iter().any(|a| a == "--json");
    let scale = match parse_opt::<f64>(args, "--scale", 1.0) {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        Ok(v) => { eprintln!("❌ --scale 必须为正有限数（实际 {v}）"); return 2 }
        Err(e) => { eprintln!("❌ {e}"); return 2 }
    };
    let transform = MeshTransform::new(scale, args.iter().any(|a| a == "--y-up-to-z-up"));

    let path = Path::new(&mesh);
    let mut tri = match load_any_mesh(path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("❌ {e}");
            return 1;
        }
    };
    transform_points(&mut tri.verts, transform);
    let report = analyze_mesh_preflight(&tri.verts, &tri.tris);

    if json_only {
        match serde_json::to_string_pretty(&report) {
            Ok(j) => println!("{j}"),
            Err(e) => { eprintln!("❌ 序列化预检报告失败: {e}"); return 1 }
        }
        return 0;
    }

    println!("=== 网格预检：{} ===", path.display());
    println!("{}", report.summary_line());
    if report.is_watertight {
        println!("✅ 水密：可以直接进 ART");
    } else {
        println!("⚠️ 不水密：开放边会让能量漏掉（T60 偏短），非流形边会让 patch 归属二义");
        for (i, [a, b]) in report.open_boundary_edges.iter().enumerate().take(5) {
            println!("   开放边 #{i}: ({:.3}, {:.3}, {:.3}) → ({:.3}, {:.3}, {:.3})", a[0], a[1], a[2], b[0], b[1], b[2]);
        }
        if report.open_boundary_edges.len() > 5 {
            println!("   … 另有 {} 条开放边（--json 可拿全量）", report.open_boundary_edges.len() - 5);
        }
        if !report.degenerate_triangles.is_empty() {
            println!("   退化三角形下标（前 10）：{:?}", &report.degenerate_triangles[..report.degenerate_triangles.len().min(10)]);
        }
    }
    if let Some(w) = &report.scale_warning {
        println!("⚠️ 尺度可疑：{w}");
    }
    0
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
