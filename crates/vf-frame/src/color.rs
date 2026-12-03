//! 色彩链与"信号损伤"：线性场景 → tonemap → 显示编码 → 记录仪缺陷。
//!
//! 这一层回答的是「像不像被拍下来的」，不是「物理对不对」：
//! * `aces_filmic`：ACES 的解析近似（Narkowicz 2015），单调、0→0；
//! * `srgb_encode`：标准 sRGB 传输函数；
//! * `quantize8`：8 bit 量化误差上界；
//! * `Grain`：确定性颗粒（ISO 越高越粗）；
//! * `chroma_subsample_420`：色度 2×2 下采样（luma 不动）。

/// ACES 解析近似（Narkowicz 2015）。输入线性，输出显示线性 0..1。
///
/// 注意：这是**近似**，不是 ACES 的 RRT+ODT 48-nodule 拟合；暗部误差比正式版大，
/// 但它单调、无过冲、能直接进 shader，适合实时管线。
pub fn aces_filmic(x: f32) -> f32 {
    let x = x.max(0.0);
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    ((x * (a * x + b)) / (x * (c * x + d) + e)).clamp(0.0, 1.0)
}

/// sRGB 传输函数（显示编码）。
pub fn srgb_encode(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// 校准过的 shoulder 曲线：**中灰不动**，只压高光。
///
/// `knee` 以下严格线性（18% 灰原样穿过，sRGB 编码后 0.461），
/// `knee` 以上用指数 shoulder 收到 `white` 附近。
/// 这条曲线的意义不是"好看"，而是"可对账"：它把中灰钉死在 0.18，
/// 让后面所有关于曝光的讨论有一个不动的参照点。
pub fn shoulder_filmic(x: f32, knee: f32, white: f32) -> f32 {

    let x = x.max(0.0);
    let knee = knee.clamp(0.05, 0.95);
    let white = white.max(knee + 1e-3);
    if x <= knee {
        return x;
    }
    let e = x - knee;
    let m = white - knee;
    let t = (e / m) * 2.2;
    knee + (1.0 - knee) * (1.0 - (-t).exp())
}


/// Hill 的 ACES RRT+ODT 拟合：输入矩阵（ACEScg/线性 sRGB → AP1）
const ACES_INPUT: [[f32; 3]; 3] = [
    [0.59719, 0.35458, 0.04823],
    [0.07600, 0.90834, 0.01566],
    [0.02840, 0.13383, 0.83777],
];

/// 输出矩阵（AP1 → 线性 sRGB），与输入矩阵配套、行和为 1（中性灰不动）
const ACES_OUTPUT: [[f32; 3]; 3] = [
    [1.60475, -0.53108, -0.07367],
    [-0.10208, 1.10813, -0.00605],
    [-0.00327, -0.07276, 1.07602],
];

/// 让真实 ACES 拟合把 18% 灰落回 0.461 sRGB 所需的曝光增益（+0.548 档）。
pub const ACES_MID_GREY_GAIN: f32 = 1.4619;

fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// RRT+ODT 的逐通道有理式（Hill 2014 拟合）。
fn rrt_odt_fit(v: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        let x = v[i].max(0.0);
        let a = x * (x + 0.0245786) - 0.000090537;
        let b = x * (0.983729 * x + 0.4329510) + 0.238081;
        out[i] = a / b;
    }
    out
}

/// 真实 ACES 拟合（输入输出均为线性，输出已 clamp 到 [0,1]）。
pub fn aces_fitted(rgb: [f32; 3]) -> [f32; 3] {
    let ap1 = mul3(&ACES_INPUT, rgb);
    let fit = rrt_odt_fit(ap1);
    let out = mul3(&ACES_OUTPUT, fit);
    [
        out[0].clamp(0.0, 1.0),
        out[1].clamp(0.0, 1.0),
        out[2].clamp(0.0, 1.0),
    ]
}

/// 中性轴上的同一拟合（两个矩阵行和为 1，所以灰能不偏色）。
pub fn aces_fitted_scalar(x: f32) -> f32 {
    let ap1 = mul3(&ACES_INPUT, [x, x, x]);
    let fit = rrt_odt_fit(ap1);
    mul3(&ACES_OUTPUT, fit)[0].clamp(0.0, 1.0)
}


/// 8 bit 量化（无抖动）。
pub fn quantize8(c: f32) -> f32 {
    (c.clamp(0.0, 1.0) * 255.0).round() / 255.0
}

/// 确定性颗粒：同一个 (x, y, frame, seed) 永远同一个值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grain {
    pub seed: u32,
    /// 最大振幅（归一化亮度，0.02 = ±2%）
    pub amplitude: f32,
}

