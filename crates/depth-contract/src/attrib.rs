//! 归因：在渲染循环里顺手记一份逐像素 top-k 分解。
//!
//! 物理恒等式：`C_p = Σ_k T_k · α_k · c_k`，所以 `∂C_p/∂c_k = T_k · α_k`。
//! 只要一颗高斯对某个像素的梯度非零，它就在这个像素里有份额 —— 这条不需要训练，
//! 直接从渲染公式里掉出来。差的只是把 `(gid, α, T)` 在循环里存下来，别丢。
//!
//! 这里刻意**不另起一遍**：探针看到的分解和实际出图是同一次循环。
//! 另起一遍就会出现"调试器看到的和渲染的不是同一次"，那种偏差会吃掉所有信任。

use crate::math::{erf, sigma_from, sym_eigenvalues, Vec3};
use crate::render::{project_splats, raster_mesh, render, Img, Mode};
use crate::scene::{Camera, Scene};
use crate::ws::{self, channel_names, Gid, InvariantRow, Provenance, WeightSet, WGauss};
use std::time::Instant;

pub const K: usize = 8;
const SQRT2: f32 = std::f32::consts::SQRT_2;

#[derive(Clone, Copy, Debug, Default)]
pub struct SplatStats {
    pub cover_px: u32,
    pub sum_share: f32,
    pub max_share: f32,
    /// 屏幕包围盒 [x0, y0, x1, y1]，空为 [w, h, 0, 0]
    pub bbox: [u32; 4],
}

pub struct Decomp {
    pub w: usize,
    pub h: usize,
    /// 每像素 top-k 的 gid / alpha / T_k / share
    pub gid: Vec<[u32; K]>,
    pub alpha: Vec<[f32; K]>,
    pub tran: Vec<[f32; K]>,
    pub share: Vec<[f32; K]>,
    pub count: Vec<u8>,
    /// 前 k 之外的剩余份额（不能丢，否则归因不完备）
    pub rest: Vec<f32>,
    pub entropy: Vec<f32>,
    pub top1: Vec<f32>,
    pub top1_gid: Vec<u32>,
    pub absorbed: Vec<f32>,
    pub final_t: Vec<f32>,
    /// mesh 线性深度（用于把像素反投到世界，做 mask）
    pub depth: Vec<f32>,
    pub img: Img,
    pub stats: Vec<SplatStats>,
    /// 投影后的长短轴比（屏幕空间）
    pub elong: Vec<f32>,
    pub screen_area: Vec<f32>,
    pub ms: f64,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub gid: u32,
    pub alpha: f32,
    pub tran: f32,
    pub share: f32,
}

#[derive(Clone, Debug)]
pub struct PixelProbe {
    pub x: usize,
    pub y: usize,
    pub entries: Vec<Entry>,
    pub rest: f32,
    pub entropy: f32,
    pub absorbed: f32,
    pub final_t: f32,
    pub depth: f32,
}

impl Decomp {
    pub fn pixel(&self, x: usize, y: usize) -> PixelProbe {
        let i = y * self.w + x;
        let n = self.count[i] as usize;
        let entries = (0..n)
            .map(|j| Entry {
                gid: self.gid[i][j],
                alpha: self.alpha[i][j],
                tran: self.tran[i][j],
                share: self.share[i][j],
            })
            .collect();
        PixelProbe {
            x,
            y,
            entries,
            rest: self.rest[i],
            entropy: self.entropy[i],
            absorbed: self.absorbed[i],
            final_t: self.final_t[i],
            depth: self.depth[i],
        }
    }

    /// 份额熵最高的像素 —— "一堆高斯在合力糊这一个像素"的直接信号。
    pub fn max_entropy_pixel(&self) -> (usize, usize) {
        let mut best = (0usize, 0usize, f32::NEG_INFINITY);
        for y in 0..self.h {
            for x in 0..self.w {
                let i = y * self.w + x;
                if self.count[i] >= 2 && self.entropy[i] > best.2 {
                    best = (x, y, self.entropy[i]);
                }
            }
        }
        (best.0, best.1)
    }
}

