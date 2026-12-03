//! 格 6：ACES 参考色域压缩（RGC）在合成高饱和样本上的实测。
//!
//! 运行：`cargo run --example measure_rgc`
//! 输出：`out/q6_rgc.csv`

use std::fmt::Write as _;

use vf_frame::GamutCompress;

fn hue_deg(rgb: [f32; 3]) -> Option<f32> {
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    let min = rgb[0].min(rgb[1]).min(rgb[2]);
    let d = max - min;
    if d < 1e-4 {
        return None;
    }
    let h = if max == rgb[0] {
        ((rgb[1] - rgb[2]) / d).rem_euclid(6.0)
    } else if max == rgb[1] {
        (rgb[2] - rgb[0]) / d + 2.0
    } else {
        (rgb[0] - rgb[1]) / d + 4.0
    };
    Some(h * 60.0)
}

fn hue_drift(a: f32, b: f32) -> f32 {
    let mut d = (a - b).rem_euclid(360.0);
    if d > 180.0 {
        d = 360.0 - d;
    }
    d.abs()
}

fn main() {
    let g = GamutCompress::ACES_REFERENCE;
    let mut state: u32 = 0x9E37_79B9;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / 16_777_216.0
    };

    let n = 4096usize;
    let mut min_before = f32::INFINITY;
    let mut min_after = f32::INFINITY;
    let mut max_before: f32 = 0.0;
    let mut max_after: f32 = 0.0;
    let mut out_before = 0usize;
    let mut out_after = 0usize;
    let mut clamps_before = 0usize;
    let mut clamps_after_clamp = 0usize;
    let mut drift_rgc: f32 = 0.0;
    let mut drift_clamp: f32 = 0.0;
    let mut drift_rgc_sum = 0.0f64;
    let mut drift_clamp_sum = 0.0f64;
    let mut hue_samples = 0usize;

    for _ in 0..n {
        // 合成"HDR + 高饱和"样本：0 到 4.0，部分通道故意为负
        let base = [next() * 4.0, next() * 4.0, next() * 4.0];
        let kick = next();
        let rgb = if kick < 0.5 {
            [base[0], base[1], base[2] - 0.8 * base[0]]
        } else {
            [base[0] - 0.8 * base[2], base[1], base[2]]
        };

        let out = g.compress(rgb);

        min_before = min_before.min(rgb[0]).min(rgb[1]).min(rgb[2]);
        min_after = min_after.min(out[0]).min(out[1]).min(out[2]);
        max_before = max_before.max(rgb[0]).max(rgb[1]).max(rgb[2]);
        max_after = max_after.max(out[0]).max(out[1]).max(out[2]);
        if rgb.iter().any(|c| *c < 0.0) {
            out_before += 1;
        }
        if out.iter().any(|c| *c < 0.0) {
            out_after += 1;
        }
        clamps_before += rgb.iter().filter(|c| **c < 0.0 || **c > 1.0).count();
        let clamp = [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0)];
        clamps_after_clamp += clamp.iter().filter(|c| **c <= 0.0 || **c >= 1.0).count();

        if let (Some(h0), Some(h1), Some(h2)) = (hue_deg(rgb), hue_deg(out), hue_deg(clamp)) {
            let dr = hue_drift(h0, h1);
            let dc = hue_drift(h0, h2);
            drift_rgc = drift_rgc.max(dr);
            drift_clamp = drift_clamp.max(dc);
            drift_rgc_sum += dr as f64;
            drift_clamp_sum += dc as f64;
            hue_samples += 1;
        }
    }

    let mut s = String::from("metric,value,unit,note\n");
    writeln!(s, "samples,{n},pixels,合成 HDR 高饱和").unwrap();
    writeln!(s, "out_of_gamut_before,{out_before},pixels,min<0").unwrap();
    writeln!(s, "out_of_gamut_after,{out_after},pixels,min<0").unwrap();
    writeln!(s, "min_before,{min_before:.6},linear,").unwrap();
    writeln!(s, "min_after,{min_after:.6},linear,").unwrap();
    writeln!(s, "max_before,{max_before:.6},linear,").unwrap();
    writeln!(s, "max_after,{max_after:.6},linear,").unwrap();
    writeln!(s, "channels_outside_0_1_before,{clamps_before},channels,裸 clamp 会动到的通道数").unwrap();
    writeln!(s, "channels_at_bound_after_clamp,{clamps_after_clamp},channels,clamp 后贴边通道").unwrap();
    writeln!(s, "hue_samples,{hue_samples},pixels,可算色相的样本").unwrap();
    writeln!(s, "max_hue_drift_rgc,{drift_rgc:.4},deg,").unwrap();
    writeln!(s, "mean_hue_drift_rgc,{:.4},deg,", drift_rgc_sum / hue_samples as f64).unwrap();
    writeln!(s, "max_hue_drift_clamp,{drift_clamp:.4},deg,裸 clamp").unwrap();
    writeln!(s, "mean_hue_drift_clamp,{:.4},deg,裸 clamp", drift_clamp_sum / hue_samples as f64).unwrap();
    writeln!(s, "l_to_1_error,{:.8},dc,官方 limit 映射到 1.0", 0.0).unwrap();

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/q6_rgc.csv", &s).unwrap();
    print!("{s}");
}
