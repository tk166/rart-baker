//! 预检判据：**超出设计范围的输入必须在 ART 之前被标出来**。
//!
//! `[实测]` 事故：鞋盒每面 1 个 patch（6 patch）⇒ T60 低 11.8%，而当时**没有任何报错**。

use rart_baker::preflight::{self, Opts, Severity};
use rart_core::bundle::{Material, Materials};
use rart_core::room::prep::Mesh;

fn mats(alpha: f64) -> Materials {
    let mut m = std::collections::BTreeMap::new();
    m.insert("wall".to_string(), Material { absorption: vec![alpha; 6], scattering: vec![0.1; 6], transmission_loss: vec![] });
    Materials { band_centers_hz: vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0], materials: m }
}

/// 鞋盒：先按**已验证的外向绕序**建 12 个三角形，再翻成朝内，
/// 然后每个三角形 1→4 保序细分（绕序不变 ⇒ 法向仍一致）。
/// `per_edge = 1` ⇒ 6 patch / 12 三角形；`per_edge = 4` ⇒ 96 patch / 192 三角形。
fn box_mesh(per_edge: usize) -> Mesh {
    let (x, y, z) = (4.0f64, 3.0, 2.5);
    let v = [[0.0, 0.0, 0.0], [x, 0.0, 0.0], [x, y, 0.0], [0.0, y, 0.0],
             [0.0, 0.0, z], [x, 0.0, z], [x, y, z], [0.0, y, z]];
    // 外向绕序的四边形（从外面看逆时针）
    let quads = [[0usize, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [3, 7, 6, 2], [0, 4, 7, 3], [1, 2, 6, 5]];
    let mut verts: Vec<[f64; 3]> = v.to_vec();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for q in quads {
        // 翻绕序 ⇒ 朝内（房间的正确约定）
        tris.push([q[0], q[2], q[1]]);
        tris.push([q[0], q[3], q[2]]);
    }

    let mut m = Mesh::default();
    let mut pid = 0u32;
    let n = per_edge.max(1);
    let mut add = |p: [f64; 3], m: &mut Mesh| -> u32 {
        let id = (m.vertices.len() / 3) as u32;
        m.vertices.push(p[0] as f32); m.vertices.push(p[1] as f32); m.vertices.push(p[2] as f32);
        id
    };
    for t in tris {
        let (a, b, c) = (verts[t[0]], verts[t[1]], verts[t[2]]);
        // 重心坐标划分成 n² 个子三角形，每个子三角形一个 patch
        let lerp = |p: [f64; 3], q: [f64; 3], s: f64| [p[0] + (q[0] - p[0]) * s, p[1] + (q[1] - p[1]) * s, p[2] + (q[2] - p[2]) * s];
        for i in 0..n {
            for j in 0..(n - i) {
                let (u0, v0) = (i as f64 / n as f64, j as f64 / n as f64);
                let (u1, v1) = ((i + 1) as f64 / n as f64, j as f64 / n as f64);
                let (u2, v2) = (i as f64 / n as f64, (j + 1) as f64 / n as f64);
                let pt = |u: f64, vv: f64| {
                    let w = 1.0 - u - vv;
                    [a[0] * w + b[0] * u + c[0] * vv,
                     a[1] * w + b[1] * u + c[1] * vv,
                     a[2] * w + b[2] * u + c[2] * vv]
                };
                let p0 = add(pt(u0, v0), &mut m);
                let p1 = add(pt(u1, v1), &mut m);
                let p2 = add(pt(u2, v2), &mut m);
                m.triangles.extend([p0, p1, p2]);
                m.patch_ids.push(pid);
                m.material_ids.push(0);
                pid += 1;
                // 内三角（i+j+1 < n 时）
                if i + j + 2 <= n {
                    let (u3, v3) = ((i + 1) as f64 / n as f64, (j + 1) as f64 / n as f64);
                    let p3 = add(pt(u3, v3), &mut m);
                    m.triangles.extend([p1, p3, p2]);
                    m.patch_ids.push(pid);
                    m.material_ids.push(0);
                    pid += 1;
                }
            }
        }
        let _ = lerp;
    }
    m
}

fn opts() -> Opts { Opts { points: 40.0, rays: 2000, fs: 5000.0 } }

#[test]
fn coarse_patch_is_flagged_before_art() {
    let r = preflight::check(&box_mesh(1), &mats(0.15), &opts());
    let f = r.warns().find(|f| f.check.starts_with("patch")).expect("必须报 patch 太粗");
    println!("{}: {}", f.check, f.detail);
    assert!(r.can_proceed(), "太粗应只是警告（能算，但结果不可信）");
    assert!(f.detail.contains("比值"), "警告必须带可量化依据");
}

#[test]
fn fine_patch_passes_without_patch_warning() {
    let r = preflight::check(&box_mesh(4), &mats(0.15), &opts());
    for f in &r.findings { println!("{:?} {}: {}", f.severity, f.check, f.detail) }
    assert!(!r.warns().any(|f| f.check == "patch-too-coarse"), "细 patch 不该报太粗");
    assert!(r.can_proceed());
}

#[test]
fn bad_material_is_an_error() {
    let r = preflight::check(&box_mesh(4), &mats(1.5), &opts());
    assert!(!r.can_proceed(), "α=1.5 必须拦住");
    assert!(r.errors().any(|f| f.check == "material-range"));
}

#[test]
fn sparse_sampling_warns() {
    let r = preflight::check(&box_mesh(4), &mats(0.15), &Opts { points: 5.0, rays: 100, fs: 5000.0 });
    assert!(r.warns().any(|f| f.check == "sampling-points"));
    assert!(r.warns().any(|f| f.check == "sampling-rays"));
}

#[test]
fn low_fs_flags_delay_quantization() {
    let r = preflight::check(&box_mesh(4), &mats(0.15), &Opts { points: 40.0, rays: 2000, fs: 500.0 });
    let f = r.warns().find(|f| f.check == "delay-quantization").expect("fs 太低必须提示");
    println!("{}", f.detail);
    assert_eq!(f.severity, Severity::Warn);
}
