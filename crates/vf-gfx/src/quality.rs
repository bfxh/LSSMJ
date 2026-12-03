//! 画质四档与画质参数：`QualityLevel` → `QualityProfile`、抗锯齿方式、曝光、
//! 空气雾与水下雾/调色的构造函数。
//!
//! 迁出 Bevy 类型：`Msaa` → `msaa_samples: u8`（1 = 关）、`Bloom` → `BloomParams`、
//! `ScreenSpaceAmbientOcclusionQualityLevel` → `SsaoLevel`、`Tonemapping` → `Tonemap`、
//! `DistanceFog` → `FogSpec`、`ColorGrading` → `GradingParams`。数值逐字段照抄。

/// 四档画质。默认「高」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QualityLevel {
    Low,
    Medium,
    #[default]
    High,
    Ultra,
}

impl QualityLevel {
    pub const ALL: [QualityLevel; 4] = [
        QualityLevel::Low,
        QualityLevel::Medium,
        QualityLevel::High,
        QualityLevel::Ultra,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "低",
            Self::Medium => "中",
            Self::High => "高",
            Self::Ultra => "极致",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Ultra,
            Self::Ultra => Self::Low,
        }
    }
}

/// SMAA 预设（Bevy 的 `SmaaPreset` 四档，这里只保留名字）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmaaPreset {
    Low,
    Medium,
    High,
    Ultra,
}

/// 抗锯齿方式。四者互斥（SMAA/FXAA/TAA 都要求 MSAA 关闭）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntiAlias {
    Fxaa,
    Smaa(SmaaPreset),
    Taa,
}

/// Bloom 参数（`Bloom::NATURAL` 的数值基座：intensity 0.15 / boost 0.7 /
/// curvature 0.95 / high_pass 1.0 / max_mip 512，能量守恒、阈值 0）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BloomParams {
    pub intensity: f32,
    pub low_frequency_boost: f32,
    pub low_frequency_boost_curvature: f32,
    pub high_pass_frequency: f32,
    pub max_mip_dimension: u32,
}

impl BloomParams {
    pub const NATURAL: Self = Self {
        intensity: 0.15,
        low_frequency_boost: 0.7,
        low_frequency_boost_curvature: 0.95,
        high_pass_frequency: 1.0,
        max_mip_dimension: 512,
    };
}

/// SSAO 质量档（对应 Bevy 的 Low / High / Ultra）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SsaoLevel {
    Low,
    High,
    Ultra,
}

/// 色调映射（当前只用 TonyMcMapface）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tonemap {
    TonyMcMapface,
}

/// 一档画质的完整参数。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityProfile {
    pub aa: AntiAlias,
    /// MSAA 采样数；1 = 关闭（本项目全程关，走后期 AA）
    pub msaa_samples: u8,
    /// None = 关闭 Bloom
    pub bloom: Option<BloomParams>,
    /// None = 关闭 SSAO
    pub ssao: Option<SsaoLevel>,
    /// 屏幕空间反射（湿地面、水面）。低/中档不做，高/极致做。
    pub ssr: bool,
    /// 接触阴影（物体与地面接缝处的小尺度暗部）
    pub contact_shadows: bool,
    /// 阴影贴图边长（每级级联）
    pub shadow_map_size: u32,
    /// 级联数量（近密远疏）
    pub shadow_cascades: u8,
    /// 阴影最远距离（米）
    pub shadow_max_distance: f32,
    /// 第一级级联远平面（米）——决定近处阴影精度
    pub shadow_first_bound: f32,
    /// None = 关闭体积雾/上帝光；Some(step_count) = 光线步进次数
    pub volumetric_steps: Option<u32>,
    pub depth_of_field: bool,
    pub motion_blur: bool,
    pub tonemap: Tonemap,
    /// 太阳照度（lux）
    pub sun_illuminance: f32,
}

