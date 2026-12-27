//! 三值符号场（Inside / Null / Outside）与三态 Surface Nets 提取。
//!
//! 与二值等值面不同，`Null` 是「薄壳带 / 断路」而不是一个普通的负值：
//! 提取只把 `Inside` 与「非 Inside（Null / Outside）」之间的边界当作壳面，
//! 这样 Inside | Null | Outside 的薄壁只会生成单层界面，而不会被解释成实体。

/// 三值符号：负侧 Inside、壳带 Null、正侧 Outside。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i8)]
pub enum TriSign {
    Inside = -1,
    Null = 0,
    Outside = 1,
}

impl TriSign {
    fn slot(self) -> usize {
        match self {
            Self::Inside => 0,
            Self::Null => 1,
            Self::Outside => 2,
        }
    }
}

/// 纯三值符号场，`n × n × n` 个体素。
#[derive(Clone, Debug)]
pub struct SignField3D {
    n: u32,
    signs: Vec<TriSign>,
}

impl SignField3D {
    /// 用同一符号填满整个 `n × n × n` 场。
    pub fn filled(n: u32, sign: TriSign) -> Self {
        let len = (n as usize).saturating_pow(3);
        Self {
            n,
            signs: vec![sign; len],
        }
    }

    /// 设置体素 `(x, y, z)` 的符号；越界坐标忽略。
    pub fn set(&mut self, x: u32, y: u32, z: u32, sign: TriSign) {
        if let Some(i) = self.index(x, y, z) {
            self.signs[i] = sign;
        }
    }

    /// 读取体素符号；越界返回 `Outside`。
    pub fn get(&self, x: u32, y: u32, z: u32) -> TriSign {
        self.index(x, y, z)
            .map_or(TriSign::Outside, |i| self.signs[i])
    }

    /// `[inside, null, outside]` 三态计数。
    pub fn counts(&self) -> [usize; 3] {
        let mut out = [0usize; 3];
        for &s in &self.signs {
            out[s.slot()] += 1;
        }
        out
    }

    fn index(&self, x: u32, y: u32, z: u32) -> Option<usize> {
        let n = self.n;
        (x < n && y < n && z < n)
            .then(|| (z as usize * n as usize + y as usize) * n as usize + x as usize)
    }
}

/// 三值符号 + 逐体素平均有符号距离的混合场。
#[derive(Clone, Debug)]
pub struct MixedSignField {
    n: u32,
    signs: Vec<TriSign>,
    dists: Vec<f32>,
}

impl MixedSignField {
    /// 初始化为 `Outside`，距离为 `NaN`（无票）。
    pub fn new(n: u32) -> Self {
        let len = (n as usize).saturating_pow(3);
        Self {
            n,
            signs: vec![TriSign::Outside; len],
            dists: vec![f32::NAN; len],
        }
    }

    /// 设置体素 `(x, y, z)` 的符号与平均有符号距离；越界坐标忽略。
    pub fn set(&mut self, x: u32, y: u32, z: u32, sign: TriSign, dist: f32) {
        if let Some(i) = self.index(x, y, z) {
            self.signs[i] = sign;
            self.dists[i] = dist;
        }
    }

    /// 读取体素；越界返回 `(Outside, NaN)`。
    pub fn get(&self, x: u32, y: u32, z: u32) -> (TriSign, f32) {
        self.index(x, y, z)
            .map_or((TriSign::Outside, f32::NAN), |i| {
                (self.signs[i], self.dists[i])
            })
    }

    /// `[inside, null, outside]` 三态计数。
    pub fn counts(&self) -> [usize; 3] {
        let mut out = [0usize; 3];
        for &s in &self.signs {
            out[s.slot()] += 1;
        }
        out
    }

    fn index(&self, x: u32, y: u32, z: u32) -> Option<usize> {
        let n = self.n;
        (x < n && y < n && z < n)
            .then(|| (z as usize * n as usize + y as usize) * n as usize + x as usize)
    }
}

