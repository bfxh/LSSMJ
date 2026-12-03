//! 一帧的**渲染计划**：把「时钟 + 画质档 + 水下」压成一个纯数据快照。
//!
//! 拆 bevy 的核心动作就在这里：原来 `day_night`、`apply_quality`、`water` 三个系统
//! 各自去改 `DirectionalLight` / `DistanceFog` / `ColorGrading` / `Bloom` /
//! `Msaa` / `Camera`，写入顺序决定最终画面（`illuminance` 就被两个系统同时写过）。
//! 现在只允许**一个来源**：`RenderPlan::assemble` 每帧算一次，引擎读它、照它办。
//!
//! 口径不变：色是 sRGB 分量，太阳照度是 lux，t ∈ [0,1) 的一天。

use glam::Vec3;

use vf_frame::{Distortion, GamutCompress, Grain, LateralCa, Lens, RollingShutter, Vignette};

use crate::clock::GameClock;
use crate::quality::{
    AntiAlias, BloomParams, FogSpec, GradingParams, QualityLevel, QualityProfile, SmaaPreset,
    SsaoLevel, Tonemap,
};
use crate::sky::{SkyParams, air_fog_color, sky_params_at};
use crate::water::{select_view_fx, underwater_at};

/// 阴影配置（原 `CascadeShadowConfigBuilder` 的四个数值）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSpec {
    /// 每级级联的阴影贴图边长
    pub map_size: u32,
    /// 级联数量
    pub cascades: u8,
    /// 阴影最远距离（米）
    pub max_distance: f32,
    /// 第一级级联远平面（米）
    pub first_bound: f32,
}

/// 相机计划：镜头 + 机身 + 信号参数的一次性快照。
///
/// `enabled = false` 表示后端没有镜头模型（或玩家关了镜头特效）：引擎应忽略
/// 畸变/暗角/色差/卷帘，但**曝光与信号仍然有效**——别把"没有镜头"当成"没有相机"。
#[derive(Debug, Clone, PartialEq)]
pub struct CameraPlan {
    pub enabled: bool,
    pub lens: Lens,
    pub f_number: f32,
    pub shutter_s: f32,
    pub iso: f32,
    pub distortion: Distortion,
    pub vignette: Vignette,
    pub ca: LateralCa,
    pub rolling_shutter: RollingShutter,
    /// 自动曝光给出的补偿档数（0 = 物理曝光正好）。
    pub exposure_stops: f32,
    pub grain: Option<Grain>,
    pub chroma_420: bool,
    pub quantize_bits: Option<u8>,
    /// ACES 参考色域压缩：`None` = 关。默认开（越界像素不做裸 clamp）
    pub gamut_compress: Option<GamutCompress>,
}

impl CameraPlan {
    /// 默认 bodycam：24mm、f/2、1/50、给定 ISO、20ms 卷帘、轻畸变与色差。
    ///
    /// f/2 + 1/50 是记录仪在夜间的真实工作点；白天要不要收光圈由调用方改
    /// `f_number`，不再写死一个"看得见就行"的 f/8。
    pub fn bodycam(iso: f32) -> Self {
        Self {
            enabled: true,
            lens: Lens::BODYCAM,
            f_number: 2.0,
            shutter_s: 1.0 / 50.0,
            iso,
            distortion: Distortion {
                k1: 0.08,
                k2: -0.02,
                k3: 0.0,
            },
            vignette: Vignette::default(),
            ca: LateralCa { strength: 0.0015 },
            rolling_shutter: RollingShutter { row_span_s: 0.020 },
            exposure_stops: 0.0,
            grain: Some(Grain::for_iso(iso, 0x0404)),
            chroma_420: true,
            quantize_bits: Some(8),
            gamut_compress: Some(GamutCompress::ACES_REFERENCE),
        }
    }

    pub fn focal_px(&self, width: u32) -> f32 {
        self.lens.focal_px(width)
    }

    /// 物理曝光值 EV100：`log2(N²/t) − log2(ISO/100)`。
    ///
    /// 这是相机设置自身的结果，不再是一个按场景手调的常数。
    /// 曝光倍率 = `2^-EV100 / 1.2`（`vf-raster::post` 里执行）。
    pub fn ev100(&self) -> f32 {
        let camera_ev = (self.f_number * self.f_number / self.shutter_s.max(1e-9)).log2();
        camera_ev - (self.iso.max(1.0) / 100.0).log2()
    }
}

