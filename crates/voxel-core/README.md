# voxel-core（404 建模核）

从 `VoxelForge-V3`（开发代号 404，Bevy 0.19 游戏）整仓抽出的**纯逻辑**核心：模块、装配、
旋转、放置、连接、网格、物理、水体、tick。`lib.rs` 第一行就是它的口径——**无 bevy 依赖**，
依赖只有 serde / ron / ahash，所以抽出来不需要改一行代码。

## 为什么在这里

404 的引擎层（23k 行 Bevy）不上传；能进渲染/建模库的是**不依赖引擎的那一半**。这一半就是
本 crate：它不知道"引擎"存在，只接受数据、吐数据。未来自研引擎接它时，只需要把
`Module`/`Assembly`/`Layout` 这些结构映到自己的场景图。

## 边界

- 有：`module`（种类/尺寸/挂点规则）、`assembly`（装配体、连接、布局、损伤、存盘）、
  `grid`/`placement`/`rotation`/`connect`（格与格的摆法）、`physics`/`water`/`tick`（纯数值模拟）
- 没有：渲染、输入、UI、网络、资源加载——那些在游戏仓的 `app`/`net`/`server` 里

## 验证

```
cargo test          # 含 tests/ 下 stress / fuzz / audit_fixes 全套
```

来源：`D:\KF\VoxelForge-V3\crates\core`（2026-12-01 抽取，代码逐字未改）。
