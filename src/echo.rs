//! **反射图样对比**：RS 类自由场场景的正确判据（`EVAL01 §8`）。
//!
//! # 为什么不用 ISO 3382-1 的混响参数
//!
//! RS1–RS7 是"自由场 + 刚性板"，IR 只有几个离散脉冲。实测 RS3 上算出的 T30=0.4 s
//! 是 **EDC 撞噪声底后的伪斜率**；我们的一阶仿真给出 C80=288 dB（晚场≈0 的数学产物）。
//! ⇒ 对这类场景要比**逐个反射的到达时间与相对电平**。
//!
//! # 口径
//!
//! - 包络：1 ms 窗口 RMS，电平一律相对**直达峰**；
//! - 直达：前 `DIRECT_WINDOW_MS` 内最强的峰；
//! - 某次反射：**按几何预期到达时间**在 `±tol` 内找峰（`[踩过]` 早先按"第 2 强峰"找，
//!   结果把 14 ms 的旁瓣当成了 22 ms 的反射，得出 +22 dB 的假偏差）。

/// 一个峰：到达时间（ms）与相对直达的电平（dB）。
#[derive(Debug, Clone, Copy)]
pub struct Peak { pub t_ms: f64, pub level_db: f64 }

/// 直达峰的搜索窗口（ms）。`[踩过]` 原来写死 8 ms，但 BRAS RS4 的直达在 **11 ms**
/// （声源到麦克风 3.8 m）⇒ 直接被排除，整个对比返回"没找到峰"。
/// 现在默认 20 ms，并允许调用方覆盖（大房间直达可以更晚）。
pub const DIRECT_WINDOW_MS: f64 = 20.0;

/// 直达判据的门槛（相对全局最大峰，dB）。直达要"够响"才算，避免抓到噪声。
const DIRECT_FLOOR_DB: f64 = -30.0;
pub const MIN_GAP_MS: f64 = 1.0;

/// 1 ms RMS 包络上的局部峰，按时间排序，电平相对全局最大。
fn envelope_peaks(ir: &[f64], fs: f64, floor_db: f64) -> Vec<(f64, f64)> {
    let w = ((0.001 * fs).round() as usize).max(1);
    let n = ir.len() / w;
    if n == 0 { return Vec::new() }
    let env: Vec<f64> = (0..n).map(|i| {
        let seg = &ir[i * w..(i + 1) * w];
        (seg.iter().map(|v| v * v).sum::<f64>() / seg.len() as f64).sqrt()
    }).collect();
    let peak = env.iter().cloned().fold(0.0f64, f64::max);
    if peak <= 0.0 { return Vec::new() }
    let thr = peak * 10f64.powf(floor_db / 20.0);
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (i, &e) in env.iter().enumerate() {
        if e < thr { continue }
        let t = (i as f64 * w as f64) / fs * 1e3;
        match out.last_mut() {
            Some(last) if t - last.0 <= MIN_GAP_MS => { if e > last.1 { *last = (t, e) } }
            _ => out.push((t, e)),
        }
    }
    out.into_iter().map(|(t, e)| (t, 20.0 * (e / peak).log10())).collect()
}

/// 取**直达峰**：窗口内**最先到达**且高于门槛的那个峰。
///
/// ⚠️ `[踩过]` 早先写成"窗口内最强者"。在 BRAS RS1 里声源是**瞄准地板**的
/// ⇒ 反射比直达强，于是"直达"抓到了反射，三组配置都返回同一个 16.96 ms，
/// 看上去像"直达没对上"。物理上直达的定义是**最先到达**，不是最响。
pub fn direct_peak(ir: &[f64], fs: f64) -> Option<Peak> { direct_peak_within(ir, fs, DIRECT_WINDOW_MS) }

/// 指定直达搜索窗口的版本（同样取**最先**到达的合格峰）。
pub fn direct_peak_within(ir: &[f64], fs: f64, window_ms: f64) -> Option<Peak> {
    let ps = envelope_peaks(ir, fs, -40.0);
    let first = ps.iter().copied().find(|(t, l)| *t <= window_ms && *l >= DIRECT_FLOOR_DB)?;
    Some(Peak { t_ms: first.0, level_db: first.1 })
}