/// 一帧的渲染计划。引擎侧的 `apply_plan` 只需按字段逐项落实。
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    /// 游戏时刻（0 午夜 / 0.25 日出 / 0.5 正午 / 0.75 日落）
    pub t: f32,
    /// 相机与镜头（唯一的"被拍下来"参数源）
    pub camera: CameraPlan,
    /// 天穹 + 太阳盘参数（唯一数据源）
    pub sky: SkyParams,
    /// 方向光照度（lux）——**唯一来源**：天穹关键帧的 `sun_intensity`。
    /// 画质档里的 `sun_illuminance` 只在"没有昼夜系统"时兜底，不允许再当第二写入方。
    pub sun_lux: f32,
    /// 方向光颜色（线性）
    pub sun_color: Vec3,
    /// 距离雾（水上线性 / 水下指数）
    pub fog: FogSpec,
    /// 调色（水上轻调 / 水下压青绿）
    pub grading: GradingParams,
    /// Bloom；`None` = 该档关闭
    pub bloom: Option<BloomParams>,
    /// 相机曝光 EV100：由镜头/快门/ISO 推出（见 `CameraPlan::ev100`）。
    /// 曾经是常数 11.6（按地形场景标定的白天值），物理化后不再有第二个来源。
    pub exposure_ev100: f32,
    /// 抗锯齿方式
    pub aa: AntiAlias,
    /// MSAA 采样数（1 = 关；本项目全程 1，走后期 AA）
    pub msaa_samples: u8,
    /// SSAO 档；`None` = 关
    pub ssao: Option<SsaoLevel>,
    /// 屏幕空间反射（湿地面）。与 `BackendCaps::ssr` 联动：能力不支持时降级关掉。
    pub ssr: bool,
    /// 级联阴影
    pub shadow: ShadowSpec,
    /// 接触阴影
    pub contact_shadows: bool,
    /// 体积雾步进次数；`None` = 关
    pub volumetric_steps: Option<u32>,
    pub depth_of_field: bool,
    pub motion_blur: bool,
    pub tonemap: Tonemap,
    /// 本帧相机是否在水下
    pub underwater: bool,
}

impl RenderPlan {
    /// 主入口：给时刻、画质档、相机高度与该处水面高度，算出这一帧该长什么样。
    pub fn assemble(t: f32, quality: QualityLevel, cam_y: f32, surface_y: Option<f32>) -> Self {
        Self::assemble_with_camera(t, quality, cam_y, surface_y, CameraPlan::bodycam(100.0))
    }

    /// 装配入口（可带自定义相机）。
    pub fn assemble_with_camera(
        t: f32,
        quality: QualityLevel,
        cam_y: f32,
        surface_y: Option<f32>,
        camera: CameraPlan,
    ) -> Self {
        let t = t.rem_euclid(1.0);
        let profile = QualityProfile::of(quality);
        let sky = sky_params_at(t);
        let underwater = underwater_at(cam_y, surface_y);
        let (fog, grading) = select_view_fx(underwater, air_fog_color(&sky));
        let exposure_ev100 = camera.ev100();
        Self {
            t,
            camera,
            // 方向光照度以天穹为准：原实现里 day_night 与 apply_quality 各写一次，
            // 谁后跑谁赢，画面随调度顺序抖。单来源后不可能再出现。
            sun_lux: sky.sun_intensity,
            sun_color: sky.sun_color,
            sky,
            fog,
            grading,
            bloom: profile.bloom,
            exposure_ev100,
            aa: profile.aa,
            msaa_samples: profile.msaa_samples,
            ssao: profile.ssao,
            ssr: profile.ssr,
            shadow: ShadowSpec {
                map_size: profile.shadow_map_size,
                cascades: profile.shadow_cascades,
                max_distance: profile.shadow_max_distance,
                first_bound: profile.shadow_first_bound,
            },
            contact_shadows: profile.contact_shadows,
            volumetric_steps: profile.volumetric_steps,
            depth_of_field: profile.depth_of_field,
            motion_blur: profile.motion_blur,
            tonemap: profile.tonemap,
            underwater,
        }
    }

