//! BFS 规模性能门：root 分量与孤岛升格随格数的代价上界。

use super::*;

/// ---- 性能尺子（防复杂度回归）----
/// O(V·E) 全表扫 → O(V+E) 邻接表的回归护栏：
/// 500 模块链 + 100 次断边事件。旧实现在此规模约秒级，新实现毫秒级。
/// 上限取 2.0s（宽裕 3 个数量级，防 CI 抖动误报），超过即说明复杂度退化。
#[test]
fn perf_root_component_bfs_scale() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    for i in 1..500i32 {
        a.place("nexus.b", Vec3i(i, 0, 0), 0).unwrap();
    }
    let start = std::time::Instant::now();
    for i in 1..=100u32 {
        // 从链中间断边：每次都触发 root_component + 全图连通分量 + 孤岛收尾
        let root = a.root.unwrap();
        let mid = i * 3;
        a.damage_connection(root, mid, 1000.0).unwrap_or_default();
    }
    let elapsed = start.elapsed();
    eprintln!("perf_root_component_bfs_scale: {elapsed:?}");
    assert!(
        elapsed.as_secs_f32() < 2.0,
        "BFS 复杂度疑似退化到全表扫: {elapsed:?}"
    );
}

/// B 键成立载具路径的回归护栏：5000 散落相邻模块 promote。
/// 旧实现格邻接 O(N·V) + 边重建 O(V²) 在此规模为秒级~十秒级；
/// 新实现两者均 O(V)。上限 2.0s（宽裕数个数量级，防 CI 抖动）。
#[test]
fn perf_promote_island_bfs_scale() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    for i in 0..5000i32 {
        // 散落但格邻接连成链（promote 前无载具归属）
        a.place_free("nexus.b", Vec3i(i, 0, 0), 0).unwrap();
    }
    let start = std::time::Instant::now();
    let first = a.modules.keys().copied().min().unwrap();
    let (v, comp) = a.promote_island(first).expect("promote 5000 链");
    let elapsed = start.elapsed();
    eprintln!("perf_promote_island_bfs_scale: {elapsed:?}");
    assert!(
        elapsed.as_secs_f32() < 2.0,
        "promote 复杂度疑似退化: {elapsed:?}"
    );
    // 全体收编 + 边表重建完整（链 = N-1 条边）；成员清单与实际归属一致
    assert_eq!(comp.len(), 5000);
    assert_eq!(a.modules.values().filter(|m| m.vehicle == v).count(), 5000);
    assert_eq!(a.edges.len(), 4999);
}
