//! 把三块核的关键数字导成 csv：`cargo run --example measure > out/q1-3_measure.csv`
//!
//! 只做测量，不做渲染；每个数字都对应一条测试判据。

use glam::Vec2;
use vf_frame::camera::*;
use vf_frame::color::*;
use vf_frame::light::*;

fn row(metric: &str, value: f32, unit: &str, note: &str) {
    println!("{metric},{value:.6},{unit},{note}");
}

fn main() {
    println!("metric,value,unit,note");

    // 相机与镜头
    let lens = Lens::BODYCAM;
    row("lens_fov_x", lens.fov_x_rad().to_degrees(), "deg", "24mm 全画幅");
    row("lens_fov_y", lens.fov_y_rad().to_degrees(), "deg", "24mm 全画幅");
    row("lens_focal_px", lens.focal_px(1920), "px", "1920 宽");
    row(
        "lens_half_diag_px",
        lens.half_diag_px(1920, 1080),
        "px",
        "1920×1080 画幅半对角",
    );

    let dist = Distortion {
        k1: 0.12,
        k2: -0.03,
        k3: 0.004,
    };
    row(
        "distortion_roundtrip_residual",
        dist.max_roundtrip_residual(512, 0.8),
        "normalized",
        "k1=.12 k2=-.03 k3=.004, r<=.8",
    );

    let vign = Vignette::default();
    let f = lens.focal_px(1920);
    let hd = lens.half_diag_px(1920, 1080);
    row("vignette_center_ev", vign.corner_ev(Vec2::ZERO, f, hd), "EV", "中心");
    row(
        "vignette_90pct_diag_ev",
        vign.corner_ev(Vec2::new(hd * 0.9, 0.0), f, hd),
        "EV",
        "90% 半对角",
    );

    let ca = LateralCa { strength: 0.0015 };
    row("lateral_ca_edge_px", ca.displacement_px(900.0), "px", "r=900px, strength=1.5e-3");

    let rs = RollingShutter { row_span_s: 0.020 };
    row("rolling_shutter_top_px", rs.skew_px(0.0, 1.0, f), "px", "1rad/s, 20ms 扫描");
    row("rolling_shutter_bottom_px", rs.skew_px(1.0, 1.0, f), "px", "同上");

    // 曝光
    let sunny_scene = ev_scene(2720.0, 100.0);
    let sunny_cam = ev_camera(16.0, 1.0 / 100.0);
    row("ev_scene_sunny16", sunny_scene, "EV", "L=2720 cd/m2, ISO100");
    row("ev_camera_f16_1_100", sunny_cam, "EV", "f/16, 1/100");
    row(
        "exposure_bias_sunny16",
        exposure_bias_stops(2720.0, 100.0, 16.0, 1.0 / 100.0),
        "stops",
        "|bias|<0.3 通过",
    );

    let mut ae = AutoExposure::default();
    ae.update(10.0, 12.0, 1.0);
    let c0 = ae.current();
    let mut t = 0.0;
    while t < 0.3 {
        ae.update(12.0, 12.0, 1.0 / 120.0);
        t += 1.0 / 120.0;
    }
    row("ae_attack_63_moved", (c0 - ae.current()).abs(), "stops", "期望 1.26±0.15");
    let c1 = ae.current();
    let mut t = 0.0;
    while t < 0.3 {
        ae.update(10.0, 12.0, 1.0 / 120.0);
        t += 1.0 / 120.0;
    }
    row("ae_release_03s_moved", (ae.current() - c1).abs(), "stops", "期望 <0.8");

    // 色彩与信号
    row("aces_18pct", aces_filmic(0.18), "code", "线性 0.18 输入");
    row("srgb_18pct", srgb_encode(0.18), "code", "标准 sRGB");
    row(
        "chain_18pct",
        srgb_encode(aces_filmic(0.18)),
        "code",
        "ACES→sRGB 后中灰",
    );
    row("chain_white", srgb_encode(aces_filmic(1.0)), "code", "线性 1.0");
    let mut worst_q = 0.0f32;
    for i in 0..=1000 {
        let x = i as f32 / 1000.0;
        worst_q = worst_q.max((quantize8(x) - x).abs());
    }
    row("quantize8_max_error", worst_q, "code", "上界 1/510");

    let g = Grain::for_iso(400.0, 7);
    let n = 100_000u32;
    let mut sum = 0.0f64;
    let mut sum2 = 0.0f64;
    for i in 0..n {
        let v = g.sample(i % 640, i / 640, 3) as f64;
        sum += v;
        sum2 += v * v;
    }
    let mean = sum / n as f64;
    let std = (sum2 / n as f64 - mean * mean).sqrt();
    row("grain_iso400_amp", g.amplitude, "code", "ISO400");
    row("grain_iso400_std", std as f32, "code", "均匀分布 √(a²/3)");

    // 近场光照
    for gap in [1.0f32, 2.0, 4.0] {
        row(
            &format!("pcss_penumbra_gap{gap}"),
            pcss_penumbra_world(2.0, 2.0 + gap, 0.5),
            "m",
            "blocker=2m, r=0.5m",
        );
    }
    for gap in [0.0f32, 0.05, 0.1, 0.3] {
        row(&format!("contact_ao_gap{gap}"), contact_ao(gap, 0.1), "0..1", "falloff=0.1m");
    }

    let (w, h) = (33usize, 33usize);
    let flat = vec![0.5f32; w * h];
    let fld = HeightField { height: &flat, w, h, pixel_world: 0.1 };
    row("gtao_flat", fld.gtao(16, 16, 8), "0..1", "平地");
    let mut pit = vec![0.5f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - 16.0;
            let dy = y as f32 - 16.0;
            if dx * dx + dy * dy > 36.0 {
                pit[y * w + x] = 1.0;
            }
        }
    }
    let pf = HeightField { height: &pit, w, h, pixel_world: 0.1 };
    row("gtao_pit_center", pf.gtao(16, 16, 8), "0..1", "半径 6px 的坑");

    let mut depth = vec![100.0f32; 64];
    for x in 10..64 {
        depth[x] = 5.0;
    }
    let ray = ScreenRay { x0: 0.0, z0: 1.0, dx: 1.0, dz: 0.5 };
    match march_ssr(&depth, ray, 40, 1.5) {
        Some(hit) => row("ssr_hit_step", hit.step as f32, "step", "thickness=1.5 命中"),
        None => row("ssr_hit_step", -1.0, "step", "未命中（不应发生）"),
    }
    row(
        "ssr_hit_ratio_thickness_0p5",
        march_ssr(&depth, ray, 40, 0.5).is_some() as u8 as f32,
        "0/1",
        "厚度不足应为 0",
    );
}
