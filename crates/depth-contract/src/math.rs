//! 最小线性代数：Vec3 / Mat3 / 四元数。零依赖，只为这件事服务。

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn normalize(self) -> Vec3 {
        let l = self.length();
        if l > 1e-8 { self * (1.0 / l) } else { self }
    }
}

impl std::ops::Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl std::ops::Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl std::ops::Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}
impl std::ops::Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

impl std::ops::Index<usize> for Vec3 {
    type Output = f32;
    fn index(&self, i: usize) -> &f32 {
        match i {
            0 => &self.x,
            1 => &self.y,
            2 => &self.z,
            _ => panic!("Vec3 index {i}"),
        }
    }
}

impl std::ops::IndexMut<usize> for Vec3 {
    fn index_mut(&mut self, i: usize) -> &mut f32 {
        match i {
            0 => &mut self.x,
            1 => &mut self.y,
            2 => &mut self.z,
            _ => panic!("Vec3 index {i}"),
        }
    }
}

/// 行主序 3×3 矩阵。第 i 行 = `r[i]`。
#[derive(Clone, Copy, Debug)]
pub struct Mat3 {
    pub r: [Vec3; 3],
}

impl Mat3 {
    pub fn identity() -> Mat3 {
        Mat3 {
            r: [
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ],
        }
    }

    pub fn from_rows(a: Vec3, b: Vec3, c: Vec3) -> Mat3 {
        Mat3 { r: [a, b, c] }
    }

    /// M · v
    pub fn mul_vec(&self, v: Vec3) -> Vec3 {
        Vec3::new(self.r[0].dot(v), self.r[1].dot(v), self.r[2].dot(v))
    }

    /// self · o
    pub fn mul_mat(&self, o: &Mat3) -> Mat3 {
        let mut out = [Vec3::default(); 3];
        for i in 0..3 {
            out[i] = o.r[0] * self.r[i].x + o.r[1] * self.r[i].y + o.r[2] * self.r[i].z;
        }
        Mat3 { r: out }
    }

    pub fn transpose(&self) -> Mat3 {
        Mat3 {
            r: [
                Vec3::new(self.r[0].x, self.r[1].x, self.r[2].x),
                Vec3::new(self.r[0].y, self.r[1].y, self.r[2].y),
                Vec3::new(self.r[0].z, self.r[1].z, self.r[2].z),
            ],
        }
    }

    /// 伴随矩阵求逆。奇异（det≈0）返回 None。
    pub fn inverse(&self) -> Option<Mat3> {
        let a = self.r[0].x;
        let b = self.r[0].y;
        let c = self.r[0].z;
        let d = self.r[1].x;
        let e = self.r[1].y;
        let f = self.r[1].z;
        let g = self.r[2].x;
        let h = self.r[2].y;
        let i = self.r[2].z;

        let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        Some(Mat3 {
            r: [
                Vec3::new(e * i - f * h, c * h - b * i, b * f - c * e),
                Vec3::new(f * g - d * i, a * i - c * g, c * d - a * f),
                Vec3::new(d * h - e * g, b * g - a * h, a * e - b * d),
            ]
            .map(|r| r * inv),
        })
    }
}

/// erf 近似（Abramowitz & Stegun 7.1.26），误差 < 1.5e-7。
pub fn erf(x: f32) -> f32 {
    let s = if x < 0.0 { -1.0 } else { 1.0 };
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let y = 1.0
        - (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_7) * t - 0.284_496_72) * t
            + 0.254_829_6)
            * t
            * (-x * x).exp();
    s * y
}

/// 3×3 对称矩阵的特征值（Jacobi 旋转），升序返回：x = λmin，z = λmax。
///
/// 只服务一件事：判 `Σ` 是否对称正定、条件数多大。
/// 3×3 用 12 次旋转就收敛到 f32 精度，不需要 LAPACK。
pub fn sym_eigenvalues(m: &Mat3) -> Vec3 {
    let mut a = *m;
    for _ in 0..12 {
        // 找最大的非对角元
        let (mut p, mut q, mut best) = (0usize, 1usize, 0.0f32);
        for i in 0..3 {
            for j in (i + 1)..3 {
                if a.r[i][j].abs() > best {
                    best = a.r[i][j].abs();
                    p = i;
                    q = j;
                }
            }
        }
        if best < 1e-9 {
            break;
        }
        let theta = 0.5 * (a.r[q][q] - a.r[p][p]) / a.r[p][q];
        // 数值稳定的 t = tan(φ)
        let t = if theta >= 0.0 {
            1.0 / (theta + (1.0 + theta * theta).sqrt())
        } else {
            -1.0 / (-theta + (1.0 + theta * theta).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;

        let mut r = Mat3::identity();
        r.r[p][p] = c;
        r.r[q][q] = c;
        r.r[p][q] = s;
        r.r[q][p] = -s;
        a = r.transpose().mul_mat(&a).mul_mat(&r);
    }
    let mut v = [a.r[0][0], a.r[1][1], a.r[2][2]];
    v.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    Vec3::new(v[0], v[1], v[2])
}

/// 四元数 (w,x,y,z) → 旋转矩阵（行主序）
pub fn quat_to_mat3(q: [f32; 4]) -> Mat3 {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt().max(1e-8);
    let (w, x, y, z) = (q[0] / n, q[1] / n, q[2] / n, q[3] / n);
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    Mat3 {
        r: [
            Vec3::new(1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)),
            Vec3::new(2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)),
            Vec3::new(2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)),
        ],
    }
}

