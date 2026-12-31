//! `rart-eval` 评测/仿真/科研对比入口（`PLAN22_6 Phase 3 / S1-C`）。
//!
//! 承载从 `rart-baker` 拆出的 13 条评测、对比、基准与研究型仿真子命令；
//! 生产烘焙请使用 `rart-baker`。

use std::path::Path;
use rart_baker::iso3382::{BandParams, BandStat, BANDS_THIRD};

const EVAL_LEGACY_CMDS: &[&str] = &[
    "verify", "solve", "integrate", "t60", "bench-lu", "fem", "early", "latet60",
];

const BAKER_CMDS: &[&str] = &[
    "build", "art", "modart", "bake", "gate", "report", "stages",
    "inspect", "repair", "dedupe", "cavity", "from-raves",
];

/// 本次运行的 provenance（`AUDIT_20261214 A1`）。
fn run_meta() -> &'static rart_baker::provenance::RunMeta {
    static META: std::sync::OnceLock<rart_baker::provenance::RunMeta> = std::sync::OnceLock::new();
    META.get_or_init(rart_baker::provenance::RunMeta::capture)
}

fn usage_text() -> &'static str {
    "rart-eval —— 空间音频声学评测、仿真与基准测试 CLI\n\
     \n\
     用法:\n\
     \x20 rart-eval <子命令> [参数...]\n\
     \n\
     评测/仿真/科研子命令（13）:\n\
     \x20 eval        <rir.wav | dir>... [--third-octave] [--against <txt>]   ISO 3382-1 声学参数评估\n\
     \x20 echo        <meas.wav> <sim.wav> [--expect ms,...] [--tol ms]       自由场反射图样对拍\n\
     \x20 compare     <measured_dir> <sim.wav>                                实测 vs 仿真逐带 ISO 3382-1 对比\n\
     \x20 sim-rs      <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z -o <wav>  自由场/镜像/衍射/Kirchhoff 仿真\n\
     \x20 sim-rt      <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z    射线追踪能量直方图与 ISO 参数仿真\n\
     \x20 verify      <bundle_dir>                                            与 Eyring 理论公式对拍\n\
     \x20 solve       <art_kernel.mtx> [--nev N]                              直接调用 ARPACK 求解传递核极点\n\
     \x20 integrate   <raves_dir> [--gpu] [--points P] [--rays R]             ART 形状因子积分交叉验证\n\
     \x20 t60         <raves_dir> --methods perron,edc [--bands 1,2] [--fs F] 多口径 T60 对拍\n\
     \x20 bench-lu    <args...>                                               稀疏 LU 求解器性能基准\n\
     \x20 fem         <args...>                                               低频 FEM 腔体模态实验\n\
     \x20 early       <args...>                                               早期反射几何路径诊断\n\
     \x20 latet60     <args...>                                               晚场衰减 T60 诊断\n\
     \n\
     说明:\n\
     \x20 生产烘焙子命令在 `rart-baker` 中提供（运行 `rart-baker --help` 查看）。\n"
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
        Some("eval") => cmd_eval(&args),
        Some("echo") => cmd_echo(&args),
        Some("compare") => cmd_compare(&args),
        Some("sim-rs") => cmd_sim_rs(&args),
        Some("sim-rs-batch") => cmd_sim_rs_batch(&args),
        Some("sim-rt") => cmd_sim_rt(&args),
        Some(cmd) if EVAL_LEGACY_CMDS.contains(&cmd) => rart_baker::legacy::run_eval(args),
        Some(cmd) if BAKER_CMDS.contains(&cmd) => {
            eprintln!("❌ 子命令 `{cmd}` 属于生产烘焙工具集，请在 `rart-baker` 中调用。");
            eprintln!("   请改用：rart-baker {cmd} ...（或运行 `rart-baker --help`）");
            2
        }
        Some(other) => {
            eprintln!("❌ 未知子命令 `{other}`（运行 `rart-eval --help` 查看 13 条评测/仿真命令）");
            2
        }
    };
    std::process::exit(code);
}

/// `rart-eval echo <meas.wav> <sim.wav> --expect <ms>[,<ms>...]`：**反射图样对比**。
///
/// RS 类自由场场景的正确判据：逐个反射的**到达时间**与**相对电平**。
fn cmd_echo(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let (Some(mp), Some(sp)) = (args.get(1), args.get(2)) else {
        eprintln!("用法: rart-eval echo <实测.wav> <仿真.wav> [--expect 22.1] [--tol 2.0] [--sim-ch 3]");
        return 2;
    };
    let tol: f64 = get("--tol").and_then(|v| v.parse().ok()).unwrap_or(2.0);
    let expect: Vec<f64> = get("--expect").map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![22.1]);
    let sim_ch: Option<usize> = get("--sim-ch").and_then(|v| v.parse().ok());

    let read = |p: &str, ch: Option<usize>| -> Option<(f64, Vec<f64>)> {
        let b = std::fs::read(p).ok()?;
        let raw = rart_baker::wavread::read_wav_mono(&b).ok()?;
        Some((raw.fs, ch.map(|c| raw.channels.get(c).cloned().unwrap_or_default()).unwrap_or(raw.mono)))
    };
    let Some((fm, m)) = read(mp, None) else { eprintln!("❌ 读 {mp}"); return 1 };
    let Some((fs_, s)) = read(sp, sim_ch) else { eprintln!("❌ 读 {sp}"); return 1 };

    let dm = rart_baker::echo::direct_peak(&m, fm);
    let ds = rart_baker::echo::direct_peak(&s, fs_);
    println!("{:<10}{:>20}{:>20}{:>22}", "反射", "实测 t(ms) / dB", "仿真 t(ms) / dB", "Δ t(ms) / Δ dB");
    if let (Some(a), Some(b)) = (dm, ds) {
        println!("{:<10}{:>20}{:>20}{:>22}", "直达",
            format!("{:.2} / {:.1}", a.t_ms, a.level_db), format!("{:.2} / {:.1}", b.t_ms, b.level_db),
            format!("{:+.2} / {:+.1}", b.t_ms - a.t_ms, b.level_db - a.level_db));
    }
    for &te in &expect {
        let a = rart_baker::echo::echo_peak(&m, fm, te, tol);
        let b = rart_baker::echo::echo_peak(&s, fs_, te, tol);
        match (a, b) {
            (Some(a), Some(b)) => println!("{:<10}{:>20}{:>20}{:>22}",
                format!("@{te}"),
                format!("{:.2} / {:+.1}", a.t_ms, a.level_db), format!("{:.2} / {:+.1}", b.t_ms, b.level_db),
                format!("{:+.2} / {:+.1}", b.t_ms - a.t_ms, b.level_db - a.level_db)),
            _ => println!("{:<10}（±{tol} ms 内没找到峰）", format!("@{te}")),
        }
    }
    println!("\n口径：1 ms RMS 包络峰，电平相对**直达**；反射按几何预期时间定位（不用「第 2 强峰」，那会把旁瓣认成反射）。");
    0
}

