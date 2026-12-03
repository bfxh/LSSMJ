//! 格 9：`RenderPlan` 接管 `vf-raster`——同一场景、同一时刻，只换计划，看像素怎么变。
//!
//! 运行：`cargo run --release --example night_rain`
//! 输出：`out/night_rain.png`（高）、`out/night_rain_low.png`（低）、`out/q9_plan.csv`

use std::fmt::Write as _;
use std::time::Instant;

use vf_gfx::{CameraPlan, QualityLevel, RenderPlan};
use vf_raster::post::{self, Develop};
use vf_raster::raster::Targets;
use vf_raster::scene::{Scene, NIGHT_STREET_GAIN};
use vf_raster::{downsample, png, render_hdr, ssaa_for_plan};

struct Row {
    key: &'static str,
    ssaa: u32,
    bloom: f32,
    ssr: bool,
    exposure: f32,
    hdr_ms: f64,
    develop_ms: f64,
    png_ms: f64,
    png_bytes: usize,
    rgb: Vec<u8>,
}

fn key_of(q: QualityLevel) -> &'static str {
    match q {
        QualityLevel::Low => "low",
        QualityLevel::Medium => "medium",
        QualityLevel::High => "high",
        QualityLevel::Ultra => "ultra",
    }
}

fn mean_abs(a: &[u8], b: &[u8]) -> f64 {
    let n = a.len().min(b.len());
    let sum: u64 = (0..n).map(|i| a[i].abs_diff(b[i]) as u64).sum();
    sum as f64 / n.max(1) as f64
}

fn max_abs(a: &[u8], b: &[u8]) -> u8 {
    (0..a.len().min(b.len()))
        .map(|i| a[i].abs_diff(b[i]))
        .max()
        .unwrap_or(0)
}

/// 有多少像素至少一个通道差超过 `thr`（平均值会被大片相同背景稀释，这个数更直观）。
fn pixels_over(a: &[u8], b: &[u8], thr: u8) -> usize {
    a.chunks_exact(3)
        .zip(b.chunks_exact(3))
        .filter(|(x, y)| (0..3).any(|i| x[i].abs_diff(y[i]) > thr))
        .count()
}

fn mean_code(rgb: &[u8]) -> f64 {
    let sum: u64 = rgb.iter().map(|v| *v as u64).sum();
    sum as f64 / rgb.len().max(1) as f64
}