/// 3×3 协方差 Σ = R · diag(s²) · Rᵀ
pub fn sigma_from(scale: Vec3, rot: [f32; 4]) -> Mat3 {
    let r = quat_to_mat3(rot);
    let s2 = Mat3::from_rows(
        Vec3::new(scale.x * scale.x, 0.0, 0.0),
        Vec3::new(0.0, scale.y * scale.y, 0.0),
        Vec3::new(0.0, 0.0, scale.z * scale.z),
    );
    r.mul_mat(&s2).mul_mat(&r.transpose())
}

/// 线性相机深度 → NDC 深度（0=near, 1=far），即 StreamSplat 的 Eq.1。
/// 注意：Bevy / D3D / Vulkan 用的是**反向 Z**（1=near, 0=far），这里是 1-z。
pub fn linear_to_ndc(z: f32, near: f32, far: f32) -> f32 {
    (far * (z - near)) / (z * (far - near))
}

/// 反向 Z：1=near，0=far（D3D / Vulkan / wgpu 的默认）
///
/// 注意写法：**不要**写成 `1 - far*(z-n)/(z*(far-n))`。
/// 那个形式在 f32 下远处会发生灾难性相减（1 减掉一个接近 1 的数），
/// 800 m 处能丢掉两位有效数字。直接化简成下面这个形式就不会。
pub fn linear_to_ndc_rev(z: f32, near: f32, far: f32) -> f32 {
    near * (far - z) / (z * (far - near))
}

/// 反向 Z 反算回线性（同样是化简后的形式）
pub fn ndc_rev_to_linear(n: f32, near: f32, far: f32) -> f32 {
    (near * far) / (n * (far - near) + near)
}

/// 模拟固定位宽的深度缓冲：量化到 NDC 再还原。这就是 GPU 上真实发生的事。
pub fn quantize_depth(z: f32, near: f32, far: f32, bits: u32) -> f32 {
    let n = linear_to_ndc_rev(z, near, far);
    let levels = ((1u32 << bits) - 1) as f32;
    let q = (n * levels).round() / levels;
    ndc_rev_to_linear(q, near, far)
}

/// 量化误差（米）。反向 Z 下 `dz ≈ z² / near × Δndc`，所以它**平方增长**。
pub fn quant_error(z: f32, near: f32, far: f32, bits: u32) -> f32 {
    (quantize_depth(z, near, far, bits) - z).abs()
}

/// 射线与轴对齐盒是否相交（slab 法），只认 `[tmin, tmax]` 区间内的交点。
pub fn ray_hits_box(o: Vec3, d: Vec3, bmin: Vec3, bmax: Vec3, tmin: f32, tmax: f32) -> bool {
    let mut t0 = tmin;
    let mut t1 = tmax;
    for axis in 0..3usize {
        let (orig, dir, lo, hi) = match axis {
            0 => (o.x, d.x, bmin.x, bmax.x),
            1 => (o.y, d.y, bmin.y, bmax.y),
            _ => (o.z, d.z, bmin.z, bmax.z),
        };
        if dir.abs() < 1e-9 {
            if orig < lo || orig > hi {
                return false;
            }
            continue;
        }
        let ta = (lo - orig) / dir;
        let tb = (hi - orig) / dir;
        let (a, b) = if ta < tb { (ta, tb) } else { (tb, ta) };
        t0 = t0.max(a);
        t1 = t1.min(b);
        if t0 > t1 {
            return false;
        }
    }
    true
}