impl QualityProfile {
    pub fn of(level: QualityLevel) -> Self {
        match level {
            QualityLevel::Low => Self {
                aa: AntiAlias::Fxaa,
                msaa_samples: 1,
                bloom: None,
                ssao: None,
                ssr: false,
                contact_shadows: false,
                shadow_map_size: 1024,
                shadow_cascades: 2,
                shadow_max_distance: 60.0,
                shadow_first_bound: 12.0,
                volumetric_steps: None,
                depth_of_field: false,
                motion_blur: false,
                tonemap: Tonemap::TonyMcMapface,
                sun_illuminance: 18_000.0,
            },
            QualityLevel::Medium => Self {
                aa: AntiAlias::Smaa(SmaaPreset::High),
                msaa_samples: 1,
                bloom: Some(BloomParams {
                    intensity: 0.12,
                    ..BloomParams::NATURAL
                }),
                ssao: Some(SsaoLevel::Low),
                ssr: true,
                contact_shadows: false,
                shadow_map_size: 2048,
                shadow_cascades: 3,
                shadow_max_distance: 90.0,
                shadow_first_bound: 15.0,
                volumetric_steps: None,
                depth_of_field: false,
                motion_blur: false,
                tonemap: Tonemap::TonyMcMapface,
                sun_illuminance: 18_000.0,
            },
            QualityLevel::High => Self {
                // TAA：唯一能同时压住 SSAO 噪点和高光闪动的方案
                aa: AntiAlias::Taa,
                msaa_samples: 1,
                bloom: Some(BloomParams {
                    intensity: 0.18,
                    low_frequency_boost: 0.75,
                    ..BloomParams::NATURAL
                }),
                ssao: Some(SsaoLevel::High),
                ssr: true,
                contact_shadows: true,
                shadow_map_size: 2048,
                shadow_cascades: 4,
                shadow_max_distance: 140.0,
                shadow_first_bound: 18.0,
                volumetric_steps: Some(32),
                depth_of_field: false,
                motion_blur: false,
                tonemap: Tonemap::TonyMcMapface,
                sun_illuminance: 20_000.0,
            },
            QualityLevel::Ultra => Self {
                aa: AntiAlias::Taa,
                msaa_samples: 1,
                bloom: Some(BloomParams {
                    intensity: 0.24,
                    low_frequency_boost: 0.8,
                    low_frequency_boost_curvature: 0.9,
                    max_mip_dimension: 1024,
                    ..BloomParams::NATURAL
                }),
                ssao: Some(SsaoLevel::Ultra),
                ssr: true,
                contact_shadows: true,
                shadow_map_size: 4096,
                shadow_cascades: 4,
                shadow_max_distance: 220.0,
                shadow_first_bound: 20.0,
                volumetric_steps: Some(64),
                depth_of_field: true,
                motion_blur: true,
                tonemap: Tonemap::TonyMcMapface,
                sun_illuminance: 22_000.0,
            },
        }
    }
}

/// 相机曝光（EV100）。场景走物理光照单位（太阳 2 万 lux、天空 ~2000 cd/m²），
/// 必须靠它压回 tonemapper 的工作区间。换算：exposure = 2^(-ev100) / 1.2。
/// 11.6 是算出来的：地形反照率 0.45、太阳 20000 lux、NdotL 0.85 → 直射约
/// 2400 cd/m²，加 IBL 天光约 900，合计 ~3400 × 2.66e-4 ≈ 0.9，正好落在
/// TonyMcMapface 中段。
pub const EXPOSURE_EV100: f32 = 11.6;

/// 距离雾规格（`FogSpec::Linear` / `Exponential` 对应原 `FogFalloff`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FogSpec {
    Linear {
        start: f32,
        end: f32,
        color: [f32; 3],
    },
    Exponential {
        density: f32,
        color: [f32; 3],
    },
}

/// 水面之上的距离雾。颜色由 `sky` 地平色派生（昼夜同步）。
pub fn air_fog(color: [f32; 3]) -> FogSpec {
    FogSpec::Linear {
        start: 55.0,
        end: 190.0,
        color,
    }
}

/// 水下：浓、青绿、迅速吞没远景。
pub fn underwater_fog() -> FogSpec {
    FogSpec::Exponential {
        density: 0.16,
        color: [0.06, 0.30, 0.36],
    }
}

/// 调色全局段（原 `ColorGradingGlobal`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradingGlobal {
    pub exposure: f32,
    pub temperature: f32,
    pub tint: f32,
    pub hue: f32,
    pub post_saturation: f32,
    pub midtones_lo: f32,
    pub midtones_hi: f32,
}

/// 调色区段（原 `ColorGradingSection`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradingSection {
    pub saturation: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub gain: f32,
    pub lift: f32,
}

/// 一套调色参数（原 `ColorGrading::with_identical_sections`，全段同值）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradingParams {
    pub global: GradingGlobal,
    pub section: GradingSection,
}

/// 水面之上的调色：轻微加对比与饱和，抵消 TonyMcMapface 的中性偏灰。
pub fn air_grading() -> GradingParams {
    GradingParams {
        global: GradingGlobal {
            exposure: 0.0,
            temperature: -0.02,
            tint: 0.0,
            hue: 0.0,
            post_saturation: 1.1,
            midtones_lo: 0.2,
            midtones_hi: 0.7,
        },
        section: GradingSection {
            saturation: 1.06,
            contrast: 1.06,
            gamma: 1.0,
            gain: 1.0,
            lift: 0.0,
        },
    }
}