impl Grain {
    pub fn for_iso(iso: f32, seed: u32) -> Self {
        // 经验口径：ISO100 时 ±1.2%，ISO 每翻倍振幅 ×1.41
        Self {
            seed,
            amplitude: 0.012 * (iso.max(1.0) / 100.0).sqrt(),
        }
    }

    /// 返回 [-amplitude, +amplitude] 的确定性噪声。
    pub fn sample(self, x: u32, y: u32, frame: u32) -> f32 {
        let mut h = self.seed
            ^ x.wrapping_mul(0x9E37_79B9)
            ^ y.wrapping_mul(0x85EB_CA6B)
            ^ frame.wrapping_mul(0xC2B2_AE35);
        h ^= h >> 16;
        h = h.wrapping_mul(0x7FEB_352D);
        h ^= h >> 15;
        h = h.wrapping_mul(0x846C_A68B);
        h ^= h >> 16;
        let u = h as f32 / u32::MAX as f32; // 0..1
        (u * 2.0 - 1.0) * self.amplitude
    }
}

/// 色度 2×2 下采样（模拟 4:2:0）：每个 2×2 块取均值，块内像素都拿均值。
/// luma 不走这条路径，所以清晰度不受影响——这正是记录仪"颜色糊、亮度利"的来源。
pub fn chroma_subsample_420(plane: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    for by in (0..h).step_by(2) {
        for bx in (0..w).step_by(2) {
            let mut sum = 0.0f32;
            let mut n = 0.0f32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let (x, y) = (bx + dx, by + dy);
                    if x < w && y < h {
                        sum += plane[y * w + x];
                        n += 1.0;
                    }
                }
            }
            let avg = sum / n.max(1.0);
            for dy in 0..2 {
                for dx in 0..2 {
                    let (x, y) = (bx + dx, by + dy);
                    if x < w && y < h {
                        out[y * w + x] = avg;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tonemap 必须单调：任何一段反着走都会在暗部出"带状"
    #[test]
    fn aces_is_monotonic() {
        let mut prev = aces_filmic(0.0);
        for i in 1..=400 {
            let x = i as f32 / 100.0;
            let y = aces_filmic(x);
            assert!(y >= prev - 1e-6, "x={x} 处非单调：{prev} → {y}");
            prev = y;
        }
        assert_eq!(aces_filmic(0.0), 0.0);
        assert!(aces_filmic(1.0) > 0.75 && aces_filmic(1.0) < 0.85);
        assert!(aces_filmic(4.0) > 0.95, "高光应收到接近 1");
    }

    /// 18% 中灰与白点：中灰落在 0.2–0.32，白点 > 0.75（不是死白也不是灰）
    #[test]
    fn aces_mid_grey_and_white_points() {
        let g = aces_filmic(0.18);
        assert!((0.2..=0.32).contains(&g), "18% 灰映射到 {g}");
        assert!(aces_filmic(1.0) > aces_filmic(0.18));
    }

    /// sRGB 编码：18% 线性应编码到 ≈0.465；0 与 1 不动
    #[test]
    fn srgb_encoding_reference_points() {
        assert!((srgb_encode(0.18) - 0.465).abs() < 0.01, "实测 {}", srgb_encode(0.18));
        assert_eq!(srgb_encode(0.0), 0.0);
        assert!((srgb_encode(1.0) - 1.0).abs() < 1e-6);
    }

    /// 8 bit 量化误差上界 1/510 ≈ 0.00196
    #[test]
    fn quantization_error_is_bounded() {
        let mut worst = 0.0f32;
        for i in 0..=1000 {
            let x = i as f32 / 1000.0;
            worst = worst.max((quantize8(x) - x).abs());
        }
        assert!(worst <= 1.0 / 510.0 + 1e-7, "最大量化误差 {worst}");
    }

    /// 颗粒：均值接近 0、标准差符合均匀分布 √(amp²/3)，且完全可复现
    #[test]
    fn grain_is_deterministic_and_zero_mean() {
        let g = Grain::for_iso(400.0, 7);
        let amp = g.amplitude;
        assert!((amp - 0.024).abs() < 1e-4, "ISO400 振幅应为 0.024，实测 {amp}");
        let n = 100_000u32;
        let mut sum = 0.0f64;
        let mut sum2 = 0.0f64;
        for i in 0..n {
            let v = g.sample(i % 640, i / 640, 3) as f64;
            sum += v;
            sum2 += v * v;
        }
        let mean = sum / n as f64;
        let var = sum2 / n as f64 - mean * mean;
        assert!(mean.abs() < 2e-4, "均值 {mean}");
        let expect_var = (amp as f64) * (amp as f64) / 3.0;
        assert!((var - expect_var).abs() < expect_var * 0.02, "方差 {var} vs {expect_var}");
        assert_eq!(g.sample(10, 20, 3), g.sample(10, 20, 3));
        assert_ne!(g.sample(10, 20, 3), g.sample(10, 20, 4));
    }

    /// 色度 2×2 下采样：块内变成均值，跨块边界从"阶跃"变"两像素过渡"
    #[test]
    fn chroma_subsampling_blurs_only_chroma() {
        let w = 8;
        let h = 4;
        let mut plane = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                // 边界落在 3/4 之间（x=3 与 x=4），正好横跨一个 2×2 块
                plane[y * w + x] = if x < 3 { 0.0 } else { 1.0 };
            }
        }
        let out = chroma_subsample_420(&plane, w, h);
        assert_eq!(out[0], 0.0, "纯暗块不变");
        assert!((out[2] - 0.5).abs() < 1e-6, "跨界块均值应为 0.5，实测 {}", out[2]);
        assert!((out[3] - 0.5).abs() < 1e-6, "跨界块另一列同理");
        assert_eq!(out[4], 1.0, "纯亮块不变");
    }

    /// 完整链：18% 灰经过 ACES + sRGB 后落在中灰附近（不是 0.18 也不是 0.9）
    #[test]
    fn full_chain_keeps_mid_grey_in_place() {
        let v = srgb_encode(aces_filmic(0.18));
        assert!((0.45..=0.62).contains(&v), "18% 灰最终编码 {v}");
        let w = srgb_encode(aces_filmic(1.0));
        assert!(w > 0.85, "白点 {w}");
    }

    /// 校准曲线：中灰必须原样穿过（sRGB 0.461），高光才压
    #[test]
    fn shoulder_keeps_mid_grey_exact() {
        let y = shoulder_filmic(0.18, 0.75, 4.0);
        assert!((y - 0.18).abs() < 1e-6, "中灰被动了：{y}");
        let s = srgb_encode(y);
        assert!((s - 0.461).abs() < 0.005, "中灰 sRGB {s}");
        let y1 = shoulder_filmic(1.0, 0.75, 4.0);
        assert!((0.7..0.9).contains(&y1), "1.0 应压到 0.79 附近，实测 {y1}");
        let y4 = shoulder_filmic(4.0, 0.75, 4.0);
        assert!(y4 > 0.95 && y4 <= 1.0, "白点 {y4}");
        let mut prev = shoulder_filmic(0.0, 0.75, 4.0);
        for i in 1..=400 {
            let x = i as f32 / 100.0;
            let cur = shoulder_filmic(x, 0.75, 4.0);
            assert!(cur >= prev - 1e-6, "x={x} 非单调");
            prev = cur;
        }
    }
}

#[cfg(test)]
mod aces_fit_tests {
    use super::*;

    #[test]
    fn matrices_preserve_neutral_and_are_consistent() {
        for row in ACES_INPUT.iter().chain(ACES_OUTPUT.iter()) {
            let s: f32 = row.iter().sum();
            assert!((s - 1.0).abs() < 5e-5, "行和 {s} ≠ 1");
        }
        let rgb = aces_fitted([0.18, 0.18, 0.18]);
        for c in rgb {
            assert!((c - 0.105591).abs() < 1e-4, "灰不中性：{c}");
        }
        assert!((rgb[0] - aces_fitted_scalar(0.18)).abs() < 1e-5);
    }

    #[test]
    fn real_fit_is_darker_than_standard_mid_grey() {
        let y = aces_fitted_scalar(0.18);
        assert!((y - 0.105591).abs() < 1e-4, "18% 灰拟合值 {y}");
        assert!((srgb_encode(y) - 0.35846).abs() < 0.001);
        let calibrated = aces_fitted_scalar(0.18 * ACES_MID_GREY_GAIN);
        assert!(
            (srgb_encode(calibrated) - 0.461356).abs() < 0.002,
            "补偿后中灰 {}",
            srgb_encode(calibrated)
        );
    }

    #[test]
    fn fit_is_monotonic_and_bounded() {
        let mut prev = aces_fitted_scalar(0.0);
        for i in 1..=800 {
            let x = i as f32 / 100.0;
            let cur = aces_fitted_scalar(x);
            assert!((0.0..=1.0).contains(&cur), "x={x} 越界 {cur}");
            assert!(cur >= prev - 1e-6, "x={x} 非单调");
            prev = cur;
        }
    }
}
