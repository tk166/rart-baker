//! **移植自 `sabake`（老仓 2 083 行 CLI，零逻辑改动）**。
//!
//! 只有路径改名：`sacore::` → `rart_core::`（`sacore::geom` 单独改成 `rart_core::prep`，
//! 因为老的 `sacore::geom` 是几何**预处理**，而新的 `rart_core::geom` 是 `sageo` 几何前端）、
//! `sageo::` → `rart_core::sageo::`、`sabundle::` → `rart_core::bundle::`。
//!
//! ⚠️ 待办（M2）：把 `cmd_*` 拆成 `src/cli/*.rs`，判据逻辑搬进 [`crate::pipeline`]。
//! 现在保持整块移植是**故意的**：先让能力可用，再增量重构（避免一次性大改引入回归）。
//!
//! # 原文档
//!
//! `sabake` —— 空间音频离线烘焙 CLI。
//!
//! 这是 REF01 那套 Python 链路在 Rust 的对应物。**刻意只有 4 个子命令**：
//! 每个对应烘焙流水线上的一个**可单独验证**的关卡。
//!
//! ```text
//! sabake inspect  <mesh.obj>                 # 几何健康检查（法向/开放边/体积）
//! sabake repair   <mesh.obj> -o out.obj      # 去重/焊接/共面聚类
//! sabake from-raves <raves_dir> -o out.sabundle   # 导入 raves 的真实产物
//! sabake verify   <out.sabundle>             # 与 Eyring 对拍
//! ```
//!
//! # 为什么不给「一键到底」
//!
//! REF01 的教训（PLAN09）：出错时长的离线任务会浪费一小时。
//! 把流水线切成 4 个**各自有独立判据**的关卡，错在哪一步立刻可见。

use rart_core::bundle::{Bundle, Mode, Poles, Recipe, Topology};
use std::path::{Path, PathBuf};

/// 老 CLI 的入口（移植件）。返回**退出码**，不自己 `exit`——让调用方决定怎么处理。
///
/// `[为什么返回码而不是 `()`]` 老的 16 个子命令本来就靠退出码表达结果，
/// 保留它才能被脚本/CI 直接复用。
pub fn run(args: Vec<String>) -> i32 {
    if args.is_empty() {
        usage();
        return 2;
    }
    let r = match args[0].as_str() {
        "inspect" => cmd_inspect(args.get(1).map(String::as_str)),
        "repair" => cmd_repair(&args),
        "from-raves" => cmd_from_raves(&args),
        "verify" => cmd_verify(args.get(1).map(String::as_str)),
        "solve" => cmd_solve(&args),
        "modart" => cmd_modart(&args),
        "integrate" => cmd_integrate(&args),
        "art" => cmd_art(&args),
        "bake" => cmd_bake(&args),
        "t60" => cmd_t60(&args),
        "bench-lu" => cmd_bench_lu(&args),
        "cavity" => cmd_cavity(&args),
        "dedupe" => cmd_dedupe(&args),
        "fem" => cmd_fem(&args),
        "early" => cmd_early(&args),
        "latet60" => cmd_latet60(&args),
        "-h" | "--help" | "help" => { usage(); Ok(()) }
        other => Err(format!("未知子命令 {other}（用 --help 看用法）")),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("❌ {e}");
            1
        }
    }
}

fn usage() {
    eprintln!(
        "rart-baker (legacy) —— 空间音频离线烘焙\n\
         \n\
         用法:\n\
         \x20 baker-cli inspect   <mesh.obj>                 几何健康检查\n\
         \x20 baker-cli repair    <mesh.obj> -o <out.obj>    去重/焊接/共面聚类\n\
         \x20 baker-cli from-raves <raves_dir> -o <out.sabundle>  导入 raves 产物\n\
         \x20 baker-cli verify    <bundle_dir>               与 Eyring 对拍\n\
         \x20 baker-cli solve     <art_kernel.mtx> [--nev N]  用自研 ARPACK 求极点\n\
         \x20 baker-cli modart    <raves_dir> [--nev N]       完整 MoD-ART（含延迟线）并与 raves 对拍\n\
         \x20 baker-cli integrate <raves_dir> [--gpu] [--points P] [--rays R]\n\
         \x20 baker-cli art       <mesh.obj> --materials <csv> -o <out_dir>\n\
         \x20                     [--points P] [--rays R] [--sampler raves|golden]\n\
         \x20                     [--sweep-s 0,0.25,0.5,0.75,1]\n\
         \x20                                             完整自研 ART（两束射线）→ raves 格式产物\n\
         \x20 baker-cli t60       <raves_dir> --methods perron,edc [--bands 1,2] [--fs 2000]
         \x20 baker-cli bake      <raves_dir> -o <out.sabundle> [--nev N]\n\
         \x20                                             完整自研管线：ART→SSM→极点→残差→产物\n\
         \x20                                             ART 形状因子积分（可选用 GPU 并交叉验证）\n\
         \n\
         说明:\n\
         \x20 每个子命令是一个独立的关卡，各自有判据；失败时退出码非 0。"
    );
}

fn cmd_inspect(path: Option<&str>) -> rart_core::Result<()> {
    let path = path.ok_or("inspect 需要 <mesh.obj>")?;
    let mesh = load_obj(Path::new(path))?;
    let report = mesh.check_normals_inward();
    // ⚠️ 场景里有**室内独立物体**（吸声板、泡棉柱）时，全局质心判据会误判，
    // 所以同时按连通分量判一遍。以**分量判据**为准。
    let per = mesh.check_normals_inward_per_component();
    let n_comp = {
        let mut l = mesh.component_labels();
        l.sort_unstable(); l.dedup(); l.len()
    };
    println!("=== 几何健康检查：{path} ===");
    println!("  顶点 {}  三角形 {}  patch {}  连通分量 {}",
             mesh.num_vertices(), mesh.num_triangles(), mesh.num_patches(), n_comp);
    let (lo, hi) = mesh.bounds();
    println!("  包围盒 x[{:.3},{:.3}] y[{:.3},{:.3}] z[{:.3},{:.3}]",
             lo[0], hi[0], lo[1], hi[1], lo[2], hi[2]);
    println!("  表面积 {:.3} m²", mesh.surface_area());
    println!("  法向(全局质心)：朝内 {} 朝外 {} 退化 {}{}",
             report.inward, report.outward, report.degenerate,
             if n_comp > 1 { "   ← 多分量时此判据不可靠" } else { "" });
    if n_comp > 1 {
        println!("  法向(逐分量)  ：朝内 {} 朝外 {} 退化 {}   ← 以此为准",
                 per.inward, per.outward, per.degenerate);
    }
    println!("  开放边 {}  非流形边 {}  重复三角形 {}",
             rart_core::prep::repair::count_open_edges(&mesh),
             rart_core::prep::repair::count_nonmanifold_edges(&mesh),
             rart_core::prep::repair::count_duplicate_triangles(&mesh));

    // ⚠️ 法向朝外是最贵的错：ART 可见性单向，反了 T60 差 3300 倍
    if !report.is_inward() {
        println!("\n❌ **法向多数朝外** —— ART 会算出完全错误的结果（T60 可能差几千倍）");
        println!("   修法：sabake repair 会自动翻转，或手工修正网格绕序");
        return Err("法向朝外".into());
    }
    println!("\n✅ 法向朝内");
    Ok(())
}

fn cmd_repair(args: &[String]) -> rart_core::Result<()> {
    let input = args.get(1).ok_or("repair 需要 <mesh.obj>")?;
    let out = arg_value(args, "-o").ok_or("repair 需要 -o <out.obj>")?;
    let mut mesh = load_obj(Path::new(input))?;
    let before = mesh.num_triangles();
    let rep = rart_core::prep::repair::repair(&mut mesh, rart_core::prep::repair::DEFAULT_WELD_TOLERANCE)?;
    println!("=== 修复：{input} ===");
    println!("  三角形 {before} → {}", rep.triangles_after);
    println!("  合并顶点 {}  重复三角形 {}  去掉退化 {}",
             rep.merged_vertices, rep.duplicate_triangles, rep.removed_degenerate);
    println!("  修复后开放边 {}  非流形边 {}", rep.open_edges, rep.nonmanifold_edges);

    // 共面聚类（ART 要求同一 patch 共面，raves 会断言这件事）
    let np = rart_core::prep::repair::cluster_coplanar(&mut mesh, 1e-3, 1e-3);
    println!("  共面聚类后 patch 数：{np}");

    write_obj(Path::new(out), &mesh)?;
    println!("✅ 已写出 {out}");
    Ok(())
}

/// 从 raves 的目录格式导入，产出 `.sabundle`。
///
/// # 读什么
///
/// - `mesh.obj`（`mtllib mesh.mtl` 开头，`Patch_N_Mat_X` 命名）
/// - `materials.csv`（第一行 `Frequencies,...`，每材质两行：α 与 s）
/// - `MoD-ART.csv`（每 3 行一组：`band,T60` / `V_hat` / `W_hat`）
/// - `path_indexing.mtx` + `path_lengths.csv`
///
/// # ⚠️ 两个必须处理的差异（否则运行时输出恒为零）
///
/// 1. raves 的 `path_indexing` 是 **patch×patch**，编号 **1 起**，`0` = 无效
///    → 转成 **0 起**，`-1` = 无效
/// 2. 但 **`-1` 会让 RAC 输出恒为零**（RAC 的射线会命中同平面相邻三角形，
///    而这些对在 raves 里是不可见的）⇒ 重定向到路径 0
fn cmd_from_raves(args: &[String]) -> rart_core::Result<()> {
    let src = args.get(1).ok_or("from-raves 需要 <raves_dir>")?;
    let out = arg_value(args, "-o").ok_or("from-raves 需要 -o <out.sabundle>")?;
    let src = Path::new(src);

    println!("=== 导入 raves 产物：{} ===", src.display());

    // 1. 几何
    let mesh = load_raves_obj(&src.join("mesh.obj"))?;
    println!("  几何：{} 顶点  {} 三角形  {} patch",
             mesh.num_vertices(), mesh.num_triangles(), mesh.num_patches());

    // 2. 材质
    let materials = load_raves_materials(&src.join("materials.csv"))?;
    println!("  材质：{} 种  {} 频段",
             materials.materials.len(), materials.band_centers_hz.len());

    // 3. 模态
    let (modes, modes_per_band) = load_raves_modart(&src.join("MoD-ART.csv"))?;
    let npaths = modes.first().map_or(0, |m| m.left.len());
    println!("  模态：{} 个（每频段 {:?}）  路径数 {}",
             modes.len(), modes_per_band, npaths);

    // 4. 路径表（patch×patch）
    let (table, n_neg) = load_raves_path_table(&src.join("path_indexing.mtx"), npaths)?;
    // 无效对拿到了追加槽位 ⇒ 模态向量要同步扩展（内存里改）
    let mut modes = modes;
    extend_modes(&mut modes, table.num_slots - npaths);
    println!(
        "  路径表：{} 对，其中 {} 个无效 → 分配了 {} 个独立槽位（共 {} 槽）",
        table.pairs.len(), n_neg, table.planar_slots, table.num_slots
    );

    // 5. 组装
    let topo = Topology {
        open_edges: rart_core::prep::repair::count_open_edges(&mesh),
        nonmanifold_edges: rart_core::prep::repair::count_nonmanifold_edges(&mesh),
        degenerate_triangles: 0,
        surface_m2: mesh.surface_area(),
        volume_m3: 0.0,
        normals_inward: mesh.check_normals_inward().is_inward(),
        mean_absorption: vec![],
    };
    let mut recipe = Recipe::default();
    recipe.num_patches = Some(mesh.num_patches());
    recipe.num_triangles = Some(mesh.num_triangles());
    recipe.num_paths = Some(npaths);
    recipe.band_centers_hz = materials.band_centers_hz.clone();

    let bundle = Bundle {
        manifest: rart_core::bundle::Manifest {
            version: rart_core::bundle::FORMAT_VERSION,
            created_at: now_iso8601(),
            generator: format!("sabake {}", env!("CARGO_PKG_VERSION")),
            files: Default::default(),
            recipe,
        },
        geometry: mesh.to_bundle_geometry(),
        materials,
        poles: Poles { modes, modes_per_band, band_summary: Vec::new(), paths: Some(table) },
        kernels: None,
        topology: topo,
    };
    bundle.write(out)?;
    println!("✅ 已写出 {out}");
    Ok(())
}

fn cmd_verify(path: Option<&str>) -> rart_core::Result<()> {
    let path = path.ok_or("verify 需要 <bundle_dir>")?;
    let b = Bundle::read(path)?;
    println!("=== 校验：{path} ===");
    println!("  格式版本 {}", b.manifest.version);
    println!("  几何 {} 三角形  {} patch", b.geometry.num_triangles(), b.geometry.num_patches());
    println!("  模态 {} 个", b.poles.modes.len());

    let check = rart_core::verify::EyringCheck::default();
    let rpm = &b.manifest.recipe;
    let (v, s) = match (rpm.volume_m3, rpm.surface_m2) {
        (Some(v), Some(s)) if s > 0.0 && v > 0.0 => (v, s),
        _ => {
            println!("\n⚠️ 产物里没有可靠的 volume/surface（recipe 缺失）⇒ 跳过 Eyring 对拍");
            return Ok(());
        }
    };

    // 每频段取最长 T60（主模态）
    let mut by_band: std::collections::BTreeMap<u32, f64> = Default::default();
    for m in &b.poles.modes {
        let e = by_band.entry(m.band).or_insert(0.0);
        if m.t60 > *e { *e = m.t60 }
    }
    let bands: Vec<f64> = by_band.keys().map(|&b| b as f64).collect();
    let t60s: Vec<f64> = by_band.values().copied().collect();
    let alpha: Vec<f64> = bands.iter().map(|_| 0.05).collect();
    let errs = check.run(&bands, &alpha, &alpha, v, s, &t60s)?;
    println!();
    let mut all_pass = true;
    for e in &errs {
        println!("  {}", e.summary());
        all_pass &= e.pass;
    }
    if !all_pass {
        return Err("有频段未通过 Eyring 判据".into());
    }
    println!("\n✅ 全部通过");
    Ok(())
}

// ─────────────────────────────────────────────────────────────
// 辅助
// ─────────────────────────────────────────────────────────────

fn arg_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn now_iso8601() -> String {
    // 不引 chrono：只用秒级精度，够 manifest 用
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")  // 简化：Unix 秒。若需要 ISO，接入 chrono 时替换
}

fn load_obj(path: &Path) -> rart_core::Result<rart_core::Mesh> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut mesh = rart_core::Mesh::default();
    let mut cur_patch = 0u32;
    let mut patch_names: std::collections::HashMap<String, u32> = Default::default();
    for line in txt.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() { continue }
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                for _ in 0..3 {
                    let c: f32 = it.next().ok_or("顶点坐标不足 3 个")?
                        .parse().map_err(|e| format!("顶点解析失败: {e}"))?;
                    mesh.vertices.push(c);
                }
            }
            Some("usemtl") => {
                let name = it.next().unwrap_or("default").to_string();
                let next = patch_names.len() as u32;
                cur_patch = *patch_names.entry(name).or_insert(next);
            }
            Some("f") => {
                let idx: Vec<u32> = it.filter_map(|t| t.split('/').next())
                    .filter_map(|s| s.parse::<i64>().ok())
                    .map(|i| if i < 0 { 0 } else { (i - 1) as u32 })
                    .collect();
                // 三角化扇形
                // 普通 OBJ 的材质由调用方另行指定（不是 `Patch_N_Mat_X` 格式）⇒ 这里填 0
                for k in 1..idx.len().saturating_sub(1) {
                    mesh.triangles.extend([idx[0], idx[k], idx[k + 1]]);
                    mesh.patch_ids.push(cur_patch);
                    mesh.material_ids.push(0);
                }
            }
            _ => {}
        }
    }
    mesh.validate()?;
    Ok(mesh)
}

/// 给预检用的入口（只是把私有解析器暴露出来，不做任何额外处理）。
pub fn load_mesh_for_preflight(path: &Path) -> rart_core::Result<rart_core::Mesh> {
    load_raves_obj(path)
}

fn load_raves_obj(path: &Path) -> rart_core::Result<rart_core::Mesh> {
    load_raves_obj_inner(path, None)
}

