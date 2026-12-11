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