/// `rart-eval compare <measured_dir> <sim.wav>`：**实测 vs 仿真**，按 ISO 3382-1 并排。
fn cmd_compare(args: &[String]) -> i32 {
    let (Some(dir), Some(sim)) = (args.get(1), args.get(2)) else {
        eprintln!("用法: rart-eval compare <实测 IR 目录> <仿真 IR wav>"); return 2;
    };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir).ok()
        .into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("wav")).unwrap_or(false))
        .collect();
    files.sort();
    if files.is_empty() { eprintln!("❌ {dir} 里没有 wav"); return 1 }

    let mut meas = Vec::new();
    for f in &files {
        let Ok(b) = std::fs::read(f) else { continue };
        if let Ok(w) = rart_baker::wavread::read_wav_mono(&b) {
            meas.push(rart_baker::point_from_ir(&f.file_name().unwrap().to_string_lossy(), &w.mono, w.fs));
        }
    }
    let Ok(bytes) = std::fs::read(sim) else { eprintln!("❌ 读 {sim} 失败"); return 1 };
    let Ok(sw) = rart_baker::wavread::read_wav_mono(&bytes) else { eprintln!("❌ 解析 {sim} 失败"); return 1 };
    let sim_p = if sw.channels.len() >= 6 {
        rart_baker::point_from_band_irs_with("sim(逐带)", &sw.channels, sw.fs,
                                             &rart_baker::DEFAULT_BANDS_HZ)
    } else {
        rart_baker::point_from_ir("sim", &sw.mono, sw.fs)
    };

    let mst = rart_baker::aggregate(&meas);
    println!("实测 {} 个测点（均值 ± 空间标准差）  vs  仿真 1 条", meas.len());
    println!("{:>7}{:>20}{:>16}{:>10}   {:>20}{:>16}{:>10}", "band", "实测 T30", "仿真 T30", "差", "实测 C80", "仿真 C80", "差");
    for m in &mst {
        let Some(s) = sim_p.bands.iter().find(|b| (b.band_hz - m.band_hz).abs() < 0.5) else { continue };
        println!("{:>7.0}{:>20}{:>16}{:>10.2}   {:>20}{:>16}{:>10.2}",
            m.band_hz,
            format!("{:.2}±{:.2}", m.mean.t30_s, m.std.t30_s), format!("{:.2}", s.t30_s),
            s.t30_s - m.mean.t30_s,
            format!("{:.1}±{:.1}", m.mean.c80_db, m.std.c80_db), format!("{:.1}", s.c80_db),
            s.c80_db - m.mean.c80_db);
    }
    println!("\n{:>7}{:>16}{:>16}{:>10}{:>14}{:>14}", "band", "实测 D50", "仿真 D50", "", "实测 Ts ms", "仿真 Ts ms");
    for m in &mst {
        let Some(s) = sim_p.bands.iter().find(|b| (b.band_hz - m.band_hz).abs() < 0.5) else { continue };
        println!("{:>7.0}{:>16}{:>16}{:>10}{:>14}{:>14}", m.band_hz,
            format!("{:.2}", m.mean.d50), format!("{:.2}", s.d50), "",
            format!("{:.1}", m.mean.ts_ms), format!("{:.1}", s.ts_ms));
    }
    println!("\n口径：ISO 3382-1（T30/EDT/C80/D50/Ts 对整体电平不敏感 ⇒ 不需要声源标定）。G 需标定，未比。");
    0
}

/// 由 `--materials`（+ 可选 `--materials-angle`）建 `Absorber`。
fn build_absorber(mats_obj: &rart_core::bundle::Materials, angle_csv: Option<&str>)
    -> Result<rart_core::room::absorption::Absorber, String>
{
    let names: Vec<String> = mats_obj.materials.keys().cloned().collect();
    let alpha: Vec<[f64; 6]> = names.iter().map(|n| {
        let mm = &mats_obj.materials[n];
        let mut r = [0.0; 6];
        for b in 0..6 { r[b] = mm.absorption.get(b).copied().unwrap_or(0.0).clamp(0.0, 1.0) }
        r
    }).collect();
    let scatter: Vec<[f64; 6]> = names.iter().map(|n| {
        let mm = &mats_obj.materials[n];
        let mut r = [0.0; 6];
        for b in 0..6 { r[b] = mm.scattering.get(b).copied().unwrap_or(0.0).clamp(0.0, 1.0) }
        r
    }).collect();
    let mut ab = rart_core::room::absorption::Absorber::new(names.clone(), alpha).with_scatter(scatter);
    if let Some(p) = angle_csv {
        let rows = rart_baker::load_angle_csv_public(Path::new(p))?;
        let mut by_name: std::collections::BTreeMap<String, Vec<(f64, [f64; 6])>> = Default::default();
        for (n, ang, a) in rows { by_name.entry(n).or_default().push((ang, a)) }
        let mut ok: Vec<String> = Vec::new();
        let mut miss: Vec<String> = Vec::new();
        for (n, t) in by_name {
            if ab.set_angle_table(&n, t) { ok.push(n) } else { miss.push(n) }
        }
        println!("逐角度实测 α 表：{}（{} 个材质生效）",
                 Path::new(p).file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default(),
                 ok.len());
        for n in &ok {
            if let Some(i) = ab.names.iter().position(|x| x == n) {
                let t = ab.angle_alpha[i].as_ref().map(|v| v.iter().map(|(a, _)| *a).collect::<Vec<_>>()).unwrap_or_default();
                println!("   {n}: 角度 {t:?}°（不走 ζ 反解）");
            }
        }
        if !miss.is_empty() {
            println!("   ⚠️ 材质表里没有这些名字，表被忽略: {}", miss.join(", "));
        }
    }
    Ok(ab)
}

/// 从材质表取**逐带 TL 表**（只含有 `transmission_loss` 的材质）。
fn build_tl_table(mats_obj: &rart_core::bundle::Materials)
    -> std::collections::BTreeMap<String, Vec<f64>> {
    let mut out = std::collections::BTreeMap::new();
    for (n, m) in mats_obj.materials.iter() {
        if !m.transmission_loss.is_empty() {
            out.insert(n.clone(), m.transmission_loss.clone());
        }
    }
    out
}

