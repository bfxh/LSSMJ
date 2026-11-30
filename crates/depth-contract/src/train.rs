//! 第 59 格：训练的最小闭环 —— 用同一个 EWA 光栅器做**可微渲染**，Adam 拟合已知位姿的图。
//!
//! 这一格不碰 COLMAP：位姿和真值都是我们自己造的。它只回答一个问题：
//! **从随机初始化出发，我们自己这套渲染能不能把 PSNR 拉回来。**
//!
//! 训什么：
//!   · `pos`   3/splat（世界坐标，米）
//!   · `alpha` 1/splat（存 logit，渲染时 sigmoid）
//!   · `dc`    3/splat（l=0 颜色，c = 0.5 + dc·0.2821）
//! 不训：`scale` / `rot` / 高阶 SH —— 见 README 的局限。
//!
//! 反向传播是手写的，只走"屏幕中心偏移"这一支：
//!   ∂α/∂pos ≈ (−α/2)·∂e/∂pos，其中 e 里只保留 px,py 对 pos 的依赖，
//!   **忽略 conic 对 pos 的二阶依赖**。所以契约只对 dc 与 alpha 做有限差校验，
//!   pos 用"loss 是否下降"间接确认（并在 README 里写明这是近似）。
//!
//! 合成顺序是**近 → 远**（front-to-back），与 `splat::render_ewa` 的远→近画家算法数学等价：
//!   C = Σ_k c_k α_k T_k，T_k = Π_{j<k}(1−α_j)。

use crate::budget::Cloud;
use crate::math::Vec3;
use crate::splat::{Render, View};

const SIG: f32 = 0.282_094_8;

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

struct Geo {
    idx: usize,
    px: f32,
    py: f32,
    z: f32,
    conic: [f32; 3],
    rad: f32,
    alpha: f32,
    c: [f32; 3],
    /// ∂px/∂pos 与 ∂py/∂pos 在这个 draw 上是常数，先算好
    dpx: Vec3,
    dpy: Vec3,
    /// J Σ Jᵀ + dilate·I 的三个独立分量 (p, q, r) 与行列式 —— 协方差梯度要用
    jac: [[f32; 3]; 2],
    apqr: [f32; 3],
    det: f32,
}

struct Entry {
    pix: u32,
    alpha: f32,
    t: f32,
}

pub struct Train {
    pub cloud: Cloud,
    pub n: usize,
    /// θ = [pos 3n][alpha_logit n][dc 3n]
    pub theta: Vec<f32>,
    m: Vec<f32>,
    v: Vec<f32>,
    step_no: usize,
    pub lr_pos: f32,
    pub lr_alpha: f32,
    pub lr_dc: f32,
    pub lr_cov: f32,
    /// 把协方差（scale + rot 合起来）直接当参数训
    pub cov: bool,
    /// 诊断：有多少次 draw 撞上 λmin<0 的兜底（这条兜底会让梯度与前向不一致）
    pub lmin_hits: std::cell::Cell<usize>,
    pub last_l1: f32,
}

fn basis(v: &View) -> (Vec3, Vec3, Vec3, f32, f32, f32) {
    let f = v.fwd.normalize();
    let mut r = f.cross(v.up).normalize();
    if r.length() < 1e-3 {
        r = f.cross(Vec3::new(1.0, 0.0, 0.0)).normalize();
    }
    let u = r.cross(f);
    let fpy = 0.5 * v.h as f32 / (v.fov_y_deg.to_radians() * 0.5).tan();
    (r, u, f, fpy, v.w as f32 * 0.5, v.h as f32 * 0.5)
}

impl Train {
    pub fn new(cloud: Cloud) -> Self {
        let n = cloud.len();
        let mut theta = Vec::with_capacity(n * 7);
        for i in 0..n {
            theta.extend_from_slice(&cloud.pos[i]);
        }
        for i in 0..n {
            let a = cloud.alpha[i].clamp(1e-3, 1.0 - 1e-3);
            theta.push((a / (1.0 - a)).ln());
        }
        for i in 0..n {
            for ch in 0..3 {
                theta.push(cloud.sh[i][ch * 16] * SIG);
            }
        }
        Train {
            cloud,
            n,
            theta,
            m: vec![0.0; n * 7],
            v: vec![0.0; n * 7],
            step_no: 0,
            lr_pos: 0.02,
            lr_alpha: 0.05,
            lr_dc: 0.05,
            lr_cov: 0.002,
            cov: false,
            lmin_hits: std::cell::Cell::new(0),
            last_l1: 0.0,
        }
    }

