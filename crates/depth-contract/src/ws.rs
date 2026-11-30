//! 权重空间：稳定身份、血统、参数不变量、快照与 gid 对齐差分。
//!
//! 3DGS 没有"行号"：一次 densify 就整表重排，**数组下标不是身份**。
//! 这一层只做三件事，让"改权重"从玄学变成可回归的工程：
//!
//! - 身份：`Gid` 单调递增、永不复用；所有快照/归因/日志/探针都以它为键。
//! - 血统：每颗记 `parent / event / iter`，出问题第一个问题永远是"这颗哪来的"。
//! - 不变量：把"参数合法"写成可跑断言，在渲染之前拦住 90% 的"看起来不对"。
//!
//! 注意：本仓没有训练日志，"init from view" 的视角归属按方位角分桶模拟；
//! SH 余项在本场景全是 0（渲染只用 DC），SH 不变量用注入坏值的方式验证机制本身。

use crate::math::{quat_to_mat3, sigma_from, sym_eigenvalues, Vec3};
use crate::render::project_splats;
use crate::scene::{Camera, Scene, Splat};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

// ---------------------------------------------------------------- 身份

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Gid(pub u32);

impl Gid {
    pub fn invalid() -> Gid {
        Gid(u32::MAX)
    }
    pub fn valid(self) -> bool {
        self.0 != u32::MAX
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditChannel {
    Opacity,
    Scale,
    Pos,
    ShDc,
}

impl EditChannel {
    pub fn tag(&self) -> &'static str {
        match self {
            EditChannel::Opacity => "opacity",
            EditChannel::Scale => "scale",
            EditChannel::Pos => "pos",
            EditChannel::ShDc => "sh_dc",
        }
    }
    pub fn parse(s: &str) -> EditChannel {
        match s {
            "scale" => EditChannel::Scale,
            "pos" => EditChannel::Pos,
            "sh_dc" => EditChannel::ShDc,
            _ => EditChannel::Opacity,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// 第几路采集视角生的（本仓按方位角分桶模拟）
    InitFromView(u16),
    Clone,
    Split,
    Densify,
    Prune,
    /// 按标签/范围改参数（不改 gid、不改血统）
    Edit(EditChannel),
}

impl Event {
    pub fn tag(&self) -> String {
        match self {
            Event::InitFromView(v) => format!("init:{v}"),
            Event::Clone => "clone".into(),
            Event::Split => "split".into(),
            Event::Densify => "densify".into(),
            Event::Prune => "prune".into(),
            Event::Edit(ch) => format!("edit:{}", ch.tag()),
        }
    }
    pub fn parse(s: &str) -> Event {
        match s {
            "clone" => Event::Clone,
            "split" => Event::Split,
            "densify" => Event::Densify,
            "prune" => Event::Prune,
            "edit" => Event::Edit(EditChannel::Opacity),
            other => {
                if let Some(ch) = other.strip_prefix("edit:") {
                    return Event::Edit(EditChannel::parse(ch));
                }
                let v = other.strip_prefix("init:").unwrap_or("0");
                Event::InitFromView(v.parse().unwrap_or(0))
            }
        }
    }
    pub fn label(&self) -> String {
        match self {
            Event::InitFromView(v) => format!("init:v{v}"),
            other => other.tag(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provenance {
    pub parent: Option<Gid>,
    pub event: Event,
    pub iter: u32,
}

impl Default for Provenance {
    fn default() -> Self {
        Provenance {
            parent: None,
            event: Event::InitFromView(0),
            iter: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WGauss {
    pub gid: Gid,
    pub prov: Provenance,
    pub pos: Vec3,
    pub scale: Vec3,
    pub rot: [f32; 4],
    pub opacity: f32,
    pub dc: Vec3,
    /// SH 余项（45 项 = 3 通道 × (3+5+7)）。本场景全 0，渲染只用 DC。
    pub rest: [f32; 45],
    pub label: Option<u16>,
}

impl WGauss {
    pub fn new(gid: Gid, pos: Vec3, scale: Vec3, rot: [f32; 4], opacity: f32, dc: Vec3) -> Self {
        WGauss {
            gid,
            prov: Provenance::default(),
            pos,
            scale,
            rot,
            opacity,
            dc,
            rest: [0.0; 45],
            label: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct EventRec {
    pub iter: u32,
    pub event: Event,
    pub parents: Vec<Gid>,
    pub kids: Vec<Gid>,
}

// ---------------------------------------------------------------- 集合

#[derive(Clone, Default)]
pub struct WeightSet {
    pub gs: Vec<WGauss>,
    pub next_gid: u32,
    pub iter: u32,
    pub labels: Vec<String>,
    /// 所有出现过的 gid（含已 prune 的）—— 血统不能随实体一起消失
    pub history: BTreeMap<u32, Provenance>,
    pub log: Vec<EventRec>,
}

impl WeightSet {
    pub fn from_scene(scene: &Scene) -> WeightSet {
        let mut ws = WeightSet::default();
        for (i, s) in scene.splats.iter().enumerate() {
            let gid = Gid(i as u32);
            let view = view_of(s.pos);
            let mut g = WGauss::new(gid, s.pos, s.scale, s.rot, s.opacity, s.color);
            g.prov = Provenance {
                parent: None,
                event: Event::InitFromView(view),
                iter: 0,
            };
            ws.history.insert(gid.0, g.prov);
            ws.gs.push(g);
        }
        ws.next_gid = scene.splats.len() as u32;
        ws
    }

    pub fn to_scene(&self, mesh: &Scene) -> Scene {
        Scene {
            tris: mesh.tris.clone(),
            splats: self
                .gs
                .iter()
                .map(|g| Splat {
                    pos: g.pos,
                    scale: g.scale,
                    rot: g.rot,
                    opacity: g.opacity,
                    color: g.dc,
                })
                .collect(),
            bg: mesh.bg,
        }
    }

    pub fn len(&self) -> usize {
        self.gs.len()
    }

    pub fn find(&self, gid: Gid) -> Option<usize> {
        self.gs.iter().position(|g| g.gid == gid)
    }

    pub fn get(&self, gid: Gid) -> Option<&WGauss> {
        self.find(gid).map(|i| &self.gs[i])
    }

    fn take_gid(&mut self) -> Gid {
        let g = Gid(self.next_gid);
        self.next_gid += 1;
        g
    }

    pub fn clone_splat(&mut self, gid: Gid, iter: u32) -> Option<Gid> {
        let idx = self.find(gid)?;
        let src = self.gs[idx].clone();
        let new_gid = self.take_gid();
        let mut g = src;
        g.gid = new_gid;
        g.prov = Provenance {
            parent: Some(gid),
            event: Event::Clone,
            iter,
        };
        // clone 在原位复制，给一点确定性偏移避免完全重叠（真实训练里由梯度把它们分开）
        g.pos = g.pos + Vec3::new(0.01, 0.0, 0.0);
        self.history.insert(new_gid.0, g.prov);
        self.gs.push(g);
        self.log.push(EventRec {
            iter,
            event: Event::Clone,
            parents: vec![gid],
            kids: vec![new_gid],
        });
        Some(new_gid)
    }

    /// split：原始 gid 作废（血统留在 history 里），沿最长轴裂成两颗。
    pub fn split_splat(&mut self, gid: Gid, iter: u32) -> Option<[Gid; 2]> {
        let idx = self.find(gid)?;
        let src = self.gs[idx].clone();

        // 最长轴（本地）→ 世界方向
        let mut axis = 0usize;
        let mut s = src.scale.x;
        if src.scale.y > s {
            axis = 1;
            s = src.scale.y;
        }
        if src.scale.z > s {
            axis = 2;
            s = src.scale.z;
        }
        let local = match axis {
            0 => Vec3::new(1.0, 0.0, 0.0),
            1 => Vec3::new(0.0, 1.0, 0.0),
            _ => Vec3::new(0.0, 0.0, 1.0),
        };
        let dir = quat_to_mat3(src.rot).mul_vec(local).normalize();
        let off = dir * (s * 0.45);

        self.gs.remove(idx);
        let mut kids = [Gid(0); 2];
        for (k, kid) in kids.iter_mut().enumerate() {
            let new_gid = self.take_gid();
            let mut g = src.clone();
            g.gid = new_gid;
            g.prov = Provenance {
                parent: Some(gid),
                event: Event::Split,
                iter,
            };
            g.pos = if k == 0 {
                src.pos + off
            } else {
                src.pos - off
            };
            g.scale = src.scale * 0.7;
            self.history.insert(new_gid.0, g.prov);
            *kid = new_gid;
            self.gs.push(g);
        }
        self.log.push(EventRec {
            iter,
            event: Event::Split,
            parents: vec![gid],
            kids: kids.to_vec(),
        });
        Some(kids)
    }

    /// 按"屏幕足迹"抽稀：足迹最大的 top_n 颗做 split。
    /// 这不是训练，是调试期的 re-densify —— 用它制造一次真实的下标重排。
    pub fn densify_from_camera(
        &mut self,
        mesh: &Scene,
        cam: &Camera,
        iter: u32,
        top_n: usize,
    ) -> Vec<Gid> {
        let view = self.to_scene(mesh);
        let proj = project_splats(&view, cam);
        let mut cand: Vec<(f32, Gid)> = proj
            .iter()
            .map(|p| {
                let area = std::f32::consts::PI * (p.l1 * p.l2).sqrt();
                (area, self.gs[p.idx].gid)
            })
            .filter(|(area, _)| *area > 24.0)
            .collect();
        cand.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let picks: Vec<Gid> = cand.into_iter().take(top_n).map(|(_, g)| g).collect();

        let mut kids = Vec::new();
        for gid in &picks {
            if let Some(k) = self.split_splat(*gid, iter) {
                kids.extend(k);
            }
        }
        self.log.push(EventRec {
            iter,
            event: Event::Densify,
            parents: picks,
            kids: kids.clone(),
        });
        kids
    }

    pub fn prune(&mut self, iter: u32, opacity_below: f32) -> Vec<Gid> {
        let mut doomed: Vec<(usize, Gid)> = self
            .gs
            .iter()
            .enumerate()
            .filter(|(_, g)| g.opacity < opacity_below)
            .map(|(i, g)| (i, g.gid))
            .collect();
        doomed.sort_by_key(|(i, _)| *i);
        for (i, _) in doomed.iter().rev() {
            self.gs.remove(*i);
        }
        let gids: Vec<Gid> = doomed.into_iter().map(|(_, g)| g).collect();
        self.log.push(EventRec {
            iter,
            event: Event::Prune,
            parents: gids.clone(),
            kids: Vec::new(),
        });
        gids
    }

    pub fn assign_label(&mut self, gids: &[Gid], name: &str) -> u16 {
        let id = match self.labels.iter().position(|l| l == name) {
            Some(i) => i as u16,
            None => {
                self.labels.push(name.to_string());
                (self.labels.len() - 1) as u16
            }
        };
        for gid in gids {
            if let Some(i) = self.find(*gid) {
                self.gs[i].label = Some(id);
            }
        }
        id
    }

    pub fn label_gids(&self, name: &str) -> Vec<Gid> {
        match self.labels.iter().position(|l| l == name) {
            None => Vec::new(),
            Some(id) => self
                .gs
                .iter()
                .filter(|g| g.label == Some(id as u16))
                .map(|g| g.gid)
                .collect(),
        }
    }

    pub fn with_opacity(&self, gids: &[Gid], factor: f32) -> WeightSet {
        let mut out = self.clone();
        out.iter += 1;
        for gid in gids {
            if let Some(i) = out.find(*gid) {
                out.gs[i].opacity = (out.gs[i].opacity * factor).clamp(0.0, 1.0);
            }
        }
        out
    }

    pub fn with_scale(&self, gids: &[Gid], factor: f32) -> WeightSet {
        let mut out = self.clone();
        out.iter += 1;
        for gid in gids {
            if let Some(i) = out.find(*gid) {
                out.gs[i].scale = out.gs[i].scale * factor;
            }
        }
        out
    }

    pub fn with_pos(&self, gids: &[Gid], delta: Vec3) -> WeightSet {
        let mut out = self.clone();
        out.iter += 1;
        for gid in gids {
            if let Some(i) = out.find(*gid) {
                out.gs[i].pos = out.gs[i].pos + delta;
            }
        }
        out
    }

    /// 只动 SH 的 DC 项；本场景 rest 全 0，DC 就是颜色本身。
    pub fn with_sh_dc(&self, gids: &[Gid], factor: f32) -> WeightSet {
        let mut out = self.clone();
        out.iter += 1;
        for gid in gids {
            if let Some(i) = out.find(*gid) {
                out.gs[i].dc = out.gs[i].dc * factor;
            }
        }
        out
    }

    // ------------------------------------------------------------ 快照

    /// 内容哈希：对**按 gid 排序后**的 (gid, 参数) 做 FNV-1a，不是对内存布局。
    pub fn content_hash(&self) -> u64 {
        let mut sorted: Vec<&WGauss> = self.gs.iter().collect();
        sorted.sort_by_key(|g| g.gid.0);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |v: u32| {
            h ^= v as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        };
        for g in sorted {
            feed(g.gid.0);
            for v in [g.pos.x, g.pos.y, g.pos.z] {
                feed(v.to_bits());
            }
            for v in [g.scale.x, g.scale.y, g.scale.z] {
                feed(v.to_bits());
            }
            for v in g.rot {
                feed(v.to_bits());
            }
            feed(g.opacity.to_bits());
            for v in [g.dc.x, g.dc.y, g.dc.z] {
                feed(v.to_bits());
            }
            for v in g.rest {
                feed(v.to_bits());
            }
            if let Some(l) = g.label {
                feed(l as u32);
            }
        }
        h
    }

    pub fn snapshot(&self, name: &str) -> Snapshot {
        Snapshot {
            name: name.to_string(),
            iter: self.iter,
            n: self.gs.len(),
            hash: self.content_hash(),
            next_gid: self.next_gid,
        }
    }

    pub fn save(&self, path: &Path, cam: &Camera) -> io::Result<()> {
        let mut out = String::new();
        out.push_str("wset 1\n");
        out.push_str(&format!("iter {}\n", self.iter));
        out.push_str(&format!("next {}\n", self.next_gid));
        out.push_str(&format!(
            "cam {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {} {}\n",
            cam.eye.x,
            cam.eye.y,
            cam.eye.z,
            cam.target.x,
            cam.target.y,
            cam.target.z,
            cam.up.x,
            cam.up.y,
            cam.up.z,
            cam.fov_y_deg,
            cam.near,
            cam.far,
            cam.w,
            cam.h
        ));
        for (i, l) in self.labels.iter().enumerate() {
            out.push_str(&format!("label {} {}\n", i, l));
        }
        let mut hist: Vec<(u32, Provenance)> = self.history.iter().map(|(k, v)| (*k, *v)).collect();
        hist.sort_by_key(|(k, _)| *k);
        for (gid, p) in hist {
            out.push_str(&format!(
                "h {} {} {} {}\n",
                gid,
                p.parent.map(|g| g.0.to_string()).unwrap_or_else(|| "-".into()),
                p.event.tag(),
                p.iter
            ));
        }
        for rec in &self.log {
            let parents = if rec.parents.is_empty() {
                "-".to_string()
            } else {
                rec.parents
                    .iter()
                    .map(|g| g.0.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let kids = if rec.kids.is_empty() {
                "-".to_string()
            } else {
                rec.kids
                    .iter()
                    .map(|g| g.0.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            };
            out.push_str(&format!(
                "e {} {} {} {}\n",
                rec.iter,
                rec.event.tag(),
                parents,
                kids
            ));
        }

        let mut sorted: Vec<&WGauss> = self.gs.iter().collect();
        sorted.sort_by_key(|g| g.gid.0);
        for g in sorted {
            out.push_str(&format!("g {}\n", g.gid.0));
            out.push_str(&format!(
                "prov {} {} {}\n",
                g.prov.parent.map(|p| p.0.to_string()).unwrap_or_else(|| "-".into()),
                g.prov.event.tag(),
                g.prov.iter
            ));
            out.push_str(&format!("p {:?} {:?} {:?}\n", g.pos.x, g.pos.y, g.pos.z));
            out.push_str(&format!("s {:?} {:?} {:?}\n", g.scale.x, g.scale.y, g.scale.z));
            out.push_str(&format!(
                "q {:?} {:?} {:?} {:?}\n",
                g.rot[0], g.rot[1], g.rot[2], g.rot[3]
            ));
            out.push_str(&format!("o {:?}\n", g.opacity));
            out.push_str(&format!("c {:?} {:?} {:?}\n", g.dc.x, g.dc.y, g.dc.z));
            out.push_str("sh");
            for v in g.rest {
                out.push_str(&format!(" {v:?}"));
            }
            out.push('\n');
            out.push_str(&format!(
                "l {}\n",
                g.label.map(|l| l.to_string()).unwrap_or_else(|| "-".into())
            ));
        }
        std::fs::write(path, out)
    }

    pub fn load(path: &Path) -> io::Result<(WeightSet, Camera)> {
        let text = std::fs::read_to_string(path)?;
        let mut ws = WeightSet::default();
        let mut cam: Option<Camera> = None;
        let mut pending: Option<WGauss> = None;

        let flush = |pending: &mut Option<WGauss>, ws: &mut WeightSet| {
            if let Some(g) = pending.take() {
                ws.history.entry(g.gid.0).or_insert(g.prov);
                ws.gs.push(g);
            }
        };

        for line in text.lines() {
            let mut it = line.split_whitespace();
            let key = match it.next() {
                Some(k) => k,
                None => continue,
            };
            let num = |it: &mut std::str::SplitWhitespace<'_>| -> f32 {
                it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0)
            };
            match key {
                "wset" => {}
                "iter" => ws.iter = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                "next" => ws.next_gid = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                "cam" => {
                    let eye = Vec3::new(num(&mut it), num(&mut it), num(&mut it));
                    let target = Vec3::new(num(&mut it), num(&mut it), num(&mut it));
                    let up = Vec3::new(num(&mut it), num(&mut it), num(&mut it));
                    let fov = num(&mut it);
                    let near = num(&mut it);
                    let far = num(&mut it);
                    let w = num(&mut it) as usize;
                    let h = num(&mut it) as usize;
                    let mut c = Camera::new(eye, target, fov, near, far, w, h);
                    c.up = up;
                    cam = Some(c);
                }
                "label" => {
                    let idx: usize = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let name = it.collect::<Vec<_>>().join(" ");
                    if ws.labels.len() <= idx {
                        ws.labels.resize(idx + 1, String::new());
                    }
                    ws.labels[idx] = name;
                }
                "h" => {
                    let gid: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let parent = match it.next() {
                        Some("-") | None => None,
                        Some(v) => v.parse().ok().map(Gid),
                    };
                    let event = it.next().map(Event::parse).unwrap_or(Event::InitFromView(0));
                    let iter: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    ws.history.insert(gid, Provenance { parent, event, iter });
                }
                "e" => {
                    let iter: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let event = it.next().map(Event::parse).unwrap_or(Event::InitFromView(0));
                    let parse = |s: Option<&str>| -> Vec<Gid> {
                        match s {
                            Some("-") | None => Vec::new(),
                            Some(v) => v
                                .split(',')
                                .filter_map(|x| x.parse().ok())
                                .map(Gid)
                                .collect(),
                        }
                    };
                    let parents = parse(it.next());
                    let kids = parse(it.next());
                    ws.log.push(EventRec {
                        iter,
                        event,
                        parents,
                        kids,
                    });
                }
                "g" => {
                    flush(&mut pending, &mut ws);
                    let gid: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    pending = Some(WGauss::new(
                        Gid(gid),
                        Vec3::default(),
                        Vec3::new(1.0, 1.0, 1.0),
                        [1.0, 0.0, 0.0, 0.0],
                        0.0,
                        Vec3::default(),
                    ));
                }
                "prov" => {
                    if let Some(g) = pending.as_mut() {
                        g.prov.parent = match it.next() {
                            Some("-") | None => None,
                            Some(v) => v.parse().ok().map(Gid),
                        };
                        g.prov.event = it.next().map(Event::parse).unwrap_or(Event::InitFromView(0));
                        g.prov.iter = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    }
                }
                "p" => {
                    if let Some(g) = pending.as_mut() {
                        g.pos = Vec3::new(num(&mut it), num(&mut it), num(&mut it));
                    }
                }
                "s" => {
                    if let Some(g) = pending.as_mut() {
                        g.scale = Vec3::new(num(&mut it), num(&mut it), num(&mut it));
                    }
                }
                "q" => {
                    if let Some(g) = pending.as_mut() {
                        g.rot = [num(&mut it), num(&mut it), num(&mut it), num(&mut it)];
                    }
                }
                "o" => {
                    if let Some(g) = pending.as_mut() {
                        g.opacity = num(&mut it);
                    }
                }
                "c" => {
                    if let Some(g) = pending.as_mut() {
                        g.dc = Vec3::new(num(&mut it), num(&mut it), num(&mut it));
                    }
                }
                "sh" => {
                    if let Some(g) = pending.as_mut() {
                        for k in 0..45 {
                            g.rest[k] = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                        }
                    }
                }
                "l" => {
                    if let Some(g) = pending.as_mut() {
                        g.label = match it.next() {
                            Some("-") | None => None,
                            Some(v) => v.parse().ok(),
                        };
                    }
                }
                _ => {}
            }
        }
        flush(&mut pending, &mut ws);

        // 文件里 next_gid 必须大于最大 gid，否则新生的会撞号
        let max_gid = ws.gs.iter().map(|g| g.gid.0).max().unwrap_or(0);
        ws.next_gid = ws.next_gid.max(max_gid + 1);

        match cam {
            Some(c) => Ok((ws, c)),
            None => Err(io::Error::new(io::ErrorKind::InvalidData, "快照缺少相机")),
        }
    }

    // ------------------------------------------------------------ 血统

    /// 从自己一路走到根，返回 root → self 的顺序。
    pub fn lineage(&self, gid: Gid) -> Vec<(Gid, Event, u32)> {
        let mut out = Vec::new();
        let mut cur = gid;
        for _ in 0..256 {
            match self.history.get(&cur.0) {
                Some(p) => {
                    out.push((cur, p.event, p.iter));
                    match p.parent {
                        Some(par) => cur = par,
                        None => break,
                    }
                }
                None => break,
            }
        }
        out.reverse();
        out
    }

    pub fn tree_stats(&self) -> TreeStats {
        let mut fanout: BTreeMap<u32, usize> = BTreeMap::new();
        let mut roots = 0usize;
        for p in self.history.values() {
            match p.parent {
                Some(par) => *fanout.entry(par.0).or_insert(0) += 1,
                None => roots += 1,
            }
        }
        let mut max_depth = 0usize;
        for gid in self.history.keys() {
            let mut d = 0usize;
            let mut cur = Gid(*gid);
            for _ in 0..256 {
                match self.history.get(&cur.0).and_then(|p| p.parent) {
                    Some(par) => {
                        d += 1;
                        cur = par;
                    }
                    None => break,
                }
            }
            max_depth = max_depth.max(d);
        }
        TreeStats {
            nodes: self.history.len(),
            roots,
            max_depth,
            max_fanout: fanout.values().copied().max().unwrap_or(0),
            alive: self.gs.len(),
            orphans: self
                .history
                .values()
                .filter(|p| p.parent.map(|par| !self.history.contains_key(&par.0)).unwrap_or(false))
                .count(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TreeStats {
    pub nodes: usize,
    pub roots: usize,
    pub max_depth: usize,
    pub max_fanout: usize,
    pub alive: usize,
    pub orphans: usize,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub name: String,
    pub iter: u32,
    pub n: usize,
    pub hash: u64,
    pub next_gid: u32,
}

fn view_of(p: Vec3) -> u16 {
    let mut a = p.z.atan2(p.x);
    if a < 0.0 {
        a += std::f32::consts::TAU;
    }
    ((a / std::f32::consts::TAU) * 12.0).floor().clamp(0.0, 11.0) as u16
}

// ---------------------------------------------------------------- 差分

pub const CH_POS: u8 = 1;
pub const CH_SCALE: u8 = 2;
pub const CH_ROT: u8 = 4;
pub const CH_OPACITY: u8 = 8;
pub const CH_COLOR: u8 = 16;
pub const CH_SH: u8 = 32;
pub const CH_LABEL: u8 = 64;

/// 参与权重变更审计的通道：label 是元数据，`select` 改标签不该被当成改参数。
const CH_PARAM: u8 = CH_POS | CH_SCALE | CH_ROT | CH_OPACITY | CH_COLOR | CH_SH;

fn f32_bits(a: f32, b: f32) -> bool {
    a.to_bits() != b.to_bits()
}

pub fn channels_differ(a: &WGauss, b: &WGauss) -> u8 {
    let mut m = 0u8;
    if f32_bits(a.pos.x, b.pos.x) || f32_bits(a.pos.y, b.pos.y) || f32_bits(a.pos.z, b.pos.z) {
        m |= CH_POS;
    }
    if f32_bits(a.scale.x, b.scale.x)
        || f32_bits(a.scale.y, b.scale.y)
        || f32_bits(a.scale.z, b.scale.z)
    {
        m |= CH_SCALE;
    }
    if (0..4).any(|i| f32_bits(a.rot[i], b.rot[i])) {
        m |= CH_ROT;
    }
    if f32_bits(a.opacity, b.opacity) {
        m |= CH_OPACITY;
    }
    if f32_bits(a.dc.x, b.dc.x) || f32_bits(a.dc.y, b.dc.y) || f32_bits(a.dc.z, b.dc.z) {
        m |= CH_COLOR;
    }
    if a.rest.iter().zip(b.rest.iter()).any(|(x, y)| f32_bits(*x, *y)) {
        m |= CH_SH;
    }
    if a.label != b.label {
        m |= CH_LABEL;
    }
    m
}

pub fn channel_names(mask: u8) -> String {
    let mut v = Vec::new();
    for (bit, name) in [
        (CH_POS, "pos"),
        (CH_SCALE, "scale"),
        (CH_ROT, "rot"),
        (CH_OPACITY, "opacity"),
        (CH_COLOR, "color"),
        (CH_SH, "sh"),
        (CH_LABEL, "label"),
    ] {
        if mask & bit != 0 {
            v.push(name);
        }
    }
    v.join("+")
}

#[derive(Clone, Debug)]
pub struct WsDiff {
    pub added: Vec<Gid>,
    pub removed: Vec<Gid>,
    pub changed: Vec<(Gid, u8)>,
    pub unchanged: usize,
    pub hash_a: u64,
    pub hash_b: u64,
}

impl WsDiff {
    pub fn changed_by(&self, bit: u8) -> usize {
        self.changed.iter().filter(|(_, m)| m & bit != 0).count()
    }
}

/// 按 gid 对齐。这是唯一有意义的 diff。
pub fn diff(a: &WeightSet, b: &WeightSet) -> WsDiff {
    let am: BTreeMap<u32, &WGauss> = a.gs.iter().map(|g| (g.gid.0, g)).collect();
    let bm: BTreeMap<u32, &WGauss> = b.gs.iter().map(|g| (g.gid.0, g)).collect();
    let mut d = WsDiff {
        added: Vec::new(),
        removed: Vec::new(),
        changed: Vec::new(),
        unchanged: 0,
        hash_a: a.content_hash(),
        hash_b: b.content_hash(),
    };
    for (gid, g) in &bm {
        match am.get(gid) {
            None => d.added.push(Gid(*gid)),
            Some(old) => {
                let m = channels_differ(old, g);
                if m == 0 {
                    d.unchanged += 1;
                } else {
                    d.changed.push((Gid(*gid), m));
                }
            }
        }
    }
    for gid in am.keys() {
        if !bm.contains_key(gid) {
            d.removed.push(Gid(*gid));
        }
    }
    d
}

/// 对"两个快照之间的变化"做可解释性审计：
/// 新增 gid 必须有血统，消失 gid 必须出现在某个 split/densify/prune 事件里，
/// 参数变了的 gid 必须被某个 edit 事件点名。没有事件记录的改动 = 无法归因的改动。
#[derive(Clone, Debug, Default)]
pub struct ChangeAudit {
    pub base_n: usize,
    pub cand_n: usize,
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub unchanged: usize,
    /// (added + removed + changed) / base_n
    pub rate: f32,
    pub added_explained: usize,
    pub removed_explained: usize,
    pub changed_explained: usize,
    /// 有 edit 事件点名，但事件通道盖不住实际改动的通道（例如 event=scale，实际改了 opacity）
    pub channel_mismatch: usize,
    /// label 位变了多少颗；标签是元数据，不计入改参数、不要求 edit 事件
    pub label_changed: usize,
    pub unexplained_added: Vec<Gid>,
    pub unexplained_removed: Vec<Gid>,
    pub unexplained_changed: Vec<Gid>,
    pub unexplained_channel: Vec<Gid>,
}

impl ChangeAudit {
    pub fn pass(&self, max_rate: f32) -> bool {
        self.rate <= max_rate
            && self.unexplained_added.is_empty()
            && self.unexplained_removed.is_empty()
            && self.unexplained_changed.is_empty()
            && self.unexplained_channel.is_empty()
    }
}

fn edit_mask(ch: EditChannel) -> u8 {
    match ch {
        EditChannel::Opacity => CH_OPACITY,
        EditChannel::Scale => CH_SCALE,
        EditChannel::Pos => CH_POS,
        // `with_sh_dc` 改的是 dc，差分把它记在 CH_COLOR；CH_SH 是 rest 余项。
        EditChannel::ShDc => CH_COLOR,
    }
}

pub fn audit_change(base: &WeightSet, cand: &WeightSet) -> ChangeAudit {
    let d = diff(base, cand);
    let mut event_parents: BTreeSet<u32> = BTreeSet::new();
    // gid -> 它所有 edit 事件声明过的通道掩码
    let mut edits: BTreeMap<u32, u8> = BTreeMap::new();
    for rec in &cand.log {
        for g in &rec.parents {
            event_parents.insert(g.0);
        }
        if let Event::Edit(ch) = rec.event {
            for g in &rec.parents {
                *edits.entry(g.0).or_insert(0) |= edit_mask(ch);
            }
        }
    }

    let mut a = ChangeAudit {
        base_n: base.len(),
        cand_n: cand.len(),
        added: d.added.len(),
        removed: d.removed.len(),
        changed: 0,
        unchanged: d.unchanged,
        rate: 0.0,
        ..Default::default()
    };
    for (_, mask) in &d.changed {
        if *mask & CH_PARAM != 0 {
            a.changed += 1;
        }
        if *mask & CH_LABEL != 0 {
            a.label_changed += 1;
        }
    }
    if a.base_n == 0 {
        a.rate = if a.added + a.removed + a.changed == 0 { 0.0 } else { 1.0 };
    } else {
        a.rate = (a.added + a.removed + a.changed) as f32 / a.base_n as f32;
    }

    for g in &d.added {
        let ok = cand
            .history
            .get(&g.0)
            .map(|p| p.event != Event::Prune)
            .unwrap_or(false);
        if ok {
            a.added_explained += 1;
        } else {
            a.unexplained_added.push(*g);
        }
    }
    for g in &d.removed {
        if event_parents.contains(&g.0) {
            a.removed_explained += 1;
        } else {
            a.unexplained_removed.push(*g);
        }
    }
    for (g, mask) in &d.changed {
        let changed = *mask & CH_PARAM;
        if changed == 0 {
            continue; // 纯标签变更：元数据，不进权重审计
        }
        match edits.get(&g.0) {
            // 事件通道必须覆盖实际改动的每一个通道；只点名不够。
            Some(declared) if (*declared & changed) == changed => {
                a.changed_explained += 1;
            }
            Some(_) => {
                a.channel_mismatch += 1;
                a.unexplained_channel.push(*g);
            }
            None => {
                a.unexplained_changed.push(*g);
            }
        }
    }
    a
}

#[derive(Clone, Copy, Debug, Default)]
pub struct IndexDiff {
    pub slots: usize,
    /// 同一个槽位，现在装的是另一颗高斯 —— 下标骗人的直接证据
    pub other_gid: usize,
    /// 同一个槽位、同一个 gid，参数变了
    pub same_gid_changed: usize,
    pub same_gid_same: usize,
}

/// 按下标对齐。保留它**只是为了量它的噪声**，不要用它做任何判断。
pub fn index_diff(a: &WeightSet, b: &WeightSet) -> IndexDiff {
    let n = a.gs.len().min(b.gs.len());
    let mut d = IndexDiff {
        slots: n,
        ..Default::default()
    };
    for i in 0..n {
        if a.gs[i].gid != b.gs[i].gid {
            d.other_gid += 1;
        } else if channels_differ(&a.gs[i], &b.gs[i]) != 0 {
            d.same_gid_changed += 1;
        } else {
            d.same_gid_same += 1;
        }
    }
    d
}

// ---------------------------------------------------------------- 不变量

#[derive(Clone, Debug)]
pub struct InvariantRow {
    pub name: String,
    pub ok: bool,
    pub value: String,
    pub limit: String,
}

fn row(name: &str, ok: bool, value: String, limit: &str) -> InvariantRow {
    InvariantRow {
        name: name.to_string(),
        ok,
        value,
        limit: limit.to_string(),
    }
}

pub fn scene_diag(ws: &WeightSet) -> f32 {
    if ws.gs.is_empty() {
        return 0.0;
    }
    let mut lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut hi = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for g in &ws.gs {
        lo.x = lo.x.min(g.pos.x);
        lo.y = lo.y.min(g.pos.y);
        lo.z = lo.z.min(g.pos.z);
        hi.x = hi.x.max(g.pos.x);
        hi.y = hi.y.max(g.pos.y);
        hi.z = hi.z.max(g.pos.z);
    }
    let d = hi - lo;
    d.length()
}

fn sh_order_energy(rest: &[f32; 45], lo: usize, hi: usize) -> f32 {
    rest[lo..hi].iter().map(|v| v * v).sum()
}

/// 参数层的 6 条不变量。渲染层的 2 条（确定性 / 顺序不变性）在 `attrib` 里。
pub fn param_invariants(ws: &WeightSet) -> Vec<InvariantRow> {
    let mut spd_bad = 0usize;
    let mut worst_cond = 0.0f32;
    let mut min_eig = f32::INFINITY;
    let mut max_scale = 0.0f32;
    let mut min_scale = f32::INFINITY;
    let mut saturated = 0usize;
    let mut sh_bad = 0usize;
    let mut worst_sh = 0.0f32;
    let mut nonfinite = 0usize;

    for g in &ws.gs {
        let sigma = sigma_from(g.scale, g.rot);
        let eig = sym_eigenvalues(&sigma);
        let cond = if eig.x > 0.0 { eig.z / eig.x } else { f32::INFINITY };
        if !(eig.x > 0.0) || cond >= 1e6 {
            spd_bad += 1;
        }
        if eig.x.is_finite() {
            min_eig = min_eig.min(eig.x);
        }
        if cond.is_finite() {
            worst_cond = worst_cond.max(cond);
        }

        let smax = g.scale.x.max(g.scale.y).max(g.scale.z);
        let smin = g.scale.x.min(g.scale.y).min(g.scale.z);
        max_scale = max_scale.max(smax);
        min_scale = min_scale.min(smin);

        if g.opacity > 0.99 {
            saturated += 1;
        }

        let dc = g.dc.dot(g.dc);
        for (lo, hi) in [(0usize, 9usize), (9, 24), (24, 45)] {
            let e = sh_order_energy(&g.rest, lo, hi);
            let ratio = if dc > 1e-12 { e / dc } else { e };
            if ratio > 0.30 {
                sh_bad += 1;
            }
            worst_sh = worst_sh.max(ratio);
        }

        for v in [
            g.pos.x,
            g.pos.y,
            g.pos.z,
            g.scale.x,
            g.scale.y,
            g.scale.z,
            g.rot[0],
            g.rot[1],
            g.rot[2],
            g.rot[3],
            g.opacity,
            g.dc.x,
            g.dc.y,
            g.dc.z,
        ] {
            if !v.is_finite() {
                nonfinite += 1;
            }
        }
        if g.rest.iter().any(|v| !v.is_finite()) {
            nonfinite += 1;
        }
    }

    let n = ws.gs.len().max(1) as f32;
    let diag = scene_diag(ws);
    let scale_hi = (diag / 10.0).max(1e-6);
    let sat_ratio = saturated as f32 / n;

    vec![
        row(
            "Σ 对称正定",
            spd_bad == 0,
            format!("坏 {spd_bad} 颗；最差 cond {worst_cond:.1}；λmin {:.3e}", if min_eig.is_finite() { min_eig } else { 0.0 }),
            "λmin>0 且 cond<1e6",
        ),
        row(
            "尺度上限",
            max_scale < scale_hi,
            format!("max(s) {max_scale:.3} m / 场景门限 {scale_hi:.3} m"),
            "max(s) < 对角线的 1/10",
        ),
        row(
            "尺度下限",
            min_scale > 1e-4,
            format!("min(s) {min_scale:.4} m"),
            "min(s) > 1e-4 m",
        ),
        row(
            "opacity 饱和",
            sat_ratio < 0.02,
            format!("{:.2}% 的颗 > 0.99", sat_ratio * 100.0),
            "< 2%",
        ),
        row(
            "SH 各阶能量",
            sh_bad == 0,
            format!("最差 阶能量/DC = {worst_sh:.2}（坏 {sh_bad} 颗）"),
            "每阶 < 30% DC",
        ),
        row(
            "NaN / Inf",
            nonfinite == 0,
            format!("{nonfinite} 个非有限值"),
            "0",
        ),
    ]
}

// 注：尺度上限/下限直接用 max/min 判定，不另设计数。

/// 身份/血统层的 6 条不变量。
///
/// 参数全绿、画面也对，不代表这份快照还能被追责：重复 gid、断掉的血统、
/// 指向不存在 gid 的事件，都会让 `diff` / `trace` / `gate-diff` 静默给出错误答案。
/// 这 6 条只查"身份图"本身，不查渲染。
pub fn identity_invariants(ws: &WeightSet) -> Vec<InvariantRow> {
    // 1) gid 唯一，且 next_gid 真的在所有已出现 gid 之后（永不复用）。
    let mut live: BTreeSet<u32> = BTreeSet::new();
    let mut dup = 0usize;
    for g in &ws.gs {
        if !live.insert(g.gid.0) {
            dup += 1;
        }
    }
    let max_live = live.iter().next_back().copied().unwrap_or(0);
    let max_hist = ws.history.keys().next_back().copied().unwrap_or(0);
    let next_ok = (ws.gs.is_empty() && ws.history.is_empty())
        || (ws.next_gid > max_live
            && ws.next_gid > max_hist
            && live.iter().all(|g| *g < ws.next_gid)
            && ws.history.keys().all(|g| *g < ws.next_gid));

    // 2) 每颗在世高斯的 gid 都在 history 里，且快照里存的 prov 与 history 一致。
    let mut missing_hist = 0usize;
    let mut prov_mismatch = 0usize;
    for g in &ws.gs {
        match ws.history.get(&g.gid.0) {
            None => missing_hist += 1,
            Some(p) => {
                if *p != g.prov {
                    prov_mismatch += 1;
                }
            }
        }
    }

    // 3) history 里的每个 parent 都必须存在，且不能指向自己。
    let mut parent_refs = 0usize;
    let mut dangling_parent = 0usize;
    for (&gid, p) in &ws.history {
        if let Some(parent) = p.parent {
            parent_refs += 1;
            if parent.0 == gid || !ws.history.contains_key(&parent.0) {
                dangling_parent += 1;
            }
        }
    }

    // 4) 事件里的 parent/kid 必须都在 history 里；split/clone 的 kid 血统必须与事件一致。
    let mut event_refs = 0usize;
    let mut dangling_event = 0usize;
    let mut lineage_mismatch = 0usize;
    for rec in &ws.log {
        for g in rec.parents.iter().chain(rec.kids.iter()) {
            event_refs += 1;
            if !ws.history.contains_key(&g.0) {
                dangling_event += 1;
            }
        }
        if matches!(rec.event, Event::Split | Event::Clone) {
            if rec.parents.len() != 1 {
                lineage_mismatch += 1;
            } else {
                for kid in &rec.kids {
                    let ok = ws
                        .history
                        .get(&kid.0)
                        .map(|p| {
                            p.parent == Some(rec.parents[0])
                                && p.event == rec.event
                                && p.iter == rec.iter
                        })
                        .unwrap_or(false);
                    if !ok {
                        lineage_mismatch += 1;
                    }
                }
            }
        }
    }

    // 5) 时间单调：事件/血统不能来自未来，父必须早于子，日志不能倒序；
    //    split / densify / prune 的父不能再出现在实体数组里（gid 被复用）。
    let mut future_event = 0usize;
    let mut future_prov = 0usize;
    let mut time_reversal = 0usize;
    let mut log_disorder = 0usize;
    for rec in &ws.log {
        if rec.iter > ws.iter {
            future_event += 1;
        }
    }
    for p in ws.history.values() {
        if p.iter > ws.iter {
            future_prov += 1;
        }
        if let Some(parent) = p.parent {
            if let Some(pp) = ws.history.get(&parent.0) {
                if pp.iter > p.iter {
                    time_reversal += 1;
                }
            }
        }
    }
    for w in ws.log.windows(2) {
        if w[0].iter > w[1].iter {
            log_disorder += 1;
        }
    }
    let mut dead_parents: BTreeSet<u32> = BTreeSet::new();
    for rec in &ws.log {
        if matches!(rec.event, Event::Split | Event::Densify | Event::Prune) {
            for p in &rec.parents {
                dead_parents.insert(p.0);
            }
        }
    }
    let resurrected = dead_parents.iter().filter(|g| live.contains(g)).count();

    // 6) 标签 id 必须在 labels 范围内，标签名不能重名。
    let mut bad_label = 0usize;
    for g in &ws.gs {
        if let Some(id) = g.label {
            if id as usize >= ws.labels.len() {
                bad_label += 1;
            }
        }
    }
    let mut names: BTreeSet<&str> = BTreeSet::new();
    let mut dup_names = 0usize;
    for name in &ws.labels {
        if !names.insert(name.as_str()) {
            dup_names += 1;
        }
    }

    vec![
        row(
            "Gid 唯一不复用",
            dup == 0 && next_ok,
            format!(
                "重复 {dup} 颗；next_gid {} / 最大 gid {}",
                ws.next_gid,
                max_live.max(max_hist)
            ),
            "重复=0；所有 gid < next_gid",
        ),
        row(
            "活体血统完整",
            missing_hist == 0 && prov_mismatch == 0,
            format!("缺 history {missing_hist} 颗；prov 不一致 {prov_mismatch} 颗"),
            "每颗在世 gid 都在 history 且 prov 一致",
        ),
        row(
            "父引用闭合",
            dangling_parent == 0,
            format!("父边 {parent_refs} 条；悬空/自指 {dangling_parent} 颗"),
            "parent 存在且不是自己",
        ),
        row(
            "事件引用闭合",
            dangling_event == 0 && lineage_mismatch == 0,
            format!(
                "引用 {event_refs} 条；悬空 {dangling_event}；split/clone 子父不一致 {lineage_mismatch}"
            ),
            "parents/kids 均在 history；split/clone 与 prov 一致",
        ),
        row(
            "生命周期单调",
            future_event == 0
                && future_prov == 0
                && time_reversal == 0
                && log_disorder == 0
                && resurrected == 0,
            format!(
                "未来事件 {future_event} / 未来血统 {future_prov} / 父子倒流 {time_reversal} / 日志乱序 {log_disorder} / 死父复活 {resurrected}"
            ),
            "iter ≤ 当前；父早于子；split/prune 父不在世",
        ),
        row(
            "标签索引",
            bad_label == 0 && dup_names == 0,
            format!("越界 label id {bad_label} 颗；重名 {dup_names} 个"),
            "label id < labels.len；名称不重",
        ),
    ]
}

/// 注入 5 处坏值，用来验证"断言真的会红"，而不是一张永远绿色的表。
pub fn corrupt_demo(ws: &WeightSet) -> WeightSet {
    let mut bad = ws.clone();
    if bad.gs.len() > 4 {
        // 1) 退化尺度 → Σ 不再正定、尺度下限也破
        bad.gs[0].scale = Vec3::new(0.0, 0.2, 0.2);
        // 2) 巨型 splat → 尺度上限破（场景对角线 30 m 量级，门限 3 m 左右）
        bad.gs[1].scale = Vec3::new(5.0, 5.0, 5.0);
        // 3) opacity 饱和 → 失去可微性
        let k = (bad.gs.len() as f32 * 0.025) as usize;
        for g in bad.gs.iter_mut().take(k) {
            g.opacity = 0.999;
        }
        // 4) NaN
        bad.gs[2].rest[0] = f32::NAN;
        // 5) 高阶 SH 接管颜色
        bad.gs[3].rest[24] = 0.8;
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{orbit_camera, testbed_scene};

    fn base() -> WeightSet {
        WeightSet::from_scene(&testbed_scene())
    }

    #[test]
    fn hash_is_order_independent() {
        let a = base();
        let mut b = a.clone();
        b.gs.reverse();
        assert_eq!(a.content_hash(), b.content_hash(), "哈希不该依赖数组顺序");
    }

    #[test]
    fn hash_sees_one_bit() {
        let a = base();
        let mut b = a.clone();
        b.gs[0].pos.x += 1e-6;
        assert_ne!(a.content_hash(), b.content_hash(), "改了一个浮点，哈希必须变");
    }

    #[test]
    fn split_records_lineage_and_reorders_indices() {
        let mut ws = base();
        let victim = ws.gs[10].gid;
        let kids = ws.split_splat(victim, 12000).expect("split 失败");
        assert_eq!(ws.get(kids[0]).unwrap().prov.parent, Some(victim));
        assert_eq!(ws.get(kids[1]).unwrap().prov.iter, 12000);
        assert!(ws.get(victim).is_none(), "split 后原 gid 应作废");
        // 原来第 10 槽现在装的是别人 —— 下标不再是身份
        assert_ne!(ws.gs[10].gid, victim);
        let idx = index_diff(&base(), &ws);
        assert!(idx.other_gid > 0);
    }

    #[test]
    fn gid_diff_is_small_where_index_diff_is_noise() {
        let mut a = base();
        let mut b = a.clone();
        for gid in [12u32, 40, 77, 120] {
            b.split_splat(Gid(gid), 12000);
        }
        a.iter = 0;
        b.iter = 12000;
        let gd = diff(&a, &b);
        let id = index_diff(&a, &b);
        assert_eq!(gd.added.len(), 8);
        assert_eq!(gd.removed.len(), 4);
        assert!(
            id.other_gid > gd.added.len() * 50,
            "下标 diff 只有 {} 个错位？应该远大于 gid diff 的 {}",
            id.other_gid,
            gd.added.len()
        );
    }

    #[test]
    fn invariants_are_green_on_scene_and_red_on_corruption() {
        let ws = base();
        let base_rows = param_invariants(&ws);
        assert!(base_rows.iter().all(|r| r.ok), "基线不该有红：{base_rows:?}");

        let bad = corrupt_demo(&ws);
        let rows = param_invariants(&bad);
        let red: Vec<&str> = rows.iter().filter(|r| !r.ok).map(|r| r.name.as_str()).collect();
        for want in ["Σ 对称正定", "尺度上限", "尺度下限", "opacity 饱和", "SH 各阶能量", "NaN / Inf"] {
            assert!(red.contains(&want), "注入坏值后「{want}」没红：{red:?}");
        }
    }

    #[test]
    fn identity_invariants_are_green_and_catch_tampering() {
        let mut ws = base();
        let victim = ws.gs[10].gid;
        ws.split_splat(victim, 12000).expect("split");
        ws.iter = 12000;
        let rows = identity_invariants(&ws);
        assert!(rows.iter().all(|r| r.ok), "合法快照应全绿：{rows:?}");

        let red = |rows: &[InvariantRow], name: &str| {
            rows.iter().any(|r| !r.ok && r.name == name)
        };
        let child = ws
            .history
            .iter()
            .find_map(|(g, p)| (p.parent == Some(victim)).then_some(Gid(*g)))
            .expect("split 子 gid");

        let mut dup = ws.clone();
        dup.gs.push(dup.gs[0].clone());
        assert!(red(&identity_invariants(&dup), "Gid 唯一不复用"));

        let mut next = ws.clone();
        next.next_gid = *next.history.keys().next_back().unwrap();
        assert!(red(&identity_invariants(&next), "Gid 唯一不复用"));

        let mut orphan = ws.clone();
        let live_gid = orphan.gs[0].gid;
        orphan.history.remove(&live_gid.0);
        assert!(red(&identity_invariants(&orphan), "活体血统完整"));

        let mut prov = ws.clone();
        prov.gs[0].prov.iter = 9999;
        assert!(red(&identity_invariants(&prov), "活体血统完整"));

        let mut parent = ws.clone();
        parent.history.get_mut(&child.0).unwrap().parent = Some(Gid(999_999));
        assert!(red(&identity_invariants(&parent), "父引用闭合"));

        let mut event = ws.clone();
        event.log.push(EventRec {
            iter: 12000,
            event: Event::Clone,
            parents: vec![Gid(999_999)],
            kids: vec![],
        });
        assert!(red(&identity_invariants(&event), "事件引用闭合"));

        let mut future = ws.clone();
        future.log.push(EventRec {
            iter: 13000,
            event: Event::Edit(EditChannel::Opacity),
            parents: vec![live_gid],
            kids: vec![],
        });
        assert!(red(&identity_invariants(&future), "生命周期单调"));

        let mut label = ws.clone();
        label.gs[0].label = Some(9);
        assert!(red(&identity_invariants(&label), "标签索引"));
    }

    #[test]
    fn channel_edits_stay_in_their_channel() {
        let ws = base();
        let gid = ws.gs[0].gid;
        let i = ws.find(gid).expect("gid");
        let scale = ws.with_scale(&[gid], 1.2);
        assert_ne!(scale.gs[i].scale.x, ws.gs[i].scale.x);
        assert_eq!(scale.gs[i].opacity, ws.gs[i].opacity);
        assert_eq!(scale.gs[i].pos.x, ws.gs[i].pos.x);
        assert_eq!(scale.iter, ws.iter + 1);

        let moved = ws.with_pos(&[gid], Vec3::new(0.1, 0.0, 0.0));
        assert_ne!(moved.gs[i].pos.x, ws.gs[i].pos.x);
        assert_eq!(moved.gs[i].scale.x, ws.gs[i].scale.x);
        assert_eq!(moved.gs[i].dc.x, ws.gs[i].dc.x);

        let sh = ws.with_sh_dc(&[gid], 0.5);
        assert_ne!(sh.gs[i].dc.x, ws.gs[i].dc.x);
        assert_eq!(sh.gs[i].pos.x, ws.gs[i].pos.x);
        assert_eq!(sh.gs[i].opacity, ws.gs[i].opacity);
    }

    #[test]
    fn edit_event_tags_roundtrip() {
        for ch in [
            EditChannel::Opacity,
            EditChannel::Scale,
            EditChannel::Pos,
            EditChannel::ShDc,
        ] {
            let tag = Event::Edit(ch).tag();
            assert_eq!(Event::parse(&tag), Event::Edit(ch), "tag {tag}");
        }
        assert_eq!(Event::parse("edit"), Event::Edit(EditChannel::Opacity));
    }

    #[test]
    fn change_audit_requires_event_coverage() {
        let base = base();
        let mut cand = base.clone();
        let gid = cand.gs[0].gid;
        cand.gs[0].scale.x *= 1.1;

        let before = audit_change(&base, &cand);
        assert_eq!(before.changed, 1);
        assert_eq!(before.removed, 0);
        assert!(!before.pass(0.9), "没有 edit 事件，改动必须被判为不可归因");
        assert_eq!(before.unexplained_changed, vec![gid]);

        // 点名了，但点的是 opacity；实际改的是 scale → 仍然不可归因。
        cand.log.push(EventRec {
            iter: cand.iter + 1,
            event: Event::Edit(EditChannel::Opacity),
            parents: vec![gid],
            kids: Vec::new(),
        });
        let wrong = audit_change(&base, &cand);
        assert_eq!(wrong.changed_explained, 0);
        assert_eq!(wrong.channel_mismatch, 1);
        assert_eq!(wrong.unexplained_channel, vec![gid]);
        assert!(!wrong.pass(0.9), "通道不符的事件不该通过");

        cand.log.last_mut().unwrap().event = Event::Edit(EditChannel::Scale);
        let after = audit_change(&base, &cand);
        assert_eq!(after.changed_explained, 1);
        assert_eq!(after.channel_mismatch, 0);
        assert!(after.pass(0.9), "edit:scale 点名 scale 改动后，同一处改动应通过");

        // 只打标签：元数据变化，不是改参数，也不该被要求有 edit 事件。
        let mut labeled = base.clone();
        labeled.assign_label(&[gid], "selected");
        let meta = audit_change(&base, &labeled);
        assert_eq!(meta.changed, 0);
        assert_eq!(meta.label_changed, 1);
        assert!(meta.pass(0.1), "纯标签选择不该判成权重变更");
    }

    #[test]
    fn snapshot_roundtrips() {
        let mut ws = base();
        ws.log.push(EventRec {
            iter: 1,
            event: Event::Edit(EditChannel::Opacity),
            parents: vec![Gid(1)],
            kids: vec![Gid(1)],
        });
        let cam = orbit_camera(20.0, 320, 180);
        let path = std::env::temp_dir().join("ws_roundtrip_test.wset");
        ws.save(&path, &cam).expect("save");
        let (back, back_cam) = WeightSet::load(&path).expect("load");
        assert_eq!(ws.content_hash(), back.content_hash(), "round-trip 必须逐位一致");
        assert_eq!(ws.len(), back.len());
        assert_eq!(back_cam.w, 320);
        assert_eq!(back_cam.h, 180);
        assert_eq!(back.tree_stats().roots, ws.tree_stats().roots);
        assert_eq!(back.log.len(), 1, "事件流必须随快照 round-trip");
        assert_eq!(back.log[0].event, Event::Edit(EditChannel::Opacity));
        assert_eq!(back.log[0].parents[0], Gid(1));
    }
}
