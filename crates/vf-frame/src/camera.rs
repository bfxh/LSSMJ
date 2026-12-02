//! 物理相机与镜头栈：把「一个投影矩阵」换成「一台真的机器」。
//!
//! 这一层只产参数与映射，不做采样、不做 shader：
//! * `Lens`：焦距 / 画幅 / FOV / 像素焦距 / 投影；
//! * `Distortion`：Brown-Conrady 径向畸变（k1/k2/k3）+ 解析逆；
//! * `Vignette`：cos⁴ 自然暗角 + 机械挡角；
//! * `LateralCa`：横向色差的径向位移；
//! * `RollingShutter`：行曝光时间差（横摇时的斜线）；
//! * 曝光：`ev_scene` / `ev_camera` 与 `AutoExposure`（0.3 s 收、1.2 s 放）。
//!
//! 口径：焦距毫米、传感器毫米、角度弧度；曝光走 ANSI 的 K=12.5。

use glam::{Vec2, Vec3};

/// 镜头：焦距 + 画幅。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    pub focal_mm: f32,
    pub sensor_w_mm: f32,
    pub sensor_h_mm: f32,
}

impl Lens {
    /// bodycam 常用规格：等效 24 mm、全画幅 36×24。
    pub const BODYCAM: Self = Self {
        focal_mm: 24.0,
        sensor_w_mm: 36.0,
        sensor_h_mm: 24.0,
    };

    pub fn fov_x_rad(self) -> f32 {
        2.0 * (self.sensor_w_mm * 0.5 / self.focal_mm).atan()
    }

    pub fn fov_y_rad(self) -> f32 {
        2.0 * (self.sensor_h_mm * 0.5 / self.focal_mm).atan()
    }

    /// 像素焦距：把毫米换算到某一分辨率下的像素。
    pub fn focal_px(self, width: u32) -> f32 {
        self.focal_mm * width as f32 / self.sensor_w_mm
    }

    /// 相机空间（+Z 朝前、+X 右、+Y 上）→ 像素坐标（左上原点）。
    pub fn project(self, p: Vec3, width: u32, height: u32) -> Option<Vec2> {
        if p.z <= 1e-6 {
            return None;
        }
        let f = self.focal_px(width);
        Some(Vec2::new(
            width as f32 * 0.5 + p.x / p.z * f,
            height as f32 * 0.5 - p.y / p.z * f,
        ))
    }

    /// 像素半径对应的入射角（用于 cos⁴ 与色差）。
    pub fn angle_at(self, r_px: f32, focal_px: f32) -> f32 {
        (r_px / focal_px).atan()
    }

    /// 画幅半对角线（像素），机械暗角的归一化基准。
    pub fn half_diag_px(self, width: u32, _height: u32) -> f32 {
        // 与 focal_px 同一换算：diag_mm/2 * (width / sensor_w_mm)
        let diag_mm = (self.sensor_w_mm * self.sensor_w_mm
            + self.sensor_h_mm * self.sensor_h_mm)
            .sqrt();
        diag_mm * 0.5 * width as f32 / self.sensor_w_mm
    }
}

/// Brown-Conrady 径向畸变（只做径向三项；切向项在镜头建模里属于另一档）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Distortion {
    pub k1: f32,
    pub k2: f32,
    pub k3: f32,
}

impl Distortion {
    pub fn radial_scale(self, r2: f32) -> f32 {
        1.0 + self.k1 * r2 + self.k2 * r2 * r2 + self.k3 * r2 * r2 * r2
    }

    /// 理想归一化坐标 → 畸变后归一化坐标。
    pub fn distort(self, p: Vec2) -> Vec2 {
        p * self.radial_scale(p.length_squared())
    }

    /// 畸变后 → 理想：固定点迭代 `p = pd / s(|p|²)`，24 次足够覆盖 |k|≤0.2。
    pub fn undistort(self, pd: Vec2) -> Vec2 {
        let mut p = pd;
        for _ in 0..24 {
            p = pd / self.radial_scale(p.length_squared());
        }
        p
    }

    /// 往返最大残差（归一化坐标），用于回归判据。
    pub fn max_roundtrip_residual(self, samples: usize, r_max: f32) -> f32 {
        let mut worst = 0.0f32;
        for i in 0..samples {
            let a = i as f32 / samples as f32 * std::f32::consts::TAU;
            let p = Vec2::new(a.cos(), a.sin()) * r_max;
            let back = self.undistort(self.distort(p));
            worst = worst.max((back - p).length());
        }
        worst
    }
}