    /// 协方差版本：θ 多 6n 个参数（Σ 的 6 个独立分量），scale/rot 不再固定。
    ///
    /// 为什么不直接训 scale(3)+rot(4)：那要做四元数→矩阵的 4×9 雅可比，
    /// 而"Σ 当参数"只多一条 2×2→3×3 的链，收尾时做一次特征分解就换回 (scale, rot)。
    /// 这也是 3DGS 里"自由形状"最省事的一种参数化。
    pub fn new_free_cov(cloud: Cloud) -> Self {
        let n = cloud.len();
        let mut theta = Vec::with_capacity(n * 13);
        for i in 0..n {
            theta.extend_from_slice(&cloud.pos[i]);
        }
        for i in 0..n {
            let a = cloud.alpha[i].clamp(1e-3, 1.0 - 1e-3);
            theta.push((a / (1.0 - a)).ln());
        }
        for i in 0..n {
            for ch in 0..3 {
                theta.push(cloud.sh[i][ch * 16] * SIG);
            }
        }
        for i in 0..n {
            // 第 60 格第二版参数化：Σ = L Lᵀ，L = diag(e^a)·(I + H)，
            // H = [[0,0,0],[h1,0,0],[h2,h3,0]]。半正定是构造出来的：
            // 不需要每步投影，也不会再触发 λmin<0 兜底 —— 梯度与前向永远同一条式子。
            let s = crate::splat::cov3_pub(&cloud, i);
            let (l, _sc) = chol_of(&s);
            theta.push(l[0][0].max(1e-4).ln());
            theta.push(l[1][1].max(1e-4).ln());
            theta.push(l[2][2].max(1e-4).ln());
            theta.push((l[1][0] / l[1][1].max(1e-4)).clamp(-4.0, 4.0));
            theta.push((l[2][0] / l[2][2].max(1e-4)).clamp(-4.0, 4.0));
            theta.push((l[2][1] / l[2][2].max(1e-4)).clamp(-4.0, 4.0));
        }
        Train {
            cloud,
            n,
            theta,
            m: vec![0.0; n * 13],
            v: vec![0.0; n * 13],
            step_no: 0,
            lr_pos: 0.02,
            lr_alpha: 0.05,
            lr_dc: 0.05,
            lr_cov: 0.002,
            cov: true,
            lmin_hits: std::cell::Cell::new(0),
            last_l1: 0.0,
        }
    }

    #[inline]
    fn cov6(&self, i: usize) -> [f32; 6] {
        let b = self.n * 7 + i * 6;
        [self.theta[b], self.theta[b + 1], self.theta[b + 2],
         self.theta[b + 3], self.theta[b + 4], self.theta[b + 5]]
    }

    /// [log s1, log s2, log s3, h1, h2, h3] → L = diag(s)·(I+H)
    /// 对角取对数，所以 Adam 的每步都是"相对步长"，不会像直接训 Σ 分量那样
    /// 在 0.02 的方差上以 1e-3 的绝对步长乱跳（3DGS 存 log-scale 就是为这个）。
    fn chol(&self, i: usize) -> ([[f32; 3]; 3], [f32; 3]) {
        let p = self.cov6(i);
        let s = [
            p[0].clamp(-9.2, 6.9).exp(),
            p[1].clamp(-9.2, 6.9).exp(),
            p[2].clamp(-9.2, 6.9).exp(),
        ];
        let l = [
            [s[0], 0.0, 0.0],
            [s[1] * p[3], s[1], 0.0],
            [s[2] * p[4], s[2] * p[5], s[2]],
        ];
        (l, s)
    }

    fn sigma_of(&self, i: usize) -> [[f32; 3]; 3] {
        let (l, _s) = self.chol(i);
        let mut m = [[0.0f32; 3]; 3];
        for a in 0..3 {
            for b in 0..3 {
                let mut acc = 0.0f32;
                for k in 0..3 {
                    acc += l[a][k] * l[b][k];
                }
                m[a][b] = acc;
            }
        }
        m
    }

    /// ∂L/∂Σ（每颗一个对称 3×3，按 6 分量存）→ ∂L/∂(log s1..3, h1..3)
    /// Σ = L Lᵀ ⇒ ∂L/∂L = 2 G L（G 对称，省掉另一半）；L_ii = s_i、L_10 = s1 h1 …
    fn cov_chain(&self, gsig: &[f32], grad: &mut [f32]) {
        for i in 0..self.n {
            let (l, sc) = self.chol(i);
            let b = i * 6;
            let gs = [
                [gsig[b], gsig[b + 1], gsig[b + 2]],
                [gsig[b + 1], gsig[b + 3], gsig[b + 4]],
                [gsig[b + 2], gsig[b + 4], gsig[b + 5]],
            ];
            let mut ga = [[0.0f32; 3]; 3];
            for a in 0..3 {
                for c in 0..3 {
                    let mut acc = 0.0f32;
                    for k in 0..3 {
                        acc += gs[a][k] * l[k][c];
                    }
                    ga[a][c] = 2.0 * acc;
                }
            }
            let cb = self.n * 7 + i * 6;
            grad[cb] += ga[0][0] * sc[0];
            grad[cb + 1] += ga[1][1] * sc[1] + ga[1][0] * l[1][0];
            grad[cb + 2] += ga[2][2] * sc[2] + ga[2][0] * l[2][0] + ga[2][1] * l[2][1];
            grad[cb + 3] += ga[1][0] * sc[1];
            grad[cb + 4] += ga[2][0] * sc[2];
            grad[cb + 5] += ga[2][1] * sc[2];
        }
    }

    /// 把 θ 写回 cloud（渲染 / 打包都读 cloud）
    pub fn sync(&mut self) {
        for i in 0..self.n {
            self.cloud.pos[i] = [self.theta[i * 3], self.theta[i * 3 + 1], self.theta[i * 3 + 2]];
            let base = self.n * 3;
            self.cloud.alpha[i] = sigmoid(self.theta[base + i]).clamp(1e-3, 1.0 - 1e-3);
            let db = self.n * 4;
            for ch in 0..3 {
                self.cloud.sh[i][ch * 16] = self.theta[db + i * 3 + ch] / SIG;
            }
            if self.cov {
                let m = self.sigma_of(i);
                let (sc, rt) = decompose(m);
                self.cloud.scale[i] = sc;
                self.cloud.rot[i] = rt;
            }
        }
    }

