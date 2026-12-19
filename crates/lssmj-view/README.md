# lssmj-view

D-03 的**权威视图契约**：`ViewSnapshot` / `SceneFrame` / `FrameOutput` / `InputEvent` / `ViewBackend`。

## 归属

- 本 crate 属于 **LSSMJ**，是视图侧契约的唯一正本。
- 依赖边界：**只允许依赖主库**；当前为零依赖（后续需要 `FrameId` 等原语时再接主库公开 API）。**绝不依赖 `trit-engine`**。
- 引擎侧 `30-engine/code/crates/trit-view-adapter` 只做 `WorldPos → InstanceView` 的适配；最终应改为对本 crate 的 re-export。

## 版本

`VIEW_API_VERSION = "view-api/1"`。v1 把 `InstanceView::shape` 升为正式形状槽：`ShapeView::Box { half_m }` / `ShapeView::Capsule { radius_m, half_height_m }`，单位米、精确尺寸，`None` 仍走旧的 asset / envelope 路径。形状槽是不兼容的结构体字段变更，因此 major 从 0 升到 1；引擎侧 golden case 与 `flags` 兼容 hint 已同步。

## 验收

```bash
cd crates/lssmj-view
cargo test
```

覆盖：

- 线性插值；
- `ShapeView` 的盒 / 胶囊尺寸与合法性；
- `SceneFrame::validate` 拒绝非法 `alpha` / 非有限数 / 非正或非有限形状；
- 假后端两次提交结果一致、命中表一致；
- ID 前缀与版本号稳定。