    /// 从时钟直接装配（省得调用方再取 `clock.t`）。
    pub fn from_clock(
        clock: &GameClock,
        quality: QualityLevel,
        cam_y: f32,
        surface_y: Option<f32>,
    ) -> Self {
        Self::assemble(clock.t, quality, cam_y, surface_y)
    }

    /// 按后端能力降级。返回的计划仍是"同一帧"，只是关掉这个后端做不到的项。
    ///
    /// 降级不改变几何/光照的物理量（lux、雾、调色照样给），只关掉开销项——
    /// 这样低端机也能先跑起来，画面退化是"少后期"，不是"变黑变绿"。
    pub fn degraded(mut self, caps: &BackendCaps) -> Self {
        if !caps.bloom {
            self.bloom = None;
        }
        if !caps.ssao {
            self.ssao = None;
        }
        if !caps.ssr {
            self.ssr = false;
        }
        if !caps.volumetric {
            self.volumetric_steps = None;
        }
        if !caps.contact_shadows {
            self.contact_shadows = false;
        }
        if !caps.depth_of_field {
            self.depth_of_field = false;
        }
        if !caps.motion_blur {
            self.motion_blur = false;
        }
        if !caps.lens_model {
            // 只关镜头项，不动曝光/颗粒/量化：那些是"信号"，不是"镜片"。
            self.camera.enabled = false;
        }
        self.aa = match (caps.taa, caps.smaa, self.aa) {
            (_, _, AntiAlias::Fxaa) => AntiAlias::Fxaa,
            (true, _, a) => a,
            (false, true, AntiAlias::Taa) => AntiAlias::Smaa(SmaaPreset::High),
            (false, true, AntiAlias::Smaa(p)) => AntiAlias::Smaa(p),
            (false, false, AntiAlias::Taa) => AntiAlias::Fxaa,
            (false, false, AntiAlias::Smaa(_)) => AntiAlias::Fxaa,
        };
        self
    }

    /// 太阳方向（单位向量，与方向光同源）
    pub fn sun_dir(&self) -> Vec3 {
        self.sky.sun_dir
    }

    /// 雾色（不论线性/指数，取同一个颜色字段）
    pub fn fog_color(&self) -> [f32; 3] {
        match self.fog {
            FogSpec::Linear { color, .. } | FogSpec::Exponential { color, .. } => color,
        }
    }
}

/// 后端能力表。自研引擎先照实填，`RenderPlan::degraded` 会把计划压到它能做的范围。
///
/// 默认 `FULL` 对应"非光追、但接近现实"的目标管线：
/// PBR + IBL/探针 GI + 级联阴影 + SSAO + SSR（水面/湿地）+ TAA + Bloom +
/// 体积雾 + 接触阴影 + AgX 级 tonemap。光追不在表里——它是另一个量级的钱。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendCaps {
    pub taa: bool,
    pub smaa: bool,
    pub bloom: bool,
    pub ssao: bool,
    /// 屏幕空间反射（水面、湿地、车漆补光）
    pub ssr: bool,
    pub volumetric: bool,
    pub contact_shadows: bool,
    pub depth_of_field: bool,
    pub motion_blur: bool,
    /// 镜头模型（畸变/暗角/色差/卷帘）。关掉后画面会"太干净"，不像被拍下来的。
    pub lens_model: bool,
}

impl BackendCaps {
    /// 目标管线（非光追）
    pub const FULL: Self = Self {
        taa: true,
        smaa: true,
        bloom: true,
        ssao: true,
        ssr: true,
        volumetric: true,
        contact_shadows: true,
        depth_of_field: true,
        motion_blur: true,
        lens_model: true,
    };

    /// 第一版自研后端：能跑、能看，暂时只做直接光 + 距离雾
    pub const MINIMAL: Self = Self {
        taa: false,
        smaa: true,
        bloom: true,
        ssao: false,
        ssr: false,
        volumetric: false,
        contact_shadows: false,
        depth_of_field: false,
        motion_blur: false,
        lens_model: true,
    };
}

