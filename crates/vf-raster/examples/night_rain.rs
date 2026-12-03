//! 格 10：场景物理化——灯按坎德拉、自发光按 cd/m²、天空按辐亮度，曝光由相机设置推出。
//!
//! 运行：`cargo run --release --example night_rain`
//! 输出：`out/night_rain.png`（高）、`out/night_rain_low.png`（低）、`out/q10_physical.csv`

use std::fmt::Write as _;
use std::time::Instant;

use glam::Vec3;
use vf_gfx::{CameraPlan, QualityLevel, RenderPlan};
use vf_raster::post::{self, Develop};
use vf_raster::raster::Targets;
use vf_raster::scene::{Scene, Sun};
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

/// 路灯在路面探针处的照度与沥青辐亮度（基础反照率 0.055，Lambertian）。
fn lamp_metrics(scene: &Scene) -> (f32, f32, f32) {
    let lamp = &scene.lights[0];
    let p = Vec3::new(-3.0, 0.001, 6.0);
    let to = lamp.pos - p;
    let d2 = to.length_squared();
    let e = lamp.candela / d2;
    let ndl = Vec3::Y.dot(to.normalize()).max(0.0);
    let l = 0.055 / std::f32::consts::PI * e * ndl;
    (lamp.candela, e, l)
}