/// `materials = Some(..)` ⇒ 材质下标按 CSV 键序；`None` ⇒ 退回"OBJ 出现名排序"（仅 preflight）。
fn load_raves_obj_inner(
    path: &Path, materials: Option<&rart_core::bundle::Materials>,
) -> rart_core::Result<rart_core::Mesh> {
    // raves 的 OBJ 与普通 OBJ 的差别：`usemtl Patch_N_Mat_X`
    // ⇒ patch id 从名字里取，不从出现顺序取
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut mesh = rart_core::Mesh::default();
    let mut cur_patch = 0u32;
    // ⚠️⚠️ `cur_mat` 必须真的用上：原来这里 `mesh.material_ids.push(0)` **恒为 0**，
    // 于是 `patch_materials_from_mesh` 给每个 patch 都返回 0（= plaster），
    // 所有 patch 都用 plaster 的 α/s ⇒ 与 raves 的 wood/concrete 不符。
    //
    // `[实测]` 从 raves 的 band 核逐列反解系数，得到
    //   patch 0-1  wood(α=0.15) / patch 2-5  plaster(α=0.02) /
    //   patch 6-9  concrete(α=0.01) / patch 10-11 wood
    // 而按 `push(0)` 的话 12 个 patch 全是 plaster ⇒ 少数行整体差 1.5~2.0 倍
    // （正是两个材质 s 相差 2 倍的地方），端到端 T60 差 35~38%。
    let mut cur_mat = 0u32;
    let mut names: std::collections::BTreeMap<String, u32> = Default::default();
    let mut mat_names: std::collections::BTreeMap<String, u32> = Default::default();
    for line in txt.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() { continue }
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => for _ in 0..3 {
                let c: f32 = it.next().ok_or("顶点坐标不足")?
                    .parse().map_err(|e| format!("顶点解析失败: {e}"))?;
                mesh.vertices.push(c);
            },
            Some("usemtl") => {
                let raw = it.next().unwrap_or("Patch_1_Mat_default");
                // 形如 Patch_<n>_Mat_<material>
                let parts: Vec<&str> = raw.split("_Mat_").collect();
                let mat = parts.get(1).copied().unwrap_or("default").to_string();
                // ⚠️⚠️ 材质下标必须与 `rart_core::bundle::Materials.materials` 的键序一致，
                // 而那是 **`BTreeMap`（字典序）**，不是出现顺序！
                //
                // `[实测]` 我原来用出现顺序 ⇒ wood=0/plaster=1/concrete=2，
                // 而 BTreeMap 是 concrete=0/plaster=1/wood=2 ⇒ **完全错配**，
                // 每个 patch 都拿到了错的 α/s（端到端 T60 差 35~38%）。
                //
                // 解法：先记名字，读完整个文件后按字典序排序再赋下标（见下面的 remap）。
                let nextm = mat_names.len() as u32;
                cur_mat = *mat_names.entry(mat).or_insert(nextm);
                // 先算 next id，再插（避免闭包里再借 names）
                let next = names.len() as u32;
                cur_patch = *names.entry(raw.to_string()).or_insert(next);
            }
            Some("f") => {
                let idx: Vec<u32> = it.filter_map(|t| t.split('/').next())
                    .filter_map(|s| s.parse::<u32>().ok())
                    .map(|i| i.saturating_sub(1))
                    .collect();
                for k in 1..idx.len().saturating_sub(1) {
                    mesh.triangles.extend([idx[0], idx[k], idx[k + 1]]);
                    mesh.patch_ids.push(cur_patch);
                    mesh.material_ids.push(cur_mat);
                }
            }
            _ => {}
        }
    }
    // ── 把「出现序」的 material_id 重映射成「**CSV 键序**」──
    //
    // ⚠️⚠️ `[S0-B / REV-F4]` 旧实现按"**本 OBJ 出现过的材质名**"排序（`mat_names.keys()`），
    // 而 ART 积分按 **`materials.csv` 全表**的 BTreeMap 键序取 α/s。
    // 两者只在"CSV 恰好只含 OBJ 用到的材质"时一致；用公共建材库时**全部静默错配**。
    // 现在优先按传入的 `materials` 定序（缺材质报错）；没有 `materials` 时退回旧序
    // （只用于 preflight 这类不碰 α/s 的场景）。
    let names_in_occ: Vec<String> = (0..mat_names.len())
        .map(|i| mat_names.iter().find(|(_, &v)| v == i as u32).map(|(k, _)| k.clone())
            .unwrap_or_default())
        .collect();
    match materials {
        Some(mats) => {
            let remap = rart_core::art::kernel::material_ids_in_csv_order(&names_in_occ, mats)
                .map_err(|e| format!("材质映射失败（{}）：{e}", path.display()))?;
            for mid in mesh.material_ids.iter_mut() { *mid = remap[*mid as usize] }
        }
        None => {
            let mut sorted: Vec<&String> = mat_names.keys().collect();
            sorted.sort();
            let rank: std::collections::BTreeMap<&String, u32> =
                sorted.iter().enumerate().map(|(i, n)| (*n, i as u32)).collect();
            for mid in mesh.material_ids.iter_mut() {
                *mid = rank[&names_in_occ[*mid as usize]]
            }
        }
    }
    mesh.validate()?;
    Ok(mesh)
}

/// 同 [`load_raves_obj`]，但**按给定的 `materials` 定序**（生产路径必须用这个）。
///
/// 缺材质时返回 `Err`，而不是把该面静默当成 α=0。
pub fn load_raves_obj_bound(
    path: &Path, materials: &rart_core::bundle::Materials,
) -> rart_core::Result<rart_core::Mesh> {
    load_raves_obj_inner(path, Some(materials))
}

fn load_raves_materials(path: &Path) -> rart_core::Result<rart_core::bundle::Materials> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut lines = txt.lines().filter(|l| !l.trim().is_empty());
    let head = lines.next().ok_or("materials.csv 为空")?;
    let mut it = head.split(',');
    let key = it.next().unwrap_or("").trim();
    if key != "Frequencies" {
        return Err(format!("materials.csv 第一行必须以 Frequencies 开头，实际 {key:?}"));
    }
    let bands: Vec<f64> = it.filter_map(|s| s.trim().parse().ok()).collect();

    let mut materials: std::collections::BTreeMap<String, rart_core::bundle::Material> = Default::default();
    let mut expecting_scatter: std::collections::HashSet<String> = Default::default();
    for line in lines {
        let mut it = line.split(',');
        let name = it.next().unwrap_or("").trim().to_string();
        let coeffs: Vec<f64> = it.filter_map(|s| s.trim().parse().ok()).collect();
        let full = if coeffs.len() == 1 {
            vec![coeffs[0]; bands.len()]
        } else if coeffs.len() == bands.len() {
            coeffs
        } else {
            return Err(format!("材质 {name} 的系数个数 {} 既不等于 1 也不等于频段数 {}",
                               coeffs.len(), bands.len()));
        };
        if !materials.contains_key(&name) {
            expecting_scatter.insert(name.clone());
            materials.insert(name, rart_core::bundle::Material { absorption: full, scattering: vec![], transmission_loss: vec![] });
        } else if expecting_scatter.remove(&name) {
            if let Some(m) = materials.get_mut(&name) { m.scattering = full; }
        } else {
            return Err(format!("材质 {name} 出现超过两次（应各一次 α 与 s）"));
        }
    }
    if !expecting_scatter.is_empty() {
        return Err(format!("这些材质只有 α 没有 s：{expecting_scatter:?}"));
    }
    let m = rart_core::bundle::Materials { band_centers_hz: bands, materials };
    m.validate()?;
    Ok(m)
}

fn load_raves_modart(path: &Path) -> rart_core::Result<(Vec<Mode>, std::collections::BTreeMap<u32, usize>)> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let rows: Vec<&str> = txt.lines().filter(|l| !l.trim().is_empty()).collect();
    if rows.len() % 3 != 0 {
        return Err(format!("MoD-ART.csv 行数 {} 不是 3 的倍数", rows.len()));
    }
    let mut modes = Vec::new();
    let mut per_band: std::collections::BTreeMap<u32, usize> = Default::default();
    for chunk in rows.chunks(3) {
        let mut h = chunk[0].split(',');
        let band: u32 = h.next().unwrap_or("0").trim().parse()
            .map_err(|e| format!("频段号解析失败: {e}"))?;
        let t60: f64 = h.next().unwrap_or("0").trim().parse()
            .map_err(|e| format!("T60 解析失败: {e}"))?;
        let left: Vec<f64> = chunk[2].split(',').filter_map(|s| s.trim().parse().ok()).collect();
        let right: Vec<f64> = chunk[1].split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if left.len() != right.len() {
            return Err(format!("band {band} 的 V_hat({}) 与 W_hat({}) 长度不等",
                               right.len(), left.len()));
        }
        *per_band.entry(band).or_insert(0) += 1;
        modes.push(Mode { band, t60, left, right });
    }
    Ok((modes, per_band))
}

/// 读 raves 的 `path_indexing.mtx` 并构造**路径表**。
///
/// # raves 的约定（原文注释 `compute_ART.py:470-475`）
///
/// > the indices in this matrix start from **1** and go up to num_visible_paths.
/// > **0 elements** in this matrix denote invalid paths.
///
/// # 为什么不能直接 `0 → -1`
///
/// `[实测]` 只要 `indexing` 里出现**一个** `-1`，RAC 的输出就**恒为零**
/// （一轮都出不来，且 `RACProcessOutput` 照样返回 true）。实测：
///
/// | 做法 | 输出峰值 |
/// |---|---|
/// | 无效对 → `-1` | **0.000e0** |
/// | 无效对 → 路径 0（硬塞） | 4.259e-2 |
///
/// 而无效对**恰好是 RAC 射线必然大量命中的那一类**
/// （同平面相邻三角形：射线穿过一块后立刻打到同一平面的另一块）
/// ⇒ 两部分冲突：既不能丢，也不能混进别的传播模式。
///
/// # 解法
///
/// 给无效对分配**追加的独立槽位**，每个无效对一条（`planar_slots`）。
/// 模态特征向量同步扩展这些槽位（取该模态已有分量的均值，不引入新能量）。
///
/// `[待验]` 这些槽位的特征向量「取均值」是近似：严格做法应该由 ART
/// 对同平面耦合单独求残差。当前实现保证**能量不丢、量级正确**，
/// 但不保证同平面散射的时频细节正确。
fn load_raves_path_table(
    path: &Path,
    num_paths: usize,
) -> rart_core::Result<(rart_core::bundle::PathTable, usize)> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut lines = txt.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('%'));
    let dims = lines.next().ok_or("path_indexing.mtx 缺维度行")?;
    let d: Vec<usize> = dims.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    if d.len() < 2 { return Err("path_indexing.mtx 维度行格式不对".into()) }
    let (rows, cols) = (d[0], d[1]);

    let mut raw = vec![0i32; rows * cols];
    for line in lines {
        let v: Vec<i64> = line.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        if v.len() < 3 { continue }
        let (i, j, val) = ((v[0] - 1) as usize, (v[1] - 1) as usize, v[2]);
        if i < rows && j < cols { raw[i * cols + j] = val as i32 }
    }

    // raves：1 起，0 = 无效
    let mut invalid = vec![false; raw.len()];
    let mut n_invalid = 0usize;
    for (k, v) in raw.iter().enumerate() {
        if *v <= 0 || *v as usize > num_paths {
            invalid[k] = true;
            n_invalid += 1;
        }
    }

    // 给每个无效对分配一个追加的独立槽位
    let mut next_slot = num_paths;
    let mut pairs = vec![None; raw.len()];
    for k in 0..raw.len() {
        if invalid[k] {
            pairs[k] = Some(next_slot as u32);
            next_slot += 1;
        } else {
            pairs[k] = Some(raw[k] as u32 - 1); // 1 起 → 0 起
        }
    }

    let extra = next_slot - num_paths;

    let num_valid_pairs = pairs.iter().flatten().count();
    let table = rart_core::bundle::PathTable {
        pairs,
        num_slots: next_slot,
        num_valid_pairs,
        planar_slots: extra,
    };
    Ok((table, n_invalid))
}

/// 给每个模态的特征向量尾部追加 `extra` 个分量（**纯内存，不碰源文件**）。
///
/// 追加值 = 该模态已有分量的**均值**。理由见 [`load_raves_path_table`]。
///
/// ⚠️ 绝不能就地改 raves 源目录里的 `MoD-ART.csv` —— 那属于用户的原始产物。
fn extend_modes(modes: &mut [Mode], extra: usize) {
    if extra == 0 { return }
    for m in modes.iter_mut() {
        let ml = if m.left.is_empty() { 0.0 } else { m.left.iter().sum::<f64>() / m.left.len() as f64 };
        let mr = if m.right.is_empty() { 0.0 } else { m.right.iter().sum::<f64>() / m.right.len() as f64 };
        m.left.extend(std::iter::repeat(ml).take(extra));
        m.right.extend(std::iter::repeat(mr).take(extra));
    }
}

/// 用**自研 ARPACK 求解器**从 ART kernel 求极点。
///
/// # 这个子命令的目的
///
/// 它是「求解器接对了没有」的**手动关卡**：拿 raves 的 `ART_kernel_band_*.mtx`
/// 直接求极点，然后与 `DenseSolver`（LAPACK）对照。
/// 两者不一致就说明 ARPACK 的反向通信写错了。
///
/// # 时间单位（最容易错的一处）
///
/// `A` 每前进一步是**一次反射**，不是 `1/fs` 秒。要换成秒必须除以平均反射间隔：
///
/// ```text
/// mean_free_path = 4V/S        （Sabine 的平均自由程）
/// step_seconds   = mean_free_path / c
/// ```
///
/// 用 `echogram_sample_rate`（raves 的 5000 Hz）去算 `A` 的极点会差几十倍。
fn cmd_solve(args: &[String]) -> rart_core::Result<()> {
    let path = args.get(1).ok_or("solve 需要 <art_kernel.mtx>")?;
    let nev: usize = arg_value(args, "--nev")
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let volume: f64 = arg_value(args, "--volume")
        .and_then(|v| v.parse().ok())
        .unwrap_or(144.0);
    let surface: f64 = arg_value(args, "--surface")
        .and_then(|v| v.parse().ok())
        .unwrap_or(180.0);

    let ssm = read_mtx(Path::new(path))?;
    println!("=== 求极点：{path} ===");
    println!("  矩阵 {}×{}，nnz = {}", ssm.rows, ssm.cols, ssm.nnz());

    // 时间单位：平均反射间隔
    let mean_free_path = 4.0 * volume / surface;
    let step_s = mean_free_path / rart_core::phys::analytic::SPEED_OF_SOUND;
    let energy_fs = 1.0 / step_s;
    println!("  平均自由程 {mean_free_path:.2} m ⇒ 每步 {:.2} ms（energy_fs = {energy_fs:.1} Hz）",
             step_s * 1000.0);

    let t0 = std::time::Instant::now();
    let arp = rart_core::modart::arpack::ArpackSolver::default();
    let a = rart_core::modart::PoleSolver::solve(&arp, &ssm, nev, 1.0)?;
    println!("  ARPACK：{} 个极点，耗时 {:?}", a.right.len(), t0.elapsed());

    // 对照 LAPACK（小问题才做）
    if ssm.rows <= 400 {
        let t1 = std::time::Instant::now();
        let d = rart_core::modart::PoleSolver::solve(
            &rart_core::modart::dense::DenseSolver::default(), &ssm, ssm.rows - 1, 1.0)?;
        println!("  LAPACK：{} 个极点，耗时 {:?}", d.right.len(), t1.elapsed());

        let mut av: Vec<f64> = a.right.iter().map(|(l, _)| l.re).filter(|v| *v > 0.0).collect();
        let mut dv: Vec<f64> = d.right.iter().map(|(l, _)| l.re).filter(|v| *v > 0.0).collect();
        av.sort_by(|x, y| y.total_cmp(&x));
        dv.sort_by(|x, y| y.total_cmp(&x));

        println!();
        println!("  {:>4} {:>14} {:>14} {:>10} {:>10}", "#", "ARPACK λ", "LAPACK λ", "|Δ|", "T60 (s)");
        let mut all_ok = true;
        for i in 0..av.len().min(dv.len()) {
            let diff = (av[i] - dv[i]).abs();
            let t60 = -6.0 * 10f64.ln() / (energy_fs * av[i].ln());
            let ok = diff < 1e-4;
            all_ok &= ok;
            println!("  {:>4} {:>14.10} {:>14.10} {:>10.2e} {:>10.3}  {}",
                     i, av[i], dv[i], diff, t60, if ok { "✅" } else { "❌" });
        }
        if !all_ok {
            return Err("ARPACK 与 LAPACK 的极点不一致".into());
        }
        println!("\n✅ 两套求解器一致");
    } else {
        println!("  （矩阵 > 400 阶，跳过 LAPACK 对照）");
    }

    println!();
    println!("  {:>4} {:>14} {:>10}", "#", "λ", "T60 (s)");
    for (i, (lam, _)) in a.right.iter().enumerate() {
        let t60 = -6.0 * 10f64.ln() / (energy_fs * lam.re.ln());
        println!("  {:>4} {:>14.10} {:>10.3}", i, lam.re, t60);
    }
    Ok(())
}