#[inline]
fn insert_k(
    gids: &mut [u32; K],
    alpha: &mut [f32; K],
    tran: &mut [f32; K],
    share: &mut [f32; K],
    count: &mut u8,
    gid: u32,
    a: f32,
    t: f32,
    s: f32,
) {
    let n = *count as usize;
    let pos = if n < K {
        share[..n].iter().position(|v| *v < s).unwrap_or(n)
    } else {
        if s <= share[K - 1] {
            return;
        }
        // 满 8 个时也要找位置，不能直接塞到末尾 —— 否则 top-k 不是按 share 排序的
        share[..K].iter().position(|v| *v < s).unwrap_or(K - 1)
    };
    let last = if n < K { n } else { K - 1 };
    for j in (pos..last).rev() {
        gids[j + 1] = gids[j];
        alpha[j + 1] = alpha[j];
        tran[j + 1] = tran[j];
        share[j + 1] = share[j];
    }
    gids[pos] = gid;
    alpha[pos] = a;
    tran[pos] = t;
    share[pos] = s;
    if n < K {
        *count += 1;
    }
}

/// 一次渲染 + 逐像素分解。相机、mesh、权重集三者必须和出图时完全一致。
pub fn decomp(ws: &WeightSet, mesh: &Scene, cam: &Camera, _lambda: f32) -> Decomp {
    // λ 不参与：clip 的 CDF 没有阈值。参数保留是为了和 render.rs 的调用点同名。
    let t0 = Instant::now();
    let (w, h) = (cam.w, cam.h);
    let (depth, mesh_color) = raster_mesh(mesh, cam);
    let scene = ws.to_scene(mesh);
    let mut proj = project_splats(&scene, cam);
    // 归因要 front-to-back：T_k 是"前面那堆"的透射率
    proj.sort_by(|a, b| {
        a.z_center
            .partial_cmp(&b.z_center)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let f = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let n = scene.splats.len();

    let mut dgid = vec![[u32::MAX; K]; w * h];
    let mut dalpha = vec![[0.0f32; K]; w * h];
    let mut dtran = vec![[0.0f32; K]; w * h];
    let mut dshare = vec![[0.0f32; K]; w * h];
    let mut count = vec![0u8; w * h];
    let mut rest = vec![0.0f32; w * h];
    let mut entropy = vec![0.0f32; w * h];
    let mut top1 = vec![0.0f32; w * h];
    let mut top1_gid = vec![u32::MAX; w * h];
    let mut absorbed = vec![0.0f32; w * h];
    let mut final_t = vec![1.0f32; w * h];
    let mut acc = vec![Vec3::default(); w * h];
    let mut stats = vec![SplatStats { bbox: [w as u32, h as u32, 0, 0], ..Default::default() }; n];
    let mut elong = vec![1.0f32; n];
    let mut screen_area = vec![0.0f32; n];

    for p in &proj {
        let s = &scene.splats[p.idx];
        let g = &ws.gs[p.idx];
        elong[p.idx] = (p.l1 / p.l2.max(1e-6)).sqrt();
        screen_area[p.idx] = std::f32::consts::PI * (p.l1 * p.l2).sqrt();

        let x0 = (p.sx - p.radius).floor().max(0.0) as usize;
        let x1 = (p.sx + p.radius).ceil().min(w as f32 - 1.0) as usize;
        let y0 = (p.sy - p.radius).floor().max(0.0) as usize;
        let y1 = (p.sy + p.radius).ceil().min(h as f32 - 1.0) as usize;
        if x1 < x0 || y1 < y0 {
            continue;
        }
        let inv_mu = p.inv.mul_vec(p.mu);

        for y in y0..=y1 {
            for x in x0..=x1 {
                let sxp = x as f32 + 0.5;
                let syp = y as f32 + 0.5;
                let dx = sxp - p.sx;
                let dy = syp - p.sy;
                let u = p.cos_t * dx + p.sin_t * dy;
                let v = -p.sin_t * dx + p.cos_t * dy;
                let q = (u * u) / p.l1 + (v * v) / p.l2;
                if q > 9.0 {
                    continue;
                }
                let wt = (-0.5 * q).exp();
                if wt <= 0.01 {
                    continue;
                }

                let i = y * w + x;
                let z_mesh = depth[i];
                let d = Vec3::new((sxp - cx) / f, -(syp - cy) / f, 1.0).normalize();
                let inv_d = p.inv.mul_vec(d);
                let denom = d.dot(inv_d);
                if denom <= 1e-9 {
                    continue;
                }
                let t = d.dot(inv_mu) / denom;
                if t <= 0.0 {
                    continue;
                }
                let sigma_t = (1.0 / denom).sqrt();
                let frac = if !z_mesh.is_finite() {
                    1.0
                } else {
                    let t_mesh = z_mesh / d.z;
                    0.5 * (1.0 + erf((t_mesh - t) / (sigma_t * SQRT2)))
                };
                let alpha2d = (s.opacity * wt).clamp(0.0, 1.0);
                let drawn = alpha2d * frac;
                if drawn <= 0.002 {
                    continue;
                }

                let tr = final_t[i];
                let sh = tr * drawn;
                acc[i] = acc[i] + s.color * sh;
                final_t[i] = tr * (1.0 - drawn);
                absorbed[i] += sh;

                insert_k(
                    &mut dgid[i],
                    &mut dalpha[i],
                    &mut dtran[i],
                    &mut dshare[i],
                    &mut count[i],
                    g.gid.0,
                    drawn,
                    tr,
                    sh,
                );

                let st = &mut stats[p.idx];
                st.cover_px += 1;
                st.sum_share += sh;
                st.max_share = st.max_share.max(sh);
                st.bbox[0] = st.bbox[0].min(x as u32);
                st.bbox[1] = st.bbox[1].min(y as u32);
                st.bbox[2] = st.bbox[2].max(x as u32);
                st.bbox[3] = st.bbox[3].max(y as u32);
            }
        }
    }

    let mut rgb = Vec::with_capacity(w * h * 3);
    for i in 0..w * h {
        let c = acc[i] + mesh_color[i] * final_t[i];
        rgb.push(to_u8(c.x));
        rgb.push(to_u8(c.y));
        rgb.push(to_u8(c.z));

        let n_top = count[i] as usize;
        let sum: f32 = dshare[i][..n_top].iter().sum();
        rest[i] = (absorbed[i] - sum).max(0.0);
        top1[i] = if n_top > 0 { dshare[i][0] } else { 0.0 };
        top1_gid[i] = dgid[i][0];

        let mut hh = 0.0f32;
        for j in 0..n_top {
            let p = dshare[i][j];
            if p > 0.0 {
                hh -= p * p.ln();
            }
        }
        if rest[i] > 1e-6 {
            hh -= rest[i] * rest[i].ln();
        }
        entropy[i] = hh;
    }

    Decomp {
        w,
        h,
        gid: dgid,
        alpha: dalpha,
        tran: dtran,
        share: dshare,
        count,
        rest,
        entropy,
        top1,
        top1_gid,
        absorbed,
        final_t,
        depth,
        img: Img { w, h, rgb },
        stats,
        elong,
        screen_area,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// 探针自己的出图 vs 生产路径（`render.rs` 的 clip）。
/// 只要这两个不一致，"调试器看到的"就不算数。返回 (最大通道差, 平均绝对差)。
pub fn compare_with_clip(d: &Decomp, ws: &WeightSet, mesh: &Scene, cam: &Camera, lambda: f32) -> (u8, f32) {
    let scene = ws.to_scene(mesh);
    let r = render(&scene, cam, Mode::Clip, lambda);
    let mut maxd = 0u8;
    let mut sum = 0f64;
    for (a, b) in d.img.rgb.iter().zip(r.img.rgb.iter()) {
        let v = (*a as i16 - *b as i16).unsigned_abs() as u8;
        maxd = maxd.max(v);
        sum += v as f64;
    }
    (maxd, (sum / d.img.rgb.len().max(1) as f64) as f32)
}

// ---------------------------------------------------------------- 解释

#[derive(Clone, Debug)]
pub struct Explain {
    pub gid: u32,
    pub prov: Provenance,
    pub lineage: Vec<(Gid, ws::Event, u32)>,
    pub scale: Vec3,
    pub cond: f32,
    pub opacity: f32,
    pub sh_ratio: [f32; 3],
    pub dc: Vec3,
    pub label: Option<String>,
    pub cover_px: u32,
    pub sum_share: f32,
    pub max_share: f32,
    pub bbox: [u32; 4],
    pub top_px: Vec<(usize, usize, f32)>,
}

pub fn explain(ws: &WeightSet, d: &Decomp, gid: Gid) -> Option<Explain> {
    let idx = ws.find(gid)?;
    let g = &ws.gs[idx];
    let sigma = sigma_from(g.scale, g.rot);
    let eig = sym_eigenvalues(&sigma);
    let cond = if eig.x > 0.0 { eig.z / eig.x } else { f32::INFINITY };
    let dc_e = g.dc.dot(g.dc);
    let mut sh_ratio = [0.0f32; 3];
    for (k, (lo, hi)) in [(0usize, 9usize), (9, 24), (24, 45)].into_iter().enumerate() {
        let e: f32 = g.rest[lo..hi].iter().map(|v| v * v).sum();
        sh_ratio[k] = if dc_e > 1e-12 { e / dc_e } else { e };
    }

    let st = d.stats[idx];
    let mut top: Vec<(usize, usize, f32)> = Vec::new();
    for y in 0..d.h {
        for x in 0..d.w {
            let i = y * d.w + x;
            for j in 0..d.count[i] as usize {
                if d.gid[i][j] == gid.0 {
                    top.push((x, y, d.share[i][j]));
                }
            }
        }
    }
    top.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    top.truncate(5);

    Some(Explain {
        gid: gid.0,
        prov: g.prov,
        lineage: ws.lineage(gid),
        scale: g.scale,
        cond,
        opacity: g.opacity,
        sh_ratio,
        dc: g.dc,
        label: g.label.map(|l| ws.labels.get(l as usize).cloned().unwrap_or_default()),
        cover_px: st.cover_px,
        sum_share: st.sum_share,
        max_share: st.max_share,
        bbox: st.bbox,
        top_px: top,
    })
}

// ---------------------------------------------------------------- 通道探针

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Channel {
    Pos,
    Scale,
    Opacity,
    ShDc,
}

impl Channel {
    pub fn all() -> [Channel; 4] {
        [Channel::Pos, Channel::Scale, Channel::Opacity, Channel::ShDc]
    }
    pub fn label(self) -> &'static str {
        match self {
            Channel::Pos => "mu+1cm",
            Channel::Scale => "s*1.05",
            Channel::Opacity => "opacity-10%",
            Channel::ShDc => "SH_DC+0.02",
        }
    }
    pub fn delta(self) -> f32 {
        match self {
            Channel::Pos => 0.01,
            Channel::Scale => 0.05,
            Channel::Opacity => -0.10,
            Channel::ShDc => 0.02,
        }
    }
    pub fn apply(self, g: &mut WGauss, delta: f32) {
        match self {
            Channel::Pos => g.pos.x += delta,
            Channel::Scale => g.scale = g.scale * (1.0 + delta),
            Channel::Opacity => g.opacity = (g.opacity * (1.0 + delta)).clamp(0.0, 1.0),
            Channel::ShDc => g.dc = g.dc + Vec3::new(delta, delta, delta),
        }
    }
}

pub fn perturb(ws: &WeightSet, gid: Gid, ch: Channel, delta: f32) -> Option<WeightSet> {
    let mut out = ws.clone();
    let i = out.find(gid)?;
    ch.apply(&mut out.gs[i], delta);
    Some(out)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DiffMetrics {
    /// 全图平均绝对差（0..255）
    pub dl1: f32,
    /// 仅在被改到的像素上求平均绝对差 —— 单颗高斯改动很小，全图平均会把它稀释到看不见
    pub local_l1: f32,
    pub dmax: u8,
    /// 单通道差 > 0 的像素数（单颗编辑是确定性的，任何 1/255 变化都算真改动）
    pub changed: usize,
    /// 改动落在该颗自己的屏幕包围盒（外扩 pad）内的像素数
    pub inside: usize,
    pub outside: usize,
}

pub fn diff_metrics(base: &Img, after: &Img, bbox: [u32; 4], pad: u32) -> DiffMetrics {
    let mut m = DiffMetrics::default();
    let mut sum = 0f64;
    let mut local_sum = 0f64;
    let valid = bbox[2] >= bbox[0] && bbox[3] >= bbox[1];
    for i in 0..base.rgb.len() / 3 {
        let x = (i % base.w) as u32;
        let y = (i / base.w) as u32;
        let mut any = false;
        for c in 0..3 {
            let a = base.rgb[i * 3 + c] as i16;
            let b = after.rgb[i * 3 + c] as i16;
            let d = (a - b).unsigned_abs() as u8;
            m.dmax = m.dmax.max(d);
            sum += d as f64;
            if d > 0 {
                any = true;
                local_sum += d as f64;
            }
        }
        if any {
            m.changed += 1;
            let inside = valid
                && x + pad >= bbox[0]
                && x <= bbox[2] + pad
                && y + pad >= bbox[1]
                && y <= bbox[3] + pad;
            if inside {
                m.inside += 1;
            } else {
                m.outside += 1;
            }
        }
    }
    m.dl1 = (sum / (base.rgb.len().max(1) as f64 / 3.0)) as f32;
    m.local_l1 = (local_sum / (m.changed.max(1) as f64 * 3.0)) as f32;
    m
}

// ---------------------------------------------------------------- 渲染层不变量

pub fn render_invariants(ws: &WeightSet, mesh: &Scene, cam: &Camera, lambda: f32) -> Vec<InvariantRow> {
    let scene = ws.to_scene(mesh);
    let a = render(&scene, cam, Mode::Clip, lambda);
    let b = render(&scene, cam, Mode::Clip, lambda);
    let det_ok = a.img.rgb == b.img.rgb;

    let mut shuffled = ws.to_scene(mesh);
    shuffled.splats.reverse();
    let c = render(&shuffled, cam, Mode::Clip, lambda);
    let mut maxd = 0u8;
    let mut sum = 0f64;
    for (x, y) in a.img.rgb.iter().zip(c.img.rgb.iter()) {
        let d = (*x as i16 - *y as i16).unsigned_abs() as u8;
        maxd = maxd.max(d);
        sum += d as f64;
    }
    let mean = (sum / a.img.rgb.len().max(1) as f64) as f32;

    vec![
        InvariantRow {
            name: "确定性".into(),
            ok: det_ok,
            value: if det_ok {
                "同参数两次渲染逐位一致".into()
            } else {
                "两次渲染不一致".into()
            },
            limit: "逐位一致".into(),
        },
        InvariantRow {
            name: "顺序不变性".into(),
            ok: maxd <= 2 && mean < 0.05,
            value: format!("打乱数组顺序：最大差 {maxd}/255，平均 {mean:.4}"),
            limit: "最大差 ≤ 2/255".into(),
        },
    ]
}

// ---------------------------------------------------------------- 诊断分数

#[derive(Clone, Debug)]
pub struct ScoreRow {
    pub idx: usize,
    pub gid: u32,
    pub views: u8,
    pub max_cover: u32,
    pub mean_share: f32,
    pub aspect: f32,
    pub elong: f32,
    pub blur: f32,
    pub needle: f32,
}

/// 三类伪影压成可排序的分数：
/// - floater：只在极少视角出现 → 视角覆盖数
/// - blur：大而扁、覆盖巨量像素 → 最大覆盖 × 平均份额
/// - needle：极端各向异性 → 轴比 × 屏幕长短轴比
pub fn diagnose(ws: &WeightSet, mesh: &Scene, cams: &[Camera], lambda: f32) -> (Vec<ScoreRow>, Decomp) {
    let n = ws.gs.len();
    let mut views = vec![0u8; n];
    let mut max_cover = vec![0u32; n];
    let mut share_sum = vec![0.0f32; n];
    let mut share_n = vec![0u32; n];
    let mut max_elong = vec![1.0f32; n];
    let mut primary: Option<Decomp> = None;

    for (ci, cam) in cams.iter().enumerate() {
        let d = decomp(ws, mesh, cam, lambda);
        for i in 0..n {
            let st = d.stats[i];
            if st.cover_px >= 8 {
                views[i] += 1;
                max_cover[i] = max_cover[i].max(st.cover_px);
                // 平均份额（每像素），不是整屏累加 —— 否则 blur 分数会变成 1e6 量级
                share_sum[i] += st.sum_share / st.cover_px.max(1) as f32;
                share_n[i] += 1;
                max_elong[i] = max_elong[i].max(d.elong[i]);
            }
        }
        if ci == 0 {
            primary = Some(d);
        }
    }

    let rows: Vec<ScoreRow> = (0..n)
        .map(|i| {
            let g = &ws.gs[i];
            let smax = g.scale.x.max(g.scale.y).max(g.scale.z);
            let smin = g.scale.x.min(g.scale.y).min(g.scale.z);
            let aspect = if smin > 1e-6 { smax / smin } else { f32::INFINITY };
            let mean_share = if share_n[i] > 0 { share_sum[i] / share_n[i] as f32 } else { 0.0 };
            ScoreRow {
                idx: i,
                gid: g.gid.0,
                views: views[i],
                max_cover: max_cover[i],
                mean_share,
                aspect,
                elong: max_elong[i],
                blur: max_cover[i] as f32 * mean_share,
                needle: aspect * max_elong[i],
            }
        })
        .collect();

    (rows, primary.expect("至少一个机位"))
}

/// 按"每颗高斯一个分数"着色。分数数组按 **gid** 索引（空洞填 0），
/// 像素循环只查表，不重新做归因。
pub fn heat_by_index(d: &Decomp, scores: &[f32], invert: bool) -> Vec<u8> {
    let finite: Vec<f32> = scores.iter().copied().filter(|v| v.is_finite()).collect();
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for v in &finite {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    let span = (hi - lo).max(1e-6);
    let mut rgb = vec![0u8; d.w * d.h * 3];
    for i in 0..d.w * d.h {
        let g = d.top1_gid[i];
        let t = if g == u32::MAX {
            0.0
        } else {
            let idx = g as usize; // 快照按 gid 排序保存时 gid 就是下标；基线场景也是从 0 连号
            let v = scores.get(idx).copied().unwrap_or(0.0);
            ((v - lo) / span).clamp(0.0, 1.0)
        };
        let c = heat(if invert { 1.0 - t } else { t });
        rgb[i * 3] = c[0];
        rgb[i * 3 + 1] = c[1];
        rgb[i * 3 + 2] = c[2];
    }
    rgb
}

pub fn heat(t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let lerp = |a: f32, b: f32, k: f32| (a + (b - a) * k) as u8;
    if t < 0.25 {
        let k = t / 0.25;
        [0, lerp(0.0, 255.0, k), 255]
    } else if t < 0.5 {
        let k = (t - 0.25) / 0.25;
        [0, 255, lerp(255.0, 0.0, k)]
    } else if t < 0.75 {
        let k = (t - 0.5) / 0.25;
        [lerp(0.0, 255.0, k), 255, 0]
    } else {
        let k = (t - 0.75) / 0.25;
        [255, lerp(255.0, 0.0, k), 0]
    }
}

/// 单颗的屏幕足迹图：越接近它的份额越大，越亮。
pub fn footprint_image(d: &Decomp, gid: u32) -> Vec<u8> {
    let mut rgb = vec![0u8; d.w * d.h * 3];
    for y in 0..d.h {
        for x in 0..d.w {
            let i = y * d.w + x;
            let mut share = 0.0f32;
            let mut top = false;
            for j in 0..d.count[i] as usize {
                if d.gid[i][j] == gid {
                    share = d.share[i][j];
                    top = j == 0;
                }
            }
            if share > 0.0 {
                let c = heat(0.25 + share * 0.75);
                let k = if top { 1.0 } else { 0.55 };
                rgb[i * 3] = (c[0] as f32 * k) as u8;
                rgb[i * 3 + 1] = (c[1] as f32 * k) as u8;
                rgb[i * 3 + 2] = (c[2] as f32 * k) as u8;
            } else if d.depth[i].is_finite() {
                rgb[i * 3] = 46;
                rgb[i * 3 + 1] = 48;
                rgb[i * 3 + 2] = 58;
            }
        }
    }
    rgb
}

// ---------------------------------------------------------------- 语义桥的选择器

/// mask（美术画的/几何代理的）→ 归因 → 这个区域涉及的高斯集合
pub fn mask_gids(d: &Decomp, mask: &[bool], min_share: f32) -> Vec<Gid> {
    let mut seen = std::collections::BTreeSet::new();
    for y in 0..d.h {
        for x in 0..d.w {
            if !mask[y * d.w + x] {
                continue;
            }
            let i = y * d.w + x;
            for j in 0..d.count[i] as usize {
                if d.share[i][j] >= min_share {
                    seen.insert(d.gid[i][j]);
                }
            }
        }
    }
    seen.into_iter().map(Gid).collect()
}

/// 每个 gid 在 mask 内的累计 share。用于回答"框选进来的这颗，在区域内真的可见吗？"
pub fn mask_gid_shares(d: &Decomp, mask: &[bool]) -> std::collections::BTreeMap<u32, f32> {
    let mut out = std::collections::BTreeMap::new();
    for y in 0..d.h {
        for x in 0..d.w {
            if !mask[y * d.w + x] {
                continue;
            }
            let i = y * d.w + x;
            for j in 0..d.count[i] as usize {
                *out.entry(d.gid[i][j]).or_insert(0.0) += d.share[i][j];
            }
        }
    }
    out
}

pub fn mask_bbox(mask: &[bool], w: usize, h: usize) -> Option<[usize; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            if mask[y * w + x] {
                any = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if any { Some([x0, y0, x1, y1]) } else { None }
}

/// 最朴素的"框选"：中心投在框里就选 —— 没有深度，也没有遮挡概念。
pub fn bbox_gids(ws: &WeightSet, cam: &Camera, bbox: [usize; 4]) -> Vec<Gid> {
    let mut out = Vec::new();
    for g in &ws.gs {
        let v = cam.view(g.pos);
        if v.z <= cam.near {
            continue;
        }
        if let Some((sx, sy, _)) = cam.project(v) {
            if sx >= bbox[0] as f32
                && sx <= bbox[2] as f32
                && sy >= bbox[1] as f32
                && sy <= bbox[3] as f32
            {
                out.push(g.gid);
            }
        }
    }
    out
}

pub fn edit_leak(ws: &WeightSet, mesh: &Scene, cam: &Camera, gids: &[Gid], factor: f32, mask: &[bool], lambda: f32) -> (usize, usize, usize, usize) {
    let before = decomp(ws, mesh, cam, lambda);
    let after_ws = ws.with_opacity(gids, factor);
    let after = decomp(&after_ws, mesh, cam, lambda);
    let mut changed = 0usize;
    let mut inside = 0usize;
    let mut outside = 0usize;
    for i in 0..mask.len() {
        let mut big = false;
        for c in 0..3 {
            let a = before.img.rgb[i * 3 + c] as i16;
            let b = after.img.rgb[i * 3 + c] as i16;
            if (a - b).unsigned_abs() > 2 {
                big = true;
            }
        }
        if big {
            changed += 1;
            if mask[i] {
                inside += 1;
            } else {
                outside += 1;
            }
        }
    }
    (gids.len(), changed, inside, outside)
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

// 供报告里打印通道名
pub fn channels_label(mask: u8) -> String {
    channel_names(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{orbit_camera, testbed_scene};
    use crate::ws::param_invariants;

    fn setup() -> (Scene, WeightSet, Camera) {
        let mesh = testbed_scene();
        let ws = WeightSet::from_scene(&mesh);
        let cam = orbit_camera(20.0, 320, 180);
        (mesh, ws, cam)
    }

    #[test]
    fn decomposition_reproduces_clip_and_shares_close() {
        let (mesh, ws, cam) = setup();
        let d = decomp(&ws, &mesh, &cam, 0.05);
        let (maxd, mean) = compare_with_clip(&d, &ws, &mesh, &cam, 0.05);
        assert!(maxd <= 2, "探针出图与生产路径最大差 {maxd}/255");
        assert!(mean < 0.05, "平均差 {mean:.4}");

        // 份额 + 剩余 + 最终透射率 = 1（归因必须完备）
        let mut worst = 0.0f32;
        for i in 0..d.w * d.h {
            let n = d.count[i] as usize;
            let sum: f32 = d.share[i][..n].iter().sum();
            let total = sum + d.rest[i] + d.final_t[i];
            worst = worst.max((total - 1.0).abs());
        }
        assert!(worst < 1e-3, "归因不完备，最大偏差 {worst}");
    }

    #[test]
    fn perturb_is_channel_local() {
        let (mesh, ws, cam) = setup();
        let base = decomp(&ws, &mesh, &cam, 0.05);
        // 选一颗这一帧真的画出来的高斯（基线里 gid 0 未必在屏内）
        let idx = (0..ws.gs.len())
            .max_by_key(|i| base.stats[*i].cover_px)
            .unwrap();
        let gid = ws.gs[idx].gid;
        let bbox = base.stats[idx].bbox;

        // 只改颜色：覆盖/份额不变，颜色变
        let colored = perturb(&ws, gid, Channel::ShDc, 0.02).unwrap();
        let cd = decomp(&colored, &mesh, &cam, 0.05);
        let mut max_abs = 0.0f32;
        for i in 0..base.w * base.h {
            max_abs = max_abs.max((cd.absorbed[i] - base.absorbed[i]).abs());
        }
        assert!(max_abs < 1e-6, "改 DC 不该动覆盖，实际 {max_abs}");

        // 改 opacity：覆盖应变
        let faded = perturb(&ws, gid, Channel::Opacity, -0.10).unwrap();
        let fd = decomp(&faded, &mesh, &cam, 0.05);
        let m = diff_metrics(&base.img, &fd.img, bbox, 2);
        assert!(m.changed > 0, "opacity 改了却一个像素没变");
    }

    #[test]
    fn mask_selection_is_depth_aware_and_bbox_is_not() {
        let (mesh, ws, cam) = setup();
        let d = decomp(&ws, &mesh, &cam, 0.05);
        // 用立方体正面的世界坐标做 mask（几何代理）
        let mut mask = vec![false; d.w * d.h];
        for y in 0..d.h {
            for x in 0..d.w {
                let z = d.depth[y * d.w + x];
                if !z.is_finite() {
                    continue;
                }
                let p = crate::contact::world_pos(&cam, x, y, z);
                if p.x.abs() <= 1.02 && p.z.abs() <= 1.02 && p.y >= -0.02 && p.y <= 2.02 {
                    mask[y * d.w + x] = true;
                }
            }
        }
        let bbox = mask_bbox(&mask, d.w, d.h).unwrap();
        let by_attr = mask_gids(&d, &mask, 0.02);
        let by_box = bbox_gids(&ws, &cam, bbox);
        assert!(by_attr.len() < by_box.len(), "归因选择 {} 颗，框选 {} 颗", by_attr.len(), by_box.len());
        assert!(!by_attr.is_empty());
    }

    #[test]
    fn render_layer_invariants_are_green() {
        let (mesh, ws, cam) = setup();
        let rows = render_invariants(&ws, &mesh, &cam, 0.05);
        assert!(rows.iter().all(|r| r.ok), "渲染层不变量红了：{rows:?}");
        assert!(param_invariants(&ws).iter().all(|r| r.ok));
    }
}