    fn geometry(&self, v: &View) -> Vec<Geo> {
        let (r, u, f, fpx, cx, cy) = basis(v);
        let fpy = fpx;
        let mut out = Vec::with_capacity(self.n);
        for i in 0..self.n {
            let p = Vec3::new(self.cloud.pos[i][0], self.cloud.pos[i][1], self.cloud.pos[i][2]);
            let d = p - v.eye;
            let (x, y, z) = (d.dot(r), d.dot(u), d.dot(f));
            if z < 0.15 {
                continue;
            }
            let px = cx + fpx * x / z;
            let py = cy - fpy * y / z;
            let jac: [[f32; 3]; 2] = [
                [fpx / z, 0.0, -fpx * x / (z * z)],
                [0.0, -fpy / z, fpy * y / (z * z)],
            ];
            let cap = 0.25 * ((v.w * v.w + v.h * v.h) as f32);
            // J 是"相机坐标 → 屏幕"的雅可比，世界 Σ 要先过相机基 B = [r,u,f]
            let bb = [[r.x, r.y, r.z], [u.x, u.y, u.z], [f.x, f.y, f.z]];
            let mut jb = [[0.0f32; 3]; 2];
            for pp in 0..2 {
                for aa in 0..3 {
                    jb[pp][aa] = jac[pp][0] * bb[0][aa] + jac[pp][1] * bb[1][aa] + jac[pp][2] * bb[2][aa];
                }
            }
            let (conic, rad, apqr, det) = if self.cov {
                let m = self.sigma_of(i);
                let s6 = [m[0][0], m[0][1], m[0][2], m[1][1], m[1][2], m[2][2]];
                let (c, ap, d, rr, neg) = conic_from_sigma(&s6, &jb, 0.3, cap);
                if neg {
                    self.lmin_hits.set(self.lmin_hits.get() + 1);
                }
                (c, rr, ap, d)
            } else {
                let (c, rr, _cp) = crate::splat::ewa_conic_pub(
                    &self.cloud,
                    i,
                    [r.x, r.y, r.z],
                    [u.x, u.y, u.z],
                    [f.x, f.y, f.z],
                    jac,
                    0.3,
                    cap,
                );
                // A' = C⁻¹（供协方差梯度复用；cov=false 时用不到，但算出来也就 6 次乘）
                let dc = c[0] * c[2] - c[1] * c[1];
                (c, rr, [c[2] / dc, -c[1] / dc, c[0] / dc], dc)
            };
            let rad = rad.min(cap.sqrt());
            if px < -rad || py < -rad || px > v.w as f32 + rad || py > v.h as f32 + rad {
                continue;
            }
            let c = [
                (0.5 + self.cloud.sh[i][0] * SIG).clamp(0.0, 1.0),
                (0.5 + self.cloud.sh[i][16] * SIG).clamp(0.0, 1.0),
                (0.5 + self.cloud.sh[i][32] * SIG).clamp(0.0, 1.0),
            ];
            let dpx = r * (fpx / z) - f * (fpx * x / (z * z));
            let dpy = u * (-fpy / z) + f * (fpy * y / (z * z));
            out.push(Geo {
                idx: i,
                px,
                py,
                z,
                conic,
                rad: rad.min(v.w as f32 * 0.5),
                alpha: self.cloud.alpha[i],
                c,
                dpx,
                dpy,
                jac: jb,
                apqr,
                det,
            });
        }
        out
    }

    /// 前向：返回图 + (entries, 每个 draw 的 entry 区间, draws)。
    /// 合成是画家算法（远先画、近盖上去），与 `render_ewa` 逐式相同 —— 这样
    /// 训练的目标函数和出图的函数才是同一个，否则优化器会在自己的模型里涨 PSNR、
    /// 真图却一样不动（第 59 格第一版正是如此：自报 29.86 dB，真图 15.90 dB）。
    fn forward(&self, v: &View) -> (Render, Vec<Entry>, Vec<(usize, usize)>, Vec<Geo>) {
        let mut draws = self.geometry(v);
        // 与 render_ewa 一样按 z 降序（远→近），同深度时的次序才一致
        draws.sort_by(|a, b| b.z.partial_cmp(&a.z).unwrap_or(std::cmp::Ordering::Equal));
        let mut rgb = vec![0.0f32; v.w * v.h * 3];
        let mut cov = vec![0.0f32; v.w * v.h];
        let mut entries: Vec<Entry> = Vec::new();
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(draws.len());
        let mut rad_sum = 0.0f64;
        let (mut mnx, mut mxx, mut mny, mut mxy) = (1e9f32, -1e9f32, 1e9f32, -1e9f32);
        for d in draws.iter() {
            let start = entries.len();
            rad_sum += d.rad as f64;
            mnx = mnx.min(d.px);
            mxx = mxx.max(d.px);
            mny = mny.min(d.py);
            mxy = mxy.max(d.py);
            let x0 = ((d.px - d.rad).floor() as isize).max(0);
            let x1 = ((d.px + d.rad).ceil() as isize).min(v.w as isize - 1);
            let y0 = ((d.py - d.rad).floor() as isize).max(0);
            let y1 = ((d.py + d.rad).ceil() as isize).min(v.h as isize - 1);
            if x1 >= x0 && y1 >= y0 {
                for yy in y0..=y1 {
                    let dy = yy as f32 - d.py;
                    for xx in x0..=x1 {
                        let dx = xx as f32 - d.px;
                        let e = d.conic[0] * dx * dx + 2.0 * d.conic[1] * dx * dy + d.conic[2] * dy * dy;
                        let a = d.alpha * (-0.5 * e).exp();
                        if a < 4e-3 {
                            continue;
                        }
                        let pix = (yy as usize) * v.w + (xx as usize);
                        entries.push(Entry { pix: pix as u32, alpha: a, t: 0.0 });
                        for ch in 0..3 {
                            rgb[pix * 3 + ch] = a * d.c[ch] + (1.0 - a) * rgb[pix * 3 + ch];
                        }
                        cov[pix] = a + (1.0 - a) * cov[pix];
                    }
                }
            }
            ranges.push((start, entries.len()));
        }
        let n = draws.len();
        let r = Render {
            rgb,
            cov,
            n,
            rad_mean: if n > 0 { (rad_sum / n as f64) as f32 } else { 0.0 },
            bbox: (mnx, mxx, mny, mxy),
        };
        (r, entries, ranges, draws)
    }