fn main() {
    let width = 960u32;
    let height = 540u32;
    let scene = Scene::night_street();

    let mut rows: Vec<Row> = Vec::new();

    for q in QualityLevel::ALL {
        let plan =
            RenderPlan::assemble_with_camera(0.0, q, 1.42, None, CameraPlan::bodycam(800.0));
        let ss = ssaa_for_plan(&plan);
        let key = key_of(q);

        let mut targets = Targets::new(width * ss, height * ss);
        let t0 = Instant::now();
        render_hdr(width * ss, height * ss, plan.camera.lens, &scene, &mut targets);
        let hdr_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let targets = if ss > 1 {
            downsample(&targets, ss)
        } else {
            targets
        };

        // 计划 → 显影参数：相机/信号/曝光/Bloom/SSR 全部来自 plan
        let mut dev: Develop = Develop::from_plan(&plan, NIGHT_STREET_GAIN);
        dev.camera = Some(scene.camera);
        dev.rain = true; // 天气仍归场景（计划尚未覆盖）
        dev.frame = 0;

        let t1 = Instant::now();
        let rgb = post::develop(
            &targets.color,
            &targets.normal,
            &targets.depth,
            width,
            height,
            &dev,
        );
        let develop_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = Instant::now();
        let bytes = png::encode_rgb(width, height, &rgb);
        let png_ms = t2.elapsed().as_secs_f64() * 1000.0;

        std::fs::create_dir_all("out").unwrap();
        match q {
            QualityLevel::High => std::fs::write("out/night_rain.png", &bytes).unwrap(),
            QualityLevel::Low => std::fs::write("out/night_rain_low.png", &bytes).unwrap(),
            _ => {}
        }

        rows.push(Row {
            key,
            ssaa: ss,
            bloom: plan.bloom.map(|b| b.intensity).unwrap_or(0.0),
            ssr: plan.ssr,
            exposure: dev.exposure,
            hdr_ms,
            develop_ms,
            png_ms,
            png_bytes: bytes.len(),
            rgb,
        });
    }

    // 判据：曝光 +1 档必须正好 ×2（证明曝光真从计划来，不是第二个常数）
    let base = RenderPlan::assemble_with_camera(
        0.0,
        QualityLevel::High,
        1.42,
        None,
        CameraPlan::bodycam(800.0),
    );
    let mut bumped = base.clone();
    bumped.camera.exposure_stops += 1.0;
    let e0 = post::exposure_for(&base, NIGHT_STREET_GAIN);
    let e1 = post::exposure_for(&bumped, NIGHT_STREET_GAIN);

    let high = rows
        .iter()
        .find(|r| r.key == "high")
        .expect("高档必须被渲染");

    let mut csv = String::from("metric,value,unit,note\n");
    writeln!(csv, "width,{width},px,").unwrap();
    writeln!(csv, "height,{height},px,").unwrap();
    writeln!(csv, "triangles,{},count,", scene.tris.len()).unwrap();
    writeln!(csv, "plan_ev100,{:.1},EV,plan.exposure_ev100", base.exposure_ev100).unwrap();
    writeln!(csv, "plan_iso,{:.0},ISO,plan.camera.iso", base.camera.iso).unwrap();
    writeln!(csv, "plan_exposure_stops,{:.3},stop,plan.camera.exposure_stops", base.camera.exposure_stops).unwrap();
    writeln!(csv, "scene_unit_gain,{NIGHT_STREET_GAIN:.2},x,夜街场景的单位桥（见 scene.rs）").unwrap();
    writeln!(csv, "high_exposure_scale,{:.4},x,2^-EV100/1.2 × ISO × gain", high.exposure).unwrap();
    writeln!(csv, "high_grain_amplitude,{:.6},sRGB,plan.camera.grain", base.camera.grain.unwrap().amplitude).unwrap();
    writeln!(csv, "exposure_1stop_ratio,{:.4},x,+1 档后的显影倍率", e1 / e0).unwrap();

    for r in &rows {
        writeln!(csv, "{}_ssaa,{},x,由 plan.aa 决定", r.key, r.ssaa).unwrap();
        writeln!(csv, "{}_bloom_intensity,{:.3},,plan.bloom", r.key, r.bloom).unwrap();
        writeln!(csv, "{}_ssr,{},,plan.ssr", r.key, r.ssr).unwrap();
        writeln!(csv, "{}_exposure_scale,{:.4},x,", r.key, r.exposure).unwrap();
        writeln!(csv, "{}_hdr_ms,{:.3},ms,光栅+着色", r.key, r.hdr_ms).unwrap();
        writeln!(csv, "{}_develop_ms,{:.3},ms,显影（含 chroma 4:2:0）", r.key, r.develop_ms).unwrap();
        writeln!(csv, "{}_png_ms,{:.3},ms,", r.key, r.png_ms).unwrap();
        let total = r.hdr_ms + r.develop_ms + r.png_ms;
        writeln!(csv, "{}_total_ms,{:.3},ms,", r.key, total).unwrap();
        writeln!(csv, "{}_fps_equiv,{:.3},fps,1/total", r.key, 1000.0 / total).unwrap();
        writeln!(csv, "{}_mean_code,{:.2},0..255,整幅平均 sRGB", r.key, mean_code(&r.rgb)).unwrap();
        writeln!(csv, "{}_mean_abs_vs_high,{:.2},0..255,逐通道平均绝对差", r.key, mean_abs(&r.rgb, &high.rgb)).unwrap();
        writeln!(csv, "{}_max_abs_vs_high,{},0..255,逐通道最大绝对差", r.key, max_abs(&r.rgb, &high.rgb)).unwrap();
        let changed = pixels_over(&r.rgb, &high.rgb, 8);
        writeln!(csv, "{}_pixels_gt8,{},count,至少一个通道差 >8 的像素", r.key, changed).unwrap();
        writeln!(csv, "{}_pct_gt8,{:.3},%,", r.key, changed as f64 / (width * height) as f64 * 100.0).unwrap();
        writeln!(csv, "{}_png_bytes,{},bytes,", r.key, r.png_bytes).unwrap();
    }

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/q9_plan.csv", &csv).unwrap();

    println!("{csv}");
    println!(
        "wrote out/night_rain.png ({:.0} KiB) / out/night_rain_low.png",
        high.png_bytes as f64 / 1024.0
    );
}
