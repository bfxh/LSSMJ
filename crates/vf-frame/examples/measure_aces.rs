//! 格 5b：真实 ACES（Hill RRT+ODT 拟合）对中灰做了什么。
//!
//! 运行：`cargo run --example measure_aces`
//! 输出：`out/q5b_aces.csv`

use std::fmt::Write as _;

use vf_frame::{ACES_MID_GREY_GAIN, aces_fitted, aces_fitted_scalar, aces_filmic, shoulder_filmic, srgb_encode};

fn main() {
    let mut out = String::from("metric,value,unit,note\n");

    let fit18 = aces_fitted_scalar(0.18);
    let fit18_srgb = srgb_encode(fit18);
    let approx18 = srgb_encode(aces_filmic(0.18));
    let cal18 = srgb_encode(shoulder_filmic(0.18, 0.75, 4.0));

    writeln!(out, "fit_neutral_18,{fit18:.6},linear,Hill 拟合").unwrap();
    writeln!(out, "fit_neutral_18_srgb,{fit18_srgb:.6},sRGB,").unwrap();
    writeln!(out, "approx_neutral_18_srgb,{approx18:.6},sRGB,Narkowicz").unwrap();
    writeln!(out, "calibrated_neutral_18_srgb,{cal18:.6},sRGB,shoulder").unwrap();
    writeln!(out, "fit_vs_target_stops,{:.6},EV,负数=偏暗", (fit18_srgb / 0.461356).log2()).unwrap();
    writeln!(out, "approx_vs_target_stops,{:.6},EV,", (approx18 / 0.461356).log2()).unwrap();
    writeln!(out, "mid_grey_gain,{ACES_MID_GREY_GAIN:.6},x,", ).unwrap();
    writeln!(out, "mid_grey_gain_stops,{:.6},EV,", ACES_MID_GREY_GAIN.log2()).unwrap();
    writeln!(
        out,
        "gain_check_srgb,{:.6},sRGB,应回到 0.4614",
        srgb_encode(aces_fitted_scalar(0.18 * ACES_MID_GREY_GAIN))
    )
    .unwrap();

    for x in [0.18_f32, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0] {
        writeln!(out, "fit_at_{x},{:.6},linear,", aces_fitted_scalar(x)).unwrap();
        writeln!(out, "fit_at_{x}_srgb,{:.6},sRGB,", srgb_encode(aces_fitted_scalar(x))).unwrap();
    }

    // 中性灰过完整 3×3 路径，验证不偏色
    let rgb = aces_fitted([0.18, 0.18, 0.18]);
    writeln!(
        out,
        "fit_rgb_spread,{:.9},max-min,0 表示不偏色",
        rgb.iter().cloned().fold(f32::MIN, f32::max) - rgb.iter().cloned().fold(f32::MAX, f32::min)
    )
    .unwrap();

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/q5b_aces.csv", &out).unwrap();
    print!("{out}");
}
