//! 格 8c：程序化材质与 GGX 的实测（不涉及车）。
//!
//! 运行：`cargo run --release --example measure_material`
//! 输出：`out/q8_material.csv`

use std::fmt::Write as _;

use glam::Vec3;
use vf_raster::material::{Kind, ggx_spec, surface};

fn main() {
    let asphalt_base = Vec3::new(0.055, 0.055, 0.062);
    let mut r_min = f32::INFINITY;
    let mut r_max = 0.0f32;
    let mut r_sum = 0.0f64;
    let mut alb_min = f32::INFINITY;
    let mut alb_max = 0.0f32;

    for i in 0..4096 {
        let x = (i as f32 * 0.37) % 40.0 - 20.0;
        let z = (i as f32 * 0.91) % 60.0;
        let (a, r) = surface(Kind::Asphalt, Vec3::new(x, 0.0, z), asphalt_base, 0.3);
        r_min = r_min.min(r);
        r_max = r_max.max(r);
        r_sum += r as f64;
        alb_min = alb_min.min(a.x);
        alb_max = alb_max.max(a.x);
    }

    let mut puddle_max = 0.0f32;
    for i in 0..1024 {
        let (_, r) = surface(
            Kind::Puddle,
            Vec3::new(i as f32 * 0.5, 0.008, i as f32 * 0.3),
            Vec3::new(0.03, 0.034, 0.042),
            0.06,
        );
        puddle_max = puddle_max.max(r);
    }

    let mut s = String::from("metric,value,unit,note\n");
    writeln!(s, "asphalt_roughness_min,{r_min:.4},0-1,").unwrap();
    writeln!(s, "asphalt_roughness_max,{r_max:.4},0-1,").unwrap();
    writeln!(s, "asphalt_roughness_mean,{:.4},0-1,", r_sum / 4096.0).unwrap();
    writeln!(s, "asphalt_albedo_min,{alb_min:.4},linear,r 通道").unwrap();
    writeln!(s, "asphalt_albedo_max,{alb_max:.4},linear,r 通道").unwrap();
    writeln!(s, "puddle_roughness_max,{puddle_max:.4},0-1,").unwrap();

    for r in [0.02f32, 0.2, 0.6] {
        writeln!(s, "ggx_peak_r{r},{:.4},sr^-1,正对入射/观察", ggx_spec(1.0, 1.0, 1.0, r, 0.04)).unwrap();
        writeln!(
            s,
            "ggx_45deg_r{r},{:.4},sr^-1,",
            ggx_spec(0.707, 0.707, 0.924, r, 0.04)
        )
        .unwrap();
    }

    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/q8_material.csv", &s).unwrap();
    print!("{s}");
}
