//! 旋转表（24 态，矩阵单源——数学单源原则）。

use crate::module::{Face, Vec3i};

/// 3x3 整数旋转矩阵（行主序）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RotMat(pub [[i8; 3]; 3]);

impl RotMat {
    pub const IDENTITY: RotMat = RotMat([[1, 0, 0], [0, 1, 0], [0, 0, 1]]);

    pub fn apply_to_coord(&self, v: Vec3i) -> Vec3i {
        Vec3i(
            (self.0[0][0] as i32)
                .saturating_mul(v.0)
                .saturating_add((self.0[0][1] as i32).saturating_mul(v.1))
                .saturating_add((self.0[0][2] as i32).saturating_mul(v.2)),
            (self.0[1][0] as i32)
                .saturating_mul(v.0)
                .saturating_add((self.0[1][1] as i32).saturating_mul(v.1))
                .saturating_add((self.0[1][2] as i32).saturating_mul(v.2)),
            (self.0[2][0] as i32)
                .saturating_mul(v.0)
                .saturating_add((self.0[2][1] as i32).saturating_mul(v.1))
                .saturating_add((self.0[2][2] as i32).saturating_mul(v.2)),
        )
    }

    pub fn apply_to_face(&self, f: Face) -> Face {
        face_from_dir(self.apply_to_coord(f.dir())).expect("主轴保持") // PANIC-OK: 数学不变量——旋转矩阵把主轴向量映到主轴向量，face_from_dir 必有解
    }

    pub fn inverse(&self) -> RotMat {
        RotMat([
            [self.0[0][0], self.0[1][0], self.0[2][0]],
            [self.0[0][1], self.0[1][1], self.0[2][1]],
            [self.0[0][2], self.0[1][2], self.0[2][2]],
        ])
    }

    /// 组合（self ∘ other）——固定 3×3 矩阵乘法，索引遍历可读性最佳
    #[allow(clippy::needless_range_loop)]
    pub fn compose(&self, other: &RotMat) -> RotMat {
        let mut out = [[0i8; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let mut s = 0i32;
                for k in 0..3 {
                    s += self.0[i][k] as i32 * other.0[k][j] as i32;
                }
                out[i][j] = s as i8;
            }
        }
        RotMat(out)
    }

    pub fn pow(&self, n: u32) -> RotMat {
        let mut out = RotMat::IDENTITY;
        for _ in 0..(n % 4) {
            out = out.compose(self);
        }
        out
    }
}

fn face_from_dir(v: Vec3i) -> Option<Face> {
    match (v.0, v.1, v.2) {
        (0, 1, 0) => Some(Face::Top),
        (0, -1, 0) => Some(Face::Bottom),
        (0, 0, -1) => Some(Face::North),
        (0, 0, 1) => Some(Face::South),
        (1, 0, 0) => Some(Face::East),
        (-1, 0, 0) => Some(Face::West),
        _ => None,
    }
}

pub fn gen_rotations() -> Vec<RotMat> {
    let rx = RotMat([[1, 0, 0], [0, 0, -1], [0, 1, 0]]);
    let ry = RotMat([[0, 0, 1], [0, 1, 0], [-1, 0, 0]]);
    let rz = RotMat([[0, -1, 0], [1, 0, 0], [0, 0, 1]]);
    let mut set: Vec<RotMat> = Vec::new();
    for a in 0..4u32 {
        for b in 0..4u32 {
            for c in 0..4u32 {
                let m = ry.pow(a).compose(&rx.pow(b)).compose(&rz.pow(c));
                if !set.contains(&m) {
                    set.push(m);
                }
            }
        }
    }
    set
}

pub fn rotations_24() -> &'static Vec<RotMat> {
    use std::sync::OnceLock;
    static R: OnceLock<Vec<RotMat>> = OnceLock::new();
    R.get_or_init(gen_rotations)
}

/// 旋转模块局部格并重新锚定到最小角，保证模块围绕自身占用体积旋转。
pub fn rotated_local_cells(cells: &[Vec3i], rot: u8) -> Vec<Vec3i> {
    if cells.is_empty() || rot >= 24 {
        return Vec::new();
    }
    let m = rotations_24()[rot as usize];
    let raw: Vec<Vec3i> = cells.iter().map(|&c| m.apply_to_coord(c)).collect();
    let min = raw
        .iter()
        .fold(Vec3i(i32::MAX, i32::MAX, i32::MAX), |mut min, c| {
            min.0 = min.0.min(c.0);
            min.1 = min.1.min(c.1);
            min.2 = min.2.min(c.2);
            min
        });
    raw.into_iter().map(|c| c - min).collect()
}

