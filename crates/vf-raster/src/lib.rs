//! `vf-raster` —— 404 的第一版 CPU 光栅器（一帧、无 GPU、无第三方渲染依赖）。
//!
//! 目的不是性能，而是**把前面几格算出来的参数真正落到一张图上**：
//! 相机投影（`vf_frame::Lens`）→ 三角光栅 + z-buffer → 夜雨场景 → 显影
//! （畸变/暗角/色差/曝光/色域压缩/ACES/sRGB/雨痕/颗粒/8bit）。

pub mod material;
pub mod png;
pub mod post;
pub mod raster;
pub mod scene;

use vf_frame::Lens;
use vf_gfx::{AntiAlias, RenderPlan};

use raster::Targets;
use scene::Scene;

/// 计划里的抗锯齿方式 → 本渲染器的超采样倍数。
///
/// 这套 CPU 光栅器只有 2×2 盒式超采样，没有 FXAA/SMAA/TAA 的后期实现：
/// `Fxaa` 档就老老实实 1×（锯齿回来），`Smaa`/`Taa` 档用 2× 顶替。
pub fn ssaa_for_plan(plan: &RenderPlan) -> u32 {
    match plan.aa {
        AntiAlias::Fxaa => 1,
        AntiAlias::Smaa(_) | AntiAlias::Taa => 2,
    }
}

/// 渲染一帧 HDR 缓冲（线性、未 tonemap）。
pub fn render_hdr(
    width: u32,
    height: u32,
    lens: Lens,
    scene: &Scene,
    targets: &mut Targets,
) {
    // 天空先铺满，三角形再覆盖
    for y in 0..height {
        for x in 0..width {
            let dir = scene.camera.ray(x as f32 + 0.5, y as f32 + 0.5, width, height, lens.focal_px(width));
            targets.color[(y * width + x) as usize] = scene.sky(dir);
        }
    }
    raster::rasterize(lens, scene.camera, targets, &scene.tris, |v, p, n, view| {
        scene.shade(v, p, n, view)
    });
}

/// 便捷入口：渲染 + 显影，返回 PNG 字节。
pub fn render_png(
    width: u32,
    height: u32,
    lens: Lens,
    scene: &Scene,
    develop: &post::Develop,
) -> Vec<u8> {
    let mut targets = Targets::new(width, height);
    render_hdr(width, height, lens, scene, &mut targets);
    let rgb = post::develop(&targets.color, &targets.normal, &targets.depth, width, height, develop);
    png::encode_rgb(width, height, &rgb)
}

/// 单独拿 HDR（测试用）。
pub fn render_targets(width: u32, height: u32, lens: Lens, scene: &Scene) -> Targets {
    let mut targets = Targets::new(width, height);
    render_hdr(width, height, lens, scene, &mut targets);
    targets
}

/// 盒式降采样（用于 2× 超采样抗锯齿）。深度取最近，法线取平均后归一化。
pub fn downsample(src: &Targets, factor: u32) -> Targets {
    let w = (src.width / factor).max(1);
    let h = (src.height / factor).max(1);
    let mut out = Targets::new(w, h);
    let n = (factor * factor) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut color = glam::Vec3::ZERO;
            let mut normal = glam::Vec3::ZERO;
            let mut depth = f32::INFINITY;
            for dy in 0..factor {
                for dx in 0..factor {
                    let sx = x * factor + dx;
                    let sy = y * factor + dy;
                    let si = (sy * src.width + sx) as usize;
                    color += src.color[si];
                    normal += src.normal[si];
                    depth = depth.min(src.depth[si]);
                }
            }
            let idx = (y * w + x) as usize;
            out.color[idx] = color / n;
            out.normal[idx] = normal.normalize_or_zero();
            out.depth[idx] = depth;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_frame_renders_and_is_not_empty() {
        let scene = Scene::night_street();
        let targets = render_targets(96, 54, Lens::BODYCAM, &scene);
        let lit = targets.color.iter().filter(|c| c.length() > 0.001).count();
        assert!(lit > 96 * 54 / 2, "大面积像素应有亮度，实测 {lit}");
        assert!(targets.depth.iter().any(|d| d.is_finite()), "地面/车必须被光栅化");
    }

    #[test]
    fn png_smoke() {
        let scene = Scene::night_street();
        let png = render_png(64, 36, Lens::BODYCAM, &scene, &post::Develop::default());
        assert_eq!(png::peek_size(&png), Some((64, 36)));
    }

    /// 格 9 判据：超采样倍数由计划决定，低档 1×、高/极致 2×。
    #[test]
    fn plan_decides_supersampling() {
        use vf_gfx::QualityLevel;
        let low = RenderPlan::assemble(0.0, QualityLevel::Low, 1.42, None);
        let high = RenderPlan::assemble(0.0, QualityLevel::High, 1.42, None);
        let ultra = RenderPlan::assemble(0.0, QualityLevel::Ultra, 1.42, None);
        assert_eq!(ssaa_for_plan(&low), 1, "低档是 FXAA（本渲染器未实现）→ 1×");
        assert_eq!(ssaa_for_plan(&high), 2);
        assert_eq!(ssaa_for_plan(&ultra), 2);
    }
}
