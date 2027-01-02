//! **Phase 3 Gate 2 验收测试**（`PLAN22_6 Phase 3B §3.4`）：
//!
//! > 用 `rart-baker` 烘一个**闭合鞋盒**，再烘"同一个鞋盒 + 4 块宽频 `AbsorberBlock`"，
//! > 两趟都用 `--preset fast`，断言：
//! > 1. `escaped_rays == 0`（两趟都必须，即"能量无处可漏"）；
//! > 2. T20 在**中高频（500 Hz–4 kHz）严格下降**（加了吸声必须更短）；
//! > 3. `--progress-jsonl` 的 `pct` 单调不减、以 `"stage":"done"` 收尾，事件字段齐全；
//! > 4. 两趟的 `.sabundle` 都能被 `Bundle::read` 读回（并带 `band_summary`）。
//!
//! 这一条 Gate 覆盖的是整条**侧车链路**：`preflight` → 构件合并（2 mm 离墙净空 + 逐面 6 带材质）
//! → 逐面材质 → ART → MoD-ART → 打包 → 进度流，任何一环退化成"静默出数"都会在这里掉。
//!
//! ⚠️ 用**真二进制**（`CARGO_BIN_EXE_rart-baker`）而不是库函数：`rart-ar` 就是这么调它的
//! （命令行契约、stdout 纯 JSONL、退出码都在测试范围内）。

use std::path::{Path, PathBuf};
use std::process::Command;

use rart_baker::elements::{parse_elements_json, AcousticElement};
use rart_core::bundle::Bundle;

/// 6 个倍频程中心（断言下标用）。
const BAND_HZ: [f64; 6] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];

/// 闭合鞋盒 6 × 5 × 3 m，12 个三角形 / 6 个 patch（法向朝内）。
const SHOEBOX_OBJ: &str = "\
v 0 0 0
v 6 0 0
v 6 5 0
v 0 5 0
v 0 0 3
v 6 0 3
v 6 5 3
v 0 5 3
usemtl Patch_1_Mat_wall
f 1 2 3
f 1 3 4
usemtl Patch_2_Mat_wall
f 5 7 6
f 5 8 7
usemtl Patch_3_Mat_wall
f 1 6 2
f 1 5 6
usemtl Patch_4_Mat_wall
f 4 3 7
f 4 7 8
usemtl Patch_5_Mat_wall
f 1 4 8
f 1 8 5
usemtl Patch_6_Mat_wall
f 2 6 7
f 2 7 3
";

/// 反射为主、散射中等的硬墙（α 0.20…0.30）。
const MATERIALS_CSV: &str = "\
Frequencies,125,250,500,1000,2000,4000
wall,0.20,0.20,0.22,0.25,0.28,0.30
wall,0.50,0.50,0.50,0.50,0.50,0.50
";

/// 4 块宽频吸声板：贴 4 面墙的中央，离墙 50 mm 空腔，2 mm 默认净空由 `rart-baker` 自己加。
///
/// 每块 1.2 × 0.6 × 0.10 m ⇒ 4 块共 8.04 m² 表面（≈ 房间 134 m² 的 6 %），
/// `mineral_wool_absorber` 的 α 在中高频 0.78–0.96 ⇒ 中高频 T20 必须明显变短。
fn elements_json() -> String {
    let panel = |id: &str, w: f64, cx: f64, cy: f64, cz: f64, right: &str, normal: &str| {
        format!(
            r#"{{"kind":"absorber_block","id":"{id}","enabled":true,"ab_group":"A",
                "width_m":{w},"height_m":0.6,"thickness_m":0.10,"air_gap_m":0.05,
                "center":[{cx},{cy},{cz}],"right":{right},"up":[0,0,1],"normal":{normal},
                "material":"mineral_wool_absorber"}}"#
        )
    };
    let panels = vec![
        // y=0 墙（朝 +y）
        panel("A_left", 1.2, 1.5, 0.0, 1.5, "[1,0,0]", "[0,1,0]"),
        // y=5 墙（朝 −y）
        panel("A_right", 1.2, 3.0, 5.0, 1.5, "[1,0,0]", "[0,-1,0]"),
        // x=0 墙（朝 +x）
        panel("A_back", 1.5, 0.0, 2.5, 1.5, "[0,1,0]", "[1,0,0]"),
        // x=6 墙（朝 −x）
        panel("A_front", 1.5, 6.0, 2.5, 1.5, "[0,1,0]", "[-1,0,0]"),
    ];
    format!(r#"{{"elements":[{}]}}"#, panels.join(","))
}