/// **材质名交叉校验**。
fn warn_missing_materials(mesh: &rart_core::geom::obj::MeshData, ab: &rart_core::room::absorption::Absorber) {
    use std::collections::BTreeMap;
    let mut cnt: BTreeMap<String, usize> = BTreeMap::new();
    for name in &mesh.mats {
        let base = name.rsplit("_Mat_").next().unwrap_or(name).trim().to_string();
        *cnt.entry(base).or_insert(0) += 1;
    }
    let miss: Vec<(String, usize)> = cnt.into_iter()
        .filter(|(n, _)| !ab.names.iter().any(|x| x == n)).collect();
    if !miss.is_empty() {
        println!("   ⚠️⚠️ 网格里有材质在材质表里**找不到**（会被当成 0 吸收 = 刚性面！）：");
        for (n, c) in &miss {
            println!("        {n}（{c} 个三角）");
        }
        println!("        材质表可用键：{}", ab.names.join(", "));
    }
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn norm3(a: [f64; 3]) -> f64 { (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt() }
fn unit3(a: [f64; 3]) -> [f64; 3] { let n = norm3(a).max(1e-12); [a[0] / n, a[1] / n, a[2] / n] }

// Preserve the ground-image path on small scenes. Large rooms have quadratic
// image-pair growth before edge enumeration even starts.
fn reflection_depth(groups: usize, requested: Option<u8>) -> u8 {
    if groups > 32 && requested.unwrap_or(0) > 0 {
        eprintln!("Warning: diffraction with reflected paths can be very slow for {groups} plane groups");
    }
    requested.unwrap_or(u8::from(groups <= 32))
}

/// `rart-eval sim-rs <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z -o out.wav`
fn cmd_sim_rs(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let p3 = |s: &str| -> Option<[f64; 3]> {
        let t: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (t.len() == 3).then(|| [t[0], t[1], t[2]])
    };
    let (Some(mesh), Some(mats), Some(src), Some(rcv), Some(out)) =
        (args.get(1), get("--materials"), get("--src"), get("--rcv"), get("-o")) else {
        eprintln!("用法: rart-eval sim-rs <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z -o out.wav [--sound-speed m/s]");
        return 2;
    };
    let (Some(src), Some(rcv)) = (p3(src), p3(rcv)) else { eprintln!("❌ 坐标格式应是 x,y,z"); return 2 };
    let fs: f64 = get("--fs").and_then(|v| v.parse().ok()).unwrap_or(48000.0);
    let dur: f64 = get("--duration").and_then(|v| v.parse().ok()).unwrap_or(0.5);

    let m = match rart_core::geom::obj::load_obj(Path::new(mesh)) {
        Ok(m) => m, Err(e) => { eprintln!("❌ 读 OBJ: {e}"); return 1 }
    };
    let mats_obj = match rart_baker::load_materials_csv_pub(Path::new(mats)) {
        Ok(x) => x, Err(e) => { eprintln!("❌ {e}"); return 1 }
    };
    let ab = match build_absorber(&mats_obj, get("--materials-angle")) {
        Ok(a) => a, Err(e) => { eprintln!("❌ 读逐角度 α 表: {e}"); return 1 }
    };
    warn_missing_materials(&m, &ab);
    let tl_tab = build_tl_table(&mats_obj);
    if !tl_tab.is_empty() {
        println!("透射：{} 个材质声明了 transmission_loss（{}）",
                 tl_tab.len(), tl_tab.keys().cloned().collect::<Vec<_>>().join(", "));
    }

    let dir = match get("--directivity") {
        Some(p) => match std::fs::read_to_string(p).map_err(|e| e.to_string())
            .and_then(|t| rart_core::render::directivity::Directivity::from_json(&t)) {
            Ok(d) => d,
            Err(e) => { eprintln!("❌ 读指向性: {e}"); return 1 }
        },
        None => rart_core::render::directivity::Directivity::omni(),
    };
    let aim = get("--aim").and_then(p3).unwrap_or([1.0, 0.0, 0.0]);
    if !dir.is_omni() {
        println!("声源指向性：{}，朝向 {:?}", dir.source, aim);
        let to_rcv = [rcv[0]-src[0], rcv[1]-src[1], rcv[2]-src[2]];
        let (laz, lel) = rart_core::render::directivity::to_local_angles(to_rcv, aim);
        let gl = dir.gain(to_rcv, aim);
        println!("  直达方向局部角 az={laz:+.1}° el={lel:+.1}°，DAF 逐带: {}",
                 gl.iter().map(|v| format!("{:+.1}", 20.0 * v.max(1e-12).log10()))
                   .collect::<Vec<_>>().join(" "));
    }
    let order: u8 = get("--order").and_then(|v| v.parse().ok()).unwrap_or(1);
    let min_excess: Option<f64> = get("--diffraction").and_then(|v| v.parse().ok());
    let diff_lit = args.iter().any(|a| a == "--diff-lit");
    let diff_img: Option<u8> = get("--diff-image").and_then(|v| v.parse().ok());
    let patch_self: Option<f64> = get("--diff-patch-self").and_then(|v| v.parse().ok());
    let c = if args.iter().any(|a| a == "--sound-speed") {
        let Some(speed) = get("--sound-speed").and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0) else {
            eprintln!("--sound-speed requires a finite positive speed in m/s");
            return 2;
        };
        if patch_self.is_some() || args.iter().any(|a| a == "--room-tail") {
            eprintln!("--sound-speed is unsupported with --diff-patch-self or --room-tail");
            return 2;
        }
        speed
    } else { 343.0 };
    if dir.is_omni() { eprintln!("sim-rs: omnidirectional source"); }
    if let Some(mx) = patch_self {
        let ir = rart_baker::omni::simulate_dir_diff_patch_self(
            &m, &ab, src, rcv, fs, dur, &dir, aim, mx);
        let chans: Vec<Vec<f32>> = ir.bands.iter().map(|b| b.iter().map(|v| *v as f32).collect()).collect();
        println!("厚体衍射（patch 自排除，min_excess={mx} m）：{} 条 tap，直达 {:.2} ms",
                 ir.n_diffr, ir.direct_s * 1e3);
        let out_a = rart_core::audio::wav::encode_wav_f32(&chans, fs);
        let meta = run_meta().write_sidecar(Path::new(out), &[
            ("command", "sim-rs(--diff-patch-self)".into()),
            ("fs", format!("{fs}")),
            ("duration_s", format!("{dur}")),
            ("n_diffr_taps", format!("{}", ir.n_diffr)),
            ("direct_ms", format!("{:.4}", ir.direct_s * 1e3)),
        ]);
        if let Some(m) = meta { println!("已写 provenance {m}") }
        return match std::fs::write(out, out_a) { Ok(()) => { println!("已写入 {out}"); 0 }, Err(e) => { eprintln!("❌ {e}"); 1 } };
    }
    let plate_ka: Option<f64> = get("--plate-ka").and_then(|v| v.parse().ok());
    let ka_inside = args.iter().any(|a| a == "--ka-inside");
    let plate_ka_multi = args.iter().any(|a| a == "--plate-ka-multi");
    if ka_inside {
        eprintln!("⚠️ --ka-inside：该路径**未验证**（判据未过，见 EVAL08 §1.4）。\
                   结果不得用于对外结论；已在 sidecar 记录本开关。");
    }
    let node_budget = match get("--node-budget") {
        None if args.iter().any(|a| a == "--node-budget") => { eprintln!("Missing node budget"); return 2; }
        None => 200_000,
        Some(v) => match v.parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => { eprintln!("--node-budget requires a positive integer"); return 2; }
        }
    };
    let requested = match get("--diff-refl").map(str::parse::<u8>).transpose() {
        Ok(v) => v,
        Err(_) => { eprintln!("Invalid --diff-refl"); return 2; }
    };
    let mut diff_refl = 0;
    let unified_k = if let Some(k) = diff_img {
        Some((Some(k), 0.001, diff_lit))
    } else {
        min_excess.map(|mx| (requested, mx, diff_lit))
    };
    let mut ir = if let Some((k, mx, lit)) = unified_k {
        let accel = rart_baker::omni::SceneAccel::new(&m, true);
        diff_refl = reflection_depth(accel.groups.len(), k);
        rart_baker::omni::simulate_dir_diff_general_with_at_speed(
            &m, &accel, &ab, src, rcv, fs, dur, &dir, aim, diff_refl, mx, lit, c)
    } else if plate_ka_multi {
        let (out, st) = rart_baker::plate_ka::simulate_dir_order_multi_ka(
            &m, &ab, src, rcv, fs, dur, &dir, aim, order, node_budget, c, plate_ka);
        println!("多阶 Kirchhoff 级联：{} 条有限板链（{} 到达组，缓存 {} 对板矩阵，纯 KA {:.2} ms），几何回退 {} 条",
                 st.n_ka_chains, st.n_clusters, st.n_pairs_cached, st.ka_ms, st.n_geom_taps);
        out
    } else {
        let mut skip: Vec<usize> = Vec::new();
        if let Some(margin) = plate_ka {
            let groups = rart_core::geom::early::plane_groups(&m, 0.5, 1e-3);
            let occ = rart_core::geom::bvh::Occluder::new(&m);
            let policies = rart_core::geom::early::plane_group_side_policies(&occ, &m, &groups, src);
            for (gi, g) in groups.iter().enumerate() {
                if g.area > 900.0 { continue }
                let Some(sph) = rart_baker::plate_ka::specular_point(g, src, rcv) else { continue };
                let inside = rart_core::geom::early::point_in_group_tri(&m, g, sph, 1e-3).is_some();
                if inside && !ka_inside { continue }
                if !inside && rart_baker::omni::distance_to_group(&m, g, sph) > margin { continue }
                let ds = (0..3).map(|k| g.normal[k] * src[k]).sum::<f64>() - g.offset;
                if policies[gi].rejects_signed_dist(ds) { continue }
                let u = unit3(sub3(sph, src));
                let d_s = norm3(sub3(sph, src));
                let v = unit3(sub3(rcv, sph));
                let d_r = norm3(sub3(rcv, sph));
                if d_s < 1e-9 || d_r < 1e-9 { continue }
                if occ.blocked_ray(src, u, 1e-9, d_s - 1e-3, None)
                    || occ.blocked_ray(sph, v, 1e-9, d_r - 1e-3, None) { continue }
                skip.push(gi);
            }
        }
        let mut out = rart_baker::omni::simulate_dir_order_at_speed(
            &m, &ab, src, rcv, fs, dur, &dir, aim, order, node_budget,
            skip.is_empty(), &skip, c);
        if !skip.is_empty() {
            let groups = rart_core::geom::early::plane_groups(&m, 0.5, 1e-3);
            for &gi in &skip {
                if let Some(bands) = rart_baker::plate_ka::plate_ka_bands_dir(
                    &m, &groups[gi], src, rcv, &ab, c, fs, dur, &dir, aim) {
                    for (b, ch) in bands.iter().enumerate() {
                        for (i, v) in ch.iter().enumerate() { out.bands[b][i] += v }
                    }
                } else {
                    eprintln!("KA group {gi}: no samples in requested time window");
                }
            }
            println!("Kirchhoff 面积分：{} 个有限平面组", skip.len());
        }
        out
    };
    if order > 1 {
        println!("多阶镜像：阶 ≤{order}，{} 条反射，探索 {} 个候选{}",
                 ir.n_early, ir.nodes, if ir.truncated { "（⚠️ 触节点预算，结果不完整）" } else { "" });
    }
    if ir.n_diffr > 0 { println!("一阶衍射 tap：{} 条（min excess {} m）", ir.n_diffr, min_excess.unwrap_or(0.0)) }
    println!("平面组/一阶反射 {} 条，直达 {:.2} ms", ir.n_early, ir.direct_s * 1e3);
    if let Some(spec) = get("--air-iso") {
        let t: Vec<f64> = spec.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if t.len() >= 2 {
            let at = t.get(2).copied().unwrap_or(1.0);
            let v = rart_baker::rt::air_m_iso(&[125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0],
                                              t[0], t[1], at);
            rart_baker::omni::apply_air_at_speed(&mut ir, &[v[0], v[1], v[2], v[3], v[4], v[5]], c);
            println!("空气吸收（ISO 9613-1，T={}°C rh={}% at={}）：{}", t[0], t[1], at,
                     v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(" "));
        }
    }
    if args.iter().any(|a| a == "--room-tail") {
        let start: f64 = get("--tail-start").and_then(|v| v.parse().ok()).unwrap_or(0.12);
        let ovr: Option<[f64; 6]> = get("--tail-t60").and_then(|v| {
            let t: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (t.len() == 6).then(|| [t[0], t[1], t[2], t[3], t[4], t[5]])
        });
        let (st, t60) = rart_baker::omni::append_statistical_tail_t60(
            &m, &ab, src, rcv, &mut ir.bands, fs, start, ir.direct_s, ovr);
        if ovr.is_some() { println!("⚠️ T60 由外部给定（变体 B）⇒ T20/EDT 是被给定的，不能当验证结论"); }
        println!("统计晚场：从 {:.0} ms 起，T60 = {}", st * 1e3,
                 t60.iter().map(|v| format!("{:.2}", v)).collect::<Vec<_>>().join(" / "));
        println!("  （125…4000 Hz；电平按扩散功率平衡 16πr²/A_b，不含空气吸收）");
    }
    let mut n_tx = 0usize;
    if !tl_tab.is_empty() {
        let (tx, n_tx_) = rart_baker::omni::simulate_transmission_at_speed(&m, &ab, &tl_tab, src, rcv, fs, dur, &dir, aim, c);
        n_tx = n_tx_;
        if n_tx > 0 {
            for (b, ch) in tx.bands.iter().enumerate() {
                for (i, v) in ch.iter().enumerate() { ir.bands[b][i] += v }
            }
            println!("透射到达：{n_tx} 条（按连通体去重，TL 逐带施加）");
        }
    }
    let chans: Vec<Vec<f32>> = ir.bands.iter().map(|b| b.iter().map(|v| *v as f32).collect()).collect();
    let out_a = rart_core::audio::wav::encode_wav_f32(&chans, fs);
    let meta = run_meta().write_sidecar(Path::new(out), &[
        ("command", "sim-rs".into()),
        ("sound_speed_m_s", format!("{c}")),
        ("diff_refl", diff_refl.to_string()),
        ("node_budget", node_budget.to_string()),
        ("nodes", ir.nodes.to_string()),
        ("truncated", ir.truncated.to_string()),
        ("plate_ka_multi", plate_ka_multi.to_string()),
        ("source_directivity", get("--directivity").unwrap_or("omni").into()),
        ("ka_inside", ka_inside.to_string()),
        ("omni_double", std::env::var("OMNI_DOUBLE").unwrap_or_default()),
        ("omni_double_mode", std::env::var("OMNI_DOUBLE_MODE").unwrap_or_default()),
        ("omni_subbands", std::env::var("OMNI_SUBBANDS").unwrap_or_default()),
        ("omni_win_mode", std::env::var("OMNI_WIN_MODE").unwrap_or_default()),
        ("omni_synth_mode", std::env::var("OMNI_SYNTH_MODE").unwrap_or_default()),
        ("plate_ka_margin_m", get("--plate-ka").unwrap_or("off").into()),
        ("fs", format!("{fs}")),
        ("duration_s", format!("{dur}")),
        ("n_diffr_taps", format!("{}", ir.n_diffr)),
        ("n_early", format!("{}", ir.n_early)),
        ("n_transmission", format!("{n_tx}")),
        ("direct_ms", format!("{:.4}", ir.direct_s * 1e3)),
    ]);
    if let Some(m) = meta { println!("已写 provenance {m}") }
    match std::fs::write(out, out_a) { Ok(()) => { println!("已写入 {out}（6 声道 = 6 个倍频程）"); 0 }, Err(e) => { eprintln!("❌ {e}"); 1 } }
}

