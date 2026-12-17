//! 门禁判据：**坏产物必须被拦下，好产物必须放行**。

use rart_baker::{check_bundle, Severity};
use rart_core::bundle::{
    Bundle, Geometry, Manifest, Material, Materials, Mode, Poles, Topology, FORMAT_VERSION,
};

fn bundle_with(modes: Vec<Mode>, normals_inward: bool, open_edges: usize) -> Bundle {
    let mut materials = std::collections::BTreeMap::new();
    materials.insert("wall".to_string(), Material {
        absorption: vec![0.2; 6], scattering: vec![0.1; 6], transmission_loss: vec![]
    });
    Bundle {
        manifest: Manifest {
            version: FORMAT_VERSION, created_at: "test".into(), generator: "test".into(),
            files: Default::default(), recipe: Default::default(),
        },
        geometry: Geometry {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            triangles: vec![0, 1, 2],
            normals: vec![0.0, 0.0, 1.0],
            patch_ids: vec![0],
            material_ids: vec![0],
        },
        materials: Materials { band_centers_hz: vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0], materials },
        poles: Poles { modes, modes_per_band: Default::default(), band_summary: Vec::new(), paths: None },
        kernels: None,
        fem_modes: None,
        topology: Topology {
            open_edges, nonmanifold_edges: 0, degenerate_triangles: 0,
            surface_m2: 1.0, volume_m3: 1.0, normals_inward, mean_absorption: vec![0.2; 6],
        },
    }
}

fn good_mode(band: u32, t60: f64) -> Mode {
    Mode { band, t60, left: vec![0.5, 0.5], right: vec![0.5, 0.5] }
}

#[test]
fn good_bundle_passes() {
    let b = bundle_with(vec![good_mode(1, 1.2), good_mode(3, 0.8)], true, 0);
    let v = check_bundle(&b);
    for g in &v.gates { println!("{} {:<22} {}", if g.ok { "✅" } else { "❌" }, g.check, g.detail) }
    assert!(v.ok(), "好产物被拦下了");
}

#[test]
fn non_decaying_pole_is_rejected() {
    // ⭐ 硬红线（PLAN21 §3.1 第 5 步）：|λ| ≥ 1 ⟺ t60 ≤ 0 ⇒ 能量不灭
    let b = bundle_with(vec![good_mode(1, 1.2), good_mode(2, 0.0)], true, 0);
    let v = check_bundle(&b);
    assert!(!v.ok(), "未衰减的极点必须被拦下");
    let e = v.errors().next().unwrap();
    println!("拦下原因：[{}] {} — {}", e.step, e.check, e.detail);
    assert_eq!(e.check, "poles-on-unit-circle");
    assert!(e.detail.contains("不衰减"), "错误信息要说清原因：{}", e.detail);
}

#[test]
fn out_of_range_material_coefficient_is_rejected() {
    let mut b = bundle_with(vec![good_mode(1, 1.0)], true, 0);
    b.materials.materials.get_mut("wall").unwrap().absorption[2] = 1.5;
    let v = check_bundle(&b);
    assert!(!v.ok());
    assert!(v.errors().any(|g| g.check == "coefficients-in-range"));
}

#[test]
fn outward_normals_warn_but_do_not_block() {
    let b = bundle_with(vec![good_mode(1, 1.0)], false, 0);
    let v = check_bundle(&b);
    assert!(v.ok(), "法向朝外只应警告（非凸房间会误判），不该拦");
    let w = v.warnings().next().unwrap();
    assert_eq!(w.severity, Severity::Warn);
    println!("警告：{}", w.detail);
}

#[test]
fn mismatched_eigenvector_lengths_rejected() {
    let mut b = bundle_with(vec![good_mode(1, 1.0)], true, 0);
    b.poles.modes[0].left = vec![1.0, 2.0, 3.0]; // 与 right (2) 不等长
    let v = check_bundle(&b);
    assert!(!v.ok());
    assert!(v.errors().any(|g| g.check == "eigenvector-shape"));
}