fn exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_rart-baker"))
}

/// 每个用例一个独立目录（并行测试互不干扰）。
fn case_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "rart_baker_gate2_{}_{tag}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_case(dir: &Path, with_elements: bool) -> (PathBuf, PathBuf, Option<PathBuf>) {
    let obj = dir.join("shoebox.obj");
    let csv = dir.join("materials.csv");
    std::fs::write(&obj, SHOEBOX_OBJ).unwrap();
    std::fs::write(&csv, MATERIALS_CSV).unwrap();
    let elements = if with_elements {
        let p = dir.join("elements.json");
        std::fs::write(&p, elements_json()).unwrap();
        Some(p)
    } else {
        None
    };
    (obj, csv, elements)
}

/// `--progress-jsonl` 的一行事件（只用测试需要的字段）。
#[derive(Debug, Clone, serde::Deserialize)]
struct ProgressLine {
    stage: String,
    pct: f64,
    elapsed_ms: u64,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    bundle_path: Option<String>,
    #[serde(default)]
    band_hz: Option<Vec<f64>>,
    #[serde(default)]
    t20_s: Option<Vec<Option<f64>>>,
    #[serde(default)]
    d50: Option<Vec<Option<f64>>>,
    #[serde(default)]
    escaped_rays: Option<usize>,
    #[serde(default)]
    preset: Option<String>,
    /// `[cross-review M2]` M2 质量门禁 ① 的质量信号（**不影响**侧车退出码）
    #[serde(default)]
    t60_gate_ok: Option<bool>,
    #[serde(default)]
    worst_t60_err_pct: Option<f64>,
}

struct BakeRun {
    stdout: String,
    stderr: String,
    code: i32,
    bundle: PathBuf,
}

fn run_bake(dir: &Path, with_elements: bool) -> BakeRun {
    let (obj, csv, elements) = write_case(dir, with_elements);
    let bundle_dir = dir.join("out.sabundle");
    let mut cmd = Command::new(exe());
    cmd.arg("build")
        .arg(&obj)
        .arg("--materials")
        .arg(&csv)
        .arg("-o")
        .arg(&bundle_dir)
        .arg("--preset")
        .arg("fast")
        .arg("--progress-jsonl");
    if let Some(e) = &elements {
        cmd.arg("--extra-elements").arg(e);
    }
    let out = cmd.output().expect("run rart-baker build");
    BakeRun {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        code: out.status.code().unwrap_or(-1),
        bundle: bundle_dir,
    }
}

/// 解析 JSONL。
///
/// 契约是**前缀过滤**而不是"stdout 绝对纯净"：`rart-core` 的 ART 核在少数情况下会往 stdout
/// 打一行中文诊断（`kernel.rs` 的 `println!`，侧车屏蔽不掉别人 crate 的标准输出）。
/// ⇒ 只认以 `{"stage":` 开头的行；**同时断言这些行每一行都是合法 JSON**，
/// 并且断言它们确实以 `stage` 作为第一个键（否则前缀过滤本身就会失效）。
fn parse_jsonl(stdout: &str) -> Vec<ProgressLine> {
    let mut out = Vec::new();
    for (i, line) in stdout.lines().enumerate() {
        if !line.starts_with("{\"stage\":") {
            // rart-core 的 stdout 诊断（可能夹杂中文），按契约忽略
            continue;
        }
        let v: ProgressLine = serde_json::from_str(line).unwrap_or_else(|e| {
            panic!("stdout 第 {} 行不是合法 JSONL（{e}）：{line}", i + 1)
        });
        out.push(v);
    }
    out
}