/// `rart-eval sim-rs-batch <jobs.json>`: load DLLs, mesh, materials, and directivity ONCE,
/// then execute all `(src, rcv, aim, out)` jobs in one process (eliminates per-launch ~332 ms DLL overhead).
fn cmd_sim_rs_batch(args: &[String]) -> i32 {
    let Some(manifest_path) = args.get(1) else {
        eprintln!("用法: rart-eval sim-rs-batch <jobs.json>");
        return 2;
    };
    let t_wall0 = std::time::Instant::now();
    let txt = match std::fs::read_to_string(manifest_path) {
        Ok(t) => t,
        Err(e) => { eprintln!("❌ 读批处理清单 {manifest_path}: {e}"); return 1 }
    };
    let cfg: serde_json::Value = match serde_json::from_str(&txt) {
        Ok(v) => v,
        Err(e) => { eprintln!("❌ 解析批处理 JSON: {e}"); return 1 }
    };
    let (Some(mesh_p), Some(mats_p)) = (cfg["mesh"].as_str(), cfg["materials"].as_str()) else {
        eprintln!("❌ 批处理 JSON 必须提供 mesh 与 materials");
        return 2;
    };
    let fs = cfg["fs"].as_f64().unwrap_or(44100.0);
    let dur = cfg["duration"].as_f64().unwrap_or(0.05);
    let order = match cfg.get("order") {
        None => 1,
        Some(v) => match v.as_u64().and_then(|n| u8::try_from(n).ok()) {
            Some(n) => n,
            None => { eprintln!("Invalid order"); return 2; }
        }
    };
    let min_excess = cfg["diffraction"].as_f64();
    let diff_lit = cfg["diff_lit"].as_bool().unwrap_or(false);
    let requested = match cfg.get("diff_refl") {
        None => None,
        Some(v) => match v.as_u64().and_then(|n| u8::try_from(n).ok()) {
            Some(k) => Some(k),
            None => { eprintln!("Invalid diff_refl"); return 2; }
        }
    };
    let node_budget = match cfg.get("node_budget") {
        None => 200_000,
        Some(v) => match v.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n > 0 => n,
            _ => { eprintln!("node_budget requires a positive integer"); return 2; }
        }
    };
    let plate_ka = cfg["plate_ka"].as_f64();
    let ka_inside = cfg["ka_inside"].as_bool().unwrap_or(false);
    let plate_ka_multi = cfg["plate_ka_multi"].as_bool().unwrap_or(false);
    let c = match cfg.get("sound_speed") {
        None => 343.0,
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() && n > 0.0 => n,
            _ => { eprintln!("sound_speed requires a finite positive speed in m/s"); return 2; }
        }
    };
    let air_iso: Option<(f64, f64, f64)> = cfg["air_iso"].as_array().and_then(|a| {
        if a.len() >= 2 {
            Some((a[0].as_f64()?, a[1].as_f64()?, a.get(2).and_then(|v| v.as_f64()).unwrap_or(1.0)))
        } else { None }
    });
    let write_meta = cfg["write_meta"].as_bool().unwrap_or(true);

    let m = match rart_core::geom::obj::load_obj(Path::new(mesh_p)) {
        Ok(m) => m, Err(e) => { eprintln!("❌ 读 OBJ: {e}"); return 1 }
    };
    let mats_obj = match rart_baker::load_materials_csv_pub(Path::new(mats_p)) {
        Ok(x) => x, Err(e) => { eprintln!("❌ 读材质: {e}"); return 1 }
    };
    let ab = match build_absorber(&mats_obj, cfg["materials_angle"].as_str()) {
        Ok(a) => a, Err(e) => { eprintln!("❌ 读逐角度 α 表: {e}"); return 1 }
    };
    let tl_tab = build_tl_table(&mats_obj);
    let dir = match cfg["directivity"].as_str() {
        Some(p) if !p.is_empty() => match std::fs::read_to_string(p).map_err(|e| e.to_string())
            .and_then(|t| rart_core::render::directivity::Directivity::from_json(&t)) {
            Ok(d) => d,
            Err(e) => { eprintln!("❌ 读指向性: {e}"); return 1 }
        },
        _ => rart_core::render::directivity::Directivity::omni(),
    };
    let air_m = air_iso.map(|(t, rh, at)| {
        let v = rart_baker::rt::air_m_iso(&[125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0], t, rh, at);
        [v[0], v[1], v[2], v[3], v[4], v[5]]
    });
    // Build shared mesh acceleration structures (plane_groups, BVH, and optionally edges/components)
    // ONCE per batch instead of per `(src, rcv)` job!
    let accel = rart_baker::omni::SceneAccel::new(&m, min_excess.is_some());
    let diff_refl = if min_excess.is_some() { reflection_depth(accel.groups.len(), requested) } else { 0 };
    let mut truncated_jobs = Vec::new();
    let load_ms = t_wall0.elapsed().as_secs_f64() * 1e3;

    let Some(jobs) = cfg["jobs"].as_array() else {
        eprintln!("❌ 批处理 JSON 缺少 jobs 数组");
        return 2;
    };
    let parse_v3 = |v: &serde_json::Value| -> Option<[f64; 3]> {
        let a = v.as_array()?;
        if a.len() == 3 {
            Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?])
        } else {
            None
        }
    };

    let mut job_times_ms = Vec::with_capacity(jobs.len());
    let t_sim0 = std::time::Instant::now();
    for (idx, job) in jobs.iter().enumerate() {
        let tj0 = std::time::Instant::now();
        let (Some(src), Some(rcv), Some(out)) = (
            parse_v3(&job["src"]), parse_v3(&job["rcv"]), job["out"].as_str(),
        ) else {
            eprintln!("❌ job[{idx}] 缺少 src / rcv / out");
            return 2;
        };
        let aim = parse_v3(&job["aim"]).unwrap_or([1.0, 0.0, 0.0]);
        let mut ir = if let Some(mx) = min_excess {
            rart_baker::omni::simulate_dir_diff_general_with_at_speed(&m, &accel, &ab, src, rcv, fs, dur, &dir, aim, diff_refl, mx, diff_lit, c)
        } else if plate_ka_multi {
            let (out_ir, _) = rart_baker::plate_ka::simulate_dir_order_multi_ka_with(
                &m, &accel, &ab, src, rcv, fs, dur, &dir, aim, order, node_budget, c, plate_ka);
            out_ir
        } else {
            let mut skip: Vec<usize> = Vec::new();
            if let Some(margin) = plate_ka {
                let groups = &accel.groups;
                let occ = &accel.occ;
                let policies = rart_core::geom::early::plane_group_side_policies(occ, &m, groups, src);
                for (gi, g) in groups.iter().enumerate() {
                    if g.area > 900.0 { continue }
                    let Some(sph) = rart_baker::plate_ka::specular_point(g, src, rcv) else { continue };
                    let inside = rart_core::geom::early::point_in_group_tri(&m, g, sph, 1e-3).is_some();
                    if inside && !ka_inside { continue }
                    if !inside && rart_baker::omni::distance_to_group(&m, g, sph) > margin { continue }
                    let ds = (0..3).map(|k| g.normal[k] * src[k]).sum::<f64>() - g.offset;
                    if policies[gi].rejects_signed_dist(ds) { continue }
                    let d_s = norm3(sub3(sph, src));
                    let d_r = norm3(sub3(rcv, sph));
                    if d_s < 1e-9 || d_r < 1e-9 { continue }
                    if occ.blocked_ray(src, unit3(sub3(sph, src)), 1e-9, d_s - 1e-3, None)
                        || occ.blocked_ray(sph, unit3(sub3(rcv, sph)), 1e-9, d_r - 1e-3, None) { continue }
                    skip.push(gi);
                }
            }
            let mut out_ir = rart_baker::omni::simulate_dir_order_at_speed_with(
                &m, &accel, &ab, src, rcv, fs, dur, &dir, aim, order, node_budget, skip.is_empty(), &skip, c);
            if !skip.is_empty() {
                for &gi in &skip {
                    if let Some(bands) = rart_baker::plate_ka::plate_ka_bands_dir(
                        &m, &accel.groups[gi], src, rcv, &ab, c, fs, dur, &dir, aim) {
                        for (b, ch) in bands.iter().enumerate() {
                            for (i, v) in ch.iter().enumerate() { out_ir.bands[b][i] += v }
                        }
                    }
                }
            }
            out_ir
        };
        if ir.truncated {
            truncated_jobs.push(idx);
            eprintln!("Warning: job[{idx}] truncated after {} image nodes", ir.nodes);
        }
        if let Some(ma) = air_m {
            rart_baker::omni::apply_air_at_speed(&mut ir, &ma, c);
        }
        let mut n_tx = 0usize;
        if !tl_tab.is_empty() {
            let (tx, n_tx_) = rart_baker::omni::simulate_transmission_at_speed(&m, &ab, &tl_tab, src, rcv, fs, dur, &dir, aim, c);
            n_tx = n_tx_;
            if n_tx > 0 {
                for (b, ch) in tx.bands.iter().enumerate() {
                    for (i, v) in ch.iter().enumerate() { ir.bands[b][i] += v }
                }
            }
        }
        let chans: Vec<Vec<f32>> = ir.bands.iter().map(|b| b.iter().map(|v| *v as f32).collect()).collect();
        let out_a = rart_core::audio::wav::encode_wav_f32(&chans, fs);
        if let Some(parent) = Path::new(out).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(out, out_a) {
            eprintln!("❌ 写 {out}: {e}");
            return 1;
        }
        if write_meta {
            let _ = run_meta().write_sidecar(Path::new(out), &[
                ("command", "sim-rs-batch".into()),
                ("sound_speed_m_s", format!("{c}")),
                ("diff_refl", diff_refl.to_string()),
                ("node_budget", node_budget.to_string()),
                ("nodes", ir.nodes.to_string()),
                ("truncated", ir.truncated.to_string()),
                ("plate_ka_multi", plate_ka_multi.to_string()),
                ("source_directivity", cfg["directivity"].as_str().unwrap_or("omni").into()),
                ("ka_inside", ka_inside.to_string()),
                ("omni_double", std::env::var("OMNI_DOUBLE").unwrap_or_default()),
                ("omni_double_mode", std::env::var("OMNI_DOUBLE_MODE").unwrap_or_default()),
                ("omni_subbands", std::env::var("OMNI_SUBBANDS").unwrap_or_default()),
                ("omni_win_mode", std::env::var("OMNI_WIN_MODE").unwrap_or_default()),
                ("omni_synth_mode", std::env::var("OMNI_SYNTH_MODE").unwrap_or_default()),
                ("plate_ka_margin_m", plate_ka.map(|v| format!("{v}")).unwrap_or_else(|| "off".into())),
                ("fs", format!("{fs}")),
                ("duration_s", format!("{dur}")),
                ("n_diffr_taps", format!("{}", ir.n_diffr)),
                ("n_early", format!("{}", ir.n_early)),
                ("n_transmission", format!("{n_tx}")),
                ("direct_ms", format!("{:.4}", ir.direct_s * 1e3)),
            ]);
        }
        job_times_ms.push(tj0.elapsed().as_secs_f64() * 1e3);
    }
    let sim_total_ms = t_sim0.elapsed().as_secs_f64() * 1e3;
    let wall_total_ms = t_wall0.elapsed().as_secs_f64() * 1e3;
    let mean_ms = if job_times_ms.is_empty() { 0.0 } else { sim_total_ms / job_times_ms.len() as f64 };
    let max_ms = job_times_ms.iter().copied().fold(0.0f64, f64::max);
    let summary = serde_json::json!({
        "n_jobs": job_times_ms.len(),
        "truncated_jobs": truncated_jobs.len(),
        "truncated_job_indices": truncated_jobs,
        "diff_refl": diff_refl,
        "node_budget": node_budget,
        "sound_speed_m_s": c,
        "load_ms": (load_ms * 100.0).round() / 100.0,
        "sim_total_ms": (sim_total_ms * 100.0).round() / 100.0,
        "wall_total_ms": (wall_total_ms * 100.0).round() / 100.0,
        "mean_ms_per_job": (mean_ms * 100.0).round() / 100.0,
        "max_ms_per_job": (max_ms * 100.0).round() / 100.0,
    });
    println!("{summary}");
    0
}

