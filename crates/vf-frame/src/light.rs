//! 近场光照的三个"柔和"来源：PCSS 半影、接触阴影、GTAO，外加 SSR 的厚度测试核。
//!
//! 硬阴影是"游戏感"的第一来源；这三项都是同一件事的不同尺度：
//! 光源有面积（半影）、几何有缝隙（接触阴影）、角落有遮挡（AO）。
//! 全部是纯函数，输入深度/高度场，输出 0..1 的可见度，可在 CPU 上复跑。

use glam::Vec2;

/// PCSS 半影宽度（世界单位）。
///
/// 面积光半径 `light_radius`、遮挡物深度 `blocker_depth`、接收面深度 `receiver_depth`：
/// `width = 2·r·(receiver − blocker) / blocker`。距离越远半影越宽，这是"软"的来源。
pub fn pcss_penumbra_world(blocker_depth: f32, receiver_depth: f32, light_radius: f32) -> f32 {
    let gap = (receiver_depth - blocker_depth).max(0.0);
    let blk = blocker_depth.max(1e-6);
    2.0 * light_radius * gap / blk
}

/// 把世界半影换算成像素半影（用于决定采样次数）。
pub fn penumbra_px(penumbra_world: f32, texel_world: f32) -> f32 {
    penumbra_world / texel_world.max(1e-9)
}

/// 一块深度贴图上的遮挡物搜索（PCSS 的第一步）。
pub struct DepthTile<'a> {
    pub depth: &'a [f32],
    pub w: usize,
    pub h: usize,
}

impl<'a> DepthTile<'a> {
    /// 在 `uv`（像素坐标）周围半径 `radius_px` 的方框里，找**比接收面更近**的平均深度。
    /// 返回 None = 全被更远的样本占据（无遮挡物）。
    pub fn blocker_avg(&self, uv: Vec2, radius_px: f32, receiver_z: f32) -> Option<f32> {
        let r = radius_px.max(1.0) as i32;
        let cx = uv.x.round() as i32;
        let cy = uv.y.round() as i32;
        let mut sum = 0.0;
        let mut n = 0.0;
        // 8×8 固定采样格，避免每帧采样数随半径乱跳
        for j in 0..8 {
            for i in 0..8 {
                let dx = ((i as f32 / 7.0) * 2.0 - 1.0) * r as f32;
                let dy = ((j as f32 / 7.0) * 2.0 - 1.0) * r as f32;
                let x = cx + dx.round() as i32;
                let y = cy + dy.round() as i32;
                if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
                    continue;
                }
                let z = self.depth[y as usize * self.w + x as usize];
                if z < receiver_z {
                    sum += z;
                    n += 1.0;
                }
            }
        }
        if n == 0.0 {
            None
        } else {
            Some(sum / n)
        }
    }
}

/// 接触阴影：缝隙越小越暗。`falloff` 是世界单位的衰减尺度。
/// gap=0 → 0（全黑接缝）；gap=λ → 0.63；gap=3λ → 0.95。
pub fn contact_ao(gap: f32, falloff: f32) -> f32 {
    (1.0 - (-(gap.max(0.0) / falloff.max(1e-6))).exp()).clamp(0.0, 1.0)
}

/// 高度场（用于 GTAO 单元测试与离线核算）。
pub struct HeightField<'a> {
    pub height: &'a [f32],
    pub w: usize,
    pub h: usize,
    /// 一个像素对应的世界距离（米）
    pub pixel_world: f32,
}

impl<'a> HeightField<'a> {
    fn at(&self, x: i32, y: i32) -> Option<f32> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            None
        } else {
            Some(self.height[y as usize * self.w + x as usize])
        }
    }

    /// 地平线式 AO：8 个方向取最大仰角的正弦，`AO = 1 − mean(sinθ)`。
    /// 平地 = 1；凹坑 = 明显小于 1；凸起不被算作 AO（凸起是曲率，不遮挡自己）。
    pub fn gtao(&self, x: usize, y: usize, radius_px: usize) -> f32 {
        let h0 = match self.at(x as i32, y as i32) {
            Some(v) => v,
            None => return 1.0,
        };
        let mut acc = 0.0;
        let mut dirs = 0.0;
        for k in 0..8 {
            let a = k as f32 / 8.0 * std::f32::consts::TAU;
            let (dx, dy) = (a.cos(), a.sin());
            let mut max_sin = 0.0f32;
            let r_max = radius_px.max(1);
            for step in 1..=r_max {
                let sx = x as f32 + dx * step as f32;
                let sy = y as f32 + dy * step as f32;
                let (ix, iy) = (sx.round() as i32, sy.round() as i32);
                if let Some(hs) = self.at(ix, iy) {
                    let dist = step as f32 * self.pixel_world;
                    let dh = (hs - h0).max(0.0);
                    let sin_h = dh / (dh * dh + dist * dist).sqrt();
                    if sin_h > max_sin {
                        max_sin = sin_h;
                    }
                }
            }
            acc += max_sin;
            dirs += 1.0;
        }
        (1.0 - acc / dirs).clamp(0.0, 1.0)
    }
}

/// 一条屏幕空间射线（1D 测试核）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRay {
    pub x0: f32,
    pub z0: f32,
    pub dx: f32,
    pub dz: f32,
}

/// SSR 命中结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SsrHit {
    pub step: usize,
    pub x: usize,
    pub z_ray: f32,
    pub z_buf: f32,
}

