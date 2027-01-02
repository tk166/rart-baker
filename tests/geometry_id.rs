//! **几何指纹（`obj_fnv1a64`）的 CLI 契约**（`[cross-review H1 / M3]`）。
//!
//! `--face-materials` / `--extra-elements` 都按**面序 / patch 序**落到当前网格上：
//! 换过模型之后混用旧文件会刷错面、把吸声板塞到别处，而烘焙照样 `exit 0`。
//! 两份文件都可以在顶层写 `obj_fnv1a64`（导出时那份网格的 FNV-1a 64）来锁死这份对应关系：
//!
//! | 情形 | 默认 | `--require-geometry-id` |
//! |---|---|---|
//! | 指纹一致 | 放行 | 放行 |
//! | 指纹不一致 | **`exit 1`**（绝不继续烘焙） | **`exit 1`** |
//! | 没有指纹（旧导出） | 放行 + 显式兼容告警 | **`exit 1`** |
//!
//! ⚠️ 用**真二进制**（`CARGO_BIN_EXE_rart-baker`）：`rart-ar` 就是这么调它的，
//! 参数解析（`--require-geometry-id` 是新加的布尔 flag）和退出码都在测试范围内。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 闭合鞋盒 6 × 5 × 3 m，12 个三角形 / 6 个 patch（法向朝内，raves 命名）。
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

const MATERIALS_CSV: &str = "\
Frequencies,125,250,500,1000,2000,4000
wall,0.20,0.20,0.22,0.25,0.28,0.30
";

/// 12 个面全部刷成硬墙的内联系数（配合 `--face-materials`）。
const FACES: &str = r#"{"materials":{"Painted":{"alpha":[0.20,0.20,0.22,0.25,0.28,0.30],
                                        "scatter":[0.10,0.10,0.10,0.10,0.10,0.10]}},
    "overrides":[{"triangles":[0,1,2,3,4,5,6,7,8,9,10,11],"material":"Painted"}]}"#;

fn exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_rart-baker"))
}