/// **完整 MoD-ART**：`ART kernel + 延迟线 → 状态转移矩阵 → 极点 → T60`，
/// 并与 raves 的 `MoD-ART.csv` **逐值对拍**。
///
/// # 这是"求解器完全接对了吗"的最终关卡
///
/// 与 `solve` 的区别：`solve` 只对 `A` 求极点（`N` 阶），
/// 本命令先按 raves 的做法把传播延迟展开成延迟线（`M = Σm_i` 阶）。
/// `[实测]` 本 fixture：`N=120` → `M=7234`，是 **60 倍**的规模差。
///
/// 只有走这条路，T60 才能与 raves 的 `MoD-ART.csv` 对上（实测吻合到 1e-6）。
fn cmd_modart(args: &[String]) -> rart_core::Result<()> {
    let dir = args.get(1).ok_or("modart 需要 <raves_dir>")?;
    let dir = Path::new(dir);
    let nev: usize = arg_value(args, "--nev").and_then(|v| v.parse().ok()).unwrap_or(6);
    let fs: f64 = arg_value(args, "--fs").and_then(|v| v.parse().ok()).unwrap_or(5000.0);

    println!("=== MoD-ART（含延迟线）：{} ===", dir.display());

    let delays_f = read_csv_floats(&dir.join("path_delays.csv"))?;
    println!("  路径数 {}", delays_f.len());

    // 整数延迟（raves 用 truncate：`(fs * delay).astype(int)`）
    let short_mode = match arg_value(args, "--short-delay").as_deref() {
        Some("clamp") => rart_core::modart::ssm::ShortDelay::Clamp,
        Some("drop") => rart_core::modart::ssm::ShortDelay::Drop,
        _ => rart_core::modart::ssm::ShortDelay::Error,
    };
    // PLT14-B：停止策略。`--no-t60-stop` = 旧行为（必须凑够 nev 个正实极点）。
    let num_thresh: Option<usize> = arg_value(args, "--num-thresh").and_then(|v| v.parse().ok());
    let t60_thresh: Option<f64> = if args.iter().any(|a| a == "--no-t60-stop") {
        None
    } else {
        Some(arg_value(args, "--t60-thresh").and_then(|v| v.parse().ok()).unwrap_or(0.5))
    };
    println!("  极点停止策略：num_thresh={num_thresh:?} t60_thresh={t60_thresh:?}{}",
             if t60_thresh.is_none() { "（旧行为：必须凑够 nev 个）" } else { "" });
    let (delays, short_touched) = rart_core::modart::ssm::integer_delays_with(&delays_f, fs, short_mode)?;
    if short_touched > 0 {
        println!("  ⚠️ 延迟不足 3 个采样的路径 {short_touched} 条（{short_mode:?} 处理）");
    }
    println!("  echogram fs {fs:.0} Hz ⇒ 整数延迟 {}..{}，Σm = {}",
             delays.iter().min().unwrap(), delays.iter().max().unwrap(),
             delays.iter().sum::<u32>());

    // raves 的参考 T60（按频段分组）。**可选** —— 自研 ART 的产物没有这个文件。
    let ref_by_band = if dir.join("MoD-ART.csv").exists() {
        read_modart_t60(&dir.join("MoD-ART.csv"))?
    } else {
        println!("  ℹ️ 没有 MoD-ART.csv（自研 ART 的产物）⇒ 只算不比对");
        Default::default()
    };
    if ref_by_band.is_empty() && dir.join("MoD-ART.csv").exists() {
        println!("  ⚠️ MoD-ART.csv 为空 ⇒ 只打印我方结果，不对拍");
    }

    // `[S1-B / REV-F4]` **与 `bake` 共用同一个求解步骤**。
    let materials = load_raves_materials(&dir.join("materials.csv"))?;
    let etendues = read_csv_floats(&dir.join("path_etendues.csv"))?;
    let n_paths = delays.len();
    let recipe = ModartRecipe {
        fs, nev, short_delay: format!("{short_mode:?}"),
        t60_thresh, num_thresh, lu: format!("{:?}", parse_lu(args)?),
        sigma: arg_value(args, "--sigma").and_then(|v| v.parse().ok()).unwrap_or(1.0),
        stop_on_stagnation: args.iter().any(|a| a == "--stop-on-stagnation"),
        n_paths, delay_sum: delays.iter().map(|&d| d as u64).sum(),
        kernels: kernel_fingerprints(dir)?,
    };
    let (modes, band_summary) = match ModartCache::load(&dir.join(MODART_CACHE), &recipe)? {
        Some(c) => {
            println!("  ♻️ 复用已有结果（{} 个模态，ARPACK 不重跑）", c.modes.len());
            (c.modes, c.band_summary)
        }
        None => {
            let (m, bs) = solve_poles_edc(SolveCtx {
                dir, fs, nev, t60_thresh, num_thresh, sigma: recipe.sigma,
                stop_on_stagnation: recipe.stop_on_stagnation,
                lu_backend: parse_lu(args)?,
                materials: &materials, delays: &delays, etendues: &etendues, n_paths,
            })?;
            ModartCache { recipe: recipe.clone(), modes: m.clone(), band_summary: bs.clone() }
                .save(&dir.join(MODART_CACHE))?;
            (m, bs)
        }
    };

    // 与 raves 的 MoD-ART.csv 对拍（按其 band 分组、降序）
    let mut all_pass = true;
    for (band, refs) in ref_by_band.iter() {
        let mut t60: Vec<f64> = modes.iter().filter(|m| m.band as usize == *band)
            .map(|m| m.t60).collect();
        t60.sort_by(|a, b| b.total_cmp(&a));
        let n = t60.len().min(refs.len());
        let mut worst = 0.0f64;
        for i in 0..n { worst = worst.max((t60[i] - refs[i]).abs() / refs[i]); }
        let ok = worst < 0.02;
        all_pass &= ok;
        println!("  频段 {band}：与前 {n} 个 raves 模态的最大相对误差 {:.4}%  {}",
                 worst * 100.0, if ok { "✅" } else { "❌" });
        if n <= 8 {
            for i in 0..n {
                println!("        #{i}  我方 {:.6}  raves {:.6}", t60[i], refs[i]);
            }
        }
    }
    let _ = &band_summary; // 已随缓存落盘，供 `bake` 复用
    if ref_by_band.is_empty() {
        return Ok(());
    }
    if !all_pass {
        return Err("有频段的 T60 与 raves 偏差 ≥ 2%".into());
    }
    println!("\n✅ 全部频段与 raves 的 MoD-ART.csv 吻合（< 2%）");
    Ok(())
}

fn read_csv_floats(p: &Path) -> rart_core::Result<Vec<f64>> {
    let txt = std::fs::read_to_string(p)
        .map_err(|e| format!("读 {} 失败: {e}", p.display()))?;
    Ok(txt.split(|c: char| c == ',' || c == '\n')
        .filter_map(|s| s.trim().parse().ok()).collect())
}

/// 读 raves 的 `MoD-ART.csv`：每 3 行一组（`band,T60` / V_hat / W_hat），
/// 按频段收集 T60 并**降序**排列。
fn read_modart_t60(p: &Path) -> rart_core::Result<std::collections::BTreeMap<usize, Vec<f64>>> {
    let txt = std::fs::read_to_string(p)
        .map_err(|e| format!("读 {} 失败: {e}", p.display()))?;
    let rows: Vec<&str> = txt.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out: std::collections::BTreeMap<usize, Vec<f64>> = Default::default();
    for chunk in rows.chunks(3) {
        if chunk.len() < 3 { continue }
        let mut it = chunk[0].split(',');
        let band: usize = it.next().unwrap_or("0").trim().parse().unwrap_or(0);
        let t60: f64 = it.next().unwrap_or("0").trim().parse().unwrap_or(0.0);
        out.entry(band).or_default().push(t60);
    }
    for v in out.values_mut() {
        v.sort_by(|a, b| b.total_cmp(&a));
    }
    Ok(out)
}


// ═══════════════════════════════════════════════════════════════════════════
/// 三位小数，NaN 打 `—`。
///
/// `[为什么需要]` `{:.3f}` 只能用在 `println!` 的隐式格式化里；`{}` + 已格式化的字符串
/// 必须自己转。直接用 `{:.3f}` 配 `{}` 会报 `unknown format trait `f``。
fn fmt3(x: f64) -> String {
    if x.is_finite() { format!("{:.3}", x) } else { "—".into() }
}

// `[S1-B]` 单一模态分解步骤（`modart` 与 `bake` 共用，消除 `REV-F4` 双跑）
// ═══════════════════════════════════════════════════════════════════════════

const MODART_CACHE: &str = "modart_cache.json";

/// **内容指纹**：输入变了就必须重算，所以不能只看文件名/时间。
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug, Clone)]
struct ModartRecipe {
    fs: f64,
    nev: usize,
    short_delay: String,
    t60_thresh: Option<f64>,
    num_thresh: Option<usize>,
    lu: String,
    sigma: f64,
    stop_on_stagnation: bool,
    n_paths: usize,
    delay_sum: u64,
    /// 每个 kernel 的 (文件名, 字节数, mtime 秒)
    kernels: Vec<(String, u64, u64)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ModartCache {
    recipe: ModartRecipe,
    modes: Vec<rart_core::bundle::Mode>,
    #[serde(default)]
    band_summary: Vec<rart_core::bundle::BandSummary>,
}

impl ModartCache {
    /// 读取并在指纹匹配时返回；**不匹配或读失败都返回 `None`**（→ 重算，不算错）。
    fn load(p: &std::path::Path, want: &ModartRecipe) -> rart_core::Result<Option<Self>> {
        let Ok(txt) = std::fs::read_to_string(p) else { return Ok(None) };
        match serde_json::from_str::<Self>(&txt) {
            Ok(c) if &c.recipe == want && !c.modes.is_empty() => Ok(Some(c)),
            Ok(c) => {
                println!("  ℹ️ 缓存指纹不匹配 ⇒ 重算（旧 fs={} nev={}，新 fs={} nev={}）",
                         c.recipe.fs, c.recipe.nev, want.fs, want.nev);
                Ok(None)
            }
            Err(e) => { println!("  ⚠️ 缓存无法解析（{e}）⇒ 重算"); Ok(None) }
        }
    }
    fn save(&self, p: &std::path::Path) -> rart_core::Result<()> {
        let txt = serde_json::to_string(self).map_err(|e| format!("序列化缓存: {e}"))?;
        std::fs::write(p, txt).map_err(|e| format!("写 {}: {e}", p.display()))?;
        Ok(())
    }
}

/// 列出 `ART_kernel_band_*.mtx` 的指纹（按 band 升序）。
fn kernel_fingerprints(dir: &std::path::Path) -> rart_core::Result<Vec<(String, u64, u64)>> {
    let mut out = Vec::new();
    let mut band = 1usize;
    while dir.join(format!("ART_kernel_band_{band}.mtx")).exists() {
        let name = format!("ART_kernel_band_{band}.mtx");
        let p = dir.join(&name);
        let md = std::fs::metadata(&p).map_err(|e| format!("stat {name}: {e}"))?;
        let mtime = md.modified().ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs()).unwrap_or(0);
        out.push((name, md.len(), mtime));
        band += 1;
    }
    Ok(out)
}

struct SolveCtx<'a> {
    dir: &'a std::path::Path,
    fs: f64,
    nev: usize,
    t60_thresh: Option<f64>,
    num_thresh: Option<usize>,
    sigma: f64,
    stop_on_stagnation: bool,
    lu_backend: rart_core::modart::sparselu::LuBackend,
    materials: &'a rart_core::bundle::Materials,
    delays: &'a [u32],
    etendues: &'a [f64],
    n_paths: usize,
}

/// **唯一**的「kernel → SSM → ARPACK → 残差 → 极点 / EDC」实现。
///
/// 返回值 `band_summary` 的顺序与 band 升序一致（下标 0 = 第 1 带）。
fn solve_poles_edc(c: SolveCtx<'_>) -> rart_core::Result<(
    Vec<rart_core::bundle::Mode>, Vec<rart_core::bundle::BandSummary>)> {
    let et_f32: Vec<f32> = c.etendues.iter().map(|&x| x as f64 as f32).collect();
    let weights: Vec<f64> = c.etendues.to_vec();
    let edc_rec = rart_core::modart::edc::Recursion {
        fs: c.fs,
        // 记录长度：4 s（fs=2000 ⇒ 8000 步）。`H6` 闸会独立判定"够不够"。
        steps: ((c.fs * 4.0) as usize).max(4000),
        floor: 1e-7,
        floor_hold: 16,
        min_record_ratio: 0.9,
    };
    let mut all_modes = Vec::new();
    let mut band_summary = Vec::new();
    let mut band = 1usize;
    while c.dir.join(format!("ART_kernel_band_{band}.mtx")).exists() {
        let kernel = read_mtx(&c.dir.join(format!("ART_kernel_band_{band}.mtx")))?;
        let ss = rart_core::modart::ssm::build_ssm(&kernel, c.delays)?;

        let t0 = std::time::Instant::now();
        // `[REV-F4]` 参数**这次真的传进求解器了**（旧 `cmd_modart` 只打印不传）。
        let mut arp = rart_core::modart::arpack::ArpackSolver::default();
        arp.sample_rate = c.fs;
        arp.num_thresh = c.num_thresh.or(Some(c.nev));
        arp.t60_thresh = c.t60_thresh;
        arp.stop_on_stagnation = c.stop_on_stagnation;
        arp.lu_backend = c.lu_backend;
        let set = rart_core::modart::PoleSolver::solve(&arp, &ss.ssm, c.nev, c.sigma)?;
        let solve_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let opts = rart_core::modart::residue::ResidueOpts {
            kernel: &kernel, etendues: &et_f32, num_paths: c.n_paths,
        };
        let res = rart_core::modart::residue::extract(&set, &opts, ss.size)?;
        let bands = vec![band as u32; set.right.len()];
        let poles = rart_core::modart::residue::to_poles(&set, &res, &bands, c.fs)?;

        // 逐带 EDC（**复用同一个 `ss`**，不再建一次）
        let dec = rart_core::modart::edc::energy_decay2(&ss, &weights, edc_rec);
        let r = rart_core::modart::edc::fit_edc_checked(
            &dec.energy, edc_rec.fs, edc_rec.min_record_ratio);
        let fc = c.materials.band_centers_hz.get(band - 1).copied().unwrap_or(f64::NAN);
        println!("  频段 {band}：EDC T30={:?} T20={:?} 残差 {:.2} dB（{} 样本）{}",
                 r.t30, r.t20, r.t30_rms_db, r.t30_samples,
                 if r.record_short {
                     format!("  ⛔ 记录不足（末端 {:.1} dB）", r.tail_db)
                 } else { String::new() });
        println!("  频段 {band}：{} 模态，求极点 {solve_ms:.0} ms，前 3 个 T60 = {:?}",
                 poles.modes.len(),
                 poles.modes.iter().take(3).map(|m| (m.t60 * 1000.0).round() / 1000.0)
                      .collect::<Vec<_>>());
        band_summary.push(rart_core::bundle::BandSummary {
            band_hz: fc, method: "edc".into(), count: set.right.len(),
            t30_s: r.t30, t20_s: r.t20,
            edt_s: None, // 递推法只给 T20/T30；EDT 需 0…−10 dB 窗口，另行开启
            fit_rms_db: if r.t30_rms_db.is_finite() { Some(r.t30_rms_db) } else { None },
            record_short: r.record_short,
            tail_db: Some(r.tail_db),
        });
        all_modes.extend(poles.modes);
        band += 1;
    }
    if all_modes.is_empty() {
        return Err("找不到任何 ART_kernel_band_*.mtx".into());
    }
    Ok((all_modes, band_summary))
}

