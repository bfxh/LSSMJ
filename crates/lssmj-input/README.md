# lssmj-input

D-03 的**输入路由 v0**：把平台壳的原始输入映射成 `lssmj-view::InputEvent`，并用当前帧的命中表补上 `hit`。

## 边界

- 只依赖 `lssmj-view`，不依赖 winit、wgpu 或引擎。
- 平台壳负责采集原始输入（winit / 平台原生）；本 crate 负责“坐标 → 命中 id → 事件”。
- 不拥有焦点策略、IME 候选窗口、快捷键系统；这些归平台壳或上层。
- v0 的 `InputEvent` 只有 `kind` / `hit` / `text`：pointer 阶段、key 名、wheel 增量都放在 `text`，等 view-api 扩展后再拆字段。

## 用法

```rust
use lssmj_input::{InputRouter, RawInput};

let mut router = InputRouter::new(0, frame_output.hits.clone());
let event = router.route(RawInput::PointerDown { x: 120.0, y: 40.0 });
backend.push_input(event);
```

## 验收

```bash
cd crates/lssmj-input
cargo test --locked
```

测试覆盖：重叠矩形取最上层、命中表外返回 `None`、pointer down 建立 focus 且 key/text 复用、切帧后失效 focus 被清理。
