//! 报告判据：**已知衰减的合成 IR 必须给出已知 T60**。

use rart_baker::BakeReport;

/// 测试里"缺失即失败"：把 `Option<f64>` 取出来并给出可定位的 panic 信息。
///
/// `[为什么不用 unwrap]` `Option` 化是 `PLAN22_4` 的 I3 的结果；测试若靠 `unwrap()`
/// 报错只能看到 `None`，看不到"是哪一带有问题"。
fn must(x: Option<f64>, what: &str) -> f64 {
    match x { Some(v) => v, None => panic!("{what} 缺失（None）—— IR 路径不该有缺失项") }
}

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
        let got = must(rep.bands[0].t30_s, "t30_s");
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
    let (c50a, c50b) = (must(a.bands[0].c50_db, "c50_dry"), must(b.bands[0].c50_db, "c50_wet"));
    println!("C50: 干声 {c50a:.1} dB，混响 {c50b:.1} dB");
    assert!(c50a > c50b + 6.0, "干声的 C50 应显著更高");
    assert!(must(b.bands[0].ts_ms, "ts_wet") > must(a.bands[0].ts_ms, "ts_dry"),
            "混响的中心时间应更晚");
}

#[test]
fn report_from_poles_only_fills_t60() {
    let modes = vec![
        rart_core::bundle::Mode { band: 1, t60: 1.0, left: vec![1.0], right: vec![1.0] },
        rart_core::bundle::Mode { band: 4, t60: 0.5, left: vec![1.0], right: vec![1.0] },
    ];
    let rep = BakeReport::from_poles(&modes, &rart_baker::DEFAULT_BANDS_HZ);
    println!("带0 T30 = {:?}，带3 T30 = {:?}", rep.bands[0].t30_s, rep.bands[3].t30_s);
    assert!((must(rep.bands[0].t30_s, "band0") - 1.0).abs() < 1e-12);
    assert!((must(rep.bands[3].t30_s, "band3") - 0.5).abs() < 1e-12);
    // 没有极点的带必须是 **None** 而不是 0（0 会被误读成"瞬时衰减"）
    assert!(rep.bands[1].t30_s.is_none(), "无极点的带应为 None（I3：不是 NaN）");
    assert!(rep.bands[0].c50_db.is_none(), "极点路径没有 C50 ⇒ None");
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
    assert_eq!(r.bands[0].t30_s, Some(1.111), "必须用产物的 EDC 值，不是极点汇总");
    assert_eq!(r.bands[1].t30_s, Some(0.777));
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

// ══════════════════════════════════════════════════════════════════════════
// `PLAN22_4` 的 I3：**报告必须能读回来**
//
// 旧实现用 `f64::NAN` 表示缺失，`serde_json` 写成 `null`，读回时 `f64` 拒收
// ⇒ `report.json` 写完就废掉，"读产物再分析"整条流程被静默打断。
// ══════════════════════════════════════════════════════════════════════════

/// **判据 1**：极点路径的报告（大量字段缺失）必须能 round-trip。
#[test]
fn poles_report_round_trips() {
    use rart_core::bundle::{Bundle, Mode, Poles};
    let mut b = empty_bundle();
    b.materials.band_centers_hz = vec![125.0, 250.0];
    b.poles = Poles {
        modes: vec![Mode { band: 1, t60: 1.4, left: vec![1.0], right: vec![1.0] }],
        modes_per_band: Default::default(),
        band_summary: Vec::new(),
        paths: None,
    };
    let rep = BakeReport::from_bundle(&b);
    let json = serde_json::to_string(&rep).expect("序列化失败");
    println!("json = {json}");
    assert!(!json.contains("NaN"), "JSON 里不许出现 NaN：{json}");
    let back: BakeReport = serde_json::from_str(&json).expect("读回失败（I3 的核心判据）");
    assert_eq!(back.bands.len(), rep.bands.len());
    assert!(back.bands[0].t30_s.is_some(), "有值的带必须读回 Some");
    assert!(back.bands[1].t30_s.is_none(),
            "缺失的带必须是 None（PLAN22_6 R-1：旧测试写成了 is_none || is_some 永真断言）");
    // 缺失的指标一律 None
    assert!(back.bands[0].c50_db.is_none(), "极点路径没有 C50 ⇒ 必须是 None");
}

/// **判据 2**：**旧版**报告（缺失字段写成 JSON `null`）也要能读进来。
///
/// 这是向前兼容：仓库里已有一批用旧代码生成的 `report.json`。
#[test]
fn legacy_null_report_still_parses() {
    let legacy = r#"{
        "source": "Poles",
        "fs": null,
        "note": "old",
        "bands": [
            {"band_hz": 125.0, "t30_s": 1.4, "edt_s": null,
             "c50_db": null, "c80_db": null, "d50": null, "ts_ms": null}
        ]
    }"#;
    let r: BakeReport = serde_json::from_str(legacy).expect("旧版 null 报告必须能读");
    assert_eq!(r.bands[0].t30_s, Some(1.4));
    assert_eq!(r.bands[0].edt_s, None);
    assert_eq!(r.fs, None);
}

/// **判据 3**：IR 路径的完整报告往返后数值**在容差内**不变。
///
/// ⚠️ `[别写"逐位"——`PLAN22_3 V7` 已经踩过]` `serde_json` 的 f64 **解析**
/// 在约 15 % 的样本上差 **1 ulp**（实测 2000 个样例中 302 例；例如
/// `60.864443730886876` 读回成 `60.86444373088688`）。这是 JSON 的表示精度问题，
/// 与我们的物理无关 ⇒ 判据用**相对 1e-12**，并在注释里写明容差来源。
#[test]
fn ir_report_round_trips_within_tolerance() {
    let close = |a: Option<f64>, b: Option<f64>, what: &str| {
        match (a, b) {
            (Some(x), Some(y)) => {
                let rel = (x - y).abs() / x.abs().max(1e-300);
                assert!(rel <= 1e-12, "{what} 往返偏差 {rel:e} 超过 1e-12（{x} vs {y}）");
            }
            (None, None) => {}
            _ => panic!("{what} 的 Some/None 不一致：{a:?} vs {b:?}"),
        }
    };
    let ir = decay_ir(0.8, 8000.0, 1.2);
    let rep = BakeReport::from_ir(&ir, 8000.0, &[500.0, 1000.0]);
    let json = serde_json::to_string(&rep).unwrap();
    let back: BakeReport = serde_json::from_str(&json).unwrap();
    for (a, b) in rep.bands.iter().zip(back.bands.iter()) {
        assert_eq!(a.band_hz, b.band_hz);
        close(a.t30_s, b.t30_s, "T30");
        close(a.edt_s, b.edt_s, "EDT");
        close(a.c50_db, b.c50_db, "C50");
        close(a.ts_ms, b.ts_ms, "Ts");
    }
    close(back.fs, Some(8000.0), "fs");
}
