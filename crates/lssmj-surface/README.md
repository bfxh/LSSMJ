# lssmj-surface

D-03 的**显示面后端 v0**：持有 `wgpu::Surface`、swapchain 配置、resize 与 present。

## 边界

- **窗口归平台壳**：调用方创建窗口与 `wgpu::Surface<'static>`，本 crate 只接管 surface 配置、渲染与提交。
- **离屏归 `lssmj-view-wgpu`**：需要像素级 golden / 无窗口运行时用那个 crate；本 crate 的 `pixels_hash` 是 **draw-list hash**，因为 surface 纹理通常不可回读。
- 不依赖引擎；只实现 `ViewBackend`。

## 用法

```rust
let window: std::sync::Arc<winit::window::Window> = /* platform shell */;
let instance = wgpu::Instance::new(
    wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone())),
);
let surface = instance.create_surface(window.clone())?;
let mut backend = lssmj_surface::SurfaceBackend::new(&instance, surface, 1280, 720)?;
backend.resize(1920, 1080);
backend.submit(&scene_frame)?;
```

## 验收

```bash
cd crates/lssmj-surface
cargo test --locked
cargo run --example window
```

当前 2 个测试覆盖：sRGB surface format 选择、draw-list hash 的确定性与场景敏感性。

真实窗口示例 `examples/window.rs` 已在本机跑通（NVIDIA RTX 4060 Ti，Bgra8UnormSrgb）：初始 800×600，窗口 resize 触发 `Surface::configure` 后继续 present（含程序化 1024×768 resize），120 帧无错误；`Esc`/关闭退出。