    /// 把 Σ 投影回半正定：λ 夹到 [1e-6, 1e6] 再拼回 Σ。
    /// 不做这一步，Adam 几十步就能把某些椭圆推成"负特征值"，前向的 λmin<0 兜底
    /// 会悄悄改掉 conic，而梯度并不知道 —— 两端脱钩，训练越训越糊。
    #[allow(dead_code)]
    fn project_cov(&mut self) {
        for i in 0..self.n {
            let s6 = self.cov6(i);
            // Sylvester 判据快速放行：三个 1×1、三个 2×2 与 3×3 主子式全非负就是半正定
            let m2a = s6[0] * s6[3] - s6[1] * s6[1];
            let m2b = s6[0] * s6[5] - s6[2] * s6[2];
            let m2c = s6[3] * s6[5] - s6[4] * s6[4];
            let det = s6[0] * (s6[3] * s6[5] - s6[4] * s6[4])
                - s6[1] * (s6[1] * s6[5] - s6[4] * s6[2])
                + s6[2] * (s6[1] * s6[4] - s6[3] * s6[2]);
            if s6[0] >= 0.0 && s6[3] >= 0.0 && s6[5] >= 0.0
                && m2a >= 0.0 && m2b >= 0.0 && m2c >= 0.0 && det >= 0.0
            {
                continue;
            }
            let (lam, v) = eig3(cov_mat(&s6));
            let mut m = [[0.0f32; 3]; 3];
            for k in 0..3 {
                let lk = lam[k].clamp(1e-6, 1e6);
                for a in 0..3 {
                    for b in 0..3 {
                        m[a][b] += lk * v[a][k] * v[b][k];
                    }
                }
            }
            let base = self.n * 7 + i * 6;
            self.theta[base] = m[0][0];
            self.theta[base + 1] = m[0][1];
            self.theta[base + 2] = m[0][2];
            self.theta[base + 3] = m[1][1];
            self.theta[base + 4] = m[1][2];
            self.theta[base + 5] = m[2][2];
        }
    }

    /// 诊断用：拿第 i 颗在这个视图里的 conic 与半径
    pub fn probe(&mut self, v: &View, i: usize) -> Option<([f32; 3], f32)> {
        self.sync();
        self.geometry(v).into_iter().find(|g| g.idx == i).map(|g| (g.conic, g.rad))
    }

    /// 只前向出一张图（不做梯度），给契约对比用
    pub fn render(&mut self, v: &View) -> Render {
        self.sync();
        self.forward(v).0
    }