#[test]
fn gate2_absorber_panels_reduce_t20_and_emit_valid_progress_and_bundle() {
    let bare_dir = case_dir("bare");
    let bare = run_bake(&bare_dir, false);
    assert_eq!(
        bare.code, 0,
        "bare bake 必须成功（M2 门禁也包含在内）\n--- stderr ---\n{}",
        bare.stderr
    );

    let treated_dir = case_dir("treated");
    let treated = run_bake(&treated_dir, true);
    assert_eq!(
        treated.code, 0,
        "treated bake 必须成功\n--- stderr ---\n{}",
        treated.stderr
    );

    // ── ① 进度流：纯 JSONL、pct 单调、以 done 收尾、字段齐全
    let bare_events = parse_jsonl(&bare.stdout);
    assert!(
        bare_events.len() >= 5,
        "至少要有 load_mesh/art_rays/edc_fit/write_bundle/done：{:?}",
        bare_events.iter().map(|e| e.stage.clone()).collect::<Vec<_>>()
    );
    let stages: Vec<&str> = bare_events.iter().map(|e| e.stage.as_str()).collect();
    // 契约自检：每条事件的第一个键必须是 `stage`（rart-ar 的前缀过滤靠它）
    for line in bare.stdout.lines().filter(|l| l.starts_with('{')) {
        assert!(
            line.starts_with("{\"stage\":"),
            "所有 JSON 行都必须以 {{\"stage\": 开头：{line}"
        );
    }
    assert_eq!(*stages.first().unwrap(), "load_mesh");
    assert_eq!(*stages.last().unwrap(), "done", "必须以 done 收尾：{stages:?}");
    assert!(stages.contains(&"art_rays"), "{stages:?}");
    assert!(stages.contains(&"edc_fit"), "{stages:?}");
    assert!(stages.contains(&"write_bundle"), "{stages:?}");
    for (i, w) in bare_events.windows(2).enumerate() {
        assert!(
            w[1].pct >= w[0].pct,
            "pct 必须单调不减（第 {i}→{} 条：{} → {}）",
            i + 1,
            w[0].pct,
            w[1].pct
        );
        assert!(
            w[1].elapsed_ms >= w[0].elapsed_ms,
            "elapsed_ms 必须单调不减"
        );
    }
    let done = bare_events.last().unwrap();
    assert_eq!(done.pct, 100.0);
    assert_eq!(done.preset.as_deref(), Some("fast"));
    let done_bundle = done.bundle_path.as_deref().expect("done 必须带 bundle_path");
    assert_eq!(
        done_bundle,
        bare.bundle.display().to_string(),
        "bundle_path 必须指向本次写出的 .sabundle"
    );
    assert!(bare.bundle.is_dir(), "bundle_path 指向的目录必须真实存在");
    assert_eq!(
        done.band_hz.as_deref(),
        Some(&BAND_HZ[..]),
        "6 带中心频率必须原样给 rart-ar"
    );
    let bare_t20 = done.t20_s.clone().expect("done 必须带 6 带 t20_s");
    let bare_d50 = done.d50.clone().expect("done 必须带 6 带 d50");
    // `[cross-review M2]` 质量门禁必须作为**字段**交给 UI（而不是靠退出码暗示）
    assert!(
        done.t60_gate_ok.is_some(),
        "done 事件必须带 t60_gate_ok（侧车 HUD 用它标质量警告）"
    );
    assert_eq!(bare_t20.len(), 6);
    assert_eq!(bare_d50.len(), 6);
    assert!(
        bare_events
            .iter()
            .any(|e| e.stage == "load_mesh" && e.detail.as_deref().unwrap_or("").contains("tris")),
        "load_mesh 事件必须带三角形数（HUD 要显示）"
    );

    // ── ② 两趟 escaped_rays 都必须为 0（几何无漏声）
    assert_eq!(
        done.escaped_rays,
        Some(0),
        "bare 房间是闭合的，泄漏探针必须为 0\n{:#?}",
        bare.stderr
    );
    let treated_done = parse_jsonl(&treated.stdout)
        .pop()
        .expect("treated 必须有 done 事件");
    assert_eq!(
        treated_done.escaped_rays,
        Some(0),
        "合并 4 块水密吸声板后仍必须无泄漏\n{:#?}",
        treated.stderr
    );
    let treated_t20 = treated_done.t20_s.clone().expect("treated 的 t20_s");
    let treated_d50 = treated_done.d50.clone().expect("treated 的 d50");
    assert_eq!(
        treated_done.bundle_path.as_deref(),
        Some(treated.bundle.display().to_string().as_str()),
        "treated 的 bundle_path 必须指向自己的产物目录"
    );

    // ── ③ 中高频 T20 严格下降（500 Hz–4 kHz）
    for (i, &fc) in BAND_HZ.iter().enumerate() {
        if !(500.0..=4000.0).contains(&fc) {
            continue;
        }
        let (b, t) = (
            bare_t20[i].unwrap_or_else(|| panic!("bare {fc} Hz 的 T20 不可测")),
            treated_t20[i].unwrap_or_else(|| panic!("treated {fc} Hz 的 T20 不可测")),
        );
        assert!(
            t < b,
            "{fc} Hz：加吸声板后 T20 必须变短，实得 bare {b:.4} s vs treated {t:.4} s\
             （bare={bare_t20:?} treated={treated_t20:?}）"
        );
        // 幅度必须"物理上可信"：至少 2 % 但不许离谱（>80 % 意味着材质下标错位）
        let drop = (b - t) / b;
        assert!(
            (0.02..0.80).contains(&drop),
            "{fc} Hz 的 T20 降幅 {:.1}% 不在可信区间 2%–80%（bare {b:.4} s → treated {t:.4} s）",
            drop * 100.0
        );
    }
    // 125 Hz 不该大幅变短（矿棉在低频几乎没有吸声）——防止"全频带一起掉"的假阳性
    if let (Some(b), Some(t)) = (bare_t20[0], treated_t20[0]) {
        assert!(
            (t - b).abs() / b < 0.20,
            "125 Hz 是低频段，吸声板不该让它变化超过 20 %（bare {b:.4} s vs treated {t:.4} s）"
        );
    }
    // D50（清晰度）必须随吸声升高（早期能量占比变大）
    if let (Some(b), Some(t)) = (bare_d50[3], treated_d50[3]) {
        assert!(
            t > b,
            "1 kHz 的 D50 应随吸声升高：bare {b:.4} vs treated {t:.4}"
        );
    }

    // ── ④ 两趟的 .sabundle 都必须能被 Bundle::read 读回，并带 6 带 band_summary
    for (label, run) in [("bare", &bare), ("treated", &treated)] {
        let b = Bundle::read(&run.bundle)
            .unwrap_or_else(|e| panic!("{label} 的 .sabundle 读不回来：{e}"));
        assert!(
            b.manifest.generator.starts_with("rart-baker"),
            "{label}: {:?}",
            b.manifest.generator
        );
        assert_eq!(b.poles.band_summary.len(), 6, "{label} 必须有 6 带 band_summary");
        assert!(
            b.poles.band_summary.iter().all(|s| s.method == "edc"),
            "{label} 的 band_summary 必须全是 EDC 口径"
        );
        assert!(!b.poles.modes.is_empty(), "{label} 必须有极点");
        assert!(
            b.topology.open_edges == 0 && b.topology.nonmanifold_edges == 0,
            "{label} 的产物拓扑必须闭合"
        );
        // 构件确实进了产物几何（treated 比 bare 多 48 个三角形）
        if label == "treated" {
            assert_eq!(b.geometry.num_triangles(), 60, "12（房间）+ 4×12（吸声板）");
            assert_eq!(b.geometry.num_patches(), 30, "6 + 4×6 个盒面 patch");
            // 逐面材质：每个构件 3 个材质槽（front/back/side）
            for id in ["A_left", "A_right", "A_back", "A_front"] {
                for face in ["front", "back", "side"] {
                    let name = format!("{id}__{face}");
                    let m = b.materials.materials.get(&name).unwrap_or_else(|| {
                        panic!("产物里缺少构件材质 {name}：{:?}", b.materials.materials.keys().collect::<Vec<_>>())
                    });
                    assert_eq!(m.absorption.len(), 6, "{name} 必须是 6 带");
                    assert!(m.absorption[3] > 0.8, "{name} 的 1 kHz α 应 > 0.8");
                }
            }
            // 房间墙仍是 wall 的系数（不是被面板顶替）——材质下标错位的护栏
            let wall = &b.materials.materials["wall"];
            assert!(
                (wall.absorption[2] - 0.22).abs() < 1e-12,
                "房间墙的 500 Hz α 必须是 0.22，实得 {}；这里有材质下标错位的风险",
                wall.absorption[2]
            );
            assert!(
                (b.topology.mean_absorption[2] - 0.22).abs() < 0.10,
                "面积加权 500 Hz ᾱ 应接近 0.22–0.26（实得 {}），偏大说明墙被换成了吸声材质",
                b.topology.mean_absorption[2]
            );
        } else {
            assert_eq!(b.geometry.num_triangles(), 12);
            assert_eq!(b.materials.materials.len(), 1, "bare 只有 wall 一种材质");
        }
    }
    let _ = (bare_dir, treated_dir);
}