/// 水下：整体压向青绿，暗部更暗（水下光衰减快）。
pub fn underwater_grading() -> GradingParams {
    GradingParams {
        global: GradingGlobal {
            exposure: -0.35,
            temperature: -0.12,
            tint: -0.08,
            hue: 0.0,
            post_saturation: 0.85,
            midtones_lo: 0.2,
            midtones_hi: 0.7,
        },
        section: GradingSection {
            saturation: 0.8,
            contrast: 1.12,
            gamma: 0.95,
            gain: 1.0,
            lift: -0.01,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 档位循环必须覆盖四档且能回到原点（F2 连按不会卡死）
    #[test]
    fn quality_cycles_through_all_levels() {
        let mut l = QualityLevel::default();
        let mut seen = vec![];
        for _ in 0..4 {
            seen.push(l);
            l = l.next();
        }
        assert_eq!(seen.len(), 4);
        assert_eq!(l, QualityLevel::default(), "转一圈没回到起点");
        for lv in QualityLevel::ALL {
            assert!(seen.contains(&lv), "档位 {lv:?} 未出现在循环里");
        }
    }

    /// 每档参数自洽：所有档位都走后期 AA（FXAA/SMAA/TAA），因此 MSAA 必须全程关掉，
    /// 否则两套抗锯齿叠在一起，边缘会糊成一团还多花一份带宽
    #[test]
    fn anti_alias_and_msaa_are_consistent() {
        for lv in QualityLevel::ALL {
            let p = QualityProfile::of(lv);
            assert_eq!(p.msaa_samples, 1, "{lv:?} 档同时开了后期 AA 和 MSAA");
            assert!(p.shadow_cascades >= 1, "{lv:?} 级联数非法");
            assert!(
                p.shadow_first_bound < p.shadow_max_distance,
                "{lv:?} 首级级联远平面超过最大阴影距离"
            );
            assert!(p.sun_illuminance > 1000.0, "{lv:?} 太阳太暗");
        }
    }

    /// 档位越高开销越大——防止手滑把"极致"调得比"低"还省
    #[test]
    fn higher_levels_are_monotonically_heavier() {
        let cost = |lv: QualityLevel| {
            let p = QualityProfile::of(lv);
            p.shadow_map_size * p.shadow_cascades as u32
                + if p.volumetric_steps.is_some() { 5000 } else { 0 }
                + if p.ssao.is_some() { 3000 } else { 0 }
                + if p.contact_shadows { 500 } else { 0 }
                + if p.depth_of_field { 400 } else { 0 }
                + if p.motion_blur { 400 } else { 0 }
        };
        let levels = QualityLevel::ALL;
        for w in levels.windows(2) {
            assert!(
                cost(w[1]) >= cost(w[0]),
                "{:?} 的开销反而低于 {:?}",
                w[1],
                0
            );
        }
    }

    /// Bloom 必须走能量守恒路径（阈值 0、强度 ≤ 1）：Additive 会无脑提亮导致过曝
    #[test]
    fn bloom_is_energy_conserving_by_range() {
        for lv in QualityLevel::ALL {
            if let Some(b) = QualityProfile::of(lv).bloom {
                assert!(b.intensity > 0.0 && b.intensity <= 1.0, "{lv:?} Bloom 强度越界");
                assert_eq!(b.high_pass_frequency, 1.0, "改了高通过滤频段");
            }
        }
    }

    /// 水下雾必须比空气雾浓得多，否则"入水"没有体感
    #[test]
    fn underwater_fog_is_denser_than_air() {
        let air = air_fog([0.62, 0.68, 0.72]);
        let under = underwater_fog();
        let FogSpec::Linear { end: air_end, .. } = air else {
            panic!("空气雾应为线性");
        };
        let FogSpec::Exponential { density, .. } = under else {
            panic!("水下雾应为指数");
        };
        // 指数密度 0.16 → 约 6m 处衰减到 1/e，远浓于 190m 的空气雾
        assert!(density > 0.05, "水下密度太低: {density}");
        assert!(air_end > 100.0, "空气雾太近: {air_end}");
    }

    /// 景深只在极致档开——载具建造游戏里糊掉的画面是干扰
    #[test]
    fn depth_of_field_only_on_ultra() {
        for lv in QualityLevel::ALL {
            let p = QualityProfile::of(lv);
            assert_eq!(p.depth_of_field, lv == QualityLevel::Ultra);
            assert_eq!(p.motion_blur, lv == QualityLevel::Ultra);
        }
    }
}