    /// 一次训练步：前向 + 反向 + Adam。返回 L1。
    pub fn step(&mut self, v: &View, target: &Render) -> f32 {
        self.sync();
        let (img, mut entries, ranges, draws) = self.forward(v);
        let npix = v.w * v.h;
        let mut g = vec![0.0f32; npix * 3];
        let mut l1 = 0.0f32;
        for i in 0..npix {
            for ch in 0..3 {
                let d = img.rgb[i * 3 + ch] - target.rgb[i * 3 + ch];
                l1 += d.abs();
                g[i * 3 + ch] = if d > 0.0 {
                    1.0 / 3.0
                } else if d < 0.0 {
                    -1.0 / 3.0
                } else {
                    0.0
                };
            }
        }
        self.last_l1 = l1 / (npix * 3) as f32;

        let mut grad = vec![0.0f32; self.theta.len()];
        // 画家算法的权重 W_k = Π_{k 之后画的}(1−a)。第一遍从后往前攒出来，存进 en.t。
        let mut wprod = vec![1.0f32; npix];
        for ei in (0..entries.len()).rev() {
            let pix = entries[ei].pix as usize;
            let a = entries[ei].alpha;
            entries[ei].t = wprod[pix];
            wprod[pix] *= 1.0 - a;
        }
        // 第二遍从远往近，边算 ∂c/∂α 边把"更远那一侧已被衰减的项"累进 u。
        let mut u = vec![0.0f32; npix * 3];
        let mut gsig = vec![0.0f32; if self.cov { self.n * 6 } else { 0 }];
        for di in 0..draws.len() {
            let geo = &draws[di];
            let (s, e) = ranges[di];
            for ei in s..e {
                let en = &entries[ei];
                let pix = en.pix as usize;
                let t = en.t;
                let a = en.alpha;
                let db = self.n * 4 + geo.idx * 3;
                for ch in 0..3 {
                    grad[db + ch] += g[pix * 3 + ch] * a * t * SIG;
                }
                let mut da = 0.0f32;
                for ch in 0..3 {
                    da += g[pix * 3 + ch] * (geo.c[ch] * t - u[pix * 3 + ch] / (1.0 - a));
                }
                for ch in 0..3 {
                    u[pix * 3 + ch] += g[pix * 3 + ch] * geo.c[ch] * a * t;
                }
                // ∂a/∂logit = a·(1−σ_base)，不是 a·(1−a)（a 是像素处衰减后的 α）
                grad[self.n * 3 + geo.idx] += da * a * (1.0 - geo.alpha);
                let dd = ((pix % v.w) as f32 - geo.px, (pix / v.w) as f32 - geo.py);
                let kx = geo.conic[0] * dd.0 + geo.conic[1] * dd.1;
                let ky = geo.conic[1] * dd.0 + geo.conic[2] * dd.1;
                // d = 像素 − 投影中心，所以 ∂e/∂px = −2(conic·d)_x
                let de = (geo.dpx * kx + geo.dpy * ky) * -2.0;
                // a = α·exp(−e/2)，所以 ∂a/∂e = −a/2 —— 这里 must 用**像素处**的 a，
                // 用 base α 会在椭圆边缘过冲（第 59 格遗留的近似，第 60 格修掉）
                let dl_de = da * (-a * 0.5);
                grad[geo.idx * 3] += dl_de * de.x;
                grad[geo.idx * 3 + 1] += dl_de * de.y;
                grad[geo.idx * 3 + 2] += dl_de * de.z;
                if self.cov {
                    // e = C00 dx² + 2 C01 dx dy + C11 dy²，C = A'⁻¹；再走 C→A'→Σ
                    let (p, q, r) = (geo.apqr[0], geo.apqr[1], geo.apqr[2]);
                    let det = geo.det;
                    let d2 = det * det;
                    let dcd0 = dl_de * dd.0 * dd.0;
                    let dcd1 = dl_de * 2.0 * dd.0 * dd.1;
                    let dcd2 = dl_de * dd.1 * dd.1;
                    let gp = dcd0 * (-r * r / d2) + dcd1 * (q * r / d2) + dcd2 * (-q * q / d2);
                    let gq = dcd0 * (2.0 * q * r / d2)
                        + dcd1 * ((2.0 * q * q - det) / d2)
                        + dcd2 * (2.0 * p * q / d2);
                    let gr = dcd0 * (-q * q / d2) + dcd1 * (2.0 * q * q / d2) + dcd2 * (-p * p / d2);
                    let j0 = geo.jac[0];
                    let j1 = geo.jac[1];
                    let cb = geo.idx * 6;
                    gsig[cb] += gp * j0[0] * j0[0] + gq * j0[0] * j1[0] + gr * j1[0] * j1[0];
                    gsig[cb + 1] += 2.0 * (gp * j0[0] * j0[1]
                        + gr * j1[0] * j1[1])
                        + gq * (j0[0] * j1[1] + j0[1] * j1[0]);
                    gsig[cb + 2] += 2.0 * (gp * j0[0] * j0[2]
                        + gr * j1[0] * j1[2])
                        + gq * (j0[0] * j1[2] + j0[2] * j1[0]);
                    gsig[cb + 3] += gp * j0[1] * j0[1] + gq * j0[1] * j1[1] + gr * j1[1] * j1[1];
                    gsig[cb + 4] += 2.0 * (gp * j0[1] * j0[2]
                        + gr * j1[1] * j1[2])
                        + gq * (j0[1] * j1[2] + j0[2] * j1[1]);
                    gsig[cb + 5] += gp * j0[2] * j0[2] + gq * j0[2] * j1[2] + gr * j1[2] * j1[2];
                }
            }
        }

        if self.cov {
            self.cov_chain(&gsig, &mut grad);
        }
        self.step_no += 1;
        let t = self.step_no as f32;
        let b1 = 0.9f32;
        let b2 = 0.999f32;
        let eps = 1e-8f32;
        let cor1 = 1.0 - b1.powf(t);
        let cor2 = 1.0 - b2.powf(t);
        for j in 0..self.theta.len() {
            let gj = grad[j];
            self.m[j] = b1 * self.m[j] + (1.0 - b1) * gj;
            self.v[j] = b2 * self.v[j] + (1.0 - b2) * gj * gj;
            let mh = self.m[j] / cor1;
            let vh = self.v[j] / cor2;
            let lr = if j < self.n * 3 {
                self.lr_pos
            } else if j < self.n * 4 {
                self.lr_alpha
            } else if j < self.n * 7 {
                self.lr_dc
            } else {
                self.lr_cov
            };
            self.theta[j] -= lr * mh / (vh.sqrt() + eps);
        }
        if self.cov {
            // PSD 已由 L Lᵀ 构造保证，这里只夹住数值范围（防 exp 爆掉）
            for i in 0..self.n {
                let b = self.n * 7 + i * 6;
                for k in 0..3 {
                    self.theta[b + k] = self.theta[b + k].clamp(-9.2, 6.9);
                }
                for k in 3..6 {
                    self.theta[b + k] = self.theta[b + k].clamp(-4.0, 4.0);
                }
            }
        }
        l1 / (npix * 3) as f32
    }