/// `[cross-review M2]` **退出码口径**（同一份"必然过不了 M2 门禁"的房间，跑两趟）：
///
/// | 调用 | 质量门禁 | 期望退出码 |
/// |---|---|---|
/// | 纯 legacy `build`（无侧车开关）| ❌ 27.9 % | **1**（Phase 2 的 CI 语义不变）|
/// | `--preset fast --progress-jsonl` | ❌ 28 % | **0** + `t60_gate_ok=false`（产物可用）|
///
/// 用 α = 0.95 全频带的重吸声房间把门禁**确定性**推到 25 % 以上（不受采样起伏影响），
/// 这样两条分支都不依赖"某个房间恰好卡在 15 % 边上"。
#[test]
fn gate2_sidecar_exit_code_is_zero_while_plain_legacy_build_keeps_exit_1() {
    let dir = case_dir("exit_code");
    let obj = dir.join("shoebox.obj");
    let csv = dir.join("very_absorptive.csv");
    std::fs::write(&obj, SHOEBOX_OBJ).unwrap();
    std::fs::write(
        &csv,
        "Frequencies,125,250,500,1000,2000,4000\n\
         wall,0.95,0.95,0.95,0.95,0.95,0.95\n\
         wall,0.10,0.10,0.10,0.10,0.10,0.10\n",
    )
    .unwrap();

    // ① 纯 legacy：没有任何侧车开关 ⇒ 保留严格的 M2 门禁退出码
    let legacy = Command::new(exe())
        .arg("build")
        .arg(&obj)
        .arg("--materials")
        .arg(&csv)
        .arg("-o")
        .arg(dir.join("legacy.sabundle"))
        .output()
        .expect("run legacy rart-baker build");
    let legacy_stdout = String::from_utf8_lossy(&legacy.stdout).into_owned();
    assert_eq!(
        legacy.status.code(),
        Some(1),
        "纯 legacy build 的质量门禁没过必须返回 1（CI 语义不变）\n{legacy_stdout}"
    );
    assert!(
        legacy_stdout.contains("M2 门禁 ① 未过"),
        "legacy 必须明确报出门禁未过：\n{legacy_stdout}"
    );

    // ② 侧车：产物写成即 0，质量门禁只作为 done 事件里的字段
    let sidecar = Command::new(exe())
        .arg("build")
        .arg(&obj)
        .arg("--materials")
        .arg(&csv)
        .arg("-o")
        .arg(dir.join("sidecar.sabundle"))
        .arg("--preset")
        .arg("fast")
        .arg("--progress-jsonl")
        .output()
        .expect("run sidecar rart-baker build");
    let stdout = String::from_utf8_lossy(&sidecar.stdout).into_owned();
    let done = parse_jsonl(&stdout).pop().expect("侧车必须发 done 事件");
    assert_eq!(
        done.t60_gate_ok,
        Some(false),
        "这个房间必须真的过不了质量门禁（否则这条测试就没在测分支）"
    );
    assert!(
        done.worst_t60_err_pct.unwrap_or(0.0) > 15.0,
        "最差偏差必须 > 15%：{:?}",
        done.worst_t60_err_pct
    );
    assert_eq!(
        sidecar.status.code(),
        Some(0),
        "侧车模式：`.sabundle` 已写成 ⇒ 退出码必须是 0（质量警告不是崩溃）\n{stdout}"
    );
    assert!(
        dir.join("sidecar.sabundle").join("manifest.json").is_file(),
        "退出码 0 必须对应真实写出的产物"
    );
    let _ = dir;
}

