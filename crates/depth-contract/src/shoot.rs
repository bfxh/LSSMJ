//! 第 56 格：采集覆盖计算器 —— 到现场要按什么步长、抬多少头、拍多少帧。
//!
//! 这一格全是闭式几何，没有采样，所以每个数都能手算复核：
//!   · 视场角由 画幅/焦距 定死；
//!   · 某个距离上的覆盖面 = 2·d·tan(FOV/2)；
//!   · 相邻帧的重叠 = 1 − 步长 / 覆盖面；
//!   · 一个点被几帧看到 ≈ 覆盖面 / 步长；
//!   · 抬头角 = atan((墙高/2 − 机高) / 距离)；
//!   · 拖影像素 = 速度 × 曝光时间 × 每米多少像素。
//!
//! 这里最容易被忽略的一条：**约束步长的不是分辨率，是"每个点被几帧看到"**。
//! 一台 4K 相机在 9.5 m 处每厘米 2.87 px，一个 2 cm 半径的 splat 摊到 132 px —— 富余 8 倍；
//! 但视数只由重叠率决定，跟像素多少无关。

/// 机身 + 镜头：只要画幅和焦距，视场角就定了
#[derive(Clone, Copy)]
pub struct Cam {
    pub w: usize,
    pub h: usize,
    pub f_mm: f32,
    pub sensor_w: f32,
    pub sensor_h: f32,
}

impl Cam {
    pub fn new(w: usize, h: usize, f_mm: f32) -> Self {
        Cam { w, h, f_mm, sensor_w: 36.0, sensor_h: 24.0 }
    }
    /// 水平视场（弧度）
    pub fn hfov(&self) -> f32 {
        2.0 * (self.sensor_w * 0.5 / self.f_mm).atan()
    }
    /// 垂直视场（弧度）
    pub fn vfov(&self) -> f32 {
        2.0 * (self.sensor_h * 0.5 / self.f_mm).atan()
    }
    /// 距离 d 处的覆盖：宽（沿步进方向）× 高
    pub fn footprint(&self, d: f32) -> (f32, f32) {
        let w = 2.0 * d * (self.hfov() * 0.5).tan();
        let h = 2.0 * d * (self.vfov() * 0.5).tan();
        (w, h)
    }
    pub fn px_per_m(&self, d: f32) -> f32 {
        self.w as f32 / self.footprint(d).0
    }
    /// 一个半径 r 米的 splat 在某距离上摊到多少像素（投影面积）
    pub fn px_per_splat(&self, d: f32, r: f32) -> f32 {
        let ppm = self.px_per_m(d);
        let dia = 2.0 * r * ppm;
        dia * dia
    }
}

/// 一条街
#[derive(Clone, Copy)]
pub struct Street {
    pub len: f32,
    pub half_w: f32,
    pub wall_h: f32,
}

impl Street {
    pub fn area_m2(&self) -> f32 {
        self.len * (2.0 * self.half_w + 2.0 * self.wall_h)
    }
    pub fn wall_area_m2(&self) -> f32 {
        self.len * self.wall_h
    }
}

/// 重叠率：步长 step、覆盖面沿步进方向长 fp
pub fn overlap(step: f32, fp: f32) -> f32 {
    (1.0 - step / fp).clamp(0.0, 1.0)
}

/// 一个点平均被几帧看到
pub fn views_per_point(step: f32, fp: f32) -> f32 {
    fp / step
}

/// 覆盖整段墙需要的帧数（两端各留半帧）
pub fn frames_for(len: f32, step: f32) -> usize {
    (len / step).ceil() as usize + 1
}

/// 让墙的竖直中段对准画面中心所需的抬头角（度）
pub fn pitch_for_wall(cam_h: f32, wall_h: f32, d: f32) -> f32 {
    ((wall_h * 0.5 - cam_h) / d).atan().to_degrees()
}

/// 平视（pitch=0）时墙顶还剩多高没进画面（m）
pub fn blind_top_at_level(cam: &Cam, cam_h: f32, wall_h: f32, d: f32) -> f32 {
    let top = cam_h + d * (cam.vfov() * 0.5).tan();
    (wall_h - top).max(0.0)
}

/// 非零抬头角下，画面上沿在墙面上对应的高（m）——用来核"到底拍到没拍到墙顶"
pub fn cover_top(cam: &Cam, cam_h: f32, d: f32, pitch_deg: f32) -> f32 {
    let p = pitch_deg.to_radians();
    // 画面中心射线在墙上的高度
    let center = cam_h + d * p.tan();
    // 再往上半视场（近似：距离按射线长度，差 <5%）
    let dl = d / p.cos().max(1e-3);
    center + dl * (cam.vfov() * 0.5).tan()
}

/// 一辆高 car_h 的车停在离墙 gap 米处，会把墙面多高以下挡掉（相机在 d 米外、机高 cam_h）
pub fn car_shadow_h(cam_h: f32, car_h: f32, d: f32, gap: f32) -> f32 {
    let dc = d - gap; // 相机到车
    let h = cam_h + (car_h - cam_h) * (d / dc.max(0.1));
    h.max(0.0)
}

/// 拖影像素：速度 m/s × 曝光 s × 每米像素
pub fn blur_px(speed: f32, exposure_s: f32, px_per_m: f32) -> f32 {
    speed * exposure_s * px_per_m
}

/// 焦距对应的像素焦距
pub fn f_px(cam: &Cam) -> f32 {
    cam.f_mm * cam.w as f32 / cam.sensor_w
}

/// 三角化深度误差：σz = z²/(f_px · b) · σd（σd 是视差误差，单位像素）
///
/// 注意方向：**基线越小，深度越差**。所以"多拍几张更保险"在深度上是反的 ——
/// 步长减半，视数翻倍，但深度误差翻倍。
pub fn depth_err_m(z: f32, f_px: f32, baseline: f32, disp_err_px: f32) -> f32 {
    z * z / (f_px * baseline.max(1e-6)) * disp_err_px
}
