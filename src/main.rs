//! `rart-baker` 可执行入口。
//!
//! 新命令（`gate` / `report`）优先拦截，其余**原样交给移植的老 CLI**——
//! 这样"复用已有工作"与"新增骨架"互不干扰。

use std::path::Path;
use rart_baker::iso3382::{BandParams, BandStat, BANDS_THIRD};

/// 本次运行的 provenance（`AUDIT_20261214 A1`）。在 `main` 入口挂**一次**，
/// 各子命令产出时写 sidecar —— 这样"新加一个子命令就忘记记录"不会发生
/// （`_lit` 那 394 行死代码就是"同一逻辑散落多处"教过的教训）。
fn run_meta() -> &'static rart_baker::provenance::RunMeta {
    static META: std::sync::OnceLock<rart_baker::provenance::RunMeta> = std::sync::OnceLock::new();
    META.get_or_init(rart_baker::provenance::RunMeta::capture)
}

fn main() {
    let _ = run_meta();          // 尽早冻结环境快照
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("gate") => cmd_gate(&args),
        Some("report") => cmd_report(&args),
        Some("stages") => cmd_stages(),
        Some("build") => cmd_build(&args),
        Some("eval") => cmd_eval(&args),
        Some("echo") => cmd_echo(&args),
        Some("compare") => cmd_compare(&args),
        Some("sim-rs") => cmd_sim_rs(&args),
        Some("sim-rt") => cmd_sim_rt(&args),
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

/// `rart-baker echo <meas.wav> <sim.wav> --expect <ms>[,<ms>...]`：**反射图样对比**。
///
/// RS 类自由场场景的正确判据：逐个反射的**到达时间**与**相对电平**。
fn cmd_echo(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let (Some(mp), Some(sp)) = (args.get(1), args.get(2)) else {
        eprintln!("用法: rart-baker echo <实测.wav> <仿真.wav> [--expect 22.1] [--tol 2.0] [--sim-ch 3]");
        return 2
    };
    let tol: f64 = get("--tol").and_then(|v| v.parse().ok()).unwrap_or(2.0);
    let expect: Vec<f64> = get("--expect").map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![22.1]);
    let sim_ch: Option<usize> = get("--sim-ch").and_then(|v| v.parse().ok());

    let read = |p: &str, ch: Option<usize>| -> Option<(f64, Vec<f64>)> {
        let b = std::fs::read(p).ok()?;
        let w = rart_baker::wavread::read_wav_mono(&b).ok()?;
        // 需要原声道：再解一次
        let _ = &w;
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

/// `rart-baker compare <measured_dir> <sim.wav>`：**实测 vs 仿真**，按 ISO 3382-1 并排。
///
/// 这是"打通"的核心：两边用**同一套参数定义**、同一套逐带口径，直接给偏差表。
fn cmd_compare(args: &[String]) -> i32 {
    let (Some(dir), Some(sim)) = (args.get(1), args.get(2)) else {
        eprintln!("用法: rart-baker compare <实测 IR 目录> <仿真 IR wav>"); return 2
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
    for (i, m) in mst.iter().enumerate() {
        // ⚠️ 实测 7 带（63…4000）、仿真 6 带（125…4000）⇒ 必须防越界并按**频率**对齐
        let Some(s) = sim_p.bands.iter().find(|b| (b.band_hz - m.band_hz).abs() < 0.5) else { continue };
        println!("{:>7.0}{:>20}{:>16}{:>10.2}   {:>20}{:>16}{:>10.2}",
            m.band_hz,
            format!("{:.2}±{:.2}", m.mean.t30_s, m.std.t30_s), format!("{:.2}", s.t30_s),
            s.t30_s - m.mean.t30_s,
            format!("{:.1}±{:.1}", m.mean.c80_db, m.std.c80_db), format!("{:.1}", s.c80_db),
            s.c80_db - m.mean.c80_db);
    }
    println!("\n{:>7}{:>16}{:>16}{:>10}{:>14}{:>14}", "band", "实测 D50", "仿真 D50", "", "实测 Ts ms", "仿真 Ts ms");
    for (m) in mst.iter() {
        let Some(s) = sim_p.bands.iter().find(|b| (b.band_hz - m.band_hz).abs() < 0.5) else { continue };
        println!("{:>7.0}{:>16}{:>16}{:>10}{:>14}{:>14}", m.band_hz,
            format!("{:.2}", m.mean.d50), format!("{:.2}", s.d50), "",
            format!("{:.1}", m.mean.ts_ms), format!("{:.1}", s.ts_ms));
    }
    println!("\n口径：ISO 3382-1（T30/EDT/C80/D50/Ts 对整体电平不敏感 ⇒ 不需要声源标定）。G 需标定，未比。");
    0
}

/// 由 `--materials`（+ 可选 `--materials-angle`）建 `Absorber`。
///
/// `--materials-angle <csv>`：逐角度**实测** α 表（格式见 `rart_baker::load_angle_csv_public`）。
/// 有表的材质会**跳过** `ζ` 反解那条路（`Absorber::alpha_banded` 先查表）。
/// 表里出现但材质表里没有的名字会**报出来**（否则就是"以为加载了其实没生效"）。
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
        let rows = rart_baker::load_angle_csv_public(std::path::Path::new(p))?;
        let mut by_name: std::collections::BTreeMap<String, Vec<(f64, [f64; 6])>> = Default::default();
        for (n, ang, a) in rows { by_name.entry(n).or_default().push((ang, a)) }
        let mut ok: Vec<String> = Vec::new();
        let mut miss: Vec<String> = Vec::new();
        for (n, t) in by_name {
            if ab.set_angle_table(&n, t) { ok.push(n) } else { miss.push(n) }
        }
        println!("逐角度实测 α 表：{}（{} 个材质生效）",
                 std::path::Path::new(p).file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default(),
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
///
/// ⛔ `[EVAL10 §2]` 空表 ⇒ 不产生任何透射路径 ⇒ 与今天逐位相同（这是"零影响"的保证）。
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

/// **材质名交叉校验**（`[2026-12-14 新增，血的教训]`）。
///
/// OBJ 里的材质名取 `rsplit("_Mat_")` 之后的部分（如 `Patch_1_Mat_rigid` ⇒ `rigid`）。
/// 只要它和材质表里的键**不完全一致**，`Absorber::index_of` 就返回 `None`，
/// 于是 `alpha_banded` 给 0 ⇒ **整个场景静默变成"零吸收刚性面"**，而判据照样能跑出数字。
/// 实测就踩过：RS1 三个变体共用 `floor.obj`（材质名 `rigid`），而
/// `mats_absorbing.csv` 的键写的是 `absorbing` ⇒ absorbing/diffuse 两组**其实按刚性地面算的**，
/// 与实测的 8–11 dB 差全部来自这里，不是材质模型。
///
/// ⇒ 名字对不上就**必须喊**（不静默降级）。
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

/// `rart-baker sim-rs <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z -o out.wav`
///
/// 自由场/板阵列类场景（BRAS RS 系列）用：**直达 + 一阶镜像**，全向接收。
/// 三个向量小工具（`main.rs` 里只给 Kirchhoff 那一段用）。
fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn norm3(a: [f64; 3]) -> f64 { (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt() }
fn unit3(a: [f64; 3]) -> [f64; 3] { let n = norm3(a).max(1e-12); [a[0] / n, a[1] / n, a[2] / n] }

fn cmd_sim_rs(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let p3 = |s: &str| -> Option<[f64; 3]> {
        let t: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (t.len() == 3).then(|| [t[0], t[1], t[2]])
    };
    let (Some(mesh), Some(mats), Some(src), Some(rcv), Some(out)) =
        (args.get(1), get("--materials"), get("--src"), get("--rcv"), get("-o")) else {
        eprintln!("用法: rart-baker sim-rs <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z -o out.wav");
        return 2
    };
    let (Some(src), Some(rcv)) = (p3(src), p3(rcv)) else { eprintln!("❌ 坐标格式应是 x,y,z"); return 2 };
    let fs: f64 = get("--fs").and_then(|v| v.parse().ok()).unwrap_or(48000.0);
    let dur: f64 = get("--duration").and_then(|v| v.parse().ok()).unwrap_or(0.5);

    let m = match rart_core::geom::obj::load_obj(std::path::Path::new(mesh)) {
        Ok(m) => m, Err(e) => { eprintln!("❌ 读 OBJ: {e}"); return 1 }
    };
    let mats_obj = match rart_baker::load_materials_csv_pub(std::path::Path::new(mats)) {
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
        // 诊断：直达方向的局部角与逐带 DAF，便于与网格直接对照
        let to_rcv = [rcv[0]-src[0], rcv[1]-src[1], rcv[2]-src[2]];
        let (laz, lel) = rart_core::render::directivity::to_local_angles(to_rcv, aim);
        let gl = dir.gain(to_rcv, aim);
        println!("  直达方向局部角 az={laz:+.1}° el={lel:+.1}°，DAF 逐带: {}",
                 gl.iter().map(|v| format!("{:+.1}", 20.0 * v.max(1e-12).log10()))
                   .collect::<Vec<_>>().join(" "));
    }
    let order: u8 = get("--order").and_then(|v| v.parse().ok()).unwrap_or(1);
    let min_excess: Option<f64> = get("--diffraction").and_then(|v| v.parse().ok());
    // `--diff-lit`：**关闭**“受照区⇒不算衍射”的门。有限板（RS2）在受照区也要算边绕射，见
    // `omni::simulate_dir_diff_lit`。默认不开，避免影响已验证的房间/楔形结果。
    let diff_lit = args.iter().any(|a| a == "--diff-lit");
    let diff_img: Option<u8> = get("--diff-image").and_then(|v| v.parse().ok());
    // `--diff-patch-self <min_excess>`：厚体（物件挡视线）用，逐棱可见性排除物件自身面
    let patch_self: Option<f64> = get("--diff-patch-self").and_then(|v| v.parse().ok());
    if let Some(mx) = patch_self {
        let ir = rart_baker::omni::simulate_dir_diff_patch_self(
            &m, &ab, src, rcv, fs, dur, &dir, aim, mx);
        let mut chans: Vec<Vec<f32>> = Vec::new();
        for b in &ir.bands { chans.push(b.iter().map(|v| *v as f32).collect()) }
        println!("厚体衍射（patch 自排除，min_excess={mx} m）：{} 条 tap，直达 {:.2} ms",
                 ir.n_diffr, ir.direct_s * 1e3);
        let out_a = rart_spatial_wav(&chans, fs);
        let meta = run_meta().write_sidecar(Path::new(out), &[
            ("command", "sim-rs(--diff-patch-self)".into()),
            ("fs", format!("{fs}")),
            ("duration_s", format!("{dur}")),
            ("n_diffr_taps", format!("{}", ir.n_diffr)),
            ("direct_ms", format!("{:.4}", ir.direct_s * 1e3)),
        ]);
        if let Some(m) = meta { println!("已写 provenance {m}") }
        return match std::fs::write(out, out_a) { Ok(()) => { println!("已写入 {out}"); 0 }, Err(e) => { eprintln!("❌ {e}"); 1 } }
    }
    // `--plate-ka <margin_m>`：**镜面点落在板外**但离板 ≤margin 时，用 Kirchhoff 面元积分
    // 补上散射场（代替"把 12 条棱当衍射体相加"）。判据见 `plate_ka` 模块与 `EVAL05 §3.3`。
    let plate_ka: Option<f64> = get("--plate-ka").and_then(|v| v.parse().ok());
    // `--ka-inside`：镜面点**落在有限板内**时也走面积分（覆盖 Fresnel 区截断，`R8`/`W13`）
    let ka_inside = args.iter().any(|a| a == "--ka-inside");
    // ⚠️ `[审计 2026-12-14]` 这条路径**未验证**（`EVAL08 §1.4`：覆盖 Fresnel 区截断，判据未过）。
    // 此前它可以从 CLI 直接打开而**不打任何警告**，产出的结果里也看不出用过它 ⇒ 现在显式提示。
    if ka_inside {
        eprintln!("⚠️ --ka-inside：该路径**未验证**（判据未过，见 EVAL08 §1.4）。\
                   结果不得用于对外结论；输出里不会记录本开关。");
    }
    // ── 衍射：**一条路**（`EVAL09`）
    //   `k` = 允许的反射跳数（源侧/接收侧各自独立），`lit_ok` = 关掉"受照区不算衍射"的门。
    //   `--diffraction m [--diff-refl k] [--diff-lit]` 与 `--diff-image k` 走同一个实现；
    //   `--diff-patch-self m` 退化为 k=0 的别名（连通体排除已内置，不再需要 patch 口径）。
    let diff_refl: u8 = get("--diff-refl").and_then(|v| v.parse().ok()).unwrap_or(1);
    let unified_k: Option<(u8, f64, bool)> = if let Some(k) = diff_img {
        Some((k, 0.001, diff_lit))
    } else if let Some(mx) = patch_self {
        Some((diff_refl, mx, diff_lit))
    } else {
        min_excess.map(|mx| (diff_refl, mx, diff_lit))
    };
    let mut ir = if let Some((k, mx, lit)) = unified_k {
        rart_baker::omni::simulate_dir_diff_general(&m, &ab, src, rcv, fs, dur, &dir, aim, k, mx, lit)
    } else {
        {
            // `--plate-ka`：把"有限薄板的镜面点"交给 Kirchhoff 面积分，并让几何镜像路**跳过**这些组
            // （绝不重复计一份）。三条**必须**的前置判定——缺一条就会把同一份能量算两遍
            // （实测 RS2 diff 的 500 Hz 从 −1.0 dB 变 +10.1 dB）：
            //   ① **受照面**：法向背对声源的组（板背面）Kirchhoff 不成立（声要绕过棱才到那儿）；
            //   ② **遮挡**：两段任一被挡 ⇒ 该"镜面点"不是真实路径；
            //   ③ **面积上限**：大平面（地板/墙）用几何解更准也更省。
            let mut skip: Vec<usize> = Vec::new();
            if let Some(margin) = plate_ka {
                let groups = rart_core::geom::early::plane_groups(&m, 0.5, 1e-3);
                let occ = rart_core::geom::bvh::Occluder::new(&m);
                for (gi, g) in groups.iter().enumerate() {
                    if g.area > 900.0 { continue }
                    let Some(sph) = rart_baker::plate_ka::specular_point(g, src, rcv) else { continue };
                    let inside = rart_core::geom::early::point_in_group_tri(&m, g, sph, 1e-3).is_some();
                    if inside && !ka_inside { continue }
                    if !inside && rart_baker::omni::distance_to_group(&m, g, sph) > margin { continue }
                    let cen = {
                        let mut acc = [0.0f64; 3]; let mut cnt = 0.0;
                        for &ti in &g.tris {
                            for p in m.tri(ti as usize) { for k in 0..3 { acc[k] += p[k] } }
                            cnt += 3.0;
                        }
                        if cnt > 0.0 { [acc[0] / cnt, acc[1] / cnt, acc[2] / cnt] } else { [0.0; 3] }
                    };
                    let to_src = sub3(src, cen);
                    if g.normal[0] * to_src[0] + g.normal[1] * to_src[1] + g.normal[2] * to_src[2] <= 0.0 {
                        continue;                                  // ① 受照面
                    }
                    let u = unit3(sub3(sph, src));
                    let d_s = norm3(sub3(sph, src));
                    let v = unit3(sub3(rcv, sph));
                    let d_r = norm3(sub3(rcv, sph));
                    if d_s < 1e-9 || d_r < 1e-9 { continue }
                    if occ.blocked_ray(src, u, 1e-9, d_s - 1e-3, None)
                        || occ.blocked_ray(sph, v, 1e-9, d_r - 1e-3, None) { continue }   // ② 遮挡
                    skip.push(gi);
                }
            }
            let mut out = rart_baker::omni::simulate_dir_order_skip(
                &m, &ab, src, rcv, fs, dur, &dir, aim, order, 0,
                plate_ka.is_none(), &skip);
            if !skip.is_empty() {
                let groups = rart_core::geom::early::plane_groups(&m, 0.5, 1e-3);
                for &gi in &skip {
                    if let Some(bands) = rart_baker::plate_ka::plate_ka_bands(
                        &m, &groups[gi], src, rcv, &ab, 343.0, fs, dur) {
                        for (b, ch) in bands.iter().enumerate() {
                            for (i, v) in ch.iter().enumerate() { out.bands[b][i] += v }
                        }
                    }
                }
                println!("Kirchhoff 面积分：{} 个有限平面组", skip.len());
            }
            out
        }
    };
    if order > 1 {
        println!("多阶镜像：阶 ≤{order}，{} 条反射，探索 {} 个候选{}",
                 ir.n_early, ir.nodes, if ir.truncated { "（⚠️ 触节点预算，结果不完整）" } else { "" });
    }
    if ir.n_diffr > 0 { println!("一阶衍射 tap：{} 条（min excess {} m）", ir.n_diffr, min_excess.unwrap_or(0.0)) }
    println!("平面组/一阶反射 {} 条，直达 {:.2} ms", ir.n_early, ir.direct_s * 1e3);
    // ── 空气吸收（自由场/板类）：与房间侧同一套 ISO 9613-1 公式
    if let Some(spec) = get("--air-iso") {
        let t: Vec<f64> = spec.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if t.len() >= 2 {
            let at = t.get(2).copied().unwrap_or(1.0);
            let v = rart_baker::rt::air_m_iso(&[125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0],
                                              t[0], t[1], at);
            rart_baker::omni::apply_air(&mut ir, &[v[0], v[1], v[2], v[3], v[4], v[5]]);
            println!("空气吸收（ISO 9613-1，T={}°C rh={}% at={}）：{}", t[0], t[1], at,
                     v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(" "));
        }
    }
    // ── 统计晚场尾（房间类场景才需要；自由场板类不要开）
    let mut ir = ir;
    if args.iter().any(|a| a == "--room-tail") {
        let start: f64 = get("--tail-start").and_then(|v| v.parse().ok()).unwrap_or(0.12);
        // `--tail-t60 a,b,c,d,e,f`：**给定**逐带 T60（变体 B：只验 C80/D50）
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
    // ── 透射：把"被板挡住的直达"补成"穿板到达"（只在材质表声明了 TL 时才可能非空）
    let mut n_tx = 0usize;
    if !tl_tab.is_empty() {
        let (tx, n_tx_) = rart_baker::omni::simulate_transmission(&m, &ab, &tl_tab, src, rcv, fs, dur, &dir, aim);
        n_tx = n_tx_;
        if n_tx > 0 {
            for (b, ch) in tx.bands.iter().enumerate() {
                for (i, v) in ch.iter().enumerate() { ir.bands[b][i] += v }
            }
            println!("透射到达：{n_tx} 条（按连通体去重，TL 逐带施加）");
        }
    }
    // 逐带 IR 直接写进 WAV（比较时按带独立算参）
    let mut chans: Vec<Vec<f32>> = Vec::new();
    for b in &ir.bands { chans.push(b.iter().map(|v| *v as f32).collect()) }
    let out_a = rart_spatial_wav(&chans, fs);
    // 参数 provenance（`AUDIT_20261214 A1`）：写 `<out>.meta.json`。
    // ⚠️ 必须在**物理结果已经确定之后**写，这样 `result` 里的 tap 数才是这一份的。
    let meta = run_meta().write_sidecar(Path::new(out), &[
        ("command", "sim-rs".into()),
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

/// **实测反解的有效吸收系数 `m_b`（1/m，125…4000 Hz）**。
///
/// 来源：BRAS CR2/CR3/CR4 三房实测 T20 反解（`m=(0.161V/T−A)/(4V)`）。
///
/// # 只保留 2–4 kHz（**留一验证**的结论，不是选择性地挑好看的）
///
/// | 留出房间 | 用另两房拟合的 `m` / 该房自身反解 |
/// |---|---|
/// | CR2 | 2 k:1.21×, 4 k:1.13×；而 500 Hz:1.91×、1 k:1.50× |
/// | CR3 | 2 k:0.81×, 4 k:0.95×；而 500 Hz:0.49×、1 k:0.60× |
/// | CR4 | 2 k:1.03×, 4 k:0.94×；而 500 Hz:1.25×、1 k:1.20× |
///
/// ⇒ **2–4 kHz 可跨房迁移（0.81–1.21），低频不可（0.49–1.91）**。
/// 低频那部分残差不是空气，而是**拟合 α 的欠账**（与房间的材质/面积误差绑在一起），
/// 所以低频**不填**——填了等于把 CR2/CR3/CR4 的材质误差混进"空气"这个物理常数里。
///
/// ⚠️ 即便 2–4 kHz 的值也比 ISO 9613-1 公式大 **4–7 倍**，它是**有效值**（含未建模吸收），
/// 不能当纯空气常数引用。
const SOLVED_AIR_M: [f64; 6] = [0.0, 0.0, 0.0, 0.0, 0.00371, 0.00937];

/// `rart-baker sim-rt <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z`
///
/// **射线追踪 → 能量直方图 → ISO 参数**（一次求解出 T20/EDT/C80/D50/Ts）。
/// 与 `sim-rs`（镜像 + 统计尾）的区别：不再需要"深阶镜像"与"Sabine 尾"，
/// 散射能量按真实碰撞在**时间上铺开**。
fn cmd_sim_rt(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    let p3 = |s: &str| -> Option<[f64; 3]> {
        let t: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (t.len() == 3).then(|| [t[0], t[1], t[2]])
    };
    let (Some(mesh), Some(mats), Some(src), Some(rcv)) =
        (args.get(1), get("--materials"), get("--src"), get("--rcv")) else {
        eprintln!("用法: rart-baker sim-rt <mesh.obj> --materials <csv> --src x,y,z --rcv x,y,z");
        eprintln!("      [--rays 200000] [--dt 0.001] [--t-max 4] [--r-det 0.5] [--seed 1234]");
        eprintln!("      [--random-incidence] [--csv out.csv] [--hist hist.csv]");
        return 2
    };
    let (Some(src), Some(rcv)) = (p3(src), p3(rcv)) else { eprintln!("❌ 坐标格式应是 x,y,z"); return 2 };

    let m = match rart_core::geom::obj::load_obj(std::path::Path::new(mesh)) {
        Ok(m) => m, Err(e) => { eprintln!("❌ 读 OBJ: {e}"); return 1 }
    };
    let mats_obj = match rart_baker::load_materials_csv_pub(std::path::Path::new(mats)) {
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
        // `--air-iso "T,rh[,at]"`：**老方法**（ISO 9613-1 公式），at 缺省 1.0=fc
        // `--air-m "m125,m250,..."` / `--air-m solved`：新方法（实测反解表，EVAL01 §36）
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
            (None, Some(_)) => match get("--air-m") {
            Some("solved") => Some(SOLVED_AIR_M),
            Some(v) => {
                let t: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if t.len() != 6 { eprintln!("❌ --air-m 需要 6 个值（125…4000 Hz）"); return 2 }
                Some([t[0], t[1], t[2], t[3], t[4], t[5]])
            }
                None => None,
            },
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
    // `--hist <csv>`：导出**已有的**逐带能量直方图（`RtResult.hist`）。
    //
    // `[用途]` 房间类场景看 T20/C80 就够，但"有开口的复杂几何"（如 BRAS RS6 的空心块）需要看
    // **能量的时间分布**，才能判断某条到达是否存在。这不是新算法——`hist` 本来就是
    // `trace()` 的输出，此前只被 `params_from_hist` 消费掉、没有落盘。
    //
    // 列：`t_ms, band0..band5`（**绝对时间** = `t_direct + k·dt`，与 RIR 的时间轴一致）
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

/// 极简 32-bit float WAV 写（多声道）。
fn rart_spatial_wav(chans: &[Vec<f32>], fs: f64) -> Vec<u8> {
    let ch = chans.len().max(1);
    let frames = chans.first().map_or(0, |c| c.len());
    let data_len = frames * ch * 4;
    let mut o = Vec::with_capacity(44 + data_len);
    o.extend_from_slice(b"RIFF"); o.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    o.extend_from_slice(b"WAVEfmt "); o.extend_from_slice(&16u32.to_le_bytes());
    o.extend_from_slice(&3u16.to_le_bytes());          // IEEE float
    o.extend_from_slice(&(ch as u16).to_le_bytes());
    o.extend_from_slice(&(fs as u32).to_le_bytes());
    o.extend_from_slice(&((fs as u32) * ch as u32 * 4).to_le_bytes());
    o.extend_from_slice(&((ch * 4) as u16).to_le_bytes());
    o.extend_from_slice(&32u16.to_le_bytes());
    o.extend_from_slice(b"data"); o.extend_from_slice(&(data_len as u32).to_le_bytes());
    for f in 0..frames { for c in 0..ch {
        let v = chans.get(c).and_then(|x| x.get(f)).copied().unwrap_or(0.0);
        o.extend_from_slice(&v.to_le_bytes());
    }}
    o
}

/// `rart-baker eval <dir-or-wav>...`：**按 ISO 3382-1 评估**（BRAS 的标准做法）。
///
/// 自动把一组 IR 当成"多个测点"，报**均值 + 空间标准差**。
fn cmd_eval(args: &[String]) -> i32 {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).map(String::as_str));
    // `--third-octave`：与 BRAS 官方 txt 的频带口径对齐（1/3 倍频程，80 Hz…16 kHz）
    let third = args.iter().any(|a| a == "--third-octave");
    // `--band-irs`：输入是 `sim-rs` 输出的**逐带 IR**（6 声道 = 125…4000 Hz），不要再滤波
    let band_irs = args.iter().any(|a| a == "--band-irs");
    let against = get("--against").map(str::to_string);
    // `--per-point-csv <path>`：逐文件逐带导出（供外部做中位数/分位数统计）
    let per_point = get("--per-point-csv").map(str::to_string);
    // 位置参数 = 路径；但 `--against <file>` 的**值**也是位置参数形态，要排除
    let mut skip_next = false;
    let paths: Vec<String> = args.iter().skip(1).filter(|a| {
        if skip_next { skip_next = false; return false }
        if *a == "--against" || *a == "--per-point-csv" { skip_next = true; return false }
        !a.starts_with("--")
    }).cloned().collect();
    if paths.is_empty() {
        eprintln!("用法: rart-baker eval <rir.wav | dir>...   （可给多个，按多测点统计）");
        return 2
    }
    // 展开目录下的 *.wav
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
        // 官方 txt 是 1/3 倍频程 ⇒ 必须用同一组中心频率与同一分数带宽
        let p = if band_irs {
            // 逐带 IR：每个声道已经是该带的信号，**不能**再滤波（会二次滤）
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

/// 与 BRAS 官方 `Evaluation_CR*.txt` 逐带对照（两行：频率、数值）。
///
/// # 判据的性质（重要）
///
/// 官方数值是**对全部实测 RIR 取平均**的 1/3 倍频程参数，与我们的实现**完全独立**
/// ⇒ 这条对照是**独立证据**，不是"拿同一个错误前提校验自己"。
fn print_against(stats: &[BandStat], path: &str) -> Result<(), String> {
    let txt = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut lines = txt.lines().filter(|l| !l.trim().is_empty());
    let freqs: Vec<f64> = lines.next().ok_or("缺频率行")?.split(',')
        .filter_map(|v| v.trim().parse().ok()).collect();
    let vals: Vec<f64> = lines.next().ok_or("缺数值行")?.split(',')
        .filter_map(|v| v.trim().parse().ok()).collect();
    if freqs.len() != vals.len() || freqs.is_empty() { return Err("两行列数不一致".into()) }
    // 从文件名判参数（官方每个参数一个文件）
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
        // ⚠️ 官方 `Evaluation_CR*_D50.txt` 是**百分比**（44.157 …），我们是 0…1 比值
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
        // `[S0-C]` 温湿度必须能传：BRAS 每个场景都有自己的实测值
        air: rart_core::phys::air::AirParams {
            temperature_c: get("--temperature").and_then(|v| v.parse().ok()).unwrap_or(20.0),
            relative_humidity_pct: get("--humidity").and_then(|v| v.parse().ok()).unwrap_or(50.0),
            pressure_kpa: 101.325,
            band_eval: match get("--air-at") {
                Some("lower") => rart_core::phys::air::BandFreqEval::LowerBoundary,
                _ => rart_core::phys::air::BandFreqEval::Center,
            },
        },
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
    println!("{:>8}{:>10}{:>10}{:>10}{:>12}", "band", "T30 模态 s", "Sabine s", "Eyring s", "偏差%");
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
    println!("M2 门禁 ② 电平口径：标准参数是 **G（相对自由场 10 m）**，见 rart-core/doc/EVAL01 §4.2");
    println!("   理由：RAC 吃同一份残差给出 +15 dB 上升倾斜，而这个派生公式给出 −7 dB 下降 ⇒ 公式错。");
    println!("   复现：`oracle/rac` 的 rac-levels <bundle>，再跑 rart-spatial 的 tests/level_probe.rs");
    let _ = worst_tilt;
    println!("用时 {:.1} s", t0.elapsed().as_secs_f64());
    // 报告落盘
    // ⚠️ `[2026-12-15 修，`PLAN22_4` 的 I2]` 这里原来是 `from_poles(...)`，
    // 而 `S1-B` 只把 `cmd_report` 改成了 `from_bundle` ⇒ **`build` 写出的
    // `report.json` 仍然丢失产物自带的 EDC `band_summary`**（退回最慢极点口径）。
    // 同一份产物经 `build` 与 `report` 两条路得到**不同口径的 T30**，正是
    // `PLAN22 §14.2`「同一份产物三个数」的复发入口。
    let rep = rart_baker::BakeReport::from_bundle(&o.bundle);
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
        None => rart_baker::BakeReport::from_bundle(&b),
    };

    println!("=== 报告（{:?}）===", rep.source);
    println!("{:>8}{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}",
             "band", "T30 s", "EDT s", "C50 dB", "C80 dB", "D50", "ts ms");
    for m in &rep.bands {
        // 缺失值打 `—`（`Option` 而不是 `NaN`，见 `report.rs` 的 I3 注释）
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
