# lssmj-view

D-03 的**权威视图契约**：`ViewSnapshot` / `SceneFrame` / `FrameOutput` / `InputEvent` / `ViewBackend`。

## 归属

- 本 crate 属于 **LSSMJ**，是视图侧契约的唯一正本。
- 依赖边界：**只允许依赖主库**；当前为零依赖（后续需要 `FrameId` 等原语时再接主库公开 API）。**绝不依赖 `trit-engine`**。
- 引擎侧 `30-engine/code/crates/trit-view-adapter` 只做 `WorldPos → InstanceView` 的适配；最终应改为对本 crate 的 re-export。

## 版本

`VIEW_API_VERSION = "view-api/0"`。不兼容变更升 major，并更新引擎侧 golden case。

## 验收

```bash
cd crates/lssmj-view
cargo test
```

覆盖：

- 线性插值；
- `SceneFrame::validate` 拒绝非法 `alpha` / 非有限数；
- 假后端两次提交结果一致、命中表一致；
- ID 前缀与版本号稳定。