/// **完整自研管线**：ART 核 → 延迟线状态空间 → 极点 → 残差 → `.sabundle`。
///
/// # 与 `from-raves` 的区别
///
/// `from-raves` 是**把 raves 的产物搬进来**（用于对拍）。
/// `bake` 是**用自己的求解器算**：唯一的输入是 `ART_kernel_band_*.mtx`
/// 与 `path_delays.csv` / `path_etendues.csv` / `path_indexing.mtx`（都是几何量）。
///
/// ⇒ 产出的极点完全由我们的 ARPACK + build_ssm 决定，
/// 喂给 RAC 才能证明「自研求解器的输出能变成正确的声音」。
fn cmd_bake(args: &[String]) -> rart_core::Result<()> {
    let dir = args.get(1).ok_or("bake 需要 <raves_dir>")?;
    let dir = Path::new(dir);
    let out = arg_value(args, "-o").ok_or("bake 需要 -o <out.sabundle>")?;
    let nev: usize = arg_value(args, "--nev").and_then(|v| v.parse().ok()).unwrap_or(6);
    // ⚠️ 默认 **2000**（PLAN14 方案 A）：`fs` 只是延迟量化的精度，与物理无关。
    // `[实测]` CR4 band 1：fs 5000 ⇒ Σm=922 814、1 240 s；fs 2000 ⇒ Σm=367 680、259.8 s（4.8×），
    // 而 T60 只差 0.3%（1.918 vs 1.912 s）。旧行为可用 `--fs 5000` 复现。
    let fs: f64 = arg_value(args, "--fs").and_then(|v| v.parse().ok()).unwrap_or(2000.0);

    println!("=== 自研烘焙：{} ===", dir.display());

    let delays_f = read_csv_floats(&dir.join("path_delays.csv"))?;
    let short_mode = match arg_value(args, "--short-delay").as_deref() {
        Some("clamp") => rart_core::modart::ssm::ShortDelay::Clamp,
        Some("drop") => rart_core::modart::ssm::ShortDelay::Drop,
        _ => rart_core::modart::ssm::ShortDelay::Error,
    };
    // PLT14-B：停止策略。`--no-t60-stop` = 旧行为（必须凑够 nev 个正实极点）。
    let num_thresh: Option<usize> = arg_value(args, "--num-thresh").and_then(|v| v.parse().ok());
    let t60_thresh: Option<f64> = if args.iter().any(|a| a == "--no-t60-stop") {
        None
    } else {
        Some(arg_value(args, "--t60-thresh").and_then(|v| v.parse().ok()).unwrap_or(0.5))
    };
    println!("  极点停止策略：num_thresh={num_thresh:?} t60_thresh={t60_thresh:?}{}",
             if t60_thresh.is_none() { "（旧行为：必须凑够 nev 个）" } else { "" });
    let (delays, short_touched) = rart_core::modart::ssm::integer_delays_with(&delays_f, fs, short_mode)?;
    if short_touched > 0 {
        println!("  ⚠️ 延迟不足 3 个采样的路径 {short_touched} 条（{short_mode:?} 处理）");
    }
    let etendues = read_csv_floats(&dir.join("path_etendues.csv"))?;
    let n_paths = delays.len();
    println!("  路径数 {n_paths}，整数延迟 Σm = {}", delays.iter().sum::<u32>());

    // 材质与几何（产物需要）
    // `[S0-B / REV-F4]` 先读材质，再按 **CSV 键序**绑定 mesh.material_ids
    let materials = load_raves_materials(&dir.join("materials.csv"))?;
    let mesh = load_raves_obj_bound(&dir.join("mesh.obj"), &materials)?;

    // ── `[S1-B]` 模态分解 + 逐带 EDC：**一次 SSM、一次 ARPACK**
    //
    // `[为什么]` 旧实现里 `modart` 与 `bake` 各跑一遍 ARPACK（`REV-F4`）：
    // 同一份 kernel、同一个 SSM，烧两遍 ≥5 min，而且**第一遍的
    // `t60_thresh` / `num_thresh` 参数根本没进求解器**（`legacy.rs` 只打印不传）。
    // 现在两边都调 [`solve_poles_edc`]，并落一份带内容指纹的缓存
    // （`modart_cache.json`）⇒ 第二遍直接复用，且**参数失配时自动重算**。
    let recipe = ModartRecipe {
        fs, nev, short_delay: format!("{short_mode:?}"),
        t60_thresh, num_thresh, lu: format!("{:?}", parse_lu(args)?),
        sigma: arg_value(args, "--sigma").and_then(|v| v.parse().ok()).unwrap_or(1.0),
        stop_on_stagnation: args.iter().any(|a| a == "--stop-on-stagnation"),
        n_paths, delay_sum: delays.iter().map(|&d| d as u64).sum(),
        kernels: kernel_fingerprints(dir)?,
    };
    let (mut all_modes, band_summary) = match ModartCache::load(&dir.join(MODART_CACHE), &recipe)? {
        Some(c) => {
            println!("  ♻️ 复用 modal 阶段结果（{} 个模态 / {} 带，ARPACK 不重跑）",
                     c.modes.len(), c.band_summary.len());
            (c.modes, c.band_summary)
        }
        None => {
            let (m, bs) = solve_poles_edc(SolveCtx {
                dir, fs, nev, t60_thresh, num_thresh, sigma: recipe.sigma,
                stop_on_stagnation: recipe.stop_on_stagnation,
                lu_backend: parse_lu(args)?,
                materials: &materials, delays: &delays, etendues: &etendues, n_paths,
            })?;
            ModartCache { recipe: recipe.clone(), modes: m.clone(), band_summary: bs.clone() }
                .save(&dir.join(MODART_CACHE))?;
            (m, bs)
        }
    };
    let per_band: usize = all_modes.iter().map(|m| m.band as usize).max().unwrap_or(0);

    let mut first = true;
    let mut path_indexing: Option<Vec<i32>> = None;
    for band in 1..=per_band {
        if first {
            // 路径索引只需一次（几何量）
            let (idx, n_bad) = load_raves_path_indexing_lenient(
                &dir.join("path_indexing.mtx"), n_paths)?;
            println!("  路径索引：{n_bad} 个无效项（raves 用 0 表示）");
            path_indexing = Some(idx);
            first = false;
        }
        let _ = band;
        break;
    }
    if all_modes.is_empty() {
        return Err("找不到任何 ART_kernel_band_*.mtx".into());
    }

    // 用 PathTable 表达索引（`-1` 会让 RAC 输出恒为零，见 NOTE_neg1_blackout.md）
    let n_tri = mesh.num_triangles();
    let idx = path_indexing.unwrap();
    let mut pairs: Vec<Option<u32>> = idx.iter()
        .map(|&v| if v < 0 { None } else { Some(v as u32) }).collect();
    // ── 无效对（同平面相邻 / 被遮挡）的槽位分配
    //
    // ⚠️⚠️ `[2026-12-14 实测，CR4]` 旧实现给**每个**无效对一条独立槽位
    // （`NOTE_neg1_blackout.md` 的方案 3），在 12 patch 的小算例上验过。
    // 但槽位数 = `n_patch² − n_path` 是**规模平方**的：
    //
    // | 场景 | patch | 无效对 | 槽位 | `poles.json` |
    // |---|---|---|---|---|
    // | 玩具（笔记）| 12 | 24 | 24+ | KB |
    // | CR2 | 508 | 242 478 | 25.8 万 | 0.55 GB（24 模态）|
    // | **CR4** | 1685 | **2 837 327** | **284 万** | **≈5.8 GB**（36 模态）|
    //
    // 5.8 GB 的 `serde_json::to_vec_pretty` 峰值要 ~11 GB ⇒ **16 GB 机器必 OOM**。
    // ⇒ 默认改成「所有无效对共用**一个**槽位，值为 **0**」：
    //   无效对物理上就是**没有传播路径**，贡献应当恰为 0；
    //   旧方案填该模态**均值**，等于给 284 万个对每个都加一份能量 —— 那不是近似，
    //   是随规模放大的错误（小算例上看起来只差 35 %，是因为只多算了 24 份）。
    //
    // ⚠️ 这**改变了渲染口径**：`NOTE_neg1_blackout.md` 的方案 3 是在 RAC 上验过的，
    //    「共用零值槽」还**没有**在 RAC 上复验 ⇒ 记为阻塞 **B-7**。
    //    用 `--invalid-slots per-pair` 可回到旧行为（小场景）。
    let invalid_slots = match arg_value(args, "--invalid-slots").as_deref() {
        Some("per-pair") => "per-pair",
        _ => "shared",
    };
    let mut next_slot = all_modes.first().map_or(0, |m| m.left.len());
    let n_invalid = pairs.iter().filter(|p| p.is_none()).count();
    let (extra, planar_slots) = if invalid_slots == "per-pair" {
        for p in pairs.iter_mut() {
            if p.is_none() {
                *p = Some(next_slot as u32);
                next_slot += 1;
            }
        }
        (n_invalid, n_invalid)
    } else {
        let shared = next_slot as u32;
        for p in pairs.iter_mut() {
            if p.is_none() { *p = Some(shared) }
        }
        let extra = usize::from(n_invalid > 0);
        next_slot += extra;
        (extra, extra)
    };
    if n_invalid > 0 {
        println!("  无效对 {n_invalid} 个 → {} 槽位（`--invalid-slots {invalid_slots}`）",
                 if extra == 0 { 0 } else { extra });
    }
    // 扩展每个模态的向量（`per-pair` 沿用旧口径：填该模态均值）
    if extra > 0 {
        for m in all_modes.iter_mut() {
            let (ml, mr) = if invalid_slots == "per-pair" {
                (m.left.iter().sum::<f64>() / m.left.len().max(1) as f64,
                 m.right.iter().sum::<f64>() / m.right.len().max(1) as f64)
            } else {
                (0.0, 0.0)   // 无效对不贡献能量
            };
            m.left.extend(std::iter::repeat(ml).take(extra));
            m.right.extend(std::iter::repeat(mr).take(extra));
        }
    }
    let table = rart_core::bundle::PathTable {
        pairs,
        num_slots: next_slot,
        num_valid_pairs: idx.len(),
        planar_slots,
    };
    println!("  路径表：{next_slot} 槽位（{planar_slots} 个无效对的专用槽），索引 {n_tri}² = {}",
             idx.len());

    let mut per_band: std::collections::BTreeMap<u32, usize> = Default::default();
    for m in &all_modes { *per_band.entry(m.band).or_insert(0) += 1 }

    let mut recipe = rart_core::bundle::Recipe::default();
    recipe.num_patches = Some(mesh.num_patches());
    recipe.num_triangles = Some(n_tri);
    recipe.num_paths = Some(n_paths);
    recipe.band_centers_hz = materials.band_centers_hz.clone();

    let bundle = rart_core::bundle::Bundle {
        manifest: rart_core::bundle::Manifest {
            version: rart_core::bundle::FORMAT_VERSION,
            created_at: now_iso8601(),
            generator: format!("sabake {} (自研管线)", env!("CARGO_PKG_VERSION")),
            files: Default::default(),
            recipe,
        },
        geometry: mesh.to_bundle_geometry(),
        materials,
        poles: rart_core::bundle::Poles {
            modes: all_modes, modes_per_band: per_band,
            band_summary,   // `[S1-B]` 逐带 EDC 汇总，带口径标签
            paths: Some(table),
        },
        kernels: None,
        topology: rart_core::bundle::Topology {
            open_edges: rart_core::prep::repair::count_open_edges(&mesh),
            nonmanifold_edges: rart_core::prep::repair::count_nonmanifold_edges(&mesh),
            degenerate_triangles: 0,
            surface_m2: mesh.surface_area(),
            // ⚠️ `[既有缺口，2026-12-11 修]` 这里原来写死 `0.0`。后果：产物没有体积，
            // 下游一切"逐带 T60 / 电平 / Sabine/Eyring 对拍"都只能算 0，
            // 而且**不报错**（0 是个合法数字）。朝内法向会让有符号体积为负 ⇒ 取绝对值。
            volume_m3: mesh.volume().abs(),
            normals_inward: mesh.check_normals_inward().is_inward(),
            mean_absorption: vec![],
        },
    };
    bundle.write(out)?;
    println!("✅ 已写出 {out}（{} 个模态，全部由自研求解器算出）",
             bundle.poles.modes.len());
    Ok(())
}

/// 读路径索引，无效项保持 `-1`（由调用方决定怎么映射）。
fn load_raves_path_indexing_lenient(path: &Path, num_paths: usize)
    -> rart_core::Result<(Vec<i32>, usize)> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut lines = txt.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('%'));
    let d: Vec<usize> = lines.next().ok_or("缺维度行")?
        .split_whitespace().filter_map(|s| s.parse().ok()).collect();
    if d.len() < 2 { return Err("维度行不完整".into()) }
    let (rows, cols) = (d[0], d[1]);
    let mut dense = vec![0i32; rows * cols];
    for line in lines {
        let v: Vec<i64> = line.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        if v.len() < 3 { continue }
        let (i, j, val) = ((v[0] - 1) as usize, (v[1] - 1) as usize, v[2]);
        if i < rows && j < cols { dense[i * cols + j] = val as i32 }
    }
    let mut n_bad = 0;
    for v in dense.iter_mut() {
        if *v <= 0 || *v as usize > num_paths { *v = -1; n_bad += 1 } else { *v -= 1 }
    }
    Ok((dense, n_bad))
}

/// **完整自研 ART**：投两束射线，产出 raves 格式的全部产物。
///
/// # 与 `integrate` 的区别
///
/// | | `integrate` | **`art`** |
/// |---|---|---|
/// | 射线束 | 只有半球 | **半球 + 镜面反射两束** |
/// | 产出 | `path_lengths` | `path_lengths`/`etendues`/**`diffuse`**/**`specular`**/分频段 `A` |
/// | 能与 raves 对拍 | 只能比可见性 | **全部量**（见 `tests/art_kernel_vs_raves.rs`）|
///
/// 产物写成 raves 的目录格式，这样可以直接喂 `sabake from-raves`
/// 或 `sabake modart` —— 也就是**整条链路不依赖 raves**。
use rart_core::art::kernel::ArtOpts;

