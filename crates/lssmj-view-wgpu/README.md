# lssmj-view-wgpu

D-03 的 **wgpu 30 无头后端 v0**：消费 `lssmj-view::SceneFrame`，画到 `Rgba8Unorm` 纹理，回读像素并输出 `FrameOutput { pixels_hash, hits }`。

## 边界

- 这是**离屏/无头**后端，不接窗口、交换链、显示面；显示面集成仍归 `lssmj-render`。
- 与 `lssmj-view-cpu` 共用 `build_draw_list()`；v0 只画实例投影方块与 UI 实心矩形，不做材质/网格/光照。
- 不依赖引擎；引擎只通过 `ViewBackend` trait 调用。

## 对照

`wgpu_matches_cpu_on_same_scene` 在存在 wgpu 适配器时跑：

- CPU 与 GPU 使用同一份 `SceneFrame`；
- 断言 `pixels_hash` 与 `hits` 完全一致；
- 同一适配器两次提交 `FrameOutput` 一致。

无适配器时测试打印 `skip: no wgpu adapter` 并返回，不伪装成通过。

## 验收

```bash
cd crates/lssmj-view-wgpu
cargo test --locked
```

3 个测试：CPU 参考确定性、GPU↔CPU 像素对齐、GPU 同适配器确定性。
