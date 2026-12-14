//! 报告判据：**已知衰减的合成 IR 必须给出已知 T60**。

use rart_baker::BakeReport;

/// 指数衰减噪声 IR：`x[n] = w[n] · 10^(−3n/(t60·fs))`（能量正好是 −60 dB/T60）。
fn decay_ir(t60: f64, fs: f64, secs: f64) -> Vec<f64> {
    let n = (secs * fs) as usize;
    let mut st = 0x1234_5678u64;
    (0..n).map(|k| {
        st ^= st >> 12; st ^= st << 25; st ^= st >> 27;
        let w = ((st.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0;
        w * 10f64.powf(-3.0 * k as f64 / (t60 * fs))
    }).collect()
}

#[test]
fn t60_from_synthetic_decay_matches() {
    let fs = 8000.0;
    for want in [0.3f64, 0.5, 1.0] {
        let ir = decay_ir(want, fs, want * 1.5);
        let rep = BakeReport::from_ir(&ir, fs, &[1000.0]);
        let got = rep.bands[0].t30_s;
        println!("注入 T30 {want:.2} s ⇒ 报告 {got:.3} s（偏差 {:.1}%）", (got - want) / want * 100.0);
        assert!((got - want).abs() / want < 0.10, "T30 偏差过大：{got:.3} vs {want}");
    }
}

#[test]
fn later_decay_has_lower_clarity() {
    let fs = 8000.0;
    let dry = decay_ir(0.15, fs, 0.3);
    let wet = decay_ir(2.0, fs, 3.0);
    let (a, b) = (BakeReport::from_ir(&dry, fs, &[1000.0]), BakeReport::from_ir(&wet, fs, &[1000.0]));
    println!("C50: 干声 {:.1} dB，混响 {:.1} dB", a.bands[0].c50_db, b.bands[0].c50_db);
    assert!(a.bands[0].c50_db > b.bands[0].c50_db + 6.0, "干声的 C50 应显著更高");
    assert!(b.bands[0].ts_ms > a.bands[0].ts_ms, "混响的中心时间应更晚");
}

#[test]
fn report_from_poles_only_fills_t60() {
    let modes = vec![
        rart_core::bundle::Mode { band: 1, t60: 1.0, left: vec![1.0], right: vec![1.0] },
        rart_core::bundle::Mode { band: 4, t60: 0.5, left: vec![1.0], right: vec![1.0] },
    ];
    let rep = BakeReport::from_poles(&modes, &rart_baker::DEFAULT_BANDS_HZ);
    println!("带0 T30 = {:.3}，带3 T30 = {:.3}", rep.bands[0].t30_s, rep.bands[3].t30_s);
    assert!((rep.bands[0].t30_s - 1.0).abs() < 1e-12);
    assert!((rep.bands[3].t30_s - 0.5).abs() < 1e-12);
    // 没有极点的带必须是 NaN 而不是 0（0 会被误读成"瞬时衰减"）
    assert!(rep.bands[1].t30_s.is_nan(), "无极点的带应为 NaN");
    assert!(rep.bands[0].c50_db.is_nan());
}

// ──────────────────────────────────────────────────────────────────────────
// `[S1-B]` 产物必须自带带口径标签的逐带汇总
// ──────────────────────────────────────────────────────────────────────────

/// 最小可用的空产物（`Bundle` 没有 `Default`，逐字段给零值）。
fn empty_bundle() -> rart_core::bundle::Bundle {
    use rart_core::bundle::{Bundle, Geometry, Manifest, Materials, Poles, Topology};
    let m = Manifest {
        version: rart_core::bundle::FORMAT_VERSION,
        created_at: String::new(),
        generator: String::from("test"),
        files: Default::default(),
        recipe: Default::default(),
    };
    Bundle {
        manifest: m,
        geometry: Geometry { vertices: Vec::new(), triangles: Vec::new(),
                             normals: Vec::new(), patch_ids: Vec::new(),
                             material_ids: Vec::new() },
        materials: Materials { band_centers_hz: Vec::new(), materials: Default::default() },
        poles: Poles::default(),
        kernels: None,
        topology: Topology { open_edges: 0, nonmanifold_edges: 0, degenerate_triangles: 0,
                             surface_m2: 0.0, volume_m3: 0.0, normals_inward: true,
                             mean_absorption: Vec::new() },
    }
}

/// **判据 1**：产物带 `band_summary`（`method == "edc"`）时，
/// `from_bundle` 必须**原样取用它**，不许退回极点口径。
///
/// `[为什么这条判据必须存在]` 旧实现里 `report` / `rart-spatial info` / 引擎
/// 各算各的口径，同一份产物出现 **0.54 / 1.34 / 1.97 s** 三个数却谁都不报错
/// （`PLAN22 §14.2`）。判据必须钉住"消费者用的是产物里那个数"。
#[test]
fn bundle_summary_takes_precedence_over_poles() {
    use rart_core::bundle::{BandSummary, Bundle, Mode, Poles};
    let mut b = empty_bundle();
    b.materials.band_centers_hz = vec![125.0, 250.0];
    // 极点侧故意给一个**明显不同**的值（调和平均会得到 0.25 s）
    b.poles = Poles {
        modes: vec![
            Mode { band: 1, t60: 0.5, left: vec![1.0], right: vec![1.0] },
            Mode { band: 1, t60: 2.0, left: vec![1.0], right: vec![1.0] },
        ],
        modes_per_band: Default::default(),
        band_summary: vec![
            BandSummary { band_hz: 125.0, method: "edc".into(), count: 2,
                          t30_s: Some(1.111), t20_s: Some(1.234), edt_s: None,
                          fit_rms_db: Some(0.01), record_short: false, tail_db: Some(-70.0) },
            BandSummary { band_hz: 250.0, method: "edc".into(), count: 2,
                          t30_s: Some(0.777), t20_s: Some(0.888), edt_s: None,
                          fit_rms_db: Some(0.01), record_short: false, tail_db: Some(-70.0) },
        ],
        paths: None,
    };
    let r = BakeReport::from_bundle(&b);
    assert_eq!(r.bands[0].t30_s, 1.111, "必须用产物的 EDC 值，不是极点汇总");
    assert_eq!(r.bands[1].t30_s, 0.777);
    assert!(r.note.contains("edc"), "口径必须写进 note：{}", r.note);
    assert!(r.note.contains("可用"), "EDC 且记录够 ⇒ 可验收：{}", r.note);
}

/// **判据 2**：无 `band_summary` 的旧产物 ⇒ 降级，且 **note 里必须出现"降级"字样**。
///
/// `[为什么]` 静默降级正是"三个数"的成因。缺数据必须看得见。
#[test]
fn legacy_bundle_without_summary_must_say_downgraded() {
    use rart_core::bundle::{Bundle, Mode, Poles};
    let mut b = empty_bundle();
    b.materials.band_centers_hz = vec![500.0];
    b.poles = Poles {
        modes: vec![Mode { band: 1, t60: 1.0, left: vec![1.0], right: vec![1.0] }],
        modes_per_band: Default::default(),
        band_summary: Vec::new(),
        paths: None,
    };
    let r = BakeReport::from_bundle(&b);
    assert!(r.note.contains("降级"), "缺 band_summary 时必须标注降级：{}", r.note);
    assert!(r.note.contains("不可用于验收"), "降级口径不可验收：{}", r.note);
}

/// **判据 3**：`record_short == true` 的带 ⇒ 不可验收（`H6` 闸 ①）。
#[test]
fn record_short_band_blocks_acceptance() {
    use rart_core::bundle::{BandSummary, Bundle, Poles};
    let mut b = empty_bundle();
    b.materials.band_centers_hz = vec![125.0];
    b.poles = Poles {
        modes: Vec::new(), modes_per_band: Default::default(),
        band_summary: vec![BandSummary {
            band_hz: 125.0, method: "edc".into(), count: 4,
            t30_s: None, t20_s: None, edt_s: None, fit_rms_db: None,
            record_short: true, tail_db: Some(-22.0),
        }],
        paths: None,
    };
    let r = BakeReport::from_bundle(&b);
    assert!(r.note.contains("记录不足"), "必须报出记录不足：{}", r.note);
    assert!(r.note.contains("不可用于验收"));
}
