//! 格 7：出第一张图（960×540，夜雨，bodycam 视角），并记录真实毫秒数。
//!
//! 运行：`cargo run --release --example night_rain`
//! 输出：`out/night_rain.png`、`out/q7_raster.csv`

use std::fmt::Write as _;
use std::time::Instant;

use vf_frame::Lens;
use vf_raster::post::Develop;
use vf_raster::scene::Scene;
use vf_raster::{downsample, png, post, render_hdr, raster::Targets};

fn main() {
    let width = 960u32;
    let height = 540u32;
    let lens = Lens::BODYCAM;
    let scene = Scene::night_street();

    let ss = 2u32;
    let mut targets = Targets::new(width * ss, height * ss);
    let t0 = Instant::now();
    render_hdr(width * ss, height * ss, lens, &scene, &mut targets);
    let targets = downsample(&targets, ss);
    let hdr_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let dev = Develop {
        exposure: 2.6, ssr: true, camera: Some(scene.camera),
        frame: 0,
        ..Develop::default()
    };
    let t1 = Instant::now();
    let rgb = post::develop(&targets.color, &targets.normal, &targets.depth, width, height, &dev);
    let dev_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let t2 = Instant::now();
    let bytes = png::encode_rgb(width, height, &rgb);
    let png_ms = t2.elapsed().as_secs_f64() * 1000.0;

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/night_rain.png", &bytes).unwrap();

    let total = hdr_ms + dev_ms + png_ms;
    let mut csv = String::from("metric,value,unit,note\n");
    writeln!(csv, "width,{width},px,").unwrap();
    writeln!(csv, "height,{height},px,").unwrap();
    writeln!(csv, "triangles,{},count,", scene.tris.len()).unwrap();
    writeln!(csv, "ssaa,{ss},x,2×2 超采样").unwrap();
    writeln!(csv, "samples_per_pixel,{},count,2×2 盒式平均", ss * ss).unwrap();
    writeln!(csv, "hdr_ms,{hdr_ms:.3},ms,光栅+着色").unwrap();
    writeln!(csv, "develop_ms,{dev_ms:.3},ms,显影").unwrap();
    writeln!(csv, "png_ms,{png_ms:.3},ms,store-block 编码").unwrap();
    writeln!(csv, "total_ms,{total:.3},ms,").unwrap();
    writeln!(csv, "fps_equiv,{:.3},fps,1/total", 1000.0 / total).unwrap();
    writeln!(csv, "budget_ms,16.667,ms,1080p60 口径（本图 960×540）").unwrap();
    writeln!(csv, "png_bytes,{},bytes,", bytes.len()).unwrap();
    std::fs::write("out/q7_raster.csv", &csv).unwrap();

    println!("{csv}");
    println!("wrote out/night_rain.png ({} KiB)", bytes.len() / 1024);
}