fn cmd_art(args: &[String]) -> rart_core::Result<()> {
    let mesh_path = args.get(1).ok_or("art 需要 <mesh.obj>")?;
    let mat_path = arg_value(args, "--materials").ok_or("art 需要 --materials <materials.csv>")?;
    let out = arg_value(args, "-o").ok_or("art 需要 -o <out_dir>")?;
    let points: f64 = arg_value(args, "--points").and_then(|v| v.parse().ok()).unwrap_or(30.0);
    let rays: usize = arg_value(args, "--rays").and_then(|v| v.parse().ok()).unwrap_or(1000);
    // `--sweep-s 0,0.25,0.5,0.75,1`：一次积分后，对每个 s 分别合成 band 核并各自写出
    // 到 `<out>/s0`、`<out>/s0.25`…。用于**散射系数敏感性**分析。
    // 依据：`cd+cs = 1-α` 与 s 无关 ⇒ 扩散/镜面只重新分配，不改变总吸声，
    //        所以**同一次 ART 积分可以复用到所有 s**。
    // 空气吸收参数（`[文献]` BRAS 与 SRIRACHA 都给了实测温湿度，别用默认值）
    let humidity: f64 = arg_value(args, "--humidity").and_then(|v| v.parse().ok()).unwrap_or(50.0);
    let temperature: f64 = arg_value(args, "--temperature").and_then(|v| v.parse().ok()).unwrap_or(20.0);
    // `--air-at lower|center`：空气吸收取 fc/√2（raves 口径）还是 fc（BRAS 口径）
    // 共面跳过的粒度：per-patch（旧口径，默认）/ per-tri（合并后 patch 跨平面时用）
    let skip_mode = match arg_value(args, "--skip-coplanar").as_deref() {
        Some("per-tri") | Some("per-triangle") => rart_core::art::full_integrate::SkipMode::PerTriangle,
        _ => rart_core::art::full_integrate::SkipMode::PerPatch,
    };
    let air_at: f64 = match arg_value(args, "--air-at").as_deref() {
        Some("center") => 1.0,
        Some("upper") => 1.0 / std::f64::consts::SQRT_2,
        _ => std::f64::consts::SQRT_2,
    };
    let sweep_s: Option<Vec<f64>> = arg_value(args, "--sweep-s")
        .map(|v| v.split(',').filter_map(|t| t.trim().parse().ok()).collect());

    // 读几何
    let txt = std::fs::read_to_string(mesh_path)
        .map_err(|e| format!("读 {mesh_path} 失败: {e}"))?;
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let mut patch_ids: Vec<u32> = Vec::new();
    let mut material_ids: Vec<u32> = Vec::new();
    let mut names: std::collections::BTreeMap<String, u32> = Default::default();
    let mut mnames: std::collections::BTreeMap<String, u32> = Default::default();
    let mut cur = 0u32;
    let mut cur_mat = 0u32;
    for line in txt.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() { continue }
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => for _ in 0..3 {
                vertices.push(it.next().ok_or("顶点坐标不足")?
                    .parse::<f32>().map_err(|e| format!("顶点解析: {e}"))?)
            },
            Some("usemtl") => {
                let raw = it.next().unwrap_or("Patch_1_Mat_default");
                let mat = raw.split("_Mat_").nth(1).unwrap_or("default").to_string();
                let nm = mnames.len() as u32;
                cur_mat = *mnames.entry(mat).or_insert(nm);
                let np_ = names.len() as u32;
                cur = *names.entry(raw.to_string()).or_insert(np_);
            }
            Some("f") => {
                let idx: Vec<u32> = it.filter_map(|t| t.split('/').next())
                    .filter_map(|s| s.parse::<u32>().ok())
                    .map(|i| i.saturating_sub(1)).collect();
                for k in 1..idx.len().saturating_sub(1) {
                    triangles.extend([idx[0], idx[k], idx[k + 1]]);
                    patch_ids.push(cur);
                    material_ids.push(cur_mat);
                }
            }
            _ => {}
        }
    }
    // ⚠️⚠️ 材质下标必须与 `rart_core::bundle::Materials.materials` 的键序一致 ——
    // 那是 **`BTreeMap`（字典序）**，而上面 `mnames` 给的是**出现序**。
    //
    // `[实测]` 出现序 = wood(0)/plaster(1)/concrete(2)，
    // 而 BTreeMap 是 concrete(0)/plaster(1)/wood(2) ⇒ **完全错配**，
    // 每个 patch 都拿到错的 α/s ⇒ 端到端 T60 差 35~38%，
    // band 核在少数行出现 1.5~2.0 倍的整体偏差
    // （正是 wood 的 s=0.1 与另一个材质相差 2 倍的地方）。
    // ⚠️⚠️ `[S0-B / REV-F4]` 材质下标必须与 `materials.csv` 的 **BTreeMap 键序**一致，
    // 而 ART 积分（`kernel.rs` 的 `build_band_kernels_at`）正是按那个序取 α/s。
    // 旧实现按"本 OBJ 出现过的材质名"排序 ⇒ **CSV 含多余材质时全部静默错配**。
    // 现在延后到 materials load 之后重映射（见下方 `rebind`），并缺材质直接报错。
    let mut mesh = rart_core::Mesh { vertices, triangles, patch_ids, material_ids };
    mesh.validate()?;
    println!("=== 自研 ART ===");
    println!("  几何 {} 三角形  {} patch  面积 {:.2} m²",
             mesh.num_triangles(), mesh.num_patches(), mesh.surface_area());
    let inward = mesh.check_normals_inward();
    if !inward.is_inward() {
        return Err(format!("法向多数朝外（朝内 {} / 朝外 {}）⇒ ART 会算错",
                           inward.inward, inward.outward));
    }
    let materials = load_raves_materials(Path::new(mat_path))?;
    // `[S0-B / REV-F4]` 把"OBJ 出现序 id"重映射成"**CSV 键序** id"；缺材质 ⇒ 报错退出
    {
        let name_of_occ: std::collections::BTreeMap<u32, String> =
            mnames.iter().map(|(k, &v)| (v, k.clone())).collect();
        let local: Vec<String> = (0..name_of_occ.len())
            .map(|i| name_of_occ.get(&(i as u32)).cloned().unwrap_or_default())
            .collect();
        let remap = rart_core::art::kernel::material_ids_in_csv_order(&local, &materials)
            .map_err(|e| format!("材质映射失败：{e}"))?;
        for mid in mesh.material_ids.iter_mut() {
            *mid = remap[*mid as usize];
        }
    }
    if let Some(sv) = sweep_s {
        return cmd_art_sweep(&mesh, &materials, Path::new(out), mesh_path, mat_path,
                             points, rays, &sv);
    }
    println!("  材质 {} 种  {} 频段", materials.materials.len(), materials.band_centers_hz.len());
    // 采样器：`--sampler raves|golden`，也可用环境变量 SACORE_SAMPLER
    let style = match arg_value(args, "--sampler") {
        Some("golden") => rart_core::art::sampler::SamplerStyle::GoldenSpiral,
        Some("raves") => rart_core::art::sampler::SamplerStyle::Raves,
        Some(o) => return Err(format!("未知采样器 {o}（可选 raves / golden）")),
        None => rart_core::art::sampler::SamplerStyle::from_env(),
    };
    println!("  采样器 {}（环境变量 SACORE_SAMPLER = {:?}）",
             style.name(), std::env::var("SACORE_SAMPLER").ok());
    println!("  采样 {points} 点/m²  {rays} 射线/半球（投两束），共面跳过 {:?}", skip_mode);

    // `[PLAN22_4 的 I4]` 三个原本隐式的环境变量（`RART_VISIBILITY` /
    // `RART_FILL_EMPTY_DIFFUSE` / `RART_DUMP_RAYS`）现在**显式**从 CLI 解析，
    // 核心库不再读环境变量。
    // ⚠️ 为不打断已有脚本，`--visibility` 等参数缺省时**仍回落到同名环境变量**
    // （只在这一层；核心库侧是纯显式字段）。迁移完成后可删掉回落。
    let art_opts = ArtOpts {
        visibility: match arg_value(args, "--visibility")
            .map(str::to_string)
            .or_else(|| std::env::var("RART_VISIBILITY").ok())
        {
            Some(v) => rart_core::art::kernel::Visibility::parse(&v)
                .ok_or_else(|| format!("未知 --visibility {v}（可选 intersect / union）"))?,
            None => Default::default(),
        },
        fill_empty_diffuse: args.iter().any(|a| a == "--fill-empty-diffuse")
            || std::env::var("RART_FILL_EMPTY_DIFFUSE").map(|v| v == "1" || v == "true")
                .unwrap_or(false),
        dump_rays: arg_value(args, "--dump-rays").and_then(|v| v.parse().ok())
            .or_else(|| std::env::var("RART_DUMP_RAYS").ok().and_then(|v| v.parse().ok())),
    };
    if art_opts.visibility != Default::default() || art_opts.fill_empty_diffuse
        || art_opts.dump_rays.is_some()
    {
        println!("  ART 选项：visibility={} fill_empty_diffuse={} dump_rays={:?}",
                 art_opts.visibility.name(), art_opts.fill_empty_diffuse, art_opts.dump_rays);
    }

    let t = std::time::Instant::now();
    // `[PLAN22_6 R-4]` 统一使用 ISO 标准大气压 101.325 kPa 与 `AirParams` 入口
    // （`--air-at upper` 保留旧 `integrate_full_opts` 兼容路径，同样用 101.325 kPa）。
    let pressure_kpa = rart_core::phys::air::AirParams::default().pressure_kpa;
    let model = if (air_at - 1.0).abs() < 1e-12 || (air_at - std::f64::consts::SQRT_2).abs() < 1e-12 {
        let band_eval = if (air_at - 1.0).abs() < 1e-12 {
            rart_core::phys::air::BandFreqEval::Center
        } else {
            rart_core::phys::air::BandFreqEval::LowerBoundary
        };
        let air_params = rart_core::phys::air::AirParams {
            temperature_c: temperature,
            relative_humidity_pct: humidity,
            pressure_kpa,
            band_eval,
        };
        rart_core::art::full_integrate::integrate_full_air_opts(
            style, &mesh, &materials, points, rays, air_params, skip_mode, &art_opts)?
    } else {
        rart_core::art::full_integrate::integrate_full_opts(
            style, &mesh, &materials, points, rays, humidity, temperature, pressure_kpa, air_at,
            skip_mode, &art_opts)?
    };
    println!("  空气吸收: {humidity:.1}%RH / {temperature:.1}°C, 取值 {}",
             if air_at == 1.0 { "fc（中心）".to_string() }
             else { format!("fc/√2={:.0} Hz 基准（下边界）", air_at) });
    println!("  逃逸射线 {}/{} = {:.2}%（几何开口的直接指标）",
             model.raw_escaped, model.raw_total_rays,
             if model.raw_total_rays > 0 { model.raw_escaped as f64 / model.raw_total_rays as f64 * 100.0 } else { 0.0 });
    println!("  积分完成 {:?}：{} 个 patch，{} 条可见路径",
             t.elapsed(), model.num_patches, model.num_paths);
    println!("  列和归一化最大偏差 {:.2e}", model.column_sum_max_dev);
    // `[EVAL18 §4quinquies]` MFP 的两种可见性口径。两者差异大 ⇒ 采样太稀（见 kernel.rs 的注释）。
    println!("  平均自由程（MFP）交集口径 {} m / 并集口径 {} m{}",
             fmt3(model.mfp_intersect), fmt3(model.mfp_union),
             if model.mfp_union.is_finite() && model.mfp_intersect.is_finite()
                && (model.mfp_intersect / model.mfp_union - 1.0).abs() > 0.05
             { "  ⚠️ 两者差 >5 % ⇒ 采样偏稀，T 会偏长" } else { "" });

    // ── 写成 raves 的目录格式 ──
    let dir = Path::new(out);
    std::fs::create_dir_all(dir).map_err(|e| format!("建目录失败: {e}"))?;

    // path_lengths / path_delays / path_etendues（CSV）
    let csv = |v: &[f64]| v.iter().map(|x| format!("{x:.18}")).collect::<Vec<_>>().join(", ");
    std::fs::write(dir.join("path_lengths.csv"), csv(&model.path_lengths) + "\n")
        .map_err(|e| format!("写 path_lengths: {e}"))?;
    std::fs::write(dir.join("path_delays.csv"), csv(&model.path_delays) + "\n")
        .map_err(|e| format!("写 path_delays: {e}"))?;
    std::fs::write(dir.join("path_etendues.csv"), csv(&model.path_etendues) + "\n")
        .map_err(|e| format!("写 path_etendues: {e}"))?;

    // path_indexing.mtx（Matrix Market，**1 起，0 = 无效**，与 raves 一致）
    let np = model.num_patches;
    let mut mm = String::from("%%MatrixMarket matrix coordinate integer general\n");
    let nz: Vec<(usize, usize, i32)> = (0..np * np)
        .filter(|&k| model.path_indexing[k] > 0)
        .map(|k| (k % np, k / np, model.path_indexing[k]))  // (i, j, val)
        .collect();
    mm.push_str(&format!("{np} {np} {}\n", nz.len()));
    for (i, j, v) in &nz {
        mm.push_str(&format!("{} {} {v}\n", i + 1, j + 1));
    }
    std::fs::write(dir.join("path_indexing.mtx"), mm)
        .map_err(|e| format!("写 path_indexing: {e}"))?;

    // ART_kernel_band_*.mtx
    for (bi, bk) in model.band_kernels.iter().enumerate() {
        let n = bk.kernel.rows;
        let mut s = String::from("%%MatrixMarket matrix coordinate real general\n");
        s.push_str(&format!("{n} {n} {}\n", bk.kernel.nnz()));
        for r in 0..n {
            for p in bk.kernel.indptr[r] as usize..bk.kernel.indptr[r + 1] as usize {
                s.push_str(&format!("{} {} {:.18e}\n",
                                    r + 1, bk.kernel.indices[p] + 1, bk.kernel.data[p]));
            }
        }
        std::fs::write(dir.join(format!("ART_kernel_band_{}.mtx", bi + 1)), s)
            .map_err(|e| format!("写 band kernel: {e}"))?;
    }
    // ── 导出 diffuse / specular 子核 ──
    //
    // ⚠️ 这两个子核**只依赖几何**（不依赖 α 与 s）。band 核的合成是
    //     v = ( s(1−α)·D + (1−s)(1−α)·S ) × air
    // 所以只要存下 D 与 S，任意 (α, s) 组合都能**离线重组**，不必重跑射线积分。
    // `[实测]` CR2 场景（92 patch）单次积分 832 s，重组 6 个频段 <1 s。
    //
    // 与 raves 的产物名保持一致（`ART_kernel_diffuse.mtx` / `ART_kernel_specular.mtx`），
    // 便于直接互相对拍。
    let nv = model.num_paths;
    for (name, sub) in [("diffuse", &model.diffuse_sub), ("specular", &model.specular_sub)] {
        let mut mm = String::from("%%MatrixMarket matrix coordinate real general\n");
        let mut nz: Vec<(usize, usize, f64)> = Vec::new();
        for (r, row) in sub.rows.iter().enumerate() {
            for &(c, v) in row { if v != 0.0 { nz.push((r, c as usize, v)) } }
        }
        mm.push_str(&format!("{nv} {nv} {}\n", nz.len()));
        for (r, c, v) in nz {
            mm.push_str(&format!("{} {} {:.18e}\n", r + 1, c + 1, v));
        }
        std::fs::write(dir.join(format!("ART_kernel_{name}.mtx")), mm)
            .map_err(|e| format!("写 {name} 子核: {e}"))?;
    }

    // 几何与材质（供后续 sabake from-raves/modart 直接用）
    std::fs::copy(mesh_path, dir.join("mesh.obj")).ok();
    std::fs::copy(mat_path, dir.join("materials.csv")).ok();

    println!("✅ 已写出 raves 格式产物到 {out}");
    println!("   path_lengths.csv / path_delays.csv / path_etendues.csv");
    println!("   path_indexing.mtx / ART_kernel_band_{{1..{}}}.mtx", model.band_kernels.len());
    println!("   ART_kernel_diffuse.mtx / ART_kernel_specular.mtx（只依赖几何，可离线重组 α/s）");
    Ok(())
}

/// 散射系数扫描：**只做一次 ART 积分**，然后对每个 s 分别合成 band 核。
///
/// # 为什么一次积分就够
///
/// band 核的合成是 `v = (s(1−α)·D + (1−s)(1−α)·S) × air`，
/// 其中 `D`/`S` 与 `s` **无关**（来自 `assemble`），`s` 只在最后一步线性加权。
/// 且 `cd + cs = 1−α` 与 `s` 无关 ⇒ 改 `s` **不改变总吸声量**，
/// 只是把能量在"扩散"与"镜面"之间重新分配。
fn cmd_art_sweep(
    mesh: &rart_core::Mesh, materials: &rart_core::bundle::Materials, out: &Path,
    mesh_path: &str, mat_path: &str, points: f64, rays: usize, svals: &[f64],
) -> rart_core::Result<()> {
    println!("=== 散射系数扫描（一次积分，{} 个 s）===", svals.len());
    let t0 = std::time::Instant::now();
    let raw = rart_core::art::full_integrate::integrate_raw_with(
        rart_core::art::sampler::SamplerStyle::Raves, mesh, points, rays)?;
    let mut model = rart_core::art::kernel::assemble(&raw, mesh, rays, points, 343.2)?;
    model.patch_material = rart_core::art::kernel::patch_materials_from_mesh(mesh);
    println!("  积分完成 {:.1}s：{} 个 patch，{} 条可见路径",
             t0.elapsed().as_secs_f64(), model.num_patches, model.num_paths);

    for &sv in svals {
        // 把材质表里的散射系数全替换成 sv
        let mut mats2 = materials.clone();
        for (_, m) in mats2.materials.iter_mut() {
            m.scattering = vec![sv; mats2.band_centers_hz.len()];
        }
        let mut m2 = model.clone();
        rart_core::art::kernel::build_band_kernels(&mut m2, &mats2, 50.0, 20.0, 101.325)?;

        let sub = out.join(format!("s{sv}"));
        std::fs::create_dir_all(&sub).map_err(|e| format!("建目录失败: {e}"))?;
        let csv = |v: &[f64]| v.iter().map(|x| format!("{x:.18}")).collect::<Vec<_>>().join(", ");
        std::fs::write(sub.join("path_lengths.csv"), csv(&m2.path_lengths) + "\n").ok();
        std::fs::write(sub.join("path_delays.csv"), csv(&m2.path_delays) + "\n").ok();
        std::fs::write(sub.join("path_etendues.csv"), csv(&m2.path_etendues) + "\n").ok();
        let np = m2.num_patches;
        let mut mm = String::from("%%MatrixMarket matrix coordinate integer general\n");
        let nz: Vec<(usize, usize, i32)> = (0..np * np)
            .filter(|&k| m2.path_indexing[k] > 0)
            .map(|k| (k % np, k / np, m2.path_indexing[k]))
            .collect();
        mm.push_str(&format!("{np} {np} {}\n", nz.len()));
        for (i, j, v) in &nz { mm.push_str(&format!("{} {} {v}\n", i + 1, j + 1)); }
        std::fs::write(sub.join("path_indexing.mtx"), mm).ok();
        for (bi, bk) in m2.band_kernels.iter().enumerate() {
            let n = bk.kernel.rows;
            let mut s = String::from("%%MatrixMarket matrix coordinate real general\n");
            s.push_str(&format!("{n} {n} {}\n", bk.kernel.nnz()));
            for r in 0..n {
                for p in bk.kernel.indptr[r] as usize..bk.kernel.indptr[r + 1] as usize {
                    s.push_str(&format!("{} {} {:.18e}\n",
                        r + 1, bk.kernel.indices[p] + 1, bk.kernel.data[p]));
                }
            }
            std::fs::write(sub.join(format!("ART_kernel_band_{}.mtx", bi + 1)), s).ok();
        }
        std::fs::copy(mesh_path, sub.join("mesh.obj")).ok();
        // 写出该 s 实际使用的材质表，便于复现
        let mut txt = String::from("Frequencies, ");
        txt.push_str(&mats2.band_centers_hz.iter().map(|f| format!("{f}"))
            .collect::<Vec<_>>().join(", "));
        txt.push('\n');
        for (name, m) in mats2.materials.iter() {
            txt.push_str(&format!("{name}, {}\n", m.absorption.iter()
                .map(|a| format!("{a:.6}")).collect::<Vec<_>>().join(", ")));
            txt.push_str(&format!("{name}, {}\n", vec![format!("{sv}"); m.absorption.len()].join(", ")));
        }
        std::fs::write(sub.join("materials.csv"), txt).ok();
        println!("  s={sv}: → {}", sub.display());
    }
    println!("✅ 扫描完成，用时 {:.1}s", t0.elapsed().as_secs_f64());
    Ok(())
}

