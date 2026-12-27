# lssmj-view-cpu

D-03 的 **CPU 像素参考后端**：把 `lssmj-view::SceneFrame` 画成确定性的 RGBA8 缓冲，输出 `FrameOutput { pixels_hash, hits }`。

## 作用

- 作为 `lssmj-view-wgpu` 的像素级 golden：同一份 `SceneFrame`、同一份整数 draw list，CPU 与 GPU 的 `pixels_hash` 必须一致。
- 不依赖 wgpu；CI 可在无 GPU 环境运行。
- 只做 v0 调试渲染：实例画成投影后的 6×6 方块，UI 画成实心矩形；真正材质/网格管线仍归 `lssmj-render`。

## 共享的整数 draw list

`build_draw_list()` 输出 `DrawQuad { x0, y0, x1, y1, rgba }`，CPU 与 wgpu 后端都消费它，避免两套光栅口径。

## 验收

```bash
cd crates/lssmj-view-cpu
cargo test --locked
```

4 个测试：纯 clear、UI 矩形 + 命中表、实例投影到中心、两次提交确定性。