/// 实测反解的有效吸收系数 `m_b`（1/m，125…4000 Hz，仅保留 2–4 kHz）。
const SOLVED_AIR_M: [f64; 6] = [0.0, 0.0, 0.0, 0.0, 0.00371, 0.00937];

/// `rart-eval sim-rt <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z`
fn cmd_sim_rt(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let p3 = |s: &str| -> Option<[f64; 3]> {
        let t: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (t.len() == 3).then(|| [t[0], t[1], t[2]])
    };
    let (Some(mesh), Some(mats), Some(src), Some(rcv)) =
        (args.get(1), get("--materials"), get("--src"), get("--rcv")) else {
        eprintln!("用法: rart-eval sim-rt <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z");
        eprintln!("      [--rays 200000] [--dt 0.001] [--t-max 4] [--r-det 0.5] [--seed 1234]");
        eprintln!("      [--random-incidence] [--csv out.csv] [--hist hist.csv]");
        return 2;
    };
    let (Some(src), Some(rcv)) = (p3(src), p3(rcv)) else { eprintln!("❌ 坐标格式应是 x,y,z"); return 2 };

    let m = match rart_core::geom::obj::load_obj(Path::new(mesh)) {
        Ok(m) => m, Err(e) => { eprintln!("❌ 读 OBJ: {e}"); return 1 }
    };
    let mats_obj = match rart_baker::load_materials_csv_pub(Path::new(mats)) {
        Ok(x) => x, Err(e) => { eprintln!("❌ {e}"); return 1 }
    };
    let ab = match build_absorber(&mats_obj, get("--materials-angle")) {
        Ok(a) => a, Err(e) => { eprintln!("❌ 读逐角度 α 表: {e}"); return 1 }
    };
    warn_missing_materials(&m, &ab);

    let opts = rart_baker::rt::RtOpts {
        rays: get("--rays").and_then(|v| v.parse().ok()).unwrap_or(200_000),
        dt: get("--dt").and_then(|v| v.parse().ok()).unwrap_or(0.001),
        t_max: get("--t-max").and_then(|v| v.parse().ok()).unwrap_or(4.0),
        max_bounces: get("--max-bounces").and_then(|v| v.parse().ok()).unwrap_or(2000),
        r_det: get("--r-det").and_then(|v| v.parse().ok()).unwrap_or(0.5),
        e_min: get("--e-min").and_then(|v| v.parse().ok()).unwrap_or(1e-8),
        seed: get("--seed").and_then(|v| v.parse().ok()).unwrap_or(0x5EED_1234),
        random_incidence: args.iter().any(|a| a == "--random-incidence"),
        air_m: match (get("--air-iso"), get("--air-m")) {
            (Some(spec), _) => {
                let t: Vec<f64> = spec.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if t.len() < 2 { eprintln!("❌ --air-iso 需要 \"温度,湿度[,at比值]\""); return 2 }
                let at = t.get(2).copied().unwrap_or(1.0);
                let v = rart_baker::rt::air_m_iso(&[125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0],
                                                  t[0], t[1], at);
                println!("空气吸收（ISO 9613-1，T={}°C rh={}% at={}）：{}",
                         t[0], t[1], at,
                         v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(" "));
                Some([v[0], v[1], v[2], v[3], v[4], v[5]])
            }
            (None, Some("solved")) => Some(SOLVED_AIR_M),
            (None, Some(v)) => {
                let t: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if t.len() != 6 { eprintln!("❌ --air-m 需要 6 个值（125…4000 Hz）"); return 2 }
                Some([t[0], t[1], t[2], t[3], t[4], t[5]])
            }
            (None, None) => None,
        },
    };
    let t0 = std::time::Instant::now();
    let r = rart_baker::rt::trace(&m, &ab, src, rcv, &opts);
    let el = t0.elapsed().as_secs_f64();
    println!("射线追踪：{} 条 × {} 次碰撞，平均自由程 {:.2} m，直达 {:.2} ms，用时 {:.2} s",
             opts.rays, r.bounces, r.mean_free_path, r.t_direct * 1e3, el);
    println!("{:>7}{:>10}{:>10}{:>10}{:>11}{:>9}{:>9}", "band", "T30 s", "T20 s", "EDT s", "C80 dB", "D50", "Ts ms");
    let centers = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];
    let mut rows = vec!["band,t30_s,t20_s,edt_s,c50_db,c80_db,d50,ts_ms".to_string()];
    for b in 0..6 {
        let p = rart_baker::rt::params_from_hist(&r, b);
        println!("{:>7.0}{:>10.3}{:>10.3}{:>10.3}{:>11.2}{:>9.3}{:>9.1}",
                 centers[b], p.t30_s, p.t20_s, p.edt_s, p.c80_db, p.d50, p.ts_ms);
        rows.push(format!("{},{:.6},{:.6},{:.6},{:.4},{:.4},{:.6},{:.3}",
                          centers[b], p.t30_s, p.t20_s, p.edt_s, p.c50_db, p.c80_db, p.d50, p.ts_ms));
    }
    if let Some(p) = get("--csv") {
        if let Err(e) = std::fs::write(p, rows.join("\n") + "\n") { eprintln!("❌ 写 {p}: {e}"); return 1 }
        println!("已写入 {p}");
    }
    if let Some(p) = get("--hist") {
        let mut out = String::from("t_ms,125,250,500,1000,2000,4000\n");
        for (k, row) in r.hist.iter().enumerate() {
            let t = (r.t_direct + k as f64 * opts.dt) * 1e3;
            out.push_str(&format!("{:.3}", t));
            for b in 0..6 { out.push_str(&format!(",{:.6e}", row[b])) }
            out.push('\n');
        }
        if let Err(e) = std::fs::write(p, out) { eprintln!("❌ 写 {p}: {e}"); return 1 }
        println!("已写入直方图 {p}（{} bin，dt={} ms）", r.hist.len(), opts.dt * 1e3);
    }
    println!("\n口径：时间原点 = 直达；逐带独立；C80/D50 直接用直方图的能量比（无需对齐、无需统计尾）。");
    0
}