/// ART 形状因子积分：CPU 或 **GPU（硬件光追）**，并可选交叉验证。
///
/// # 为什么默认 CPU
///
/// `[实测]` 小场景 GPU 只快 4.7×（固定开销主导：编译 shader + 建 BLAS/TLAS），
/// 到 768 三角形才拉开到 139×。
/// ⇒ 规模小的时候用 GPU 反而增加复杂度，所以 `--gpu` 是**显式选择**。
fn cmd_integrate(args: &[String]) -> rart_core::Result<()> {
    let dir = args.get(1).ok_or("integrate 需要 <raves_dir>")?;
    let dir = Path::new(dir);
    let use_gpu = args.iter().any(|a| a == "--gpu");
    let points: f64 = arg_value(args, "--points").and_then(|v| v.parse().ok()).unwrap_or(30.0);
    let rays: u32 = arg_value(args, "--rays").and_then(|v| v.parse().ok()).unwrap_or(1000);

    // 读 raves 的 mesh.obj（按 CSV 键序绑定材质）
    let materials = load_raves_materials(&dir.join("materials.csv"))?;
    let mesh = load_raves_obj_bound(&dir.join("mesh.obj"), &materials)?;
    println!("=== ART 积分：{} ===", dir.display());
    println!("  几何 {} 三角形  {} patch  面积 {:.2} m²",
             mesh.num_triangles(), mesh.num_patches(), mesh.surface_area());
    println!("  采样 {points} 点/m²  {rays} 射线/半球");

    let inward = mesh.check_normals_inward();
    if !inward.is_inward() {
        return Err(format!(
            "法向多数朝外（朝内 {} / 朝外 {}）⇒ ART 会算错\n\
             法向反了等于每个面都背对房间（REF01 §0.2 结论 3）",
            inward.inward, inward.outward));
    }

    let scene = rart_core::art::Scene { mesh: &mesh, materials: &materials };
    let opts = rart_core::art::IntegrateOpts {
        points_per_square_meter: points,
        rays_per_hemisphere: rays,
    };

    let t0 = std::time::Instant::now();
    let cpu = rart_core::art::Integrator::integrate(
        &rart_core::art::integrate::PatchRayIntegrator, &scene, &opts)?;
    let cpu_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("  CPU：{} 条可见路径，{cpu_ms:.0} ms", cpu.num_paths);

    if use_gpu {
        #[cfg(feature = "gpu")]
        {
            match sagpu::metal::probe() {
                Ok(st) if st.supports_raytracing => {
                    println!("  GPU：{}（硬件光追）", st.device_name);
                }
                Ok(st) => return Err(format!("{} 不支持硬件光追", st.device_name)),
                Err(e) => return Err(format!("GPU 不可用：{e}")),
            }
            let t1 = std::time::Instant::now();
            let gpu = rart_core::art::Integrator::integrate(
                &sagpu::GpuIntegrator::default(), &scene, &opts)?;
            let gpu_ms = t1.elapsed().as_secs_f64() * 1000.0;
            println!("  GPU：{} 条可见路径，{gpu_ms:.0} ms  ⇒ 加速 {:.1}×",
                     gpu.num_paths, cpu_ms / gpu_ms);

            // 交叉验证
            let same = cpu.path_indexing == gpu.path_indexing;
            let cl: Vec<f32> = cpu.path_lengths.iter().cloned().filter(|&x| x > 0.0).collect();
            let gl: Vec<f32> = gpu.path_lengths.iter().cloned().filter(|&x| x > 0.0).collect();
            let med = |v: &[f32]| { let mut x = v.to_vec();
                x.sort_by(|a,b| a.total_cmp(&b)); x[x.len()/2] };
            let rel = if cl.is_empty() || gl.is_empty() { f32::NAN }
                      else { let (mc, mg) = (med(&cl), med(&gl));
                             (mg - mc).abs() / mc };
            println!("  交叉验证：可见性 {}   路径长度中位数相对误差 {:.2}%",
                     if same { "✅ 一致" } else { "❌ 不一致" }, rel * 100.0);
            if !same { return Err("GPU 与 CPU 的可见性不一致".into()) }
            if !(rel < 0.05) { return Err(format!("路径长度中位数差 {:.1}% ≥ 5%", rel * 100.0)) }
        }
        #[cfg(not(feature = "gpu"))]
        {
            return Err("本二进制未启用 GPU 后端（用 `cargo build --features gpu`）".into());
        }
    }
    Ok(())
}

/// 读 Matrix Market 稀疏矩阵（`coordinate real general`）。
fn read_mtx(path: &Path) -> rart_core::Result<rart_core::bundle::Csr> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let mut lines = txt.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('%'));
    let d: Vec<usize> = lines.next().ok_or("缺维度行")?
        .split_whitespace().filter_map(|s| s.parse().ok()).collect();
    if d.len() < 2 { return Err("维度行不完整".into()) }
    let (rows, cols) = (d[0], d[1]);
    let mut trips: Vec<(usize, usize, f64)> = Vec::new();
    for line in lines {
        let v: Vec<f64> = line.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        if v.len() >= 3 && v[0] >= 1.0 && v[1] >= 1.0 {
            trips.push((v[0] as usize - 1, v[1] as usize - 1, v[2]));
        }
    }
    trips.sort_by_key(|&(r, c, _)| (r, c));
    let mut counts = vec![0u32; rows];
    for &(r, _, _) in &trips { counts[r] += 1 }
    let mut indptr = vec![0u32];
    for c in counts { let last = *indptr.last().unwrap(); indptr.push(last + c) }
    let indices: Vec<u32> = trips.iter().map(|&(_, c, _)| c as u32).collect();
    let data: Vec<f32> = trips.iter().map(|&(_, _, v)| v as f32).collect();
    let csr = rart_core::bundle::Csr { rows, cols, indptr, indices, data };
    csr.validate()?;
    Ok(csr)
}

fn write_obj(path: &Path, mesh: &rart_core::Mesh) -> rart_core::Result<()> {
    let mut s = String::new();
    for i in 0..mesh.num_vertices() {
        let v = mesh.vertex(i);
        s.push_str(&format!("v {:.6} {:.6} {:.6}\n", v[0], v[1], v[2]));
    }
    let mut cur = None;
    for t in 0..mesh.num_triangles() {
        if Some(mesh.patch_ids[t]) != cur {
            cur = Some(mesh.patch_ids[t]);
            s.push_str(&format!("usemtl Patch_{}_Mat_m{}\n", cur.unwrap() + 1, mesh.material_ids[t]));
        }
        s.push_str(&format!("f {} {} {}\n",
                            mesh.triangles[t * 3] + 1,
                            mesh.triangles[t * 3 + 1] + 1,
                            mesh.triangles[t * 3 + 2] + 1));
    }
    std::fs::write(path, s).map_err(|e| format!("写 {} 失败: {e}", path.display()))
}

#[allow(dead_code)]
fn _unused(p: PathBuf) -> PathBuf { p }

/// `--lu apple|superlu`：稀疏 LU 后端。
///
/// 默认 **superlu**（`[实测]` 同一份 SSM：分解 2.78 s vs 27.7 s、回代 11.1 ms vs 37.9 ms；
/// 六频段极点求解 152.8 s vs 936.7 s = 6.1×，且 T60 逐位一致）。
/// 库来自 `tools/superlu/dist/libsuperlu.dylib`（随仓库分发，463 KB，仅依赖 Accelerate）。
fn parse_lu(args: &[String]) -> rart_core::Result<rart_core::modart::sparselu::LuBackend> {
    match arg_value(args, "--lu").as_deref() {
        None => Ok(rart_core::modart::sparselu::LuBackend::SuperLu),
        Some(s) => rart_core::modart::sparselu::LuBackend::parse(s)
            .ok_or_else(|| format!("未知的 LU 后端 {s:?}（支持 apple / superlu）")),
    }
}

// ───────────────────────────────────────────────────────────────────────────
// T60 估计量多选：一次准备中间结果，多种方法并排算
// ───────────────────────────────────────────────────────────────────────────

