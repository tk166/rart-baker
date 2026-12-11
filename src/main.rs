//! `rart-baker` 可执行入口。
//!
//! 新命令（`gate` / `report`）优先拦截，其余**原样交给移植的老 CLI**——
//! 这样"复用已有工作"与"新增骨架"互不干扰。

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("gate") => cmd_gate(&args),
        Some("report") => cmd_report(&args),
        Some("stages") => cmd_stages(),
        Some("build") => cmd_build(&args),
        _ => rart_baker::legacy::run(args),
    };
    std::process::exit(code);
}

fn cmd_stages() -> i32 {
    println!("流水线 8 个阶段（PLAN21 §3.1）：");
    for s in rart_baker::Stage::ALL {
        println!("  {s}");
    }
    println!("\n老 CLI 的子命令（移植件）用 `--help` 看；本轮新增的是 `gate` 与 `report`。");
    0
}

/// `rart-baker build <mesh.obj> --materials <csv> -o <bundle_dir>`：**一键烘焙**。
fn cmd_build(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let (Some(mesh), Some(mats), Some(out)) = (args.get(1), get("--materials"), get("-o")) else {
        eprintln!("用法: rart-baker build <mesh.obj> --materials <materials.csv> -o <bundle_dir>");
        eprintln!("      [--work <dir>] [--points 20] [--rays 500] [--nev 6] [--fs 2000]");
        return 2;
    };
    let out_path = std::path::PathBuf::from(out);
    let work = get("--work").map(std::path::PathBuf::from)
        .unwrap_or_else(|| out_path.with_extension("work"));
    let opts = rart_baker::BuildOpts {
        mesh: mesh.into(), materials_csv: mats.into(),
        out: out_path.clone(), work,
        points: get("--points").and_then(|v| v.parse().ok()).unwrap_or(20.0),
        rays: get("--rays").and_then(|v| v.parse().ok()).unwrap_or(500),
        nev: get("--nev").and_then(|v| v.parse().ok()).unwrap_or(6),
        fs: get("--fs").and_then(|v| v.parse().ok()).unwrap_or(2000.0),
        short_delay: get("--short-delay").unwrap_or("").to_string(),
    };
    println!("=== 一键烘焙 ===");
    let t0 = std::time::Instant::now();
    let o = match rart_baker::build(&opts) {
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
    println!("
=== 逐带 T60：模态 vs Sabine vs Eyring（独立方法）===");
    println!("{:>8}{:>10}{:>10}{:>10}{:>12}", "band", "模态 s", "Sabine s", "Eyring s", "偏差%");
    for r in &o.t60 {
        println!("{:>8.0}{:>10.3}{:>10.3}{:>10.3}{:>12.1}",
                 r.band_hz, r.t60_modal, r.t60_sabine, r.t60_eyring, r.err_vs_eyring_pct);
    }
    println!("
=== 逐带电平倾斜：模态残差 vs 扩散场（PLAN18 §21.8）===");
    println!("{:>8}{:>12}{:>12}{:>12}", "band", "模态 dB", "扩散 dB", "差 dB");
    for r in &o.tilt {
        println!("{:>8.0}{:>12.2}{:>12.2}{:>12.2}", r.band_hz, r.modal_db, r.diffuse_db, r.diff_db);
    }
    let worst_t60 = o.t60.iter().filter_map(|r| r.err_vs_eyring_pct.is_finite().then_some(r.err_vs_eyring_pct.abs()))
        .fold(0.0f64, f64::max);
    let worst_tilt = o.tilt.iter().skip(1).map(|r| r.diff_db.abs()).fold(0.0f64, f64::max);
    println!("\nM2 门禁 ① T60 vs Eyring：最差 {worst_t60:.1}%（判据 <15%）{}",
             if worst_t60 < 15.0 { " ✅" } else { " ❌" });
    println!("M2 门禁 ② 逐带倾斜（PLAN18 §21.8）：最差 {worst_tilt:.2} dB（判据 <3 dB）⚠️ 开放项");
    if worst_tilt > 3.0 {
        println!("   ⚠️ 这条**没有闭合**：模态残差给出的逐带倾斜（−2.3 dB/oct）与扩散场公式（+5.3 dB/oct）");
        println!("      方向都相反。假设：`pole_bands_from_bundle` 给的是 SSM 离散冲激响应能量，");
        println!("      不是声压²，中间缺 ART 的 Q/4π 归一化。⇒ 记在 doc/M2.md 的开放项，不当作通过。");
    }
    println!("用时 {:.1} s", t0.elapsed().as_secs_f64());
    // 报告落盘
    let rep = rart_baker::BakeReport::from_poles(&o.bundle.poles.modes,
        &o.bundle.materials.band_centers_hz.clone());
    if let Ok(j) = serde_json::to_string_pretty(&rep) {
        let _ = std::fs::write(out_path.join("report.json"), j);
    }
    if worst_t60 > 15.0 { println!("❌ M2 门禁 ① 未过"); 1 } else { println!("✅ M2 门禁 ① 通过（② 为开放项）"); 0 }
}

/// `rart-baker gate <bundle_dir>`：产物出库前的门禁。
fn cmd_gate(args: &[String]) -> i32 {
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

    // `--ir <samples.json>`：用实测脉冲响应算全套指标（否则只从极点汇总 T60）
    let ir_path = args.iter().position(|a| a == "--ir").and_then(|i| args.get(i + 1));
    let fs = args.iter().position(|a| a == "--fs").and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<f64>().ok()).unwrap_or(48000.0);

    let rep = match ir_path {
        Some(p) => {
            let txt = std::fs::read_to_string(p).unwrap_or_else(|e| { eprintln!("❌ 读 {p}: {e}"); std::process::exit(1) });
            let ir: Vec<f64> = match serde_json::from_str(&txt) {
                Ok(v) => v,
                Err(e) => { eprintln!("❌ 解析 IR（应为 f64 数组）: {e}"); return 1 }
            };
            rart_baker::BakeReport::from_ir(&ir, fs, &centers)
        }
        None => rart_baker::BakeReport::from_poles(&b.poles.modes, &centers),
    };

    println!("=== 报告（{:?}）===", rep.source);
    println!("{:>8}{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}",
             "band", "T60 s", "EDT s", "C50 dB", "C80 dB", "D50", "ts ms");
    for m in &rep.bands {
        println!("{:>8.0}{:>10.3}{:>10.3}{:>10.1}{:>10.1}{:>10.3}{:>10.1}",
                 m.band_hz, m.t60_s, m.edt_s, m.c50_db, m.c80_db, m.d50, m.ts_ms);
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
