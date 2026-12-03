//! ACES 参考色域压缩（Reference Gamut Compression, RGC）。
//!
//! 来源：ACES 官方 RGC 规范（ACES 1.3 引入，2.0 沿用的 Look Transform）。
//! 算法逐通道、基于"离中性轴的距离"压缩，**不做感知色域映射**，只把越界像素
//! 拉回可编码范围，避免直接 clamp 造成的色相跳变。
//!
//! 参数默认值即官方默认：limit = [1.147, 1.264, 1.312]（C/M/Y → R/G/B），
//! threshold = [0.815, 0.803, 0.880]，power = 1.2。
//!
//! 注意：官方参数是在 ACEScg（AP1）上按相机编码域统计出来的。这里在任意线性
//! 工作 RGB 上按同一公式执行，属于**同一算子的移植**，阈值不再有 ACEScg 下的
//! 原始含义；要严格对账，必须先把像素转到 AP1。

/// RGC 参数（三通道各自的 limit / threshold + 一个幂）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GamutCompress {
    /// 压缩到 1.0 的距离上限（R/G/B）
    pub limit: [f32; 3],
    /// 开始压缩的阈值（R/G/B）
    pub threshold: [f32; 3],
    pub power: f32,
}

impl Default for GamutCompress {
    fn default() -> Self {
        Self::ACES_REFERENCE
    }
}

impl GamutCompress {
    /// 官方默认参数（等价于 ACES RGC 的默认 UI 档）。
    pub const ACES_REFERENCE: Self = Self {
        limit: [1.147, 1.264, 1.312],
        threshold: [0.815, 0.803, 0.880],
        power: 1.2,
    };

    /// 关掉压缩（阈值设到无穷大，等价于恒等）。
    pub fn disabled() -> Self {
        Self {
            limit: [f32::INFINITY; 3],
            threshold: [f32::INFINITY; 3],
            power: 1.2,
        }
    }

    /// 压缩一个线性 RGB。返回值的"离中性轴距离"已被压回 `limit` 以内。
    pub fn compress(&self, rgb: [f32; 3]) -> [f32; 3] {
        let a = rgb[0].max(rgb[1]).max(rgb[2]);
        if a == 0.0 {
            return rgb;
        }
        let inv_abs = 1.0 / a.abs();
        let mut out = [0.0f32; 3];
        for i in 0..3 {
            // dn = (A - channel) / |A|：越大越偏离中性轴
            let dn = (a - rgb[i]) * inv_abs;
            let dc = self.compress_distance(dn, i);
            // 逐通道压缩比略不同，色相会轻微移动——但远小于裸 clamp 的跳变
            out[i] = a - dc * a.abs();
        }
        out
    }

    fn compress_distance(&self, dn: f32, i: usize) -> f32 {
        let t = self.threshold[i];
        let l = self.limit[i];
        let p = self.power;
        if !dn.is_finite() || dn < t {
            return dn;
        }
        // s 使得 dn = l 恰好映射到 1.0
        let s = (l - t) / (((1.0 - t) / (l - t)).powf(-p) - 1.0).powf(1.0 / p);
        let dp = ((dn - t) / s).powf(p);
        t + (dn - t) / (1.0 + dp).powf(1.0 / p)
    }

    /// 参考实现校验用：把单个通道距离 dn 映射成 dc。
    pub fn map_distance(&self, dn: f32, channel: usize) -> f32 {
        self.compress_distance(dn, channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_gamut_pixels_pass_through_untouched() {
        let g = GamutCompress::default();
        let rgb = [0.20f32, 0.10, 0.05];
        let out = g.compress(rgb);
        for i in 0..3 {
            assert!((out[i] - rgb[i]).abs() < 1e-6, "ch{i}: {} vs {}", out[i], rgb[i]);
        }
    }

    #[test]
    fn neutral_stays_neutral() {
        let g = GamutCompress::default();
        let rgb = [0.7f32, 0.7, 0.7];
        assert_eq!(g.compress(rgb), rgb);
    }

    #[test]
    fn limit_maps_exactly_to_one() {
        let g = GamutCompress::default();
        for ch in 0..3 {
            let l = g.limit[ch];
            let dc = g.map_distance(l, ch);
            assert!((dc - 1.0).abs() < 1e-5, "ch{ch} l→{dc}");
            assert!(g.map_distance(l - 1e-4, ch) < 1.0);
            assert!(g.map_distance(l + 0.5, ch) > 1.0);
        }
    }

    #[test]
    fn distance_map_is_monotonic() {
        let g = GamutCompress::default();
        for ch in 0..3 {
            let mut prev = g.map_distance(0.0, ch);
            for i in 1..=600 {
                let dn = i as f32 / 100.0;
                let cur = g.map_distance(dn, ch);
                assert!(cur >= prev - 1e-6, "ch{ch} dn={dn} 非单调");
                prev = cur;
            }
        }
    }

    #[test]
    fn channel_scaling_is_near_uniform() {
        let g = GamutCompress::default();
        let rgb = [2.0f32, 0.3, -0.5];
        let out = g.compress(rgb);
        let a_in = 2.0f32;
        let mut ks = Vec::new();
        for i in 0..3 {
            let dn = (a_in - rgb[i]) / a_in;
            if dn > 1e-6 {
                let dc = (a_in - out[i]) / a_in;
                ks.push(dc / dn);
            }
        }
        assert!(ks.iter().all(|k| *k > 0.0 && *k <= 1.0), "{ks:?}");
        let spread = ks.iter().cloned().fold(f32::MIN, f32::max)
            - ks.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread < 0.25, "逐通道压缩比差异过大：{ks:?}");
    }

    #[test]
    fn channel_negative_value_is_pulled_to_zero_at_limit() {
        let g = GamutCompress::default();
        let rgb = [1.0 - g.limit[0], 1.0, 1.0];
        let out = g.compress(rgb);
        assert!(out[0].abs() < 1e-5, "R 应被压到 0，实测 {}", out[0]);
        assert!((out[1] - 1.0).abs() < 1e-6);
    }
}