/// 屏幕空间射线步进（厚度测试版）：射线深度越过缓冲深度、且超出量 ≤ thickness 才算命中。
/// 这是 SSR 的核心判定，真实实现还要加法线/粗糙度门限与二分修正。
pub fn march_ssr(
    depth: &[f32],
    ray: ScreenRay,
    steps: usize,
    thickness: f32,
) -> Option<SsrHit> {
    let n = depth.len();
    for i in 1..=steps {
        let x = ray.x0 + ray.dx * i as f32;
        if x < 0.0 || x >= n as f32 {
            return None; // 出屏：SSR 的天然边界
        }
        let ix = x.round() as usize;
        let z_ray = ray.z0 + ray.dz * i as f32;
        let z_buf = depth[ix];
        if z_ray >= z_buf && (z_ray - z_buf) <= thickness {
            return Some(SsrHit {
                step: i,
                x: ix,
                z_ray,
                z_buf,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 半影：与遮挡物到接收面的距离成正比，与光源半径成正比
    #[test]
    fn penumbra_scales_linearly() {
        let r = 0.5;
        let w1 = pcss_penumbra_world(2.0, 3.0, r);
        let w2 = pcss_penumbra_world(2.0, 5.0, r);
        assert!((w2 / w1 - 3.0).abs() < 1e-4, "距离翻 3 倍半影应翻 3 倍：{w1} → {w2}");
        let wide = pcss_penumbra_world(2.0, 3.0, r * 2.0);
        assert!((wide / w1 - 2.0).abs() < 1e-4, "光源半径翻倍半影应翻倍");
        assert_eq!(pcss_penumbra_world(3.0, 2.0, r), 0.0, "遮挡物在后方时无半影");
    }

    /// 遮挡物搜索：只统计比接收面近的样本
    #[test]
    fn blocker_search_ignores_far_samples() {
        let mut d = vec![10.0f32; 16 * 16];
        // 左半边放近处遮挡物
        for y in 0..16 {
            for x in 0..8 {
                d[y * 16 + x] = 2.0;
            }
        }
        let tile = DepthTile { depth: &d, w: 16, h: 16 };
        let avg = tile.blocker_avg(Vec2::new(8.0, 8.0), 6.0, 9.0).unwrap();
        assert!(avg > 1.9 && avg < 10.0, "平均遮挡深度应在 2 附近，实测 {avg}");
        assert_eq!(tile.blocker_avg(Vec2::new(8.0, 8.0), 2.0, 1.0), None, "接收面最近时无遮挡");
    }

    /// 接触阴影：缝隙 0 全黑，3 倍衰减尺度后基本恢复
    #[test]
    fn contact_ao_has_the_right_curve() {
        assert_eq!(contact_ao(0.0, 0.1), 0.0);
        assert!((contact_ao(0.1, 0.1) - 0.632).abs() < 0.01);
        assert!(contact_ao(0.3, 0.1) > 0.94);
        assert!(contact_ao(1.0, 0.1) > 0.999);
    }

    /// GTAO：平地 = 1，凹坑中心显著变小，凸起不产生 AO
    #[test]
    fn gtao_pit_flat_and_bump() {
        let (w, h) = (33usize, 33usize);
        let flat = vec![0.5f32; w * h];
        let f = HeightField { height: &flat, w, h, pixel_world: 0.1 };
        assert!((f.gtao(16, 16, 8) - 1.0).abs() < 1e-6, "平地应无 AO");

        // 半径 8 px 的圆坑：中心低、四周高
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
        let p = HeightField { height: &pit, w, h, pixel_world: 0.1 };
        let ao = p.gtao(16, 16, 8);
        assert!(ao < 0.75, "坑底 AO 应明显小于 1，实测 {ao}");

        // 凸起：中心高，四周低 → 不应产生 AO
        let mut bump = vec![0.5f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - 16.0;
                let dy = y as f32 - 16.0;
                if dx * dx + dy * dy <= 4.0 {
                    bump[y * w + x] = 1.0;
                }
            }
        }
        let b = HeightField { height: &bump, w, h, pixel_world: 0.1 };
        assert!(b.gtao(16, 16, 8) > 0.95, "凸起不应自遮挡，实测 {}", b.gtao(16, 16, 8));
    }

    /// SSR：命中位置要对，厚度不足要拒，出屏要断
    #[test]
    fn ssr_respects_thickness_and_screen_bounds() {
        let n = 64usize;
        let mut depth = vec![100.0f32; n];
        for x in 10..n {
            depth[x] = 5.0;
        }
        // 从 x=0、z=1 出发，每步 z +0.5、x +1：第 10 步 z=6，越过 5，超厚 1.0
        let ray = ScreenRay { x0: 0.0, z0: 1.0, dx: 1.0, dz: 0.5 };
        let hit = march_ssr(&depth, ray, 40, 1.5).unwrap();
        assert_eq!(hit.step, 10, "应在第 10 步命中，实测 {}", hit.step);
        assert_eq!(hit.x, 10);
        assert!(march_ssr(&depth, ray, 40, 0.5).is_none(), "厚度 0.5 时应拒绝");
        let off = ScreenRay { x0: 60.0, z0: 1.0, dx: 1.0, dz: 0.0 };
        assert!(march_ssr(&depth, off, 20, 10.0).is_none(), "出屏应返回 None");
    }
}