/// 每个用例一个独立目录（并行测试互不干扰）。
fn case_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rart_baker_geomid_{}_{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// 写一份鞋盒 + 材质表 + 面材质/构件文件并跑一次 `build`。
///
/// `faces` / `elements` 是**完整文件内容**（由调用方决定带不带指纹）；
/// `--preset fast` 固定带上：侧车模式下退出码只回答"产物写成了没有"。
fn run_build(dir: &Path, faces: &str, elements: Option<&str>, extra_args: &[&str]) -> Run {
    let obj = dir.join("room.obj");
    std::fs::write(&obj, SHOEBOX_OBJ).unwrap();
    let csv = dir.join("materials.csv");
    std::fs::write(&csv, MATERIALS_CSV).unwrap();
    let faces_path = dir.join("faces.json");
    std::fs::write(&faces_path, faces).unwrap();

    let mut cmd = Command::new(exe());
    cmd.arg("build")
        .arg(&obj)
        .arg("--materials")
        .arg(&csv)
        .arg("-o")
        .arg(dir.join("out.sabundle"))
        .arg("--preset")
        .arg("fast")
        .arg("--face-materials")
        .arg(&faces_path);
    if let Some(el) = elements {
        let el_path = dir.join("elements.json");
        std::fs::write(&el_path, el).unwrap();
        cmd.arg("--extra-elements").arg(&el_path);
    }
    for a in extra_args {
        cmd.arg(a);
    }
    let out = cmd.output().expect("run rart-baker build");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// `SHOEBOX_OBJ` 的 FNV-1a 64（= `rart-ar` 导出时写进 `obj_fnv1a64` 的值；
/// `fs::write` 写的就是这份 UTF-8 字节，所以与烘焙时读到的完全一致）。
fn obj_digest() -> String {
    rart_core::bundle::fnv1a64_hex(SHOEBOX_OBJ.as_bytes())
}

/// 给面材质文件加/不加顶层指纹（其余内容不变）。
fn faces_with(digest: Option<&str>) -> String {
    let head = match digest {
        Some(d) => format!(r#"{{"obj_fnv1a64":"{d}","#),
        None => "{".to_string(),
    };
    head + FACES.trim_start_matches('{')
}

/// 面材质缺指纹：默认**放行但必须留痕**；`--require-geometry-id` 下必须硬失败。
#[test]
fn missing_face_materials_fingerprint_warns_by_default_and_is_fatal_when_required() {
    // ① 默认（向后兼容）：烘得出来，但人读报表里必须点名"没有指纹、无法校验"
    let dir = case_dir("faces_missing_default");
    let r = run_build(&dir, FACES, None, &[]);
    assert_eq!(r.code, 0, "默认必须兼容放行\n--- stderr ---\n{}", r.stderr);
    assert!(
        r.stdout.contains("缺少 obj_fnv1a64 几何指纹"),
        "缺失指纹必须留痕：\n{}",
        r.stdout
    );
    assert!(r.stdout.contains("--face-materials"), "{}", r.stdout);
    assert!(r.stdout.contains("兼容放行"), "{}", r.stdout);

    // ② --require-geometry-id：同样的输入必须失败，且说清缺的是什么
    let dir = case_dir("faces_missing_required");
    let r = run_build(&dir, FACES, None, &["--require-geometry-id"]);
    assert_eq!(r.code, 1, "严格模式必须拒绝\n--- stdout ---\n{}", r.stdout);
    assert!(
        r.stderr.contains("--require-geometry-id"),
        "报错必须点名开关：\n{}",
        r.stderr
    );
    assert!(r.stderr.contains("--face-materials"), "{}", r.stderr);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 面材质指纹一致 ⇒ 正常烘，且**不产生**兼容告警（不能狼来了）。
#[test]
fn matching_face_materials_fingerprint_bakes_without_the_compatibility_warning() {
    let dir = case_dir("faces_match");
    let digest = obj_digest();
    let faces = faces_with(Some(&digest));
    let r = run_build(&dir, &faces, None, &["--require-geometry-id"]);
    assert_eq!(r.code, 0, "指纹一致必须放行\n--- stderr ---\n{}", r.stderr);
    assert!(
        !r.stdout.contains("缺少 obj_fnv1a64"),
        "指纹对得上就不该报兼容告警：\n{}",
        r.stdout
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 面材质指纹不一致（换过模型）⇒ 烘焙前就失败，并点名两边的标识。
#[test]
fn mismatched_face_materials_fingerprint_is_rejected() {
    let dir = case_dir("faces_mismatch");
    let digest = obj_digest();
    let faces = faces_with(Some("0000000000000000"));
    let r = run_build(&dir, &faces, None, &[]);
    assert_eq!(r.code, 1, "指纹不一致必须拒绝\n--- stdout ---\n{}", r.stdout);
    assert!(r.stderr.contains("不一致"), "{}", r.stderr);
    assert!(r.stderr.contains("0000000000000000"), "{}", r.stderr);
    assert!(r.stderr.contains(&digest), "报错必须给出实际指纹：{}", r.stderr);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--extra-elements` 与面材质同一套规则：缺指纹默认告警、严格模式失败、不一致直接拒绝。
#[test]
fn extra_elements_fingerprint_is_enforced_too() {
    let element = |head: &str| {
        format!(
            r#"{head}"elements":[{{"kind":"absorber_block","id":"A1","enabled":true,
                "width_m":1.2,"height_m":0.6,"thickness_m":0.10,"air_gap_m":0.05,
                "center":[1.0,2.0,1.5],"right":[1,0,0],"up":[0,1,0],"normal":[0,0,1],
                "material":"mineral_wool_absorber"}}]}}"#
        )
    };
    let digest = obj_digest();
    let faces_ok = faces_with(Some(&digest));

    // ① 缺指纹 + 严格模式 ⇒ 失败（点名 --extra-elements）
    let dir = case_dir("elems_missing_required");
    let r = run_build(
        &dir,
        &faces_ok,
        Some(&element("{")),
        &["--require-geometry-id"],
    );
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(r.stderr.contains("--extra-elements"), "{}", r.stderr);
    assert!(r.stderr.contains("--require-geometry-id"), "{}", r.stderr);
    let _ = std::fs::remove_dir_all(&dir);

    // ② 指纹不一致 ⇒ 失败（即便没开严格模式）
    let dir = case_dir("elems_mismatch");
    let bad = element(r#"{"obj_fnv1a64":"0000000000000000","#);
    let r = run_build(&dir, &faces_ok, Some(&bad), &[]);
    assert_eq!(r.code, 1, "{}", r.stdout);
    assert!(r.stderr.contains("不一致"), "{}", r.stderr);
    assert!(r.stderr.contains("--extra-elements"), "{}", r.stderr);
    let _ = std::fs::remove_dir_all(&dir);

    // ③ 指纹一致 ⇒ 正常烘，且不报兼容告警
    let dir = case_dir("elems_match");
    let good = element(&format!(r#"{{"obj_fnv1a64":"{digest}","#));
    let r = run_build(&dir, &faces_ok, Some(&good), &["--require-geometry-id"]);
    assert_eq!(r.code, 0, "指纹一致必须放行\n--- stderr ---\n{}", r.stderr);
    assert!(
        !r.stdout.contains("--extra-elements 缺少"),
        "指纹对得上就不该报兼容告警：\n{}",
        r.stdout
    );
    let _ = std::fs::remove_dir_all(&dir);
}
