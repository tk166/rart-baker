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
