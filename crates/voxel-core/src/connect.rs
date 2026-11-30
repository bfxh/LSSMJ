//! 连接点（小方块）语义：暴露面判定 + 渲染提示。

use crate::module::{Face, Vec3i};
use std::collections::HashSet;

/// 判定某 cell 的某面是否暴露（相邻无占用格 = 外面）
/// V3：连接点只出现在暴露面（用户铁律：只对外面有效）
pub fn is_exposed(cell: Vec3i, face: Face, occ: &HashSet<Vec3i>) -> bool {
    !occ.contains(&face.neighbor(cell))
}

/// 收集某模块全部暴露面（占用格集合 → 可放连接点的面）
pub fn exposed_faces(cells: &[Vec3i]) -> Vec<(Vec3i, Face)> {
    let occ: HashSet<Vec3i> = cells.iter().copied().collect();
    let mut out = Vec::new();
    for &c in cells {
        for f in Face::ALL {
            if is_exposed(c, f, &occ) {
                out.push((c, f));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_cube_all_faces_exposed() {
        let f = exposed_faces(&[Vec3i(0, 0, 0)]);
        assert_eq!(f.len(), 6);
    }
    #[test]
    fn two_cubes_hide_shared_face() {
        let f = exposed_faces(&[Vec3i(0, 0, 0), Vec3i(1, 0, 0)]);
        // 共 12 面，共享面 2 个隐藏 → 10 暴露
        assert_eq!(f.len(), 10);
    }
    #[test]
    fn l_shape_exposed() {
        let cells = vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(0, 0, 1)];
        let f = exposed_faces(&cells);
        assert!(!f.is_empty());
    }
}