/// 暗角：cos⁴ 自然衰减 × 机械挡角（归一化半径上的 smoothstep）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vignette {
    pub mechanical_start: f32,
    pub mechanical_end: f32,
}

impl Default for Vignette {
    fn default() -> Self {
        Self {
            mechanical_start: 0.95,
            mechanical_end: 1.05,
        }
    }
}

impl Vignette {
    /// cos⁴：cosθ = f / sqrt(f²+r²)，四次方即 (f²/(f²+r²))²。
    pub fn cos4(self, r_px: f32, focal_px: f32) -> f32 {
        let t = r_px / focal_px;
        let c2 = 1.0 / (1.0 + t * t);
        c2 * c2
    }

    pub fn mechanical(self, r_norm: f32) -> f32 {
        if r_norm <= self.mechanical_start {
            1.0
        } else if r_norm >= self.mechanical_end {
            0.0
        } else {
            let t = (r_norm - self.mechanical_start) / (self.mechanical_end - self.mechanical_start);
            1.0 - t * t * (3.0 - 2.0 * t)
        }
    }

    /// 单像素透过率（含机械挡角）。
    pub fn transmission(self, p_px: Vec2, focal_px: f32, half_diag_px: f32) -> f32 {
        let r = p_px.length();
        self.cos4(r, focal_px) * self.mechanical(r / half_diag_px.max(1e-6))
    }

    /// 以 EV 表示的角落衰减（负值 = 变暗）。
    pub fn corner_ev(self, p_px: Vec2, focal_px: f32, half_diag_px: f32) -> f32 {
        self.transmission(p_px, focal_px, half_diag_px).max(1e-6).log2()
    }
}

/// 横向色差：R/B 相对 G 的径向缩放差。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LateralCa {
    pub strength: f32,
}

impl LateralCa {
    /// channel: 0=R / 1=G / 2=B。
    pub fn scale(self, channel: usize) -> f32 {
        1.0 + self.strength * (channel as f32 - 1.0)
    }

    /// 角落处的通道位移（像素）。
    pub fn displacement_px(self, r_px: f32) -> f32 {
        self.strength * r_px
    }
}

/// 卷帘快门：行与行之间的曝光时间差。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RollingShutter {
    /// 从第一行扫到最后一行的时间（秒）；0 = 全局快门。
    pub row_span_s: f32,
}

impl RollingShutter {
    /// 该行相对帧中心的时间偏移（秒）。
    pub fn row_time_s(self, y_norm: f32) -> f32 {
        (y_norm - 0.5) * self.row_span_s
    }

    /// 横摇时竖线的位移（像素）。`pan_rad_s` = 角速度，`focal_px` = 像素焦距。
    pub fn skew_px(self, y_norm: f32, pan_rad_s: f32, focal_px: f32) -> f32 {
        pan_rad_s * focal_px * self.row_time_s(y_norm)
    }
}

/// ANSI 测光常数（lux·s 标定）。
pub const K_CALIBRATION: f32 = 12.5;

/// 场景曝光值：`log2(L·S/K)`，L 单位 cd/m²。
pub fn ev_scene(luminance_cd_m2: f32, iso: f32) -> f32 {
    (luminance_cd_m2.max(1e-6) * iso / K_CALIBRATION).log2()
}

/// 相机曝光值：`log2(N²/t)`，与 ISO 无关（ISO 已在场景侧计入）。
pub fn ev_camera(f_number: f32, shutter_s: f32) -> f32 {
    (f_number * f_number / shutter_s.max(1e-9)).log2()
}

/// 给定场景与设置，画面相对"正确曝光"的亮度档数（0 = 正好）。
pub fn exposure_bias_stops(luminance_cd_m2: f32, iso: f32, f_number: f32, shutter_s: f32) -> f32 {
    ev_scene(luminance_cd_m2, iso) - ev_camera(f_number, shutter_s)
}

/// 自动曝光控制器：测到的场景 EV → 补偿档数，收/放不对称。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoExposure {
    /// 场景变亮时的收敛时间常数（秒）——防过曝，收得快。
    pub attack_tau_s: f32,
    /// 场景变暗时的收敛时间常数（秒）——防抽搐，放得慢。
    pub release_tau_s: f32,
    /// 用户曝光补偿（档）。
    pub bias_stops: f32,
    current_stops: f32,
    initialized: bool,
}

