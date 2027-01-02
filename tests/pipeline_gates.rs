//! Phase A 门禁 (`B-P0-1`)：`pipeline::t60_vs_analytic_with` 必须：
//! 1. 优先使用产物内 `band_summary`（EDC 口径），不再静默降级成 `SlowestPole`；
//! 2. 尊重 `record_short == true`（保持 `NaN`，不偷偷回退最慢极点）；
//! 3. 显式响应 `AirParams`（高湿度 vs 低湿度下 4 kHz Eyring 参考值明显不同）；
//! 4. 对 `band == 0` 异常模态不发生下溢 panic。

use rart_core::bundle::{
    BandSummary, Bundle, Geometry, Manifest, Material, Materials, Mode, Poles, Recipe, Topology,
};
use rart_core::phys::air::{AirParams, BandFreqEval};
use std::collections::BTreeMap;

fn synthetic_bundle(with_summary: bool, record_short_b0: bool) -> Bundle {
    // 6x4x3 m 简单单三角面积标定（实际 V=72, S=108）
    let mut mats = BTreeMap::new();
    mats.insert(
        "wall".to_string(),
        Material {
            absorption: vec![0.15; 6],
            scattering: vec![0.5; 6],
            transmission_loss: Vec::new(),
        },
    );
    let materials = Materials {
        band_centers_hz: vec![125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0],
        materials: mats,
    };
    let geometry = Geometry {
        vertices: vec![0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0],
        triangles: vec![0, 1, 2],
        normals: vec![0.0, 0.0, 1.0],
        patch_ids: vec![0],
        material_ids: vec![0],
    };
    // 构造极点：最慢极点故意设为 1.20 s，而 EDC band_summary 设为 0.65 s，便于区分是否降级
    let mut modes: Vec<Mode> = (1u32..=6)
        .map(|b| Mode {
            band: b,
            t60: 1.20,
            left: vec![1.0],
            right: vec![1.0],
        })
        .collect();
    // 故意夹入一条 band == 0 的坏记录，校验不会 underflow panic
    modes.push(Mode {
        band: 0,
        t60: 9.9,
        left: vec![1.0],
        right: vec![1.0],
    });
    let band_summary = if with_summary {
        materials
            .band_centers_hz
            .iter()
            .enumerate()
            .map(|(i, &fc)| BandSummary {
                band_hz: fc,
                method: "edc".to_string(),
                t30_s: Some(0.65),
                t20_s: Some(0.64),
                edt_s: Some(0.63),
                fit_rms_db: Some(0.1),
                tail_db: Some(-42.0),
                record_short: i == 0 && record_short_b0,
                count: 1,
            })
            .collect()
    } else {
        Vec::new()
    };
    let modes_per_band: BTreeMap<u32, usize> = (1u32..=6).map(|b| (b, 1)).collect();
    Bundle {
        manifest: Manifest {
            version: rart_core::bundle::FORMAT_VERSION,
            created_at: "0".into(),
            generator: "test".into(),
            files: BTreeMap::new(),
            recipe: Recipe::default(),
        },
        geometry,
        materials,
        poles: Poles {
            modes,
            modes_per_band,
            band_summary,
            paths: None,
        },
        kernels: None,
        fem_modes: None,
        topology: Topology {
            open_edges: 0,
            nonmanifold_edges: 0,
            degenerate_triangles: 0,
            surface_m2: 108.0,
            volume_m3: 72.0,
            normals_inward: true,
            mean_absorption: vec![0.15; 6],
        },
    }
}

#[test]
fn t60_vs_analytic_uses_band_summary_and_respects_record_short_and_air() {
    let b = synthetic_bundle(true, true);
    let dry = AirParams {
        temperature_c: 20.0,
        relative_humidity_pct: 15.0,
        pressure_kpa: 101.325,
        band_eval: BandFreqEval::Center,
    };
    let humid = AirParams {
        temperature_c: 20.0,
        relative_humidity_pct: 75.0,
        pressure_kpa: 101.325,
        band_eval: BandFreqEval::Center,
    };
    let rows_dry = rart_baker::pipeline::t60_vs_analytic_with(&b, dry);
    let rows_humid = rart_baker::pipeline::t60_vs_analytic_with(&b, humid);

    // Band 0 标记了 record_short => 必须保持 NaN（绝不可静默回退到最慢极点 1.20 s）
    assert!(
        rows_dry[0].t60_modal.is_nan(),
        "record_short 频带应保持 NaN，实得 {:?}",
        rows_dry[0]
    );
    // Band 1..5 必须直接用 band_summary 的 EDC 0.65 s（而不是最慢极点 1.20 s）
    for i in 1..6 {
        assert_eq!(rows_dry[i].method, "edc", "band {i} 误降级为 {}", rows_dry[i].method);
        assert!(
            (rows_dry[i].t60_modal - 0.65).abs() < 1e-9,
            "band {i} 未采用 band_summary EDC：实得 {}",
            rows_dry[i].t60_modal
        );
    }
    // 干燥 vs 潮湿空气下，4 kHz 的 Eyring 参考值必须有明显差异
    assert!(
        (rows_dry[5].t60_eyring - rows_humid[5].t60_eyring).abs() > 0.02,
        "t60_vs_analytic_with 未按 AirParams 计算 4 kHz 空气吸收：dry={:.4} vs humid={:.4}",
        rows_dry[5].t60_eyring,
        rows_humid[5].t60_eyring
    );
}