/// 与 `rotated_local_cells` 使用同一锚点变换连接点格坐标。
pub fn rotated_local_coord(cells: &[Vec3i], cell: Vec3i, rot: u8) -> Vec3i {
    if cells.is_empty() || rot >= 24 {
        return cell;
    }
    let m = rotations_24()[rot as usize];
    let min = cells.iter().map(|&c| m.apply_to_coord(c)).fold(
        Vec3i(i32::MAX, i32::MAX, i32::MAX),
        |mut min, c| {
            min.0 = min.0.min(c.0);
            min.1 = min.1.min(c.1);
            min.2 = min.2.min(c.2);
            min
        },
    );
    m.apply_to_coord(cell) - min
}

/// 绕 Y 轴 +90° 后的旋转索引（R 键：在 24 态表中精确查找）
pub fn rotate_y_90_idx(rot: u8) -> u8 {
    rotate_idx(rot, RotMat([[0, 0, 1], [0, 1, 0], [-1, 0, 0]]))
}

/// 绕 X 轴 +90°，供六面旋转交互使用。
pub fn rotate_x_90_idx(rot: u8) -> u8 {
    rotate_idx(rot, RotMat([[1, 0, 0], [0, 0, -1], [0, 1, 0]]))
}

/// 绕 Z 轴 +90°，供六面旋转交互使用。
pub fn rotate_z_90_idx(rot: u8) -> u8 {
    rotate_idx(rot, RotMat([[0, -1, 0], [1, 0, 0], [0, 0, 1]]))
}

fn rotate_idx(rot: u8, axis: RotMat) -> u8 {
    if rot >= 24 {
        return rot;
    }
    let next = rotations_24()[rot as usize].compose(&axis);
    rotations_24()
        .iter()
        .position(|m| *m == next)
        .unwrap_or(rot as usize) as u8
}

/// 前置复合（左复合）：新朝向 = axis ∘ R[rot]。
/// 整车绕世界轴旋转时，模块世界朝向 R[rot] 变为 axis·R[rot]——
/// 必须用左复合。旧实现误用右复合 R[rot]·axis（两者只在 axis 与
/// R[rot] 可交换时相等，24 态中 20 种不交换），导致 rotate_vehicle_y
/// 后 mounts 与 cells 脱钩、存档往返车变形。
pub fn rotate_idx_prepend(rot: u8, axis: RotMat) -> u8 {
    if rot >= 24 {
        return rot;
    }
    let next = axis.compose(&rotations_24()[rot as usize]);
    rotations_24()
        .iter()
        .position(|m| *m == next)
        .unwrap_or(rot as usize) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotations_24_orthonormal_distinct() {
        let r = rotations_24();
        assert_eq!(r.len(), 24);
        let mut seen = std::collections::HashSet::new();
        for m in r {
            let det = m.0[0][0] * (m.0[1][1] * m.0[2][2] - m.0[1][2] * m.0[2][1])
                - m.0[0][1] * (m.0[1][0] * m.0[2][2] - m.0[1][2] * m.0[2][0])
                + m.0[0][2] * (m.0[1][0] * m.0[2][1] - m.0[1][1] * m.0[2][0]);
            assert_eq!(det, 1, "det=1 保定向");
            assert!(seen.insert(*m), "去重");
        }
    }
    #[test]
    fn apply_to_face_roundtrip() {
        for m in rotations_24() {
            for f in Face::ALL {
                let f2 = m.apply_to_face(f);
                let back = m.inverse().apply_to_face(f2);
                assert_eq!(back, f);
            }
        }
    }
    #[test]
    fn coord_rotate_roundtrip() {
        let m = rotations_24()[5];
        let v = Vec3i(2, 3, 4);
        assert_eq!(m.inverse().apply_to_coord(m.apply_to_coord(v)), v);
    }

    #[test]
    fn rotate_y_90_idx_four_times_identity() {
        let mut r = 0u8;
        for _ in 0..4 {
            r = rotate_y_90_idx(r);
        }
        assert_eq!(rotations_24()[r as usize], RotMat::IDENTITY);
    }

    #[test]
    fn multi_cell_rotation_keeps_local_min_at_zero() {
        let cells = [Vec3i(0, 0, 0), Vec3i(1, 0, 0)];
        let rot = rotate_y_90_idx(0);
        let rotated = rotated_local_cells(&cells, rot);
        assert!(rotated.contains(&Vec3i(0, 0, 0)));
        assert!(rotated.contains(&Vec3i(0, 0, 1)));
        assert_eq!(
            rotated_local_coord(&cells, Vec3i(0, 0, 0), rot),
            Vec3i(0, 0, 1)
        );
        assert_eq!(
            rotated_local_coord(&cells, Vec3i(1, 0, 0), rot),
            Vec3i(0, 0, 0)
        );
    }
}
