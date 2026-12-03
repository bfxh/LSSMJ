//! `vf-frame` —— 404 的**帧构造核**：相机/镜头、色彩信号链、近场光照。
//!
//! 三块都只产参数与判定，不碰 GPU、不碰引擎：
//! * [`camera`]：焦距/画幅/畸变/暗角/色差/卷帘 + EV 与自动曝光；
//! * [`color`]：ACES 近似、sRGB、8 bit、颗粒、色度下采样；
//! * [`light`]：PCSS 半影、接触阴影、GTAO、SSR 厚度判定。
//!
//! 验收判据都写在测试里；`examples/measure.rs` 把关键数字导成 csv，便于回归对账。

pub mod camera;
pub mod color;
pub mod gamut;
pub mod light;

pub use gamut::GamutCompress;

pub use camera::{
    AutoExposure, Distortion, K_CALIBRATION, LateralCa, Lens, RollingShutter, Vignette, ev_camera,
    ev_scene, exposure_bias_stops,
};
pub use color::{
    ACES_MID_GREY_GAIN, Grain, aces_fitted, aces_fitted_scalar, aces_filmic,
    chroma_subsample_420, quantize8, shoulder_filmic, srgb_encode,
};
pub use light::{
    DepthTile, HeightField, ScreenRay, SsrHit, contact_ao, march_ssr, pcss_penumbra_world, penumbra_px,
};