/// 三态提取结果；`indices` 为三角形索引，`quads` 为原始四边形数。
#[derive(Clone, Debug, Default)]
pub struct SurfaceMesh {
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub quads: usize,
}

#[derive(Clone, Copy)]
struct Sample {
    sign: TriSign,
    dist: f32,
}

fn is_inside(sign: TriSign) -> bool {
    matches!(sign, TriSign::Inside)
}

/// 从纯三值符号场提取单层壳面（顶点放在单元内跨界边中点平均处）。
pub fn extract_surface(field: &SignField3D, origin: [f32; 3], h: f32) -> SurfaceMesh {
    extract(
        field.n,
        origin,
        h,
        |i| Sample {
            sign: field.signs[i],
            dist: f32::NAN,
        },
        false,
    )
}

/// 从符号 + 距离混合场提取单层壳面（顶点用平均有符号距离插值）。
pub fn extract_surface_mixed(field: &MixedSignField, origin: [f32; 3], h: f32) -> SurfaceMesh {
    extract(
        field.n,
        origin,
        h,
        |i| Sample {
            sign: field.signs[i],
            dist: field.dists[i],
        },
        true,
    )
}

const EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

fn grid_index(n: usize, x: usize, y: usize, z: usize) -> usize {
    (z * n + y) * n + x
}

fn cell_index(m: usize, x: usize, y: usize, z: usize) -> usize {
    (z * m + y) * m + x
}

fn corner_offset(c: usize) -> [usize; 3] {
    [c & 1, (c >> 1) & 1, (c >> 2) & 1]
}

fn push_quad(indices: &mut Vec<u32>, quads: &mut usize, ids: [u32; 4], flip: bool) {
    if ids.contains(&u32::MAX) {
        return;
    }
    let ids = if flip {
        [ids[0], ids[3], ids[2], ids[1]]
    } else {
        ids
    };
    indices.extend_from_slice(&[ids[0], ids[1], ids[2], ids[0], ids[2], ids[3]]);
    *quads += 1;
}

