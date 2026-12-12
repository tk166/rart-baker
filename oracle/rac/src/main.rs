//! RAC oracle：渲一段 IR，输出**逐带电平**，用于和我们的模态残差口径对拍。
//!
//! # 为什么是一个独立可执行文件
//!
//! RAC 是**全局单例**（`Rac::init` 第二次直接 SIGABRT，实测）⇒ 一个进程只能跑一次。
//! 测试要多次跑就得起子进程，所以做成 bin。

use rac_oracle::*;
use std::ffi::CString;

const BANDS: [f64; 6] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().cloned().unwrap_or_else(|| {
        eprintln!("用法: rac-levels <bundle_dir> [--rounds 1200]");
        std::process::exit(2)
    });
    let rounds: usize = args.iter().position(|a| a == "--rounds")
        .and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1200);
    let res = std::env::var("RAC_RES_DIR")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/assets").to_string());

    let b = match rart_core::bundle::Bundle::read(&dir) {
        Ok(b) => b,
        Err(e) => { eprintln!("❌ 读产物失败: {e}"); std::process::exit(1) }
    };
    let g = &b.geometry;
    // ⚠️ 新签名：节点数从 pairs.len() 反推（避免把三角形数当 patch 数）
    let lay = match b.poles.paths.as_ref() {
        Some(t) => match b.poles.to_rac_layout_from_table(t) {
            Ok(l) => l,
            Err(e) => { eprintln!("❌ 建 RAC 布局失败: {e}"); std::process::exit(1) }
        },
        None => { eprintln!("❌ 产物没有路径表"); std::process::exit(1) }
    };
    println!("布局：num_nodes(patch)={} num_paths={} num_fdns={}", lay.num_nodes, lay.num_paths, lay.num_fdns);

    let rac = match Rac::init(&InitParams::default()) {
        Ok(r) => r,
        Err(e) => { eprintln!("❌ RAC init: {e}"); std::process::exit(1) }
    };
    let files = [
        format!("{res}/3DTI_HRTF_IRC1008_256s_48000Hz.3dti-hrtf"),
        format!("{res}/HRTF_ILD_48000.3dti-ild"),
        format!("{res}/NearFieldCompensation_ILD_48000.3dti-ild"),
    ];
    let c: Vec<CString> = files.iter().map(|s| CString::new(s.as_str()).unwrap()).collect();
    if let Err(e) = rac.load_spatialisation_files([&c[0], &c[1], &c[2]]) {
        eprintln!("❌ 载入 3DTI 资源: {e}"); std::process::exit(1)
    }
    rac.init_early_reverb(true, 1, 2, 1, 1, 0.1, 100.0, 0);
    std::thread::sleep(std::time::Duration::from_millis(300));

    // 材质/墙面
    let all: Vec<_> = b.materials.materials.values().collect();
    let mut mats = std::collections::BTreeMap::new();
    for &mid in &g.material_ids {
        mats.entry(mid).or_insert_with(|| {
            let m = all.get(mid as usize).or_else(|| all.first()).unwrap();
            let mut a = [0.1f32; 5];
            for (k, v) in m.absorption.iter().take(5).enumerate() { a[k] = *v as f32 }
            rac.init_material(&a)
        });
    }
    let n_tri = g.num_triangles();
    for t in 0..n_tri {
        let tri: Vec<f32> = (0..3).flat_map(|k| {
            let vi = g.triangles[t * 3 + k] as usize;
            [g.vertices[vi * 3], g.vertices[vi * 3 + 1], g.vertices[vi * 3 + 2]]
        }).collect();
        rac.init_wall(&tri, mats[&g.material_ids[t]]);
    }
    rac.update_planes_and_edges();
    rac.init_modart(&MoDartData {
        enabled: true, num_rays: 1000, matrix_id: 0, delay: 0.05, min_t60: 0.1,
        indexing: lay.indexing.clone(), frequency_indexing: lay.frequency_indexing.clone(),
        t60s: lay.t60s.clone(), left_eigenvectors: lay.left_eigenvectors.clone(),
        right_eigenvectors: lay.right_eigenvectors.clone(),
        num_fdns: lay.num_fdns, num_nodes: lay.num_nodes, num_paths: lay.num_paths,
    });
    rac.enable_late_reverb(true);

    // 听者/声源：房间中心，方向 +x（与 audio_closed_loop 一致）
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for i in 0..(g.vertices.len() / 3) {
        for k in 0..3 { lo[k] = lo[k].min(g.vertices[i * 3 + k]); hi[k] = hi[k].max(g.vertices[i * 3 + k]) }
    }
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    rac.update_listener(mid, [1.0, 0.0, 0.0, 0.0]);
    let src = rac.init_source();
    rac.update_source(src, mid, [1.0, 0.0, 0.0, 0.0]);

    // 单位冲激 → IR
    let mut ir: Vec<f64> = Vec::new();
    for round in 0..rounds {
        let inp: Vec<f32> = (0..128).map(|i| if round == 0 && i == 0 { 1.0 } else { 0.0 }).collect();
        if rac.submit_audio(src, &inp).is_err() { break }
        if let Ok(out) = rac.process_and_get_output() {
            for k in 0..128 { ir.push(0.5 * (out[2 * k] as f64 + out[2 * k + 1] as f64)) }
        }
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
    let fs = 48000.0;
    let peak = ir.iter().fold(0.0f64, |a, v| a.max(v.abs()));
    println!("IR：{} 样本（{:.2} s），峰值 {peak:.4e}", ir.len(), ir.len() as f64 / fs);
    if peak <= 0.0 { eprintln!("❌ 全零 ⇒ RAC 没出声（检查资源/收敛时间）"); std::process::exit(1) }

    // 逐带电平（能量口径，dB，相对第 1 带）
    let mut e = [0.0f64; 6];
    for (band, fc) in BANDS.iter().enumerate() {
        let x = rart_core::metrics::causal_octave_filter(&ir, fs, *fc);
        e[band] = x.iter().map(|v| v * v).sum();
    }
    let e0 = e[0].max(1e-30);
    println!("\n=== RAC 逐带电平（相对 125 Hz，dB）===");
    let mut out = Vec::new();
    for (band, fc) in BANDS.iter().enumerate() {
        let db = 10.0 * (e[band].max(1e-30) / e0).log10();
        println!("{:>8.0}{:>12.2}{:>14.3e}", fc, db, e[band]);
        out.push(serde_json::json!({ "band_hz": fc, "db_rel": db, "energy": e[band] }));
    }
    // T60（Schroeder 反向积分，−5…−35 dB 外推，与 core::metrics 同口径）
    let t60 = rart_core::metrics::t30(&ir, fs);
    println!("\nRAC 渲染 T60（Schroeder，全带）= {t60:.3} s");
    let json = serde_json::json!({ "bands": out, "t60_schroeder": t60, "n_samples": ir.len() });
    std::fs::write("/tmp/rac_levels.json", serde_json::to_string_pretty(&json).unwrap()).ok();
    println!("（已写 /tmp/rac_levels.json）");
}