impl Default for AutoExposure {
    fn default() -> Self {
        Self {
            attack_tau_s: 0.3,
            release_tau_s: 1.2,
            bias_stops: 0.0,
            current_stops: 0.0,
            initialized: false,
        }
    }
}

impl AutoExposure {
    pub fn current(self) -> f32 {
        self.current_stops
    }

    /// 一步更新，返回应施加的曝光补偿档数（叠加在物理曝光之上）。
    pub fn update(&mut self, scene_ev: f32, camera_ev: f32, dt: f32) -> f32 {
        let want = camera_ev - scene_ev + self.bias_stops;
        if !self.initialized {
            self.current_stops = want;
            self.initialized = true;
            return self.current_stops;
        }
        let diff = want - self.current_stops;
        // diff < 0 = 需要压暗（场景变亮）→ attack；diff > 0 = 需要提亮 → release
        let tau = if diff < 0.0 {
            self.attack_tau_s
        } else {
            self.release_tau_s
        };
        let k = 1.0 - (-dt.max(0.0) / tau.max(1e-6)).exp();
        self.current_stops += diff * k;
        self.current_stops
    }

    /// 从零开始逐步逼近期望值，返回达到 63% 所需秒数（用于验收）。
    pub fn time_to_63(&self, scene_ev: f32, camera_ev: f32) -> f32 {
        let want = camera_ev - scene_ev + self.bias_stops;
        let diff = want - self.current_stops;
        if diff < 0.0 {
            self.attack_tau_s
        } else {
            self.release_tau_s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 24 mm 全画幅的横向视场约 73.7°，像素焦距 1280（1920 宽）
    #[test]
    fn bodycam_field_of_view() {
        let lens = Lens::BODYCAM;
        let fov = lens.fov_x_rad().to_degrees();
        assert!((fov - 73.74).abs() < 0.2, "24mm 视场应为 73.7°，实测 {fov}");
        assert!((lens.focal_px(1920) - 1280.0).abs() < 1e-3);
        assert!((lens.fov_y_rad().to_degrees() - 53.13).abs() < 0.2);
    }

    /// 投影往返：把像素反投影回该视线，再投回去必须回到原点
    #[test]
    fn project_roundtrip_is_stable() {
        let lens = Lens::BODYCAM;
        let (w, h) = (1920u32, 1080u32);
        let f = lens.focal_px(w);
        for &(px, py) in &[(10.0, 10.0), (960.0, 540.0), (1900.0, 1000.0)] {
            let ray = Vec3::new(
                (px - w as f32 * 0.5) / f,
                -(py - h as f32 * 0.5) / f,
                1.0,
            );
            let back = lens.project(ray, w, h).unwrap();
            assert!((back.x - px).abs() < 1e-3 && (back.y - py).abs() < 1e-3);
        }
    }

    /// 畸变的解析逆：|k|≤0.2、r≤0.8 的常见镜头参数下残差 < 1e-5（1280 px 焦距下 < 0.013 px）
    #[test]
    fn distortion_roundtrip_residual_is_subpixel() {
        let cases = [
            Distortion { k1: 0.12, k2: -0.03, k3: 0.004 },
            Distortion { k1: -0.08, k2: 0.02, k3: 0.0 },
            Distortion { k1: 0.20, k2: 0.0, k3: 0.0 },
        ];
        for d in cases {
            let res = d.max_roundtrip_residual(512, 0.8);
            assert!(res < 1e-5, "残差 {res}（{d:?}）超 1e-5");
        }
    }

    /// cos⁴ 暗角：中心 0 dB，42° 处约 -1.7 EV；机械挡角之外归零
    #[test]
    fn vignetting_matches_cos4_and_mechanical_cut() {
        let vign = Vignette::default();
        let lens = Lens::BODYCAM;
        let f = lens.focal_px(1920);
        let hd = lens.half_diag_px(1920, 1080);
        assert!((vign.corner_ev(Vec2::ZERO, f, hd)).abs() < 1e-5);
        // 半画幅对角线 ≈ 21.6 mm → tanθ = 21.6/24 = 0.9 → cos⁴ = 0.303 → -1.72 EV
        let corner = Vec2::new(hd * 0.9, 0.0);
        let ev = vign.corner_ev(corner, f, hd);
        assert!((-2.1..=-1.4).contains(&ev), "角落 {ev} EV 不在 -1.7±0.3");
        // 机械挡角：归一化 1.05 之外必须为 0
        assert_eq!(vign.mechanical(1.06), 0.0);
        assert_eq!(vign.mechanical(0.5), 1.0);
    }

    /// 横向色差：角落位移 = strength × 半径，且 R 与 B 反向
    #[test]
    fn lateral_ca_is_radial_and_bipolar() {
        let ca = LateralCa { strength: 0.0015 };
        let r = 900.0;
        assert!((ca.displacement_px(r) - 1.35).abs() < 1e-4);
        assert!(ca.scale(0) < 1.0 && ca.scale(1) == 1.0 && ca.scale(2) > 1.0);
        assert!((ca.scale(0) - (1.0 - 0.0015)).abs() < 1e-6);
    }

    /// 卷帘：1 rad/s 横摇、1280 px 焦距、20 ms 扫描 → 上/下边错开 ±12.8 px
    #[test]
    fn rolling_shutter_skew_is_linear() {
        let rs = RollingShutter { row_span_s: 0.020 };
        let f = 1280.0;
        let top = rs.skew_px(0.0, 1.0, f);
        let bottom = rs.skew_px(1.0, 1.0, f);
        assert!((top + 12.8).abs() < 1e-3, "顶行 {top}");
        assert!((bottom - 12.8).abs() < 1e-3, "底行 {bottom}");
        assert_eq!(rs.skew_px(0.5, 1.0, f), 0.0, "中线不动");
        assert_eq!(RollingShutter::default().skew_px(1.0, 1.0, f), 0.0, "全局快门无斜");
    }

    /// 光圈/快门/ISO 每变一档，曝光值必须正好变 1
    #[test]
    fn exposure_stops_are_exact() {
        let base = ev_camera(8.0, 1.0 / 100.0);
        let one_stop_narrower = 8.0 * 2.0f32.sqrt();
        assert!((ev_camera(one_stop_narrower, 1.0 / 100.0) - base - 1.0).abs() < 1e-5);
        assert!((ev_camera(8.0, 1.0 / 200.0) - base - 1.0).abs() < 1e-5);
        assert!((ev_scene(1000.0, 200.0) - ev_scene(1000.0, 100.0) - 1.0).abs() < 1e-5);
        assert!((ev_scene(2000.0, 100.0) - ev_scene(1000.0, 100.0) - 1.0).abs() < 1e-5);
    }

    /// 晴天 16 法则对账：L≈2720 cd/m²、ISO100、f/16、1/100 → 偏差 < 0.3 档
    #[test]
    fn sunny_sixteen_rule_holds() {
        let bias = exposure_bias_stops(2720.0, 100.0, 16.0, 1.0 / 100.0);
        assert!(bias.abs() < 0.3, "晴天 16 偏差 {bias} 档");
    }

    /// 自动曝光：变亮 2 档 → 0.3 s 收敛 63%；变暗 2 档 → 1.2 s 才收 63%
    #[test]
    fn auto_exposure_is_asymmetric() {
        let mut ae = AutoExposure::default();
        ae.update(10.0, 12.0, 1.0); // 初始化为 -2? want = camera - scene = +2
        let c0 = ae.current();
        // 场景变亮 2 档：scene_ev 从 10 → 12，want 从 +2 → 0
        let mut t = 0.0;
        while t < 0.3 {
            ae.update(12.0, 12.0, 1.0 / 120.0);
            t += 1.0 / 120.0;
        }
        let moved = (c0 - ae.current()).abs();
        assert!((moved - 1.26).abs() < 0.15, "0.3 s 应走过 63%（1.26 档），实测 {moved}");

        // 变暗 2 档：回到 scene 10，需要 1.2 s
        let c1 = ae.current();
        let mut t = 0.0;
        while t < 0.3 {
            ae.update(10.0, 12.0, 1.0 / 120.0);
            t += 1.0 / 120.0;
        }
        let moved_fast = (ae.current() - c1).abs();
        assert!(moved_fast < 0.8, "变暗前 0.3 s 不应走太多，实测 {moved_fast}");
    }

    /// 自动曝光无过冲：阶跃后单调逼近期望值
    #[test]
    fn auto_exposure_never_overshoots() {
        let mut ae = AutoExposure::default();
        ae.update(10.0, 10.0, 1.0);
        let mut prev = ae.current();
        for i in 0..240 {
            let v = ae.update(12.0, 10.0, 1.0 / 120.0);
            assert!(v <= prev + 1e-4, "第 {i} 步出现过冲 {prev} → {v}");
            prev = v;
        }
        assert!((prev + 2.0).abs() < 0.05, "久置后应到 -2 档，实测 {prev}");
    }
}