    /// 只用梯度（不更新），给有限差校验用
    pub fn grad_only(&mut self, v: &View, target: &Render) -> Vec<f32> {
        self.sync();
        let (img, mut entries, ranges, draws) = self.forward(v);
        let npix = v.w * v.h;
        let mut g = vec![0.0f32; npix * 3];
        for i in 0..npix {
            for ch in 0..3 {
                let d = img.rgb[i * 3 + ch] - target.rgb[i * 3 + ch];
                g[i * 3 + ch] = if d > 0.0 {
                    1.0 / 3.0
                } else if d < 0.0 {
                    -1.0 / 3.0
                } else {
                    0.0
                };
            }
        }
        let mut grad = vec![0.0f32; self.theta.len()];
        // 画家算法的权重 W_k = Π_{k 之后画的}(1−a)。第一遍从后往前攒出来，存进 en.t。
        let mut wprod = vec![1.0f32; npix];
        for ei in (0..entries.len()).rev() {
            let pix = entries[ei].pix as usize;
            let a = entries[ei].alpha;
            entries[ei].t = wprod[pix];
            wprod[pix] *= 1.0 - a;
        }
        // 第二遍从远往近，边算 ∂c/∂α 边把"更远那一侧已被衰减的项"累进 u。
        let mut u = vec![0.0f32; npix * 3];
        let mut gsig = vec![0.0f32; if self.cov { self.n * 6 } else { 0 }];
        for di in 0..draws.len() {
            let geo = &draws[di];
            let (s, e) = ranges[di];
            for ei in s..e {
                let en = &entries[ei];
                let pix = en.pix as usize;
                let t = en.t;
                let a = en.alpha;
                let db = self.n * 4 + geo.idx * 3;
                for ch in 0..3 {
                    grad[db + ch] += g[pix * 3 + ch] * a * t * SIG;
                }
                let mut da = 0.0f32;
                for ch in 0..3 {
                    da += g[pix * 3 + ch] * (geo.c[ch] * t - u[pix * 3 + ch] / (1.0 - a));
                }
                for ch in 0..3 {
                    u[pix * 3 + ch] += g[pix * 3 + ch] * geo.c[ch] * a * t;
                }
                // ∂a/∂logit = a·(1−σ_base)，不是 a·(1−a)（a 是像素处衰减后的 α）
                grad[self.n * 3 + geo.idx] += da * a * (1.0 - geo.alpha);
                let dd = ((pix % v.w) as f32 - geo.px, (pix / v.w) as f32 - geo.py);
                let kx = geo.conic[0] * dd.0 + geo.conic[1] * dd.1;
                let ky = geo.conic[1] * dd.0 + geo.conic[2] * dd.1;
                // d = 像素 − 投影中心，所以 ∂e/∂px = −2(conic·d)_x
                let de = (geo.dpx * kx + geo.dpy * ky) * -2.0;
                // a = α·exp(−e/2)，所以 ∂a/∂e = −a/2 —— 这里 must 用**像素处**的 a，
                // 用 base α 会在椭圆边缘过冲（第 59 格遗留的近似，第 60 格修掉）
                let dl_de = da * (-a * 0.5);
                grad[geo.idx * 3] += dl_de * de.x;
                grad[geo.idx * 3 + 1] += dl_de * de.y;
                grad[geo.idx * 3 + 2] += dl_de * de.z;
                if self.cov {
                    // e = C00 dx² + 2 C01 dx dy + C11 dy²，C = A'⁻¹；再走 C→A'→Σ
                    let (p, q, r) = (geo.apqr[0], geo.apqr[1], geo.apqr[2]);
                    let det = geo.det;
                    let d2 = det * det;
                    let dcd0 = dl_de * dd.0 * dd.0;
                    let dcd1 = dl_de * 2.0 * dd.0 * dd.1;
                    let dcd2 = dl_de * dd.1 * dd.1;
                    let gp = dcd0 * (-r * r / d2) + dcd1 * (q * r / d2) + dcd2 * (-q * q / d2);
                    let gq = dcd0 * (2.0 * q * r / d2)
                        + dcd1 * ((2.0 * q * q - det) / d2)
                        + dcd2 * (2.0 * p * q / d2);
                    let gr = dcd0 * (-q * q / d2) + dcd1 * (2.0 * q * q / d2) + dcd2 * (-p * p / d2);
                    let j0 = geo.jac[0];
                    let j1 = geo.jac[1];
                    let cb = geo.idx * 6;
                    gsig[cb] += gp * j0[0] * j0[0] + gq * j0[0] * j1[0] + gr * j1[0] * j1[0];
                    gsig[cb + 1] += 2.0 * (gp * j0[0] * j0[1]
                        + gr * j1[0] * j1[1])
                        + gq * (j0[0] * j1[1] + j0[1] * j1[0]);
                    gsig[cb + 2] += 2.0 * (gp * j0[0] * j0[2]
                        + gr * j1[0] * j1[2])
                        + gq * (j0[0] * j1[2] + j0[2] * j1[0]);
                    gsig[cb + 3] += gp * j0[1] * j0[1] + gq * j0[1] * j1[1] + gr * j1[1] * j1[1];
                    gsig[cb + 4] += 2.0 * (gp * j0[1] * j0[2]
                        + gr * j1[1] * j1[2])
                        + gq * (j0[1] * j1[2] + j0[2] * j1[1]);
                    gsig[cb + 5] += gp * j0[2] * j0[2] + gq * j0[2] * j1[2] + gr * j1[2] * j1[2];
                }
            }
        }
        if self.cov {
            self.cov_chain(&gsig, &mut grad);
        }
        grad
    }

    /// 每颗的位置梯度（取三分量最大绝对值），densify 的判据。
    /// 走 `grad_only`，所以不改任何状态。
    pub fn pos_grads(&mut self, v: &View, target: &Render) -> Vec<f32> {
        let g = self.grad_only(v, target);
        let mut out = vec![0.0f32; self.n];
        for i in 0..self.n {
            let a = g[i * 3].abs();
            let b = g[i * 3 + 1].abs();
            let c = g[i * 3 + 2].abs();
            out[i] = a.max(b).max(c);
        }
        out
    }