/// `rart-eval eval <dir-or-wav>...`：**按 ISO 3382-1 评估**（BRAS 的标准做法）。
fn cmd_eval(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let third = args.iter().any(|a| a == "--third-octave");
    let band_irs = args.iter().any(|a| a == "--band-irs");
    let against = get("--against").map(str::to_string);
    let per_point = get("--per-point-csv").map(str::to_string);
    let mut skip_next = false;
    let paths: Vec<String> = args.iter().skip(1).filter(|a| {
        if skip_next { skip_next = false; return false }
        if *a == "--against" || *a == "--per-point-csv" { skip_next = true; return false }
        !a.starts_with("--")
    }).cloned().collect();
    if paths.is_empty() {
        eprintln!("用法: rart-eval eval <rir.wav | dir>...   （可给多个，按多测点统计）");
        return 2;
    }
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for p in &paths {
        let pb = std::path::PathBuf::from(p);
        if pb.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&pb) {
                for e in rd.flatten() {
                    let q = e.path();
                    if q.extension().map(|x| x.eq_ignore_ascii_case("wav")).unwrap_or(false) { files.push(q) }
                }
            }
        } else { files.push(pb) }
    }
    files.sort();
    if files.is_empty() { eprintln!("❌ 没找到 wav"); return 1 }

    let mut points = Vec::new();
    for f in &files {
        let bytes = match std::fs::read(f) { Ok(b) => b, Err(e) => { eprintln!("❌ 读 {}: {e}", f.display()); return 1 } };
        let w = match rart_baker::wavread::read_wav_mono(&bytes) {
            Ok(w) => w,
            Err(e) => { eprintln!("❌ {}: {e}", f.display()); return 1 }
        };
        let name = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let p = if band_irs {
            let ch: Vec<Vec<f64>> = w.channels.clone();
            rart_baker::point_from_band_irs_with(&name, &ch, w.fs, &rart_baker::DEFAULT_BANDS_HZ)
        } else if third {
            rart_baker::point_from_ir_bands(&name, &w.mono, w.fs, &BANDS_THIRD, 1.0 / 3.0)
        } else {
            rart_baker::point_from_ir(&name, &w.mono, w.fs)
        };
        points.push(p);
        if points.len() <= 3 { println!("读入 {name}：{:.2} s @ {:.0} Hz", w.mono.len() as f64 / w.fs, w.fs) }
    }

    if let Some(pcsv) = &per_point {
        let mut out = String::from("file,band,t30_s,t20_s,edt_s,c50_db,c80_db,d50,ts_ms,g_db\n");
        for pt in &points {
            for b in &pt.bands {
                out.push_str(&format!("{},{},{:.6},{:.6},{:.6},{:.4},{:.4},{:.6},{:.3},{:.3}\n",
                    pt.name, b.band_hz, b.t30_s, b.t20_s, b.edt_s, b.c50_db, b.c80_db,
                    b.d50, b.ts_ms, b.g_db));
            }
        }
        if let Err(e) = std::fs::write(pcsv, out) { eprintln!("❌ 写 {pcsv}: {e}"); return 1 }
        println!("逐点明细已写入 {pcsv}（{} 个测点 × {} 带）",
                 points.len(), points.first().map_or(0, |p| p.bands.len()));
    }

    let stats = rart_baker::aggregate(&points);
    println!("\n=== ISO 3382-1 参数（{} 个测点，均值 ± 空间标准差）===", points.len());
    println!("{:>7}{:>18}{:>18}{:>18}{:>16}{:>12}{:>14}",
             "band", "T30 s", "EDT s", "C80 dB", "D50", "Ts ms", "G_rel dB");
    for s in &stats {
        let f = |mu: f64, sd: f64| if mu.is_finite() { format!("{mu:.2}±{sd:.2}") } else { "—".into() };
        println!("{:>7.0}{:>18}{:>18}{:>18}{:>16}{:>12}{:>14}",
                 s.band_hz,
                 f(s.mean.t30_s, s.std.t30_s),
                 f(s.mean.edt_s, s.std.edt_s),
                 f(s.mean.c80_db, s.std.c80_db),
                 f(s.mean.d50, s.std.d50),
                 f(s.mean.ts_ms, s.std.ts_ms),
                 f(s.mean.g_db, s.std.g_db));
    }
    if let Some(at) = &against {
        if let Err(e) = print_against(&stats, at) { eprintln!("❌ 对照 {at}: {e}"); return 1 }
    }
    println!("\n口径：ISO 3382-1:2009；逐{}在该带滤波后的 IR 上计算；T30 = −5…−35 dB 斜率按 60 dB 外推。",
             if third { "1/3 倍频程" } else { "倍频程" });
    println!("⚠️ G 未标定 ⇒ 是**相对值**（相对本场 63 Hz 带），不能与文献的绝对 G 直接比。");
    println!("⚠️ ISO 3382-1 无 T60 参数；若旧报告写 T60，其实指的是 T30。");
    0
}