/// `preflight --json`：输出的 JSON 必须与 `MeshPreflightReport` 的字段逐字对齐，
/// 并且对闭合鞋盒给出 `is_watertight == true` / `signed_volume_m3 == −90`。
#[test]
fn gate2_preflight_json_matches_report_schema() {
    let dir = case_dir("preflight");
    let (obj, _csv, _e) = write_case(&dir, false);
    let out = Command::new(exe())
        .arg("preflight")
        .arg("--mesh")
        .arg(&obj)
        .arg("--json")
        .output()
        .expect("run rart-baker preflight");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let txt = String::from_utf8_lossy(&out.stdout);
    let v: serde_json::Value = serde_json::from_str(&txt).expect("preflight 必须输出 JSON");
    for key in [
        "num_vertices", "num_triangles", "bbox_min", "bbox_max", "extents_m",
        "surface_area_m2", "signed_volume_m3", "open_boundary_edges", "non_manifold_edges",
        "degenerate_triangles", "is_watertight", "scale_warning",
    ] {
        assert!(v.get(key).is_some(), "preflight JSON 缺少字段 `{key}`：{txt}");
    }

    let rep: rart_baker::MeshPreflightReport =
        serde_json::from_str(&txt).expect("必须能被 MeshPreflightReport 反序列化（rart-ar 就是这么读的）");
    assert_eq!(rep.num_vertices, 8);
    assert_eq!(rep.num_triangles, 12);
    assert!(rep.is_watertight, "{rep:?}");
    assert_eq!(rep.open_boundary_edges.len(), 0);
    assert_eq!(rep.non_manifold_edges.len(), 0);
    assert!(rep.degenerate_triangles.is_empty());
    assert!((rep.surface_area_m2 - 126.0).abs() < 1e-9);
    // 房间法向朝内 ⇒ 有符号体积为负
    assert!((rep.signed_volume_m3 + 90.0).abs() < 1e-9, "V = {}", rep.signed_volume_m3);
    assert_eq!(rep.scale_warning, None);

    // 毫米当成米 ⇒ 必须给出可执行的换算建议（UI 的一键 rescale 靠它）
    let out_mm = Command::new(exe())
        .arg("preflight")
        .arg("--mesh")
        .arg(&obj)
        .arg("--scale")
        .arg("0.001")
        .arg("--json")
        .output()
        .expect("run preflight --scale");
    let rep_mm: rart_baker::MeshPreflightReport =
        serde_json::from_str(&String::from_utf8_lossy(&out_mm.stdout)).unwrap();
    assert!((rep_mm.extents_m[0] - 0.006).abs() < 1e-12, "{:?}", rep_mm.extents_m);
    assert!(
        rep_mm.scale_warning.as_deref().unwrap_or("").contains("--scale"),
        "缩放后仍偏小，必须提示 --scale：{:?}",
        rep_mm.scale_warning
    );
    let _ = dir;
}