/// 给一个方向配两个正交切向量（Nyquist 那一套），用于在光源圆盘上撒点。
pub fn tangent_basis(n: Vec3) -> (Vec3, Vec3) {
    let helper = if n.x.abs() < 0.9 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    };
    let t1 = n.cross(helper).normalize();
    let t2 = n.cross(t1).normalize();
    (t1, t2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quat_identity_is_identity() {
        let m = quat_to_mat3([1.0, 0.0, 0.0, 0.0]);
        assert!((m.r[0].x - 1.0).abs() < 1e-6);
        assert!((m.r[1].y - 1.0).abs() < 1e-6);
        assert!((m.r[2].z - 1.0).abs() < 1e-6);
    }

    #[test]
    fn sigma_is_symmetric_and_positive() {
        let s = sigma_from(Vec3::new(0.2, 0.1, 0.3), [0.7, 0.1, 0.5, 0.3]);
        assert!((s.r[0].y - s.r[1].x).abs() < 1e-5);
        assert!((s.r[0].z - s.r[2].x).abs() < 1e-5);
        let det = s.r[0].x * (s.r[1].y * s.r[2].z - s.r[1].z * s.r[2].y)
            - s.r[0].y * (s.r[1].x * s.r[2].z - s.r[1].z * s.r[2].x)
            + s.r[0].z * (s.r[1].x * s.r[2].y - s.r[1].y * s.r[2].x);
        assert!(det > 0.0);
    }

    #[test]
    fn eigenvalues_of_sigma_are_scale_squares() {
        let s = sigma_from(Vec3::new(0.3, 0.1, 0.2), [0.7, 0.1, 0.5, 0.3]);
        let e = sym_eigenvalues(&s);
        // Σ = R diag(s²) Rᵀ，特征值必须回到 s²（升序）
        for (got, want) in [(e.x, 0.01f32), (e.y, 0.04), (e.z, 0.09)] {
            assert!((got - want).abs() < 1e-5, "特征值 {got}，应为 {want}");
        }
    }

    #[test]
    fn eigenvalues_detect_degenerate_scale() {
        let s = sigma_from(Vec3::new(0.0, 0.2, 0.2), [1.0, 0.0, 0.0, 0.0]);
        let e = sym_eigenvalues(&s);
        assert!(e.x.abs() < 1e-6, "退化的 Σ 最小特征值应≈0，实际 {}", e.x);
        assert!(e.z > 0.03);
    }

    #[test]
    fn inverse_roundtrips_to_identity() {
        let m = sigma_from(Vec3::new(0.2, 0.1, 0.3), [0.7, 0.1, 0.5, 0.3]);
        let i = m.inverse().expect("奇异");
        let p = m.mul_mat(&i);
        for r in 0..3 {
            for c in 0..3 {
                let want = if r == c { 1.0 } else { 0.0 };
                assert!(
                    (p.r[r][c] - want).abs() < 1e-4,
                    "M·M⁻¹[{r}][{c}] = {}",
                    p.r[r][c]
                );
            }
        }
    }

    #[test]
    fn erf_matches_reference_points() {
        assert!((erf(0.0)).abs() < 1e-6);
        assert!((erf(1.0) - 0.842_700_8).abs() < 1e-4);
        assert!((erf(-1.0) + 0.842_700_8).abs() < 1e-4);
        assert!((erf(2.5) - 0.999_593).abs() < 1e-4);
        assert!((erf(3.0) - 1.0).abs() < 1e-4);
        assert!((erf(-3.0) + 1.0).abs() < 1e-4);
    }

    #[test]
    fn ndc_reverse_roundtrips() {
        for z in [0.1_f32, 1.0, 6.5, 100.0, 800.0] {
            let n = linear_to_ndc_rev(z, 0.05, 1000.0);
            let back = ndc_rev_to_linear(n, 0.05, 1000.0);
            assert!((back - z).abs() / z.max(1.0) < 1e-5, "z={z} back={back}");
        }
    }

    /// 深度缓冲量化误差按 z² 增长 —— 这条决定了"远景能不能用固定阈值"。
    #[test]
    fn depth_quantization_breaks_far_away() {
        let (near, far) = (0.05, 1000.0);
        let max_err = |lo: u32, hi: u32, bits: u32| {
            (lo..=hi)
                .map(|z| quant_error(z as f32, near, far, bits))
                .fold(0.0f32, f32::max)
        };

        // 量化是就近取整，单点误差会跳，所以看区间最大误差
        assert!(
            max_err(5, 100, 24) < 0.05,
            "24 位在 100 m 内最大误差 {:.4} m，不该超 5 cm",
            max_err(5, 100, 24)
        );
        assert!(
            max_err(300, 600, 24) > 0.05,
            "24 位在 300–600 m 最大误差只有 {:.4} m？",
            max_err(300, 600, 24)
        );
        assert!(
            max_err(50, 150, 16) > 0.5,
            "16 位在 100 m 量级最大误差只有 {:.3} m？",
            max_err(50, 150, 16)
        );
    }
}