fn print_against(stats: &[BandStat], path: &str) -> Result<(), String> {
    let txt = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut lines = txt.lines().filter(|l| !l.trim().is_empty());
    let freqs: Vec<f64> = lines.next().ok_or("缺频率行")?.split(',')
        .filter_map(|v| v.trim().parse().ok()).collect();
    let vals: Vec<f64> = lines.next().ok_or("缺数值行")?.split(',')
        .filter_map(|v| v.trim().parse().ok()).collect();
    if freqs.len() != vals.len() || freqs.is_empty() { return Err("两行列数不一致".into()) }
    let up = path.to_ascii_uppercase();
    let (label, pick): (&str, fn(&BandParams) -> f64) = if up.contains("T20") {
        ("T20 s", |b| b.t20_s)
    } else if up.contains("T30") {
        ("T30 s", |b| b.t30_s)
    } else if up.contains("EDT") {
        ("EDT s", |b| b.edt_s)
    } else if up.contains("C80") {
        ("C80 dB", |b| b.c80_db)
    } else if up.contains("D50") {
        ("D50 %", |b| b.d50 * 100.0)
    } else {
        return Err(format!("认不出参数：{path}"))
    };
    println!("\n=== 对照官方 {label}（{path}）===");
    println!("{:>7}{:>12}{:>12}{:>10}{:>8}", "band", "官方", "我们", "Δ", "Δ%");
    let (mut n, mut sum, mut worst) = (0usize, 0.0f64, 0.0f64);
    for s in stats {
        let Some(i) = freqs.iter().position(|f| (*f - s.band_hz).abs() < 0.5) else { continue };
        let ours = pick(&s.mean);
        let off = vals[i];
        if !ours.is_finite() || !off.is_finite() { continue }
        let d = ours - off;
        let pct = if off.abs() > 1e-9 { 100.0 * d / off } else { f64::NAN };
        println!("{:>7.0}{:>12.3}{:>12.3}{:>+10.3}{:>+8.1}", s.band_hz, off, ours, d, pct);
        n += 1; sum += d.abs(); worst = worst.max(d.abs());
    }
    if n > 0 {
        println!("平均 |Δ| = {:.3}，最大 |Δ| = {:.3}（{n} 带）", sum / n as f64, worst);
    } else {
        println!("（没有可对照的频带）");
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::reflection_depth;

    #[test]
    fn large_rooms_skip_reflected_diffraction_unless_requested() {
        assert_eq!(reflection_depth(32, None), 1);
        assert_eq!(reflection_depth(33, None), 0);
        assert_eq!(reflection_depth(1500, Some(1)), 1);
        assert_eq!(reflection_depth(4, Some(0)), 0);
    }
}