/// `rart-ar` 的**真实调用形态**：没有材质 CSV（`--materials` 只在 CSV 存在时才传），
/// 全部面材质走 `--face-materials` 的内联系数，另加 4 块吸声板。
///
/// 这条守的是"没有 CSV 也必须能烘"——否则侧车会在正常场景里直接退化成参数错误。
#[test]
fn gate2_bake_without_materials_csv_uses_face_materials_and_elements() {
    let dir = case_dir("no_csv");
    let obj = dir.join("room.obj");
    std::fs::write(&obj, SHOEBOX_OBJ).unwrap();
    // 12 个三角形全部刷成 Carpet（系数内联，名字只是标签）
    let faces = r#"{
        "schema_version": 1,
        "band_centers_hz": [125,250,500,1000,2000,4000],
        "materials": {"Carpet": {"alpha": [0.05,0.10,0.20,0.45,0.65,0.70],
                                 "scatter": [0.10,0.10,0.10,0.10,0.10,0.10]}},
        "overrides": [{"triangles": [0,1,2,3,4,5,6,7,8,9,10,11], "material": "Carpet"}]
    }"#;
    let faces_path = dir.join("faces.json");
    std::fs::write(&faces_path, faces).unwrap();
    let el_path = dir.join("elements.json");
    std::fs::write(&el_path, elements_json()).unwrap();
    let bundle = dir.join("out.sabundle");

    let out = Command::new(exe())
        .arg("build")
        .arg(&obj)
        .arg("-o")
        .arg(&bundle)
        .arg("--preset")
        .arg("fast")
        .arg("--extra-elements")
        .arg(&el_path)
        .arg("--face-materials")
        .arg(&faces_path)
        .arg("--progress-jsonl")
        .output()
        .expect("run rart-baker build (no --materials)");
    assert_eq!(
        out.status.code(),
        Some(0),
        "没有 --materials 也必须能烘（rart-ar 的正常形态）\n--- stderr ---\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let events = parse_jsonl(&String::from_utf8_lossy(&out.stdout));
    let done = events.last().expect("必须有 done");
    assert_eq!(done.stage, "done");
    assert_eq!(done.escaped_rays, Some(0), "合并 4 块板之后仍须无泄漏");
    assert_eq!(done.preset.as_deref(), Some("fast"));
    // 覆盖完整 ⇒ 反推表的中性兜底**不该**被当成"α 是猜的"来报警（假警报会让真警报失效）
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("未使用中性兜底"),
        "全部面都被 --face-materials 覆盖时，告警必须说未使用兜底；实得：\n{stderr}"
    );

    let b = Bundle::read(&bundle).expect(".sabundle 必须可读");
    // 面材质确实按内联系数落地（Carpet 1 kHz α = 0.45）
    let carpet = &b.materials.materials["Carpet"];
    assert!((carpet.absorption[3] - 0.45).abs() < 1e-12, "{:?}", carpet.absorption);
    // 房间墙的 usemtl 名 `wall` 不是内置预设 ⇒ 反推时用了中性兜底，但现在被 Carpet 覆盖
    let mut carpet_tris = 0;
    let carpet_id = b
        .materials
        .materials
        .keys()
        .position(|k| k == "Carpet")
        .unwrap() as u32;
    for t in 0..12 {
        if b.geometry.material_ids[t] == carpet_id {
            carpet_tris += 1;
        }
    }
    assert_eq!(carpet_tris, 12, "12 个房间三角形都必须刷成 Carpet");
    assert_eq!(b.geometry.num_triangles(), 60, "12 + 4×12");
    assert_eq!(b.geometry.num_patches(), 30);
    // 反推的兜底材质仍留在表里（被覆盖前注册），但没有任何三角形引用它
    assert!(b.materials.materials.contains_key("wall"));
    assert!(
        !b.geometry.material_ids.iter().any(|&m| m == 0)
            || b.materials.materials.keys().next().map(String::as_str) != Some("wall"),
        "材质下标必须被重映射到 Carpet"
    );
}

