//! 格 4 / 格 5 的实测：相机进入计划、镜头模型可降级、中灰校准。
//!
//! 运行：`cargo run --example measure_camera`
//! 输出：`out/q4-q5_measure.csv`（同时打印到 stdout）

use std::fmt::Write as _;

use vf_frame::{aces_filmic, shoulder_filmic, srgb_encode};
use vf_gfx::{BackendCaps, CameraPlan, QualityLevel, RenderPlan};

fn row(out: &mut String, metric: &str, value: f32, unit: &str, note: &str) {
    writeln!(out, "{metric},{value:.6},{unit},{note}").unwrap();
}

fn main() {
    let mut cam = CameraPlan::bodycam(100.0);
    cam.exposure_stops = -0.234; // 晴天 16 的实测偏差（第 1 格）
    let plan = RenderPlan::assemble_with_camera(0.5, QualityLevel::High, 1.7, None, cam.clone());

    let no_lens = plan.clone().degraded(&BackendCaps {
        lens_model: false,
        ..BackendCaps::FULL
    });

    let aces18 = srgb_encode(aces_filmic(0.18));
    let cal18 = srgb_encode(shoulder_filmic(0.18, 0.75, 4.0));
    let target = srgb_encode(0.18);

    let mut out = String::new();
    writeln!(out, "metric,value,unit,note").unwrap();

    row(&mut out, "lens_focal_px_1920", plan.camera.focal_px(1920), "px", "24mm / 36mm 传感器");
    row(&mut out, "lens_hfov", 2.0 * (18.0_f32 / 24.0).atan().to_degrees(), "deg", "水平视场");
    row(&mut out, "camera_f_number", plan.camera.f_number, "f", "机身设定");
    row(&mut out, "camera_shutter", plan.camera.shutter_s, "s", "1/100");
    row(&mut out, "camera_iso", plan.camera.iso, "ISO", "传感器");
    row(&mut out, "camera_exposure_stops", plan.camera.exposure_stops, "EV", "AE 快照");
    row(&mut out, "camera_enabled", if plan.camera.enabled { 1.0 } else { 0.0 }, "bool", "FULL 后端");
    row(&mut out, "camera_enabled_no_lens", if no_lens.camera.enabled { 1.0 } else { 0.0 }, "bool", "lens_model=false");
    row(&mut out, "exposure_ev100_kept", no_lens.exposure_ev100, "EV", "关镜头不动曝光");
    row(&mut out, "iso_kept_no_lens", no_lens.camera.iso, "ISO", "关镜头不动 ISO");

    row(&mut out, "mid_grey_target", target, "sRGB", "18% 灰线性→sRGB");
    row(&mut out, "mid_grey_aces_approx", aces18, "sRGB", "Narkowicz 近似");
    row(&mut out, "mid_grey_calibrated", cal18, "sRGB", "shoulder_filmic(0.18) 应精确");
    row(&mut out, "mid_grey_delta_rel", (aces18 - cal18) / cal18, "ratio", "ACES 近似偏亮多少");
    row(&mut out, "mid_grey_delta_stops", (aces18 / cal18).log2(), "EV", "偏亮折合档数");

    for x in [1.0_f32, 2.0, 4.0, 8.0] {
        row(&mut out, &format!("srgb_at_{x:.0}"), srgb_encode(x), "sRGB", "线性输入未 tonemap");
        row(&mut out, &format!("aces_at_{x:.0}"), srgb_encode(aces_filmic(x)), "sRGB", "ACES 近似");
        row(
            &mut out,
            &format!("cal_at_{x:.0}"),
            srgb_encode(shoulder_filmic(x, 0.75, 4.0)),
            "sRGB",
            "校准 shoulder",
        );
    }

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/q4-q5_measure.csv", &out).unwrap();
    print!("{out}");
}