#[allow(clippy::needless_range_loop)]
fn extract<F>(n: u32, origin: [f32; 3], h: f32, sample: F, use_distance: bool) -> SurfaceMesh
where
    F: Fn(usize) -> Sample,
{
    if n < 2 {
        return SurfaceMesh::default();
    }
    let n = n as usize;
    let m = n - 1;
    let mut cell_vertices = vec![u32::MAX; m * m * m];
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut quads = 0usize;

    // 每个活跃单元生成一个顶点（Surface Nets）。
    for z in 0..m {
        for y in 0..m {
            for x in 0..m {
                let mut samples = [Sample {
                    sign: TriSign::Null,
                    dist: f32::NAN,
                }; 8];
                let mut inside_mask = 0u8;
                for (c, s) in samples.iter_mut().enumerate() {
                    let o = corner_offset(c);
                    *s = sample(grid_index(n, x + o[0], y + o[1], z + o[2]));
                    if is_inside(s.sign) {
                        inside_mask |= 1 << c;
                    }
                }
                if inside_mask == 0 || inside_mask == 0xff {
                    continue;
                }
                let mut sum = [0.0f32; 3];
                let mut cnt = 0u32;
                for &(a, b) in &EDGES {
                    if ((inside_mask >> a) & 1) == ((inside_mask >> b) & 1) {
                        continue;
                    }
                    let oa = corner_offset(a);
                    let ob = corner_offset(b);
                    let ca = [(x + oa[0]) as f32, (y + oa[1]) as f32, (z + oa[2]) as f32];
                    let cb = [(x + ob[0]) as f32, (y + ob[1]) as f32, (z + ob[2]) as f32];
                    let mut t = 0.5f32;
                    if use_distance {
                        let da = samples[a].dist;
                        let db = samples[b].dist;
                        if da.is_finite() && db.is_finite() {
                            let denom = da - db;
                            if denom.abs() > 1e-6 {
                                t = (da / denom).clamp(0.0, 1.0);
                            }
                        }
                    }
                    for k in 0..3 {
                        sum[k] += ca[k] + (cb[k] - ca[k]) * t;
                    }
                    cnt += 1;
                }
                if cnt == 0 {
                    continue;
                }
                let inv = 1.0 / cnt as f32;
                let p = [
                    origin[0] + sum[0] * inv * h,
                    origin[1] + sum[1] * inv * h,
                    origin[2] + sum[2] * inv * h,
                ];
                let id = positions.len() as u32;
                positions.push(p);
                cell_vertices[cell_index(m, x, y, z)] = id;
            }
        }
    }

    // 每条跨界网格边连接其四周的 4 个单元顶点，形成一个四边形。
    for z in 1..m {
        for y in 1..m {
            for x in 0..m {
                let a = is_inside(sample(grid_index(n, x, y, z)).sign);
                let b = is_inside(sample(grid_index(n, x + 1, y, z)).sign);
                if a != b {
                    let ids = [
                        cell_vertices[cell_index(m, x, y - 1, z - 1)],
                        cell_vertices[cell_index(m, x, y, z - 1)],
                        cell_vertices[cell_index(m, x, y, z)],
                        cell_vertices[cell_index(m, x, y - 1, z)],
                    ];
                    push_quad(&mut indices, &mut quads, ids, !a);
                }
            }
        }
    }
    for z in 1..m {
        for y in 0..m {
            for x in 1..m {
                let a = is_inside(sample(grid_index(n, x, y, z)).sign);
                let b = is_inside(sample(grid_index(n, x, y + 1, z)).sign);
                if a != b {
                    let ids = [
                        cell_vertices[cell_index(m, x - 1, y, z - 1)],
                        cell_vertices[cell_index(m, x - 1, y, z)],
                        cell_vertices[cell_index(m, x, y, z)],
                        cell_vertices[cell_index(m, x, y, z - 1)],
                    ];
                    push_quad(&mut indices, &mut quads, ids, !a);
                }
            }
        }
    }
    for z in 0..m {
        for y in 1..m {
            for x in 1..m {
                let a = is_inside(sample(grid_index(n, x, y, z)).sign);
                let b = is_inside(sample(grid_index(n, x, y, z + 1)).sign);
                if a != b {
                    let ids = [
                        cell_vertices[cell_index(m, x - 1, y - 1, z)],
                        cell_vertices[cell_index(m, x, y - 1, z)],
                        cell_vertices[cell_index(m, x, y, z)],
                        cell_vertices[cell_index(m, x - 1, y, z)],
                    ];
                    push_quad(&mut indices, &mut quads, ids, !a);
                }
            }
        }
    }

    SurfaceMesh {
        positions,
        indices,
        quads,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_single_layer_surface() {
        let mut f = SignField3D::filled(5, TriSign::Outside);
        for z in 1..4 {
            for y in 1..4 {
                for x in 1..4 {
                    f.set(x, y, z, TriSign::Inside);
                }
            }
        }
        let c = f.counts();
        assert_eq!(c, [27, 0, 125 - 27]);

        let mesh = extract_surface(&f, [0.0; 3], 1.0);
        assert!(!mesh.positions.is_empty());
        assert_eq!(mesh.indices.len(), mesh.quads * 6);
        assert!(!mesh.indices.is_empty());
    }

    #[test]
    fn mixed_field_keeps_counts_and_extracts() {
        let mut f = MixedSignField::new(4);
        for z in 0..4 {
            for y in 0..4 {
                for x in 0..4 {
                    if x == 0 || x == 3 {
                        f.set(x, y, z, TriSign::Inside, -0.5);
                    } else if x == 1 || x == 2 {
                        f.set(x, y, z, TriSign::Null, 0.0);
                    } else {
                        f.set(x, y, z, TriSign::Outside, 0.5);
                    }
                }
            }
        }
        assert_eq!(f.counts(), [2 * 16, 2 * 16, 0]);
        let mesh = extract_surface_mixed(&f, [0.0; 3], 1.0);
        assert_eq!(mesh.indices.len(), mesh.quads * 6);
    }
}
