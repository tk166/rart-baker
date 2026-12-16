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