    /// 损失（只前向，不更新）
    pub fn loss(&mut self, v: &View, target: &Render) -> f32 {
        let r = self.render(v);
        let mut l1 = 0.0f32;
        for i in 0..r.rgb.len() {
            l1 += (r.rgb[i] - target.rgb[i]).abs();
        }
        l1 / r.rgb.len() as f32
    }
}

// ───────────────────────── 协方差参数化用的小工具 ─────────────────────────

/// Σ 的二次型 aᵀ Σ b（s = [xx, xy, xz, yy, yz, zz]）
#[inline]
fn quad(s: &[f32; 6], a: &[f32; 3], b: &[f32; 3]) -> f32 {
    s[0] * a[0] * b[0]
        + s[1] * (a[0] * b[1] + a[1] * b[0])
        + s[2] * (a[0] * b[2] + a[2] * b[0])
        + s[3] * a[1] * b[1]
        + s[4] * (a[1] * b[2] + a[2] * b[1])
        + s[5] * a[2] * b[2]
}

/// 从 Σ 的 6 个分量算 A' = J Σ Jᵀ + dilate·I，再复刻 `splat::ewa_conic` 的三道兜底
/// （λmax 撞 cap 就整体缩放、λmin<0 就加对角），返回 conic、A' 三分量、det、3σ 半径。
fn conic_from_sigma(
    s: &[f32; 6],
    j: &[[f32; 3]; 2],
    dilate: f32,
    cap: f32,
) -> ([f32; 3], [f32; 3], f32, f32, bool) {
    let mut p = quad(s, &j[0], &j[0]) + dilate;
    let mut q = quad(s, &j[0], &j[1]);
    let mut r = quad(s, &j[1], &j[1]) + dilate;
    let m = 0.5 * (p + r);
    let dd = (0.25 * (p - r) * (p - r) + q * q).max(0.0).sqrt();
    let l1 = m + dd;
    let l2 = m - dd;
    if l1 > cap {
        let k = cap / l1;
        p *= k;
        q *= k;
        r *= k;
    }
    let neg = l2 < 0.0;
    if neg {
        p += -l2 + 1e-4;
        r += -l2 + 1e-4;
    }
    let det = (p * r - q * q).max(1e-9);
    let l1c = 0.5 * (p + r) + (0.25 * (p - r) * (p - r) + q * q).max(0.0).sqrt();
    ([r / det, -q / det, p / det], [p, q, r], det, 3.0 * l1c.max(0.0).sqrt(), neg)
}

/// 把 `sel` 里的每颗拆成两颗：位置沿屏幕切向偏 ±0.30·s（第三轴 ±0.4 mm 保持深度序唯一），
/// scale 各取 0.7×（Σ 的质量一半，两条加起来 < 原一颗，靠后续训练补回）。
pub fn split_selected(c: &Cloud, sel: &[usize]) -> Cloud {
    let mut out = Cloud {
        pos: Vec::with_capacity(c.len() + sel.len()),
        scale: Vec::with_capacity(c.len() + sel.len()),
        rot: Vec::with_capacity(c.len() + sel.len()),
        alpha: Vec::with_capacity(c.len() + sel.len()),
        sh: Vec::with_capacity(c.len() + sel.len()),
        sh_deg: c.sh_deg,
    };
    let mut mark = vec![false; c.len()];
    for &i in sel {
        mark[i] = true;
    }
    for i in 0..c.len() {
        if !mark[i] {
            out.pos.push(c.pos[i]);
            out.scale.push(c.scale[i]);
            out.rot.push(c.rot[i]);
            out.alpha.push(c.alpha[i]);
            out.sh.push(c.sh[i]);
            continue;
        }
        let s = c.scale[i];
        let ax = if i % 2 == 0 { [1.0f32, 0.0, 0.0] } else { [0.0f32, 1.0, 0.0] };
        for k in 0..2 {
            let sg = if k == 0 { 1.0f32 } else { -1.0 };
            out.pos.push([
                c.pos[i][0] + sg * 0.30 * s[0] * ax[0],
                c.pos[i][1] + sg * 0.30 * s[1] * ax[1],
                c.pos[i][2] + sg * 0.0004,
            ]);
            out.scale.push([s[0] * 0.7, s[1] * 0.7, s[2] * 0.7]);
            out.rot.push(c.rot[i]);
            out.alpha.push(c.alpha[i]);
            out.sh.push(c.sh[i]);
        }
    }
    out
}

/// 按不透明度剪枝（α < a_min 的丢掉）；返回新点云。
pub fn prune_alpha(c: &Cloud, a_min: f32) -> Cloud {
    let mut out = Cloud {
        pos: Vec::new(),
        scale: Vec::new(),
        rot: Vec::new(),
        alpha: Vec::new(),
        sh: Vec::new(),
        sh_deg: c.sh_deg,
    };
    for i in 0..c.len() {
        if c.alpha[i] < a_min {
            continue;
        }
        out.pos.push(c.pos[i]);
        out.scale.push(c.scale[i]);
        out.rot.push(c.rot[i]);
        out.alpha.push(c.alpha[i]);
        out.sh.push(c.sh[i]);
    }
    out
}