/// Phase C 门禁：端到端纯内存类型化 `pipeline::build`（不经 `run_cli`、不写中间 `.mtx`），
/// 在合成鞋盒网格上产出合法 v1.1 `.sabundle`（含 `band_summary`、空气参数 Recipe、geom_hash）。
#[test]
fn typed_pipeline_build_end_to_end_shoebox() {
    let base = std::env::temp_dir().join(format!(
        "rart_baker_typed_build_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    // 6x5x3 m 内向法向鞋盒（6 个平面 = 12 个三角形，6 个 patch）
    let obj = "\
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
    let csv = "\
Frequencies,125,250,500,1000,2000,4000
wall,0.20,0.20,0.22,0.25,0.28,0.30
wall,0.50,0.50,0.50,0.50,0.50,0.50
";
    let obj_path = base.join("shoebox.obj");
    let csv_path = base.join("materials.csv");
    let out_dir = base.join("out.sabundle");
    std::fs::write(&obj_path, obj).unwrap();
    std::fs::write(&csv_path, csv).unwrap();

    let air = AirParams {
        temperature_c: 21.5,
        relative_humidity_pct: 40.0,
        pressure_kpa: 101.325,
        band_eval: BandFreqEval::Center,
    };
    let opts = rart_baker::BuildOpts {
        mesh: obj_path,
        materials_csv: csv_path,
        out: out_dir.clone(),
        work: std::path::PathBuf::new(), // 空路径 => 全程纯内存零中间盘 I/O
        points: 2.0,
        rays: 64,
        nev: 4,
        fs: 1000.0,
        short_delay: "clamp".into(),
        air,
    };

    let outcome = rart_baker::build(&opts).expect("typed pipeline::build 应成功");
    assert!(outcome.verdict.ok(), "产物门禁应通过: {:?}", outcome.verdict);
    assert_eq!(outcome.bundle.manifest.version, rart_core::bundle::FORMAT_VERSION);
    assert!(outcome.bundle.manifest.generator.starts_with("rart-baker"));
    let recipe = &outcome.bundle.manifest.recipe;
    assert_eq!(recipe.sampler.as_deref(), Some("interior"));
    assert_eq!(recipe.skip_mode.as_deref(), Some("per-tri"));
    assert_eq!(recipe.fs, Some(1000.0));
    assert_eq!(recipe.nev, Some(4));
    assert_eq!(recipe.short_delay.as_deref(), Some("clamp"));
    assert_eq!(recipe.visibility.as_deref(), Some("intersect"));
    assert_eq!(recipe.fill_empty_diffuse, Some(true));
    assert!(recipe.specular_columns_filled.is_some());
    assert!(recipe.diffuse_columns_filled.is_some());
    assert_eq!(outcome.bundle.manifest.recipe.air_temperature_c, Some(21.5));
    assert_eq!(outcome.bundle.manifest.recipe.air_humidity_pct, Some(40.0));
    assert_eq!(outcome.bundle.manifest.recipe.air_band_eval.as_deref(), Some("center"));
    assert!(outcome.bundle.manifest.recipe.geom_hash.is_some());
    assert_eq!(outcome.bundle.poles.band_summary.len(), 6);
    assert!(
        outcome.bundle.poles.band_summary.iter().all(|s| s.method == "edc"),
        "每带都必须记录 edc 汇总"
    );
    // T60 应在合理范围（V=90, S=126, α≈0.20..0.30 => Eyring ~0.4..0.6s）
    for row in &outcome.t60 {
        assert!(row.t60_modal.is_finite() && row.t60_modal > 0.15 && row.t60_modal < 1.5,
                "频段 {} Hz T60 异常: {:?}", row.band_hz, row);
    }

    assert!(outcome.bundle.fem_modes.is_none());
    assert!(!out_dir.join(Bundle::FEM_MODES).exists());

    // 降低采样率，使相邻面路径被删除、对面路径保留，同时验证 FEM 独立段。
    let drop_opts = rart_baker::BuildOpts { fs: 350.0, short_delay: "drop".into(), ..opts };
    let with_fem = rart_baker::pipeline::build_with_fem(&drop_opts).expect("FEM 鞋盒烘焙");
    assert!(with_fem.bundle.manifest.files.contains_key(Bundle::FEM_MODES));
    let disk = Bundle::read(&out_dir).expect("读回并校验清单");
    let kept = disk.manifest.recipe.num_paths.unwrap();
    assert!(kept > 0 && kept < outcome.bundle.manifest.recipe.num_paths.unwrap());
    let paths = disk.poles.paths.as_ref().unwrap();
    assert_eq!(paths.num_slots, kept + 1);
    assert!(paths.pairs.iter().flatten().all(|&slot| slot as usize <= kept));
    for pole in &disk.poles.modes {
        assert_eq!((pole.left[kept], pole.right[kept]), (0.0, 0.0));
    }
    let modes = disk.fem_modes.expect("fem_modes.bin");
    modes.validate().unwrap();
    assert!(modes.n_modes() > 0);
    assert!(modes.freq_hz.iter().all(|&f| f <= 120.0));
    assert!(modes.psi.iter().any(|v| v.abs() > 1e-6));
    assert!(modes.zeta.iter().any(|&z| z > 0.0));
    // 6 m 长边的首个轴向模态。
    let first = modes.freq_hz.iter().copied().fold(f64::INFINITY, f64::min);
    assert!((first - 343.2 / 12.0).abs() < 1.0, "首阶频率 {first}");

    let _ = std::fs::remove_dir_all(&base);
}