/// `sabake t60 <raves_dir> [--methods perron,edc] [--bands 1,3] [--fs 2000]
///               [--steps 8000] [--volume V --surface S] [--json out.json]`
///
/// # 为什么是"多选 + 复用"
///
/// 同一个 `ART_kernel_band_*.mtx` 与 `path_delays.csv` 可以喂给不同的估计量，
/// 而 `build_ssm`（Σm 阶稀疏矩阵）是其中唯一的大头。所以这里**先建一次 SSM**，
/// 再让每个被选中的方法各自跑，最后并排打印——烘焙界面可以照着这个接口做多选，
/// 挑一个口径收工。判据见 `EVAL03_SIMULATION01` §20。
fn cmd_t60(args: &[String]) -> rart_core::Result<()> {
    use rart_core::modart::edc::Recursion;
    use rart_core::modart::estimator::{self, Method, Prepared};

    let dir = args.get(1).ok_or("t60 需要 <raves_dir>")?;
    let dir = std::path::Path::new(dir);
    let fs: f64 = arg_value(args, "--fs").and_then(|v| v.parse().ok()).unwrap_or(2000.0);
    let steps: usize = arg_value(args, "--steps").and_then(|v| v.parse().ok())
        .unwrap_or((fs * 4.0) as usize);
    let volume: f64 = arg_value(args, "--volume").and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let surface: f64 = arg_value(args, "--surface").and_then(|v| v.parse().ok()).unwrap_or(0.0);

    let mut methods: Vec<Method> = Vec::new();
    for s in arg_value(args, "--methods").unwrap_or_else(|| "perron,edc".into()).split(',') {
        let m = Method::parse(s).ok_or_else(|| format!("未知的估计量 {s:?}（支持 perron,edc）"))?;
        if !methods.contains(&m) { methods.push(m) }
    }
    let bands: Vec<usize> = match arg_value(args, "--bands") {
        Some(s) => s.split(',').filter_map(|x| x.trim().parse().ok()).collect(),
        None => (1..=6).collect(),
    };

    let delays_all: Vec<f64> = {
        let txt = std::fs::read_to_string(dir.join("path_delays.csv"))
            .map_err(|e| format!("读 path_delays.csv 失败: {e}"))?;
        txt.trim().trim_start_matches('[').trim_end_matches(']')
            .split(',').filter_map(|x| x.trim().parse().ok()).collect()
    };
    let etendues: Vec<f64> = {
        let txt = std::fs::read_to_string(dir.join("path_etendues.csv"))
            .map_err(|e| format!("读 path_etendues.csv 失败: {e}"))?;
        txt.trim().trim_start_matches('[').trim_end_matches(']')
            .split(',').filter_map(|x| x.trim().parse().ok()).collect()
    };
    let mean_free_path = if volume > 0.0 && surface > 0.0 { 4.0 * volume / surface } else { 0.0 };
    if mean_free_path <= 0.0 {
        eprintln!("⚠️ 没给 --volume/--surface ⇒ 平均自由程未知，perron 方法换算不了时间");
    }

    let rec = Recursion { fs, steps, ..Default::default() };
    println!("=== T60 估计（{} 个方法：{}）===",
             methods.len(), methods.iter().map(|m| m.name()).collect::<Vec<_>>().join(", "));
    println!("  延迟线语音采样 {fs:.0} Hz，递推 {steps} 步（{:.1} s）", steps as f64 / fs);

    let mut rows: Vec<(usize, std::collections::BTreeMap<&'static str, estimator::MethodResult>)> = Vec::new();
    for &band in &bands {
        let kpath = dir.join(format!("ART_kernel_band_{band}.mtx"));
        if !kpath.exists() { continue }
        println!("\n--- 频段 {band}");
        let t0 = std::time::Instant::now();
        let kernel = read_mtx(&kpath)?;
        let m: Vec<u32> = delays_all.iter()
            .map(|d| (((fs * d) as i64).max(3)) as u32).collect();
        let mut prep = Prepared::new(kernel, m, etendues.clone(), mean_free_path, rec);
        let res = estimator::run_all(&mut prep, &methods)?;
        let dt = t0.elapsed();
        for (name, r) in &res {
            let t = r.t60.map(|v| format!("{v:.3} s")).unwrap_or_else(|| "—".into());
            println!("  {name:>8}: T60/T30 = {t:<9} {}", r.note);
        }
        println!("  （耗时 {:.1} s，含建 SSM）", dt.as_secs_f64());
        rows.push((band, res));
    }

    println!("\n=== 汇总（秒）===");
    print!("{:>7}", "频段");
    for m in &methods { print!("{:>12}", m.name()) }
    println!();
    for (band, res) in &rows {
        print!("{band:>7}");
        for m in &methods {
            match res.get(m.name()).and_then(|r| r.t60) {
                Some(v) => print!("{v:>12.3}"),
                None => print!("{:>12}", "—"),
            }
        }
        println!();
    }

    if let Some(p) = arg_value(args, "--json") {
        let num = |x: Option<f64>| x.map(|v| format!("{v:.6}")).unwrap_or_else(|| "null".into());
        let mut rows_json: Vec<String> = Vec::new();
        for (band, res) in &rows {
            let mut mj: Vec<String> = Vec::new();
            for m in &methods {
                if let Some(r) = res.get(m.name()) {
                    mj.push(format!("\"{}\": {{\"t60\": {}, \"t20\": {}, \"rms\": {}}}",
                                    m.name(), num(r.t60), num(r.t20), num(r.fit_rms_db)));
                }
            }
            rows_json.push(format!("{{\"band\": {band}, \"methods\": {{{}}}}}", mj.join(", ")));
        }
        let s = format!("{{\n \"fs\": {fs},\n \"steps\": {steps},\n \"rows\": [\n  {}\n ]\n}}\n",
                        rows_json.join(",\n  "));
        std::fs::write(p, s).map_err(|e| format!("写 {p}: {e}"))?;
        println!("\n→ {p}");
    }
    Ok(())
}

/// `sabake bench-lu <raves_dir> [--fs 2000] [--reps 10]`
///
/// 只做一件事：把 SSM 组装出来、用我们的 `SparseLu` 分解一次、然后反复回代计时。
/// 目的是把「LU 回代本身的成本」从 ARPACK 的缓存污染里隔离出来，
/// 与 SuperLU（scipy `splu`）在同一矩阵上的耗时对比。
fn cmd_bench_lu(args: &[String]) -> rart_core::Result<()> {
    let dir = std::path::Path::new(args.get(1).ok_or("bench-lu 需要 <raves_dir>")?);
    let fs: f64 = arg_value(args, "--fs").and_then(|v| v.parse().ok()).unwrap_or(2000.0);
    let reps: usize = arg_value(args, "--reps").and_then(|v| v.parse().ok()).unwrap_or(10);
    let delays_f: Vec<f64> = std::fs::read_to_string(dir.join("path_delays.csv"))
        .map_err(|e| format!("读 path_delays: {e}"))?
        .trim().split(',').filter_map(|x| x.trim().parse().ok()).collect();
    let kernel = read_mtx(&dir.join("ART_kernel_band_1.mtx"))?;
    let delays: Vec<u32> = delays_f.iter().map(|d| ((fs * d) as i64).max(3) as u32).collect();
    let ss = rart_core::modart::ssm::build_ssm(&kernel, &delays)?;
    println!("SSM {}×{} nnz={}（Σm = {}）", ss.size, ss.size, ss.ssm.indptr[ss.size as usize], ss.size);
    let backend = parse_lu(args)?;
    let b: Vec<f64> = (0..ss.size).map(|i| 1.0 + (i % 7) as f64 * 0.1).collect();
    let t0 = std::time::Instant::now();
    match backend {
        rart_core::modart::sparselu::LuBackend::Apple => {
            let lu = rart_core::modart::sparselu::SparseLu::new(&ss.ssm, 1.0)?;
            let t_fac = t0.elapsed().as_secs_f64();
            let _ = lu.solve(&b)?;
            let t0 = std::time::Instant::now();
            for _ in 0..reps { let _ = lu.solve(&b)?; }
            println!("Apple Sparse LU：分解 {t_fac:.2} s；每次回代 {:.2} ms（{reps} 次平均）",
                     t0.elapsed().as_secs_f64() / reps as f64 * 1000.0);
        }
        rart_core::modart::sparselu::LuBackend::SuperLu => {
            let lu = rart_core::modart::sparselu::SparseLuSuper::new(&ss.ssm, 1.0)?;
            let t_fac = t0.elapsed().as_secs_f64();
            let x0 = lu.solve(&b)?;                 // 预热 + 留作对拍
            let t0 = std::time::Instant::now();
            for _ in 0..reps { let _ = lu.solve(&b)?; }
            println!("SuperLU：分解 {t_fac:.2} s；每次回代 {:.2} ms（{reps} 次平均）",
                     t0.elapsed().as_secs_f64() / reps as f64 * 1000.0);
            std::fs::write("/tmp/slu_x.bin", bytemuck_f64(&x0))
                .map_err(|e| format!("写 /tmp/slu_x.bin: {e}"))?;
        }
    }
    Ok(())
}

fn bytemuck_f64(v: &[f64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 8);
    for x in v { out.extend_from_slice(&x.to_le_bytes()) }
    out
}

/// `sabake cavity <in_dir> <out_dir> [--voxel 0.30] [--thicken 0.5] [--seed x,y,z]`
///
/// 腔体提取（`tools/art/extract_cavity.py` 的 Rust 版）。判据 = 空气体积连通性：
/// 三角形栅格化 → 墙体膨胀封缝 → 从种子泛洪 → 只保留贴着内部空气的三角。
/// 输出 `mesh.obj`（只含保留的面）+ `cavity_report.json`（逐材质保留/剔除面积）。
fn cmd_cavity(args: &[String]) -> rart_core::Result<()> {
    let indir = std::path::Path::new(args.get(1).ok_or("cavity 需要 <in_dir>")?);
    let outdir = std::path::Path::new(args.get(2).ok_or("cavity 需要 <out_dir>")?);
    let mut opts = rart_core::sageo::CavityOpts::default();
    if let Some(v) = arg_value(args, "--voxel").and_then(|v| v.parse().ok()) { opts.voxel = v }
    if let Some(v) = arg_value(args, "--thicken").and_then(|v| v.parse().ok()) { opts.thicken = v }
    if let Some(s) = arg_value(args, "--seed") {
        let p: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if p.len() == 3 { opts.seed = Some([p[0], p[1], p[2]]) }
    }
    let mesh = rart_core::sageo::load_obj(&indir.join("mesh.obj")).map_err(|e| e.to_string())?;
    println!("输入：{} 三角，面积 {:.1} m²（voxel {:.2} m / thicken {:.2} m）",
             mesh.num_triangles(),
             (0..mesh.num_triangles()).map(|t| mesh.area(t)).sum::<f64>(),
             opts.voxel, opts.thicken);
    let t0 = std::time::Instant::now();
    let rep = rart_core::sageo::extract_cavity(&mesh, &opts).map_err(|e| e.to_string())?;
    println!("  内部空气体素 {}（占 bbox {:.2}%），种子 {:?}，耗时 {:.2} s",
             rep.interior_voxels, rep.inside_fraction * 100.0, rep.seed, t0.elapsed().as_secs_f64());
    println!("\n{:>12} {:>10} {:>10}", "材质", "保留", "剔除");
    for (m, a) in &rep.kept_area {
        let d = rep.dropped_area.iter().find(|(mm, _)| mm == m).map(|(_, v)| *v).unwrap_or(0.0);
        println!("{m:>12} {a:>10.2} {d:>10.2}");
    }
    // 写回：只保留 keep=true 的三角
    let mut out = rart_core::sageo::MeshData { verts: mesh.verts.clone(), ..Default::default() };
    for t in 0..mesh.num_triangles() {
        if rep.keep[t] {
            out.faces.push(mesh.faces[t]);
            out.mats.push(mesh.mats[t].clone());
            out.patches.push(mesh.patches[t]);
        }
    }
    std::fs::create_dir_all(outdir).map_err(|e| format!("建目录: {e}"))?;
    rart_core::sageo::write_obj(&outdir.join("mesh.obj"), &out);
    let js = serde_json::json!({
        "voxel": opts.voxel, "thicken": opts.thicken, "seed": rep.seed,
        "interior_voxels": rep.interior_voxels,
        "inside_fraction": rep.inside_fraction,
        "area_in": rep.area_in,
        "kept_area": rep.kept_area.iter().cloned().collect::<std::collections::BTreeMap<_,_>>(),
        "dropped_area": rep.dropped_area.iter().cloned().collect::<std::collections::BTreeMap<_,_>>(),
        "keep": rep.keep,
    });
    std::fs::write(outdir.join("cavity_report.json"), serde_json::to_string_pretty(&js).unwrap())
        .map_err(|e| format!("写报告: {e}"))?;
    println!("\n→ {}（{} 三角）", outdir.join("mesh.obj").display(), out.faces.len());
    Ok(())
}

/// `sabake dedupe <in_dir> <out_dir> [--angle 0.5] [--offset 1e-3] [--passes 3] [--tol 0.01]`
///
/// CSG 去重（`tools/art/csg_dedupe.py` 的 Rust 版）：同平面组内按材质优先级做
/// **多边形差集**，把叠放的重复层塌成一层（面积按并集守恒），不整块丢三角。
fn cmd_dedupe(args: &[String]) -> rart_core::Result<()> {
    let indir = std::path::Path::new(args.get(1).ok_or("dedupe 需要 <in_dir>")?);
    let outdir = std::path::Path::new(args.get(2).ok_or("dedupe 需要 <out_dir>")?);
    let mut o = rart_core::sageo::CsgOpts::default();
    if let Some(v) = arg_value(args, "--angle").and_then(|v| v.parse().ok()) { o.angle_deg = v }
    if let Some(v) = arg_value(args, "--offset").and_then(|v| v.parse().ok()) { o.offset = v }
    if let Some(v) = arg_value(args, "--passes").and_then(|v| v.parse().ok()) { o.passes = v }
    if let Some(v) = arg_value(args, "--tol").and_then(|v| v.parse().ok()) { o.tol = v }
    if let Some(s) = arg_value(args, "--priority") {
        o.priority = s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
    }
    let mesh = rart_core::sageo::load_obj(&indir.join("mesh.obj")).map_err(|e| e.to_string())?;
    println!("输入：{} 三角，面积 {:.1} m²", mesh.num_triangles(),
             (0..mesh.num_triangles()).map(|t| mesh.area(t)).sum::<f64>());
    let t0 = std::time::Instant::now();
    let (out, rep) = rart_core::sageo::csg_dedupe(&mesh, &o);
    println!("  第 {} 遍收敛，耗时 {:.2} s", rep.passes_used, t0.elapsed().as_secs_f64());
    println!("面积：{:.1} → {:.1} m²（去重 {:.1}%） 三角：{} → {}  残留重叠 {:.6} m²",
             rep.area_in, rep.area_out, (rep.area_in - rep.area_out) / rep.area_in * 100.0,
             rep.tris_in, rep.tris_out, rep.residue);
    std::fs::create_dir_all(outdir).map_err(|e| format!("建目录: {e}"))?;
    rart_core::sageo::write_obj(&outdir.join("mesh.obj"), &out);
    let a = rart_core::sageo::csg::areas_by_material(&out);
    let js = serde_json::json!({
        "angle": o.angle_deg, "offset": o.offset, "priority": o.priority,
        "area_in": rep.area_in, "area_out": rep.area_out,
        "tris_in": rep.tris_in, "tris_out": rep.tris_out,
        "residue": rep.residue, "passes": rep.passes_used,
        "areas": a,
    });
    std::fs::write(outdir.join("csg_report.json"), serde_json::to_string_pretty(&js).unwrap())
        .map_err(|e| format!("写报告: {e}"))?;
    println!("→ {}", outdir.join("mesh.obj").display());
    if rep.residue > o.tol {
        return Err(format!("残留共面重叠 {:.6} m² > {:.3}（加 --passes 或查非平面组）", rep.residue, o.tol));
    }
    Ok(())
}

/// `sabake fem <skp_mesh_dir|--box Lx,Ly,Lz> <out_dir> [--voxel 0.25] [--fmax 120] [--nev 60]`
///
/// 低频模态 FEM（`PLAN17` N1）：腔体体素掩码 → hex8 + 集中质量 → 对称 ARPACK
/// shift-invert（SuperLU，f64）→ 色散反演 → `f_n`（+ 振型与质量，供 N2/N5 用）。
fn cmd_fem(args: &[String]) -> rart_core::Result<()> {
    let src = args.get(1).ok_or("fem 需要 <mesh_dir> 或 --box Lx,Ly,Lz")?;
    let outdir = std::path::Path::new(args.get(2).ok_or("fem 需要 <out_dir>")?);
    let voxel: f64 = arg_value(args, "--voxel").and_then(|v| v.parse().ok()).unwrap_or(0.25);
    let fmax: f64 = arg_value(args, "--fmax").and_then(|v| v.parse().ok()).unwrap_or(120.0);
    let nev: usize = arg_value(args, "--nev").and_then(|v| v.parse().ok()).unwrap_or(60);
    let c = 343.0f64;

    let mesh = if let Some(bx) = arg_value(args, "--box") {
        let v: Vec<f64> = bx.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if v.len() != 3 { return Err("--box 需要 Lx,Ly,Lz".into()) }
        let dims = [
            (v[0] / voxel).round() as usize,
            (v[1] / voxel).round() as usize,
            (v[2] / voxel).round() as usize,
        ];
        // 按每个轴**独立整数分割**，保证盒子三个方向都精确（否则"误差"里混着几何误差）
        let h = [v[0] / dims[0] as f64, v[1] / dims[1] as f64, v[2] / dims[2] as f64];
        rart_core::fem::BrickMesh::from_mask(dims, [0.0; 3], h, vec![true; dims[0]*dims[1]*dims[2]])
    } else {
        // 接受目录（读 mesh.obj）或直接给 .obj 文件
        let path = std::path::Path::new(src);
        let obj_path = if path.is_dir() { path.join("mesh.obj") } else { path.to_path_buf() };
        let mesh_obj = rart_core::sageo::load_obj(&obj_path).map_err(|e| e.to_string())?;
        // ⚠️ FEM **必须**用奇偶性掩码（体素中心点包含），不能用腔体泛洪的掩码：
        // 后者是「不在栅格化墙体壳里的格子」⇒ 空气内缩约一层体素、thicken>0 时再腐蚀
        // k 格（CR2 实测 147.87 → 117.0/87.2/55.1 m³），会把房间缩小、频率顶高。
        // `--dims Nx,Ny,Nz` ⇒ 格面钉在 bbox 上（轴对齐房间几何**精确**，无阶梯）
        let dims_opt = arg_value(args, "--dims").map(|ds| {
            let v: Vec<usize> = ds.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 3 { None } else { Some([v[0], v[1], v[2]]) }
        }).flatten();
        let (mask, diag) = match dims_opt {
            Some(d) => rart_core::sageo::voxel::air_mask_smart_aligned(&mesh_obj, d)?,
            None => rart_core::sageo::voxel::air_mask_smart(&mesh_obj, [voxel; 3], 0.0)?,
        };
        println!("掩码约定：{}（分量 {}，主分量面积 {:.1} m²、奇偶内部占比 {:.1}%{}）",
            if diag.convention_is_air { "AIR（网格=空气边界）" } else { "SOLID（网格=薄壳实体）" },
            diag.n_components, diag.main_area, diag.main_inside_frac * 100.0,
            if diag.convention_is_air { String::new() } else { format!("，泛洪去掉 {} 格", diag.flood_removed) });
        let n = mask.cells.iter().filter(|&&c| c).count();
        println!("体素掩码（奇偶性）：{} 格 = {:.2} m³（dims {:?}，h {:?}）",
                 n, n as f64 * mask.h[0] * mask.h[1] * mask.h[2], mask.dims,
                 mask.h.map(|x| (x * 1000.0).round() / 1000.0));
        rart_core::fem::BrickMesh::from_mask(mask.dims, mask.origin, mask.h, mask.cells)
    };

    println!("网格：dims {:?} h {:?} m，体积 {:.2} m³",
             mesh.dims, mesh.h.map(|x| (x * 1000.0).round() / 1000.0), mesh.volume());
    let t0 = std::time::Instant::now();
    // 材质表（`--materials`）：名字 + 6 个倍频程 α。查表用**最近三角形**的 `_Mat_` 名。
    let bands: Vec<f64> = arg_value(args, "--bands")
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0]);
    let mat_table = arg_value(args, "--materials").map(|p| load_material_csv(&p)).transpose()?;
    // 材质查表要网格本身（--box 时没有文件 ⇒ 不查材质）
    let obj_path_for_mat = std::path::Path::new(src);
    let obj_path_for_mat = if obj_path_for_mat.is_dir() { obj_path_for_mat.join("mesh.obj") }
                           else { obj_path_for_mat.to_path_buf() };
    // 最近三角形 → 材质编号（面中心离真实表面不超过一格，最近质心足够）
    let lookup: Option<(Vec<([f64; 3], u16)>, Vec<f64>)> = mat_table.as_ref().map(|(names, rows)| {
        let m = rart_core::sageo::load_obj(&obj_path_for_mat).unwrap_or_default();
        let cen: Vec<([f64; 3], u16)> = (0..m.num_triangles()).map(|t| {
            let [a, b, cc] = m.tri(t);
            let c3 = [(a[0] + b[0] + cc[0]) / 3.0, (a[1] + b[1] + cc[1]) / 3.0, (a[2] + b[2] + cc[2]) / 3.0];
            let base = m.mats[t].rsplit("_Mat_").next().unwrap_or(&m.mats[t]).trim();
            let id = names.iter().position(|n| n == base).map(|i| i as u16 + 1).unwrap_or(0);
            (c3, id)
        }).collect();
        (cen, rows.clone())
    });
    let mat_of = |p: [f64; 3]| -> u16 {
        match &lookup {
            None => 0,
            Some((cen, _)) => {
                let mut best = (f64::INFINITY, 0u16);
                for (q, id) in cen {
                    let d = (p[0]-q[0]).powi(2) + (p[1]-q[1]).powi(2) + (p[2]-q[2]).powi(2);
                    if d < best.0 { best = (d, *id) }
                }
                best.1
            }
        }
    };
    let basis = {
        // 直接走 assemble_typed 以带上材质（room_modes 内部不查材质）
        rart_core::fem::room_modes_with_materials(&mesh, c, fmax, nev, 1e-10, Some(&mat_of))?
    };
    println!("节点 {}，求得 {} 阶（f ≤ {:.0} Hz），耗时 {:.2} s，DC 丢弃 {}",
             basis.nodes.len(), basis.modes.len(), fmax, t0.elapsed().as_secs_f64(), basis.dc_dropped);
    println!("{:>4}{:>12}{:>12}{:>10}", "#", "f (Hz)", "f_raw", "反演量");
    for (i, m) in basis.modes.iter().enumerate().take(20) {
        println!("{:>4}{:>12.3}{:>12.3}{:>10.3}", i + 1, m.f, m.f_raw, m.f - m.f_raw);
    }
    // N2：ζ_n / T60_n（需要材质表；没有就跳过）
    let mut damps = Vec::new();
    if let Some((names, rows)) = &mat_table {
        let alpha = |mat: u16, band: usize| -> f64 {
            if mat == 0 { return 0.0 }
            rows.get((mat as usize - 1) * bands.len() + band).copied().unwrap_or(0.0)
        };
        let band_of = |f: f64| -> usize {
            // 倍频程按**对数最近**归属（f=200 Hz 属于 250 带，不是 125 带）
            let mut best = (f64::INFINITY, 0usize);
            for (i, b) in bands.iter().enumerate() {
                let d = (f.max(1e-6).ln() - b.ln()).abs();
                if d < best.0 { best = (d, i) }
            }
            best.1
        };
        let mode_kind = arg_value(args, "--damping").unwrap_or_else(|| "modal".into());
        damps = if mode_kind == "sabine" {
            let freqs: Vec<f64> = basis.modes.iter().map(|m| m.f).collect();
            rart_core::fem::damping::sabine_damping(c, mesh.volume(), &basis.wall_faces, &alpha, &band_of, &freqs)
        } else {
            basis.damping(c, &basis.wall_faces, &alpha, &band_of)
        };
        println!("阻尼口径：{}", if mode_kind == "sabine" { "sabine（忽略壁面能量集中）" } else { "modal（刚性壁模态 ⟨ψ²⟩_壁/⟨ψ²⟩_体）" });
        println!("\n{:>4}{:>10}{:>12}{:>12}{:>10}", "#", "f (Hz)", "ζ", "T60 (s)", "材质均值");
        for (i, (m, d)) in basis.modes.iter().zip(&damps).enumerate().take(12) {
            println!("{:>4}{:>10.2}{:>12.5}{:>12.2}", i + 1, m.f, d.zeta, d.t60);
        }
        // 频段 T60：**模态 EDC 拟合**（-5…-35 dB），与实测 T30 同口径。
        // ⚠️ 不能用"各模态 T60 的算术平均"：EDC 是指数和，早期斜率由快模态主导；
        // 而且刚性壁模态的 |ψ|² 在壁面集中（比值≈2），单模 T60 系统性短于 Sabine。
        println!("\n频段 T60（模态 EDC，拟合 -5…-35 dB，与实测 T30 同口径）:");
        for (bi, b) in bands.iter().enumerate() {
            let sel: Vec<usize> = (0..basis.modes.len()).filter(|&i| band_of(basis.modes[i].f) == bi).collect();
            if sel.is_empty() { continue }
            let t60 = edc_t60(&basis.modes, &damps, &sel, 4.0, 2000.0);
            println!("  {:>5} Hz: {:>3} 阶，EDC T30 = {:.3} s", b, sel.len(), t60);
        }
        // modal.bin（0.5 m 采样网格）
        let sp: f64 = arg_value(args, "--modal-spacing").and_then(|v| v.parse().ok()).unwrap_or(0.5);
        std::fs::create_dir_all(outdir).map_err(|e| format!("建目录: {e}"))?;
        rart_core::fem::damping::write_modal_bin(&outdir.join("modal.bin"), &mesh, &basis, &damps, sp)
            .map_err(|e| format!("写 modal.bin: {e}"))?;
        println!("→ {}", outdir.join("modal.bin").display());
    } else {
        println!("（未给 --materials，跳过 ζ_n / modal.bin）");
    }
    let f: Vec<f64> = basis.modes.iter().map(|m| (m.f * 1000.0).round() / 1000.0).collect();
    let js = serde_json::json!({
        "voxel": mesh.h, "dims": mesh.dims, "nodes": basis.nodes.len(),
        "volume_m3": mesh.volume(), "wall_area_m2": basis.wall_area,
        "fmax": fmax, "frequencies": f,
        "zeta": damps.iter().map(|d| (d.zeta * 1e6).round() / 1e6).collect::<Vec<_>>(),
        "dc_dropped": basis.dc_dropped,
        "seconds": t0.elapsed().as_secs_f64(),
    });
    std::fs::create_dir_all(outdir).map_err(|e| format!("建目录: {e}"))?;
    std::fs::write(outdir.join("modal_fem.json"), serde_json::to_string_pretty(&js).unwrap())
        .map_err(|e| format!("写报告: {e}"))?;
    println!("→ {}", outdir.join("modal_fem.json").display());
    Ok(())
}