/// 在 `t_expect ± tol` 内找最强峰（= 某次反射）。
pub fn echo_peak(ir: &[f64], fs: f64, t_expect_ms: f64, tol_ms: f64) -> Option<Peak> {
    let ps = envelope_peaks(ir, fs, -40.0);
    let c: Vec<(f64, f64)> = ps.into_iter()
        .filter(|(t, _)| (t - t_expect_ms).abs() <= tol_ms).collect();
    let (t, l) = c.into_iter().fold(None, |a: Option<(f64,f64)>, x| match a {
        Some(b) if b.1 >= x.1 => Some(b), _ => Some(x) })?;
    let d = direct_peak(ir, fs)?;
    Some(Peak { t_ms: t, level_db: l - d.level_db })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ir_with(peaks: &[(f64, f64)], fs: f64, dur_s: f64) -> Vec<f64> {
        let mut v = vec![0.0; (dur_s * fs) as usize];
        for &(t_ms, amp) in peaks {
            let i = (t_ms / 1e3 * fs) as usize;
            if i < v.len() { v[i] += amp }
        }
        v
    }

    #[test]
    fn detects_direct_and_echo_with_correct_ratio() {
        let fs = 48000.0;
        // 直达 11.08 ms、反射 22.16 ms，振幅 1.0 / 0.5 ⇒ 反射应 −6.02 dB
        let ir = ir_with(&[(11.08, 1.0), (22.16, 0.5)], fs, 0.1);
        let d = direct_peak(&ir, fs).unwrap();
        let e = echo_peak(&ir, fs, 22.15, 2.0).unwrap();
        println!("直达 {:.2} ms {:.2} dB；反射 {:.2} ms {:.2} dB", d.t_ms, d.level_db, e.t_ms, e.level_db);
        assert!((d.t_ms - 11.0).abs() < 1.5);
        assert!((e.t_ms - 22.0).abs() < 2.0);
        assert!((e.level_db + 6.02).abs() < 0.6, "反射应约 −6 dB，实际 {:.2}", e.level_db);
    }

    /// **直达必须取"最先"**：反射比直达强时也不能把反射当成直达。
    #[test]
    fn direct_is_first_not_strongest() {
        let fs = 48000.0;
        // 直达 15.15 ms 振幅 0.3；反射 17.49 ms 振幅 1.0（RS1 的真实情形）
        let ir = ir_with(&[(15.15, 0.3), (17.49, 1.0)], fs, 0.05);
        let d = direct_peak(&ir, fs).unwrap();
        println!("直达取到 {:.2} ms {:.1} dB（应 15.15 ms）", d.t_ms, d.level_db);
        assert!((d.t_ms - 15.15).abs() < 1.0, "把反射当成直达了：{:.2} ms", d.t_ms);
        let e = echo_peak(&ir, fs, 17.49, 1.0).unwrap();
        assert!(e.level_db > 0.0, "反射应强于直达，实际 {:.1} dB", e.level_db);
    }

    #[test]
    fn ignores_sidelobe_far_from_expected_time() {
        let fs = 48000.0;
        // 14 ms 的旁瓣很强，但预期在 22 ms ⇒ 必须找 22 ms 那个
        let ir = ir_with(&[(11.0, 1.0), (14.0, 0.3), (22.0, 0.4)], fs, 0.1);
        let e = echo_peak(&ir, fs, 22.1, 2.0).unwrap();
        println!("选中 {:.2} ms（应 22 ms），{:.2} dB", e.t_ms, e.level_db);
        assert!((e.t_ms - 22.0).abs() < 1.5, "挑错了峰：{:.2} ms", e.t_ms);
    }

    #[test]
    fn empty_ir_is_none() {
        let ir = vec![0.0; 4800];
        assert!(direct_peak(&ir, 48000.0).is_none());
    }
}