/// 构件 JSON 的解析与"离墙 2 mm"落地（库级，不跑烘焙 ⇒ 快）：
/// 4 块板的中心必须沿各自法向推 `air_gap + 2 mm`，且合并后整网仍然水密。
#[test]
fn gate2_element_merge_is_watertight_and_clears_the_wall() {
    use rart_baker::elements::merge_elements;
    use rart_baker::mesh_preflight::{from_core_mesh, MeshPreflightReport};

    let elems: Vec<AcousticElement> = parse_elements_json(&elements_json()).unwrap();
    assert_eq!(elems.len(), 4);
    for e in &elems {
        let placed = e.placed_box();
        // front 面朝空气：法向统一指向房间内部
        assert!(placed.normal.iter().any(|v| v.abs() > 0.5), "{:?}", placed.normal);
        // 沿法向推了 air_gap + 2 mm
        let delta = [
            placed.center[0] - e.panel.center[0],
            placed.center[1] - e.panel.center[1],
            placed.center[2] - e.panel.center[2],
        ];
        let along = delta[0] * placed.normal[0]
            + delta[1] * placed.normal[1]
            + delta[2] * placed.normal[2];
        assert!(
            (along - (e.air_gap_m + 0.002)).abs() < 1e-12,
            "构件 {} 应沿法向推 air_gap+2 mm，实得 {along}",
            e.id
        );
    }

    // 合并进房间壳：整网仍然水密（这是 Gate 2 的几何前提）
    let dir = case_dir("merge");
    let (obj, csv, _e) = write_case(&dir, false);
    let mats = rart_baker::pipeline::load_materials_csv_public(&csv).unwrap();
    let mut mesh = rart_core::Mesh::from_raves_obj(&obj, Some(&mats)).unwrap();
    let mut mats = mats;
    let before = from_core_mesh(&mesh);
    assert!(before.is_watertight);
    let summary = merge_elements(&mut mesh, &mut mats, &elems).unwrap();
    assert_eq!(summary.added_triangles, 48);
    assert_eq!(summary.added_patches, 24);
    let after: MeshPreflightReport = from_core_mesh(&mesh);
    assert!(after.is_watertight, "合并后必须水密：{after:?}");
    assert_eq!(after.open_boundary_edges.len(), 0);
    // 泄漏探针也必须是 0（Gate 2 的 escaped_rays 就是它）
    let leak = rart_baker::probe_leaks(&mesh);
    assert_eq!(leak.escaped_rays, 0, "{}", leak.summary_line());
    let _ = dir;
}