/// 读材质 α 表：`名称, α125, α250, …`。返回 (名称列表, 扁平 α 数组)。
///
/// `[注意]` 文件里可能有**同名多行**（`mat_fitted.csv` 里就有两行 `ceiling`）：
/// 这里**取第一行**并在读到重复名时打印提示，避免静默错位。
fn load_material_csv(path: &str) -> rart_core::Result<(Vec<String>, Vec<f64>)> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读 {path}: {e}"))?;
    let mut names: Vec<String> = Vec::new();
    let mut vals: Vec<f64> = Vec::new();
    let mut dup = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue }
        let cells: Vec<&str> = line.split(',').map(|c| c.trim()).collect();
        // 表头（第一格不是数字起点）：跳过
        let is_header = cells.len() > 1 && cells[1].parse::<f64>().is_err();
        if is_header { continue }
        if cells.len() < 2 { continue }
        let name = cells[0].to_string();
        let nums: Vec<f64> = cells[1..].iter().filter_map(|c| c.parse::<f64>().ok()).collect();
        if nums.is_empty() { continue }
        // ⚠️ α 一定在 [0,1]：表头 `Frequencies, 125, 250, …` 的 125 能被 parse 成 f64，
        // 光看"能不能解析"会把表头当材质（实测过）。用值域判更稳。
        if nums.iter().any(|v| *v > 1.0) { continue }
        if names.iter().any(|n| *n == name) {
            dup.push((lineno + 1, name));
            continue;
        }
        names.push(name);
        vals.extend(nums);
    }
    if !dup.is_empty() {
        eprintln!("⚠️ 材质表里有重名，取第一次出现的行：{:?}", dup);
    }
    Ok((names, vals))
}

/// 用一组模态的**指数和** EDC 拟合 T60（拟合区间 -5…-35 dB，与 ISO 3382 的 T30 同口径）。
///
/// `E(t) = Σ_n exp(-2 ζ_n ω_n t)`（等模态能量假设）。返回 `−60/斜率`。
fn edc_t60(modes: &[rart_core::fem::Mode], damps: &[rart_core::fem::damping::ModeDamping],
           sel: &[usize], t_max: f64, fs: f64) -> f64 {
    let n = (t_max * fs) as usize;
    let mut e = vec![0.0f64; n];
    for &i in sel {
        let w = 2.0 * std::f64::consts::PI * modes[i].f;
        let g = 2.0 * damps[i].zeta * w;
        for (k, ek) in e.iter_mut().enumerate() { *ek += (-g * (k as f64 / fs)).exp() }
    }
    let e0 = e[0].max(1e-30);
    let db: Vec<f64> = e.iter().map(|x| 10.0 * (x / e0).max(1e-30).log10()).collect();
    // 找 -5 与 -35 dB 的时刻（线性插值）
    let cross = |target: f64| -> Option<f64> {
        for k in 1..n {
            if db[k] <= target {
                let (a, b) = (db[k - 1], db[k]);
                let f = if (a - b).abs() > 1e-12 { (a - target) / (a - b) } else { 0.0 };
                return Some((k as f64 - 1.0 + f) / fs)
            }
        }
        None
    };
    match (cross(-5.0), cross(-35.0)) {
        (Some(t1), Some(t2)) if t2 > t1 => 60.0 * (t2 - t1) / 30.0,
        _ => f64::NAN,
    }
}

/// `sabake early <mesh.obj> --src x,y,z --dst x,y,z [--materials csv] [--tau-max 0.08] [--no-angle]`
///
/// 一阶反射（`rart_core::sageo::early`）+ 逐带角度修正（`rart_core::absorption`）：
/// 把每个 tap 的延迟 / 入射角 / 材质 / 6 个倍频程的反射幅值打出来，
/// 并同时给出「不做角度修正（直接用 α_rand）」的对照，直接看差多少 dB。
fn cmd_early(args: &[String]) -> rart_core::Result<()> {
    let mesh_path = args.get(1).ok_or("early 需要 <mesh.obj>")?;
    let m = rart_core::sageo::load_obj(std::path::Path::new(mesh_path)).map_err(|e| e.to_string())?;
    let parse3 = |k: &str| -> Option<[f64; 3]> {
        arg_value(args, k).and_then(|v| {
            let t: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if t.len() == 3 { Some([t[0], t[1], t[2]]) } else { None }
        })
    };
    let src = parse3("--src").ok_or("early 需要 --src x,y,z")?;
    let dst = parse3("--dst").ok_or("early 需要 --dst x,y,z")?;
    let tau_max: f64 = arg_value(args, "--tau-max").and_then(|v| v.parse().ok()).unwrap_or(0.08);
    let bands: Vec<f64> = (arg_value(args, "--bands")
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()))
        .unwrap_or_else(|| vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0]);
    let no_angle = args.iter().any(|a| a == "--no-angle");

    let groups = rart_core::sageo::early::plane_groups(&m, 0.5, 1e-3);
    let opts = rart_core::sageo::early::EarlyOpts { c: 343.0, tau_max, tol: 1e-3 };
    let taps = rart_core::sageo::early::first_order(&m, &groups, src, dst, &opts);
    println!("平面组 {}，一阶反射 {} 条（τ ≤ {:.0} ms）", groups.len(), taps.len(), tau_max * 1e3);

    // 散射表先读好（闭包里不能用 `?`）
    let scatter_tab = arg_value(args, "--scatter").map(|p| load_material_csv(&p)).transpose()?;
    let abs = arg_value(args, "--materials").map(|p| load_material_csv(&p)).transpose()?
        .map(|(names, flat)| {
            let mut rows = vec![[0.0f64; rart_core::absorption::N_BANDS]; names.len()];
            for (i, r) in rows.iter_mut().enumerate() {
                for b in 0..rart_core::absorption::N_BANDS {
                    *r.get_mut(b).unwrap_or(&mut 0.0) = flat.get(i * bands.len() + b).copied().unwrap_or(0.0);
                }
            }
            let mut ab = rart_core::absorption::Absorber::new(names, rows);
            // `--scatter <csv>`：同格式的散射系数表（缺省 = 纯镜面）
            if let Some((sn, sf)) = &scatter_tab {
                let mut srows = vec![[0.0f64; rart_core::absorption::N_BANDS]; sn.len()];
                for (i, r) in srows.iter_mut().enumerate() {
                    for b in 0..rart_core::absorption::N_BANDS {
                        r[b] = sf.get(i * bands.len() + b).copied().unwrap_or(0.0);
                    }
                }
                // 按名字对齐到 α 表（散射表可能顺序不同）
                let mut aligned = vec![[0.0f64; rart_core::absorption::N_BANDS]; ab.names.len()];
                for (i, n) in ab.names.iter().enumerate() {
                    if let Some(j) = sn.iter().position(|x| x == n) { aligned[i] = srows[j] }
                }
                ab = ab.with_scatter(aligned);
            }
            let bad = ab.unfittable();
            if !bad.is_empty() {
                eprintln!("⚠️ 这些材质格子的 α_rand 超过实阻抗模型上界，退回 α_rand（不做角度修正）：");
                for (n, b, a) in &bad { eprintln!("    {n} @ {:?} Hz: α={a:.3}", bands.get(*b).copied().unwrap_or(0.0)) }
            }
            ab
        });

    println!("\n{:>4}{:>10}{:>9}{:>12}  {}", "#", "τ(ms)", "θ(°)", "spread", "材质");
    for (i, t) in taps.iter().enumerate() {
        println!("{:>4}{:>10.3}{:>9.1}{:>12.3e}  {}", i + 1, t.delay * 1e3,
                 t.incidence.to_degrees(), t.spread_gain, t.material);
    }

    if let Some(ab) = &abs {
        println!("\n逐带**镜面**反射幅值 |R_spec| = √((1−s)(1−α))（A）/ 旧口径 1−α_rand（B）");
        print!("{:>4}{:>12}", "#", "材质");
        for b in 0..rart_core::absorption::N_BANDS { print!("{:>13}", format!("{}Hz", bands[b] as i64)) }
        println!("   Δ(dB) 逐带");
        for (i, t) in taps.iter().enumerate() {
            let r = ab.reflect(t);
            let mi = ab.index_of(&t.material);
            print!("{:>4}{:>12}", i + 1, &t.material[..t.material.len().min(11)]);
            for b in 0..rart_core::absorption::N_BANDS {
                let a_rand = mi.map(|m| ab.zeta[m][b].alpha_rand).unwrap_or(0.0);
                print!("{:>13}", format!("{:.3}/{:.3}", r.specular[b], 1.0 - a_rand));
            }
            print!("    ");
            for b in 0..rart_core::absorption::N_BANDS {
                let a_rand = mi.map(|m| ab.zeta[m][b].alpha_rand).unwrap_or(0.0);
                let db = 20.0 * (r.reflect[b] / (1.0 - a_rand).max(1e-9)).log10();
                print!("{:>7}", format!("{:+.1}", db));
            }
            println!();
        }
        if no_angle {
            println!("\n（--no-angle：渲染时请用上面每格的 B 值）");
        }
    } else {
        println!("\n（未给 --materials，跳过逐带吸声）");
    }
    Ok(())
}

/// `sabake latet60 <bundle_dir> --mesh <obj> --materials <csv> [--volume V]`
///
/// **验收晚期场**：MoD-ART 极点尾的逐带 T60（从 `poles.json` 读）vs 同一套几何+材质
/// 的 Sabine 统计尾。两者应当接近——这是「极点尾能不能替掉扩散尾」的判据。
fn cmd_latet60(args: &[String]) -> rart_core::Result<()> {
    let bdir = std::path::Path::new(args.get(1).ok_or("latet60 需要 <bundle_dir>")?);
    let poles_txt = std::fs::read_to_string(bdir.join("poles.json"))
        .map_err(|e| format!("读 poles.json: {e}"))?;
    let pv: serde_json::Value = serde_json::from_str(&poles_txt).map_err(|e| e.to_string())?;
    let mut modes: Vec<(usize, f64)> = Vec::new();
    for m in pv["modes"].as_array().cloned().unwrap_or_default() {
        let band = m["band"].as_u64().unwrap_or(1) as usize;
        if let Some(t) = m["t60"].as_f64() { modes.push((band.saturating_sub(1), t)) }
    }
    // `[C-L1]` 生产口径由 `Convention` 决定（默认 ISO ⇒ EDC）；另两列只作**诊断对照**
    let summary = rart_core::late::band_t60_summary(
        &modes, rart_core::Convention::default().t60_summary(), None);
    let used: Vec<&str> = summary.iter().map(|s| s.method.name()).collect();
    let acceptable = summary.iter().all(|s| s.acceptable());
    let (t_diag_harm, t_diag_slow, n) = rart_core::late::pole_t60_bands(&modes, 6);
    let bands = [125.0f64, 250.0, 500.0, 1000.0, 2000.0, 4000.0];
    let t_pole: [f64; 6] = std::array::from_fn(|i| summary[i].t60);
    let t_slow = t_diag_slow;
    let mut rows: Vec<(usize, f64, f64, f64, usize)> = Vec::new();

    if let (Some(mesh), Some(csv)) = (arg_value(args, "--mesh"), arg_value(args, "--materials")) {
        let m = rart_core::sageo::load_obj(std::path::Path::new(&mesh)).map_err(|e| e.to_string())?;
        let (names, flat) = load_material_csv(&csv)?;
        // 逐材质面积
        let mut areas = vec![0.0f64; names.len()];
        let mut total = 0.0;
        for t in 0..m.num_triangles() {
            let a = m.area(t);
            total += a;
            let base = m.mats[t].rsplit("_Mat_").next().unwrap_or(&m.mats[t]).trim();
            if let Some(i) = names.iter().position(|n| n == base) { areas[i] += a }
        }
        let volume: f64 = arg_value(args, "--volume").and_then(|v| v.parse().ok())
            .or_else(|| {
                // 没有 --volume 就用包围盒（轴对齐房间成立）
                let mut mn = [f64::INFINITY; 3];
                let mut mx = [f64::NEG_INFINITY; 3];
                for v in &m.verts { for k in 0..3 { mn[k] = mn[k].min(v[k]); mx[k] = mx[k].max(v[k]) } }
                Some((mx[0] - mn[0]) * (mx[1] - mn[1]) * (mx[2] - mn[2]))
            }).unwrap_or(0.0);
        let mut a_band = [0.0f64; 6];
        for b in 0..6 {
            for (i, _) in names.iter().enumerate() {
                a_band[b] += flat.get(i * 6 + b).copied().unwrap_or(0.0) * areas[i];
            }
        }
        println!("几何 {:.1} m²（{} 三角）、V {:.1} m³", total, m.num_triangles(), volume);
        // 运行时可直接用的晚期场参数：电平=功率平衡、衰减=极点（缺失退回 Sabine）
        let late = rart_core::late::LateField::new(volume, total, &areas, &{
            let mut rows = vec![[0.0f64; 6]; names.len()];
            for (i, r) in rows.iter_mut().enumerate() {
                for b in 0..6 { r[b] = flat.get(i * 6 + b).copied().unwrap_or(0.0) }
            }
            rart_core::absorption::Absorber::new(names.clone(), rows)
        }, 343.0);
        let t_pole: [f64; 6] = std::array::from_fn(|i| summary[i].t60);
        let tail = rart_core::late::LateTail::build(&late, t_pole, &bands);
        println!("\n{:>8}{:>14}{:>12}{:>10}{:>10}", "带(Hz)", "电平 |P|²(dB)", "T60(s)", "τ(s)", "来源");
        for b in 0..6 {
            println!("{:>8.0}{:>14.1}{:>12.3}{:>10.3}{:>10}", bands[b],
                     10.0 * tail.level_sq[b].log10(), tail.t60[b], tail.tau[b],
                     if tail.from_poles[b] { "极点" } else { "Sabine" });
        }
        for b in 0..6 {
            let t60 = rart_core::late::sabine_t60(volume, a_band[b], 343.0);
            if t_pole[b].is_finite() { rows.push((b, t_pole[b], t60, t_slow[b], n[b])) }
            else { rows.push((b, f64::NAN, t60, f64::NAN, 0)) }
        }
    } else {
        for b in 0..6 { rows.push((b, t_pole[b], f64::NAN, t_slow[b], n[b])) }
    }

    println!("
{:>8}{:>7}{:>14}{:>12}{:>12}{:>10}", "带(Hz)", "模态", "生产口径", "诊断:调和", "诊断:最慢", "Sabine");
    println!("  口径：{}（{}）", used.join(","),
             if acceptable { "可用" } else { "⛔ 不与 ISO 同口径，不可用于验收" });
    for &(b, tp, ts, slow, cnt) in &rows {
        println!("{:>8.0}{:>7}{:>14.3}{:>12.3}{:>12.3}{:>10.3}", bands[b], cnt,
                 if tp.is_finite() { tp } else { f64::NAN },
                 if t_diag_harm[b].is_finite() { t_diag_harm[b] } else { f64::NAN },
                 if t_diag_slow[b].is_finite() { t_diag_slow[b] } else { f64::NAN },
                 if ts.is_finite() { ts } else { f64::NAN });
    }
    Ok(())
}