impl Default for BackendCaps {
    fn default() -> Self {
        Self::FULL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum3(c: [f32; 3]) -> f32 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    /// 正午水上：线性雾、颜色来自天穹地平色派生、太阳 2 万 lux
    #[test]
    fn noon_plan_is_air_and_bright() {
        let p = RenderPlan::assemble(0.5, QualityLevel::High, 8.0, None);
        assert!(!p.underwater);
        let FogSpec::Linear { start, end, color } = p.fog else {
            panic!("水上应为线性雾");
        };
        assert!(end > 100.0 && start < end);
        let expect = air_fog_color(&sky_params_at(0.5));
        assert_eq!(color, expect, "雾色没跟天穹走");
        assert!(
            (p.sun_lux - 20_000.0).abs() < 1e-3,
            "正午照度应为 20000 lux"
        );
    }

    /// 水下：指数雾密度 0.16 + 压暗调色，几何/光量不变
    #[test]
    fn underwater_plan_is_dense_and_dark() {
        let air = RenderPlan::assemble(0.5, QualityLevel::High, 8.0, Some(2.0));
        let water = RenderPlan::assemble(0.5, QualityLevel::High, 1.0, Some(2.0));
        assert!(!air.underwater && water.underwater);
        let FogSpec::Exponential { density, .. } = water.fog else {
            panic!("水下应为指数雾");
        };
        assert!((density - 0.16).abs() < 1e-6);
        assert!(
            water.grading.global.exposure < air.grading.global.exposure,
            "水下应变暗"
        );
        assert_eq!(water.sun_lux, air.sun_lux, "入水不改变太阳照度");
    }

    /// 画质档只影响开销项，不影响天穹/雾/照度——换档不该改变"几点钟"
    #[test]
    fn quality_does_not_touch_lighting_numbers() {
        let hi = RenderPlan::assemble(0.36, QualityLevel::High, 8.0, None);
        let lo = RenderPlan::assemble(0.36, QualityLevel::Low, 8.0, None);
        assert_eq!(hi.sky, lo.sky);
        assert_eq!(hi.sun_lux, lo.sun_lux);
        assert_eq!(hi.fog, lo.fog);
        assert_eq!(hi.grading, lo.grading);
        assert_eq!(hi.msaa_samples, 1);
        assert_eq!(lo.msaa_samples, 1);
        assert!(lo.bloom.is_none() && lo.volumetric_steps.is_none());
        assert!(!lo.ssr, "低档不该开 SSR");
        assert!(hi.ssr, "高档应开 SSR");
        assert_eq!(hi.volumetric_steps, Some(32));
    }

    /// 单一来源：计划里的照度必须等于天穹关键帧，不允许再被画质档覆写
    #[test]
    fn sun_lux_has_exactly_one_source() {
        for i in 0..40 {
            let t = i as f32 / 40.0;
            let p = RenderPlan::assemble(t, QualityLevel::Ultra, 3.0, None);
            assert!(
                (p.sun_lux - p.sky.sun_intensity).abs() < 1e-4,
                "t={t:.3} 照度不是天穹给的"
            );
            assert!((p.sun_dir().length() - 1.0).abs() < 1e-4);
        }
    }

    /// 雾色昼夜连续：不做平滑就会在关键帧处"跳一下"（远景最刺眼）
    #[test]
    fn fog_color_is_continuous_over_the_day() {
        let mut prev = RenderPlan::assemble(0.0, QualityLevel::High, 8.0, None).fog_color();
        let mut t = 0.002f32;
        while t < 1.0 {
            let cur = RenderPlan::assemble(t, QualityLevel::High, 8.0, None).fog_color();
            let d = (cur[0] - prev[0]).abs() + (cur[1] - prev[1]).abs() + (cur[2] - prev[2]).abs();
            assert!(d < 0.05, "t={t:.3} 雾色跳变 {d:.4}");
            prev = cur;
            t += 0.002;
        }
    }

    /// 降级：不支持 TAA 的后端退到 SMAA；最小后端关掉全部昂贵项，但物理量不丢
    #[test]
    fn degrade_only_touches_cost_switches() {
        let ultra = RenderPlan::assemble(0.5, QualityLevel::Ultra, 8.0, None);
        let smaa_only = ultra.clone().degraded(&BackendCaps {
            taa: false,
            ..BackendCaps::FULL
        });
        assert!(
            matches!(smaa_only.aa, AntiAlias::Smaa(_)),
            "TAA 不支持时应退 SMAA"
        );
        let min = ultra.clone().degraded(&BackendCaps::MINIMAL);
        assert!(matches!(min.aa, AntiAlias::Smaa(_)));
        assert!(min.bloom.is_some(), "Bloom 是最便宜的'像现实'项，不该砍");
        assert!(min.ssao.is_none() && min.volumetric_steps.is_none() && !min.motion_blur);
        assert!(!min.ssr, "MINIMAL 后端不支持 SSR，降级必须关掉");
        assert_eq!(min.sun_lux, ultra.sun_lux);
        assert_eq!(min.fog, ultra.fog);
        assert_eq!(min.grading, ultra.grading);
    }

    /// 午夜计划：天穹暗、雾色暗但非全黑，方向光切成月光色
    #[test]
    fn midnight_plan_is_dark_but_not_void() {
        let p = RenderPlan::assemble(0.0, QualityLevel::High, 8.0, None);
        assert!(
            lum3(p.fog_color()) > 0.0 && lum3(p.fog_color()) < 0.12,
            "午夜远景亮度失真"
        );
        assert!(p.sun_lux < 1.0, "午夜照度应为真实月光量级（<1 lux）");
        assert!(p.sky.stars > 0.5);
    }

    /// EV100 由相机设置推出：f/2、1/50、ISO800 = 4.6439；ISO 翻倍正好 −1 EV。
    #[test]
    fn exposure_ev100_is_derived_from_camera() {
        let cam = CameraPlan::bodycam(800.0);
        assert!(
            (cam.ev100() - 4.6439).abs() < 1e-3,
            "EV100 实测 {}",
            cam.ev100()
        );
        let p = RenderPlan::assemble_with_camera(0.0, QualityLevel::High, 1.7, None, cam.clone());
        assert!(
            (p.exposure_ev100 - cam.ev100()).abs() < 1e-6,
            "计划里的 EV 不是相机给的"
        );
        let mut brighter = cam;
        brighter.iso = 1600.0;
        assert!(
            (brighter.ev100() - p.exposure_ev100 + 1.0).abs() < 1e-5,
            "ISO 翻倍应低 1 EV"
        );
    }

    #[test]
    fn camera_is_part_of_plan_not_a_loose_system() {
        let p = RenderPlan::assemble(0.5, QualityLevel::High, 1.7, None);
        assert!(p.camera.enabled, "默认相机应启用镜头模型");
        assert_eq!(p.camera.iso, 100.0);
        assert!(
            (p.camera.focal_px(1920) - 1280.0).abs() < 0.01,
            "24mm@36mm、1920 宽应在 1280px"
        );
        assert!(p.camera.grain.is_some());
        assert_eq!(p.camera.quantize_bits, Some(8));
    }

    #[test]
    fn without_lens_model_exposure_and_signal_survive() {
        let base = RenderPlan::assemble(0.5, QualityLevel::High, 1.7, None);
        let caps = BackendCaps {
            lens_model: false,
            ..BackendCaps::FULL
        };
        let p = base.clone().degraded(&caps);
        assert!(!p.camera.enabled, "关镜头后必须明确关闭");
        assert_eq!(p.camera.iso, base.camera.iso, "ISO 是传感器，不是镜片");
        assert_eq!(p.camera.exposure_stops, base.camera.exposure_stops);
        assert_eq!(p.exposure_ev100, base.exposure_ev100);
        assert_eq!(p.camera.quantize_bits, Some(8), "8bit 是记录仪，不是镜头");
    }

    #[test]
    fn gamut_compression_is_on_by_default_and_survives_lens_degrade() {
        let p = RenderPlan::assemble(0.5, QualityLevel::High, 1.7, None);
        assert_eq!(p.camera.gamut_compress, Some(GamutCompress::ACES_REFERENCE));
        let q = p.degraded(&BackendCaps {
            lens_model: false,
            ..BackendCaps::FULL
        });
        assert_eq!(q.camera.gamut_compress, Some(GamutCompress::ACES_REFERENCE));
    }

    #[test]
    fn custom_camera_snapshot_reaches_the_plan_verbatim() {
        let mut cam = CameraPlan::bodycam(800.0);
        cam.exposure_stops = -0.234;
        cam.f_number = 4.0;
        let p = RenderPlan::assemble_with_camera(0.5, QualityLevel::Ultra, 1.7, None, cam.clone());
        assert_eq!(p.camera, cam);
        assert_eq!(p.camera.f_number, 4.0);
        assert!((p.camera.grain.unwrap().amplitude - 0.012 * (8.0f32).sqrt()).abs() < 1e-4);
    }
}