/// 下三角 Cholesky（Σ 必须半正定；初始化时把对角下限抬到 1e-4，避免除零）
fn chol_of(m: &[[f32; 3]; 3]) -> ([[f32; 3]; 3], [f32; 3]) {
    let mut l = [[0.0f32; 3]; 3];
    l[0][0] = m[0][0].max(1e-8).sqrt();
    l[1][0] = m[1][0] / l[0][0];
    l[2][0] = m[2][0] / l[0][0];
    l[1][1] = (m[1][1] - l[1][0] * l[1][0]).max(1e-8).sqrt();
    l[2][1] = (m[2][1] - l[2][0] * l[1][0]) / l[1][1];
    l[2][2] = (m[2][2] - l[2][0] * l[2][0] - l[2][1] * l[2][1]).max(1e-8).sqrt();
    let s = [l[0][0], l[1][1], l[2][2]];
    (l, s)
}

fn cov_mat(s: &[f32; 6]) -> [[f32; 3]; 3] {
    [[s[0], s[1], s[2]], [s[1], s[3], s[4]], [s[2], s[4], s[5]]]
}

/// 对称 3×3 的特征分解（循环 Jacobi），返回升序 λ 与按列排的特征向量
fn eig3(mut a: [[f32; 3]; 3]) -> ([f32; 3], [[f32; 3]; 3]) {
    let mut v = [[0.0f32; 3]; 3];
    for i in 0..3 {
        v[i][i] = 1.0;
    }
    for _ in 0..12 {
        for p in 0..3 {
            for q in (p + 1)..3 {
                let apq = a[p][q];
                if apq.abs() < 1e-12 {
                    continue;
                }
                let th = (a[q][q] - a[p][p]) / (2.0 * apq);
                let tt = th.signum() / (th.abs() + (th * th + 1.0).sqrt());
                let c = 1.0 / (tt * tt + 1.0).sqrt();
                let s = tt * c;
                for k in 0..3 {
                    let akp = a[k][p];
                    let akq = a[k][q];
                    a[k][p] = c * akp - s * akq;
                    a[k][q] = s * akp + c * akq;
                }
                for k in 0..3 {
                    let apk = a[p][k];
                    let aqk = a[q][k];
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for k in 0..3 {
                    let vkp = v[k][p];
                    let vkq = v[k][q];
                    v[k][p] = c * vkp - s * vkq;
                    v[k][q] = s * vkp + c * vkq;
                }
            }
        }
    }
    ([a[0][0], a[1][1], a[2][2]], v)
}

/// 3×3 矩阵 → 四元数（走最大对角元那一支，避免开根时数值塌陷）
fn quat_from_mat(r: [[f32; 3]; 3]) -> [f32; 4] {
    let tr = r[0][0] + r[1][1] + r[2][2];
    let mut q = [0.0f32; 4];
    if tr > r[0][0] && tr > r[1][1] && tr > r[2][2] {
        let w = 0.5 * (1.0 + tr).max(0.0).sqrt();
        q = [
            (r[2][1] - r[1][2]) / (4.0 * w),
            (r[0][2] - r[2][0]) / (4.0 * w),
            (r[1][0] - r[0][1]) / (4.0 * w),
            w,
        ];
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let x = 0.5 * (1.0 + r[0][0] - r[1][1] - r[2][2]).max(0.0).sqrt();
        q = [
            x,
            (r[0][1] + r[1][0]) / (4.0 * x),
            (r[0][2] + r[2][0]) / (4.0 * x),
            (r[2][1] - r[1][2]) / (4.0 * x),
        ];
    } else if r[1][1] > r[2][2] {
        let y = 0.5 * (1.0 + r[1][1] - r[0][0] - r[2][2]).max(0.0).sqrt();
        q = [
            (r[0][1] + r[1][0]) / (4.0 * y),
            y,
            (r[1][2] + r[2][1]) / (4.0 * y),
            (r[0][2] - r[2][0]) / (4.0 * y),
        ];
    } else {
        let z = 0.5 * (1.0 + r[2][2] - r[0][0] - r[1][1]).max(0.0).sqrt();
        q = [
            (r[0][2] + r[2][0]) / (4.0 * z),
            (r[1][2] + r[2][1]) / (4.0 * z),
            z,
            (r[1][0] - r[0][1]) / (4.0 * z),
        ];
    }
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-12 {
        for k in 0..4 {
            q[k] /= l;
        }
    } else {
        q = [0.0, 0.0, 0.0, 1.0];
    }
    if q[3] < 0.0 {
        for k in 0..4 {
            q[k] = -q[k];
        }
    }
    q
}

/// Σ → (scale, rot)。λ 升序取反成降序；det<0 时翻一列（Σ 不变）
fn decompose(m: [[f32; 3]; 3]) -> ([f32; 3], [f32; 4]) {
    let (lam, mut v) = eig3(m);
    // 降序
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|a, b| lam[*b].partial_cmp(&lam[*a]).unwrap_or(std::cmp::Ordering::Equal));
    let mut l2 = [0.0f32; 3];
    let mut vv = [[0.0f32; 3]; 3];
    for (k, i) in idx.iter().enumerate() {
        l2[k] = lam[*i];
        for r in 0..3 {
            vv[r][k] = v[r][*i];
        }
    }
    let det = vv[0][0] * (vv[1][1] * vv[2][2] - vv[1][2] * vv[2][1])
        - vv[0][1] * (vv[1][0] * vv[2][2] - vv[1][2] * vv[2][0])
        + vv[0][2] * (vv[1][0] * vv[2][1] - vv[1][1] * vv[2][0]);
    if det < 0.0 {
        for r in 0..3 {
            vv[r][0] = -vv[r][0];
        }
    }
    v = vv;
    let scale = [l2[0].max(1e-8).sqrt(), l2[1].max(1e-8).sqrt(), l2[2].max(1e-8).sqrt()];
    let _ = v;
    (scale, quat_from_mat(vv))
}