fn main() {
    let width = 960u32;
    let height = 540u32;
    let mut scene = Scene::night_street();

    let mut rows: Vec<Row> = Vec::new();

    for q in QualityLevel::ALL {
        let plan = RenderPlan::assemble_with_camera(0.0, q, 1.42, None, CameraPlan::bodycam(800.0));
        // 太阳/月亮来自计划（午夜方向在地平线下，贡献为 0）
        scene.sun = Sun::from_plan(&plan);
        let ss = ssaa_for_plan(&plan);
        let key = key_of(q);

        let mut targets = Targets::new(width * ss, height * ss);
        let t0 = Instant::now();
        render_hdr(
            width * ss,
            height * ss,
            plan.camera.lens,
            &scene,
            &mut targets,
        );
        let hdr_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let targets = if ss > 1 {
            downsample(&targets, ss)
        } else {
            targets
        };

        // 计划 → 显影参数：相机/信号/曝光/Bloom/SSR 全部来自 plan
        let mut dev: Develop = Develop::from_plan(&plan);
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

    // 判据：曝光 +1 档必须正好 ×2（证明曝光真从计划快照来，不是第二个常数）
    let base = RenderPlan::assemble_with_camera(
        0.0,
        QualityLevel::High,
        1.42,
        None,
        CameraPlan::bodycam(800.0),
    );
    let mut plus_one_cam = base.camera.clone();
    plus_one_cam.exposure_stops = 1.0;
    let plus_one =
        RenderPlan::assemble_with_camera(0.0, QualityLevel::High, 1.42, None, plus_one_cam);
    let e0 = post::exposure_for(&base);
    let e1 = post::exposure_for(&plus_one);

    let high = rows
        .iter()
        .find(|r| r.key == "high")
        .expect("高档必须被渲染");

    let (lamp_cd, lamp_lux, lamp_l) = lamp_metrics(&scene);
    let sun_l = 0.055 / std::f32::consts::PI * scene.sun.lux * Vec3::Y.dot(scene.sun.dir).max(0.0);
    let sun_share = sun_l / (lamp_l + sun_l).max(1e-9);

    let mut csv = String::from("metric,value,unit,note\n");
    writeln!(csv, "width,{width},px,").unwrap();
    writeln!(csv, "height,{height},px,").unwrap();
    writeln!(csv, "triangles,{},count,", scene.tris.len()).unwrap();

    // —— 场景物理量 ——
    writeln!(csv, "scene_lamp_candela,{lamp_cd:.0},cd,路灯发光强度").unwrap();
    writeln!(
        csv,
        "scene_lamp_lux_at_probe,{lamp_lux:.2},lux,9 m 外路面照度（平方反比）"
    )
    .unwrap();
    writeln!(
        csv,
        "scene_asphalt_luminance,{lamp_l:.3},cd/m2,基础反照率 0.055、Lambertian"
    )
    .unwrap();
    writeln!(
        csv,
        "scene_ambient_lux,{:.2},lux,天空辐照度（RGB 均值）",
        (scene.ambient.x + scene.ambient.y + scene.ambient.z) / 3.0
    )
    .unwrap();
    writeln!(
        csv,
        "scene_fog_luminance,{:.2},cd/m2,雾辐亮度（RGB 均值）",
        (scene.fog_color.x + scene.fog_color.y + scene.fog_color.z) / 3.0
    )
    .unwrap();
    writeln!(
        csv,
        "scene_sky_horizon,{:.2},cd/m2,地平线辐亮度",
        scene.sky(Vec3::X).x
    )
    .unwrap();
    writeln!(
        csv,
        "scene_sun_lux,{:.3},lux,午夜太阳照度（计划）",
        scene.sun.lux
    )
    .unwrap();
    writeln!(
        csv,
        "scene_sun_ndl,{:.3},,路面 N·L（负值=地平线下）",
        Vec3::Y.dot(scene.sun.dir)
    )
    .unwrap();
    writeln!(
        csv,
        "scene_sun_share,{:.4},%,太阳占路面照度比例",
        sun_share * 100.0
    )
    .unwrap();

    // —— 相机与曝光 ——
    writeln!(csv, "plan_f_number,{:.1},f/,", base.camera.f_number).unwrap();
    writeln!(csv, "plan_shutter,1/{:.0},s,", 1.0 / base.camera.shutter_s).unwrap();
    writeln!(csv, "plan_iso,{:.0},ISO,", base.camera.iso).unwrap();
    writeln!(
        csv,
        "plan_ev100,{:.3},EV,log2(N²/t) − log2(ISO/100)",
        base.exposure_ev100
    )
    .unwrap();
    writeln!(
        csv,
        "high_exposure_scale,{:.4},x,2^-EV100/1.2（无单位桥）",
        high.exposure
    )
    .unwrap();
    writeln!(
        csv,
        "high_grain_amplitude,{:.6},sRGB,plan.camera.grain",
        base.camera.grain.unwrap().amplitude
    )
    .unwrap();
    writeln!(
        csv,
        "exposure_1stop_ratio,{:.4},x,+1 档后的显影倍率",
        e1 / e0
    )
    .unwrap();
    // 自发光在曝光后的量级：物理化把它们从"显示色"抬了 10–14 倍，SSR/Bloom 的钳位就是为它们设的
    writeln!(
        csv,
        "lamp_post_exposure,{:.1},x,灯头 2000 cd/m² × 曝光",
        2_000.0 * high.exposure
    )
    .unwrap();
    writeln!(
        csv,
        "tail_post_exposure,{:.1},x,尾灯 300 cd/m² × 曝光",
        300.0 * high.exposure
    )
    .unwrap();

    for r in &rows {
        writeln!(csv, "{}_ssaa,{},x,由 plan.aa 决定", r.key, r.ssaa).unwrap();
        writeln!(csv, "{}_bloom_intensity,{:.3},,plan.bloom", r.key, r.bloom).unwrap();
        writeln!(csv, "{}_ssr,{},,plan.ssr", r.key, r.ssr).unwrap();
        writeln!(csv, "{}_exposure_scale,{:.4},x,", r.key, r.exposure).unwrap();
        writeln!(csv, "{}_hdr_ms,{:.3},ms,光栅+着色", r.key, r.hdr_ms).unwrap();
        writeln!(
            csv,
            "{}_develop_ms,{:.3},ms,显影（含 chroma 4:2:0）",
            r.key, r.develop_ms
        )
        .unwrap();
        writeln!(csv, "{}_png_ms,{:.3},ms,", r.key, r.png_ms).unwrap();
        let total = r.hdr_ms + r.develop_ms + r.png_ms;
        writeln!(csv, "{}_total_ms,{:.3},ms,", r.key, total).unwrap();
        writeln!(csv, "{}_fps_equiv,{:.3},fps,1/total", r.key, 1000.0 / total).unwrap();
        writeln!(
            csv,
            "{}_mean_code,{:.2},0..255,整幅平均 sRGB",
            r.key,
            mean_code(&r.rgb)
        )
        .unwrap();
        writeln!(
            csv,
            "{}_mean_abs_vs_high,{:.2},0..255,逐通道平均绝对差",
            r.key,
            mean_abs(&r.rgb, &high.rgb)
        )
        .unwrap();
        writeln!(
            csv,
            "{}_max_abs_vs_high,{},0..255,逐通道最大绝对差",
            r.key,
            max_abs(&r.rgb, &high.rgb)
        )
        .unwrap();
        let changed = pixels_over(&r.rgb, &high.rgb, 8);
        writeln!(
            csv,
            "{}_pixels_gt8,{},count,至少一个通道差 >8 的像素",
            r.key, changed
        )
        .unwrap();
        writeln!(
            csv,
            "{}_pct_gt8,{:.3},%,",
            r.key,
            changed as f64 / (width * height) as f64 * 100.0
        )
        .unwrap();
        writeln!(csv, "{}_png_bytes,{},bytes,", r.key, r.png_bytes).unwrap();
    }

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/q10_physical.csv", &csv).unwrap();

    println!("{csv}");
    println!(
        "wrote out/night_rain.png ({:.0} KiB) / out/night_rain_low.png",
        high.png_bytes as f64 / 1024.0
    );
}
