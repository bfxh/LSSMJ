//! 边挂点暴露：2x1 全格暴露、旋转后仍暴露、多边候选覆盖、双 2x1 边角相接。

use super::*;

/// 边缘挂点：2x1 每个格都定义挂点，内部面必须被过滤，暴露面全部保留
#[test]
fn edge_mounts_on_2x1_all_cells_exposed() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    let id = a.place_root("nexus.b2e", Vec3i(0, 0, 0), 0).unwrap();
    let md = &a.modules[&id];
    // 12 个定义挂点 - 2 个内部面 = 10 个暴露挂点，覆盖两个格
    assert_eq!(md.mounts.len(), 10);
    assert!(md.mounts.iter().any(|w| w.cell == Vec3i(0, 0, 0)));
    assert!(md.mounts.iter().any(|w| w.cell == Vec3i(1, 0, 0)));
    // 内部面不出现
    assert!(
        !md.mounts
            .iter()
            .any(|w| w.cell == Vec3i(0, 0, 0) && w.face == Face::East)
    );
    assert!(
        !md.mounts
            .iter()
            .any(|w| w.cell == Vec3i(1, 0, 0) && w.face == Face::West)
    );
}

#[test]
fn rotated_2x1_edge_mounts_still_exposed() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    let rot = voxel_core::rotation::rotate_y_90_idx(0);
    let id = a.place_root("nexus.b2e", Vec3i(0, 0, 0), rot).unwrap();
    let md = &a.modules[&id];
    assert_eq!(md.mounts.len(), 10);
    // 绕 Y 90° 后归一为 (0,0,0),(0,0,1)：相邻的 South/North 面是内部面。
    assert!(
        !md.mounts
            .iter()
            .any(|w| w.cell == Vec3i(0, 0, 0) && w.face == Face::South)
    );
    assert!(
        !md.mounts
            .iter()
            .any(|w| w.cell == Vec3i(0, 0, 1) && w.face == Face::North)
    );
}

/// 候选吸附必须包含 2x1 两端的边缘外侧位置
#[test]
fn snap_candidates_cover_2x1_both_edges() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    a.place_root("nexus.b2e", Vec3i(0, 0, 0), 0).unwrap();
    let cands = a.snap_candidates("nexus.b2e");
    // East 端（cell(1,0,0) East 挂点）外侧 = (2,0,0)；West 端外侧 = (-2,0,0)
    assert!(
        cands.iter().any(|(c, _)| *c == Vec3i(2, 0, 0)),
        "缺少 East 边缘候选"
    );
    assert!(
        cands.iter().any(|(c, _)| *c == Vec3i(-2, 0, 0)),
        "缺少 West 边缘候选"
    );
}

/// 两个 2x1 首尾相接（边缘挂点 East/West 互吸）
#[test]
fn two_2x1_connect_at_edges() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    a.place_root("nexus.b2e", Vec3i(0, 0, 0), 0).unwrap();
    // 第二个 2x1 从 (2,0,0) 开始，West 端贴第一个 East 端
    let id = a
        .place_with_vehicle("nexus.b2e", Vec3i(2, 0, 0), 0, 1)
        .unwrap();
    assert_eq!(a.len(), 2);
    assert_eq!(a.modules[&id].vehicle, 1);
    assert_eq!(a.edges.len(), 1);
}

/// 24 旋转 × 多格模块：每个旋转下暴露挂点数量恒定，且相邻格都可连接
#[test]
fn all_rotations_multi_cell_mounts_stable() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    for rot in 0..24u8 {
        let mut b = Assembly::new();
        b.register(def_b2_edge("nexus.b2e"));
        let id = b.place_root("nexus.b2e", Vec3i(0, 0, 0), rot).unwrap();
        assert_eq!(b.modules[&id].mounts.len(), 10, "rot={} 挂点数异常", rot);
        assert_eq!(b.modules[&id].cells.len(), 2, "rot={} 占用格数异常", rot);
    }
}

/// L 形模块拿起→放回多次，不丢模块（无挂点模块的往返）
#[test]
fn pick_place_roundtrip_l_shape_100x() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.register(def_l("nexus.l"));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let mut cur = a.place_free("nexus.l", Vec3i(5, 0, 5), 0).unwrap();
    for _ in 0..100 {
        let md = a.modules.get(&cur).expect("L 形应在装配中").clone();
        a.remove(cur).unwrap();
        let n = a.len();
        let mut restored = false;
        for rot in 0..24u8 {
            if let Ok(nid) = a.place_free("nexus.l", md.origin, rot) {
                cur = nid;
                restored = true;
                break;
            }
        }
        assert!(restored, "L 形放回失败");
        assert_eq!(a.len(), n + 1);
        assert_invariants(&a);
    }
}
