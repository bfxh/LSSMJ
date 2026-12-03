# vf-raster —— CPU 光栅器（一帧，只为出图）

不是渲染器，是**验收件**：把前几格的参数真正落到一张图上，证明相机/显影/色域/光照这条链能闭合。

从**格 9** 起，相机、信号与画质档**只有一个来源**：`vf_gfx::RenderPlan`。这个 crate 里不再有第二套曝光/镜头/bloom/AA 默认值。

```
Lens::project → 三角光栅（边函数 + 透视正确插值 + z-buffer + 法线 G-buffer）
→ 夜雨场景（点光 + 4 采样射线-盒体阴影 + 程序化材质 + GGX + 雾）
→ 显影：畸变 → 暗角 → 色差 → 曝光 → SSR → bloom → RGC → ACES 拟合 → sRGB
        → 雨痕 → 颗粒 → 4:2:0 色度 → 量化
→ 自写 PNG（stored deflate）
```

`out/night_rain.png`（高）、`out/night_rain_low.png`（低），960×540；高档在 2×（1920×1080）渲染后盒式降采样，428 个三角形。

## 实测（单线程，release，格 9）

| 项 | 低 | 中 | 高 | 极致 |
|---|---:|---:|---:|---:|
| 超采样（plan.aa） | 1× | 2× | 2× | 2× |
| Bloom 强度（plan.bloom） | 关 | 0.120 | 0.180 | 0.240 |
| SSR（plan.ssr） | 关 | 开 | 开 | 开 |
| 光栅 + 着色 | 148.6 ms | 592.8 ms | 593.0 ms | 592.7 ms |
| 显影（含 4:2:0） | 196.8 ms | 201.4 ms | 202.2 ms | 202.0 ms |
| PNG | 11.1 ms | 11.1 ms | 11.4 ms | 11.3 ms |
| 合计 | **356.5 ms** | **805.3 ms** | **806.6 ms** | **805.9 ms** |
| 等效帧率 | 2.81 fps | 1.24 fps | 1.24 fps | 1.24 fps |
| 1080p60 预算 | 16.667 ms | 16.667 ms | 16.667 ms | 16.667 ms |

**这不是实时**：差约 48 倍。超采样 4 倍像素 + 每像素 4 条阴影射线仍是主因；GPU 上这两项都是常数级。

## 格 9 做了什么：计划接管像素

| 改动 | 内容 |
|---|---|
| `Develop::from_plan(plan, scene_gain)` | 显影参数的唯一入口：镜头、畸变/暗角/色差、ISO/颗粒、曝光档、色域压缩、4:2:0、量化位深、Bloom、SSR |
| `ssaa_for_plan(plan)` | `plan.aa` → 本渲染器的超采样倍数（FXAA 档 1×，SMAA/TAA 档 2×） |
| `RenderPlan` 新增 `ssr` | 之前 SSR 只在 `BackendCaps` 里，计划无法表达；现由画质档给值，`degraded()` 跟能力表联动 |
| 曝光公式 | `2^(−EV100+stops)/1.2 × (ISO/100) × scene_gain`——ISO 第一次真的进曝光，不再只是颗粒旋钮 |
| 4:2:0 色度 | 显示编码之后做 YCbCr 4:2:0；重建时"往中性灰收缩"而不是逐通道 clamp，**亮度严格不变** |
| 镜头开关 | `camera.enabled=false` 只跳畸变/暗角/色差，曝光与信号照旧（沿用格 4 的约定） |
| 判据 | `vf-raster` 测试 14 → **19**：曝光 1 档 ×2、ISO800 ×8、镜头开关只动边缘、4:2:0 不动 luma、4bit ≤16 级、低档 1×/高档 2× |

### 数字（`out/q9_plan.csv`）

- **曝光 +1 档 = ×2.0000**：证明曝光真的从计划来，不是另一个常数。
- **低 vs 高：4237 个像素差 >8（0.817%），最大差 117**。差异集中在边缘（低档 1× 锯齿回来了）和灯头（低档无 bloom）。
- **中 / 极致 vs 高：只有 101 / 50 个像素差 >8**（0.019% / 0.010%），差在 bloom 强度 0.12/0.24 与 0.18 之间。
  **这是个真结论**：High/Ultra 特有的 SSAO、级联阴影、体积雾、接触阴影、DoF、动态模糊，CPU 版一个都没实现，所以"高"和"极致"目前几乎同图。

## 计划字段消费表（哪些接了、哪些没接）

**已消费**

`camera.enabled / lens / distortion / vignette / ca / grain / iso / exposure_stops / gamut_compress / chroma_420 / quantize_bits`、`exposure_ev100`、`bloom.intensity`、`ssr`、`aa`（仅决定 1×/2×）。

**未消费（诚实列出）**

| 字段 | 原因 |
|---|---|
| `bloom.low_frequency_boost` / `max_mip_dimension` | 这套 bloom 是单级 1/4 分辨率 + 两遍高斯，没有 Bevy 的 mip 链，没有对应物 |
| `aa` 的具体算法 | FXAA / SMAA / TAA 都没写；2×2 盒式超采样只是顶替 |
| `ssao` / `shadow` / `contact_shadows` / `volumetric_steps` / `depth_of_field` / `motion_blur` | CPU 版未实现，计划里给了值也没人接 |
| `sky` / `sun_lux` / `sun_color` / `fog` / `grading` / `tonemap` / `underwater` | 场景仍是自带的夜街光照与雾；这些字段留给格 10（场景物理化） |
| `camera.rolling_shutter` | 单帧静态图没有时间轴，无从表现 |

所以现在的状态是：**显影与画质档已经单源，场景光/雾/天穹仍是资产自带**。范围缩小了，但不是零。

## 单位桥：`NIGHT_STREET_GAIN = 1210.63`

这套调试场景的灯是按"灯头 95"写的，不是 20000 cd，辐亮度不按 cd/m² 记账。物理曝光公式和任意单位之间必须有座桥。标定方式是冻结上一版成片亮度：

```
2^(−11.6) / 1.2 × (800/100) × 1210.63 = 2.6000
```

**它不是曝光旋钮**。改它等于改场景单位；等场景按 cd/m² 重写后，这个常数必须回到 1。`exposure_comes_from_the_plan` 测试钉住的是"曝光只认计划，不认第二个常数"。

## 已知局限（这张图能证明什么、不能证明什么）

1. **能证明**：投影/畸变/暗角/ACES/RGC/阴影/SSR/bloom/AA/GGX/程序化材质/颗粒/4:2:0/量化全链闭合，且相机与画质参数由计划单源驱动，每项都有数值判据。
2. **不能证明**：像不像现实。几何仍是盒子拼的：没有倒角、没有法线贴图、没有接触阴影、没有体积光；车是三个方块（车不做，见下）。
3. 材质是 **value noise 调参**，不是扫描贴图：没有纹理过滤、没有各向异性、没有污渍遮罩的层次。
4. GGX 是单次散射、无 multi-scatter；峰值 clamp 6.0 是防 firefly 的权宜，会压掉最亮的镜面中心。
5. 阴影是**解析盒体阴影**，不是 shadow map：只有盒子能挡光，窗户/薄片不投影；4 采样只够软边，不够半影渐变。`RenderPlan::shadow` 的四级级联参数无人消费。
6. SSR 只在朝上的面做，40 步、无 hi-z、无粗糙度模糊；屏幕外的东西直接丢。
7. Bloom 阈值常数 1.0，不随曝光变；`low_frequency_boost` 没接。
8. PNG 是 stored block，约 1.5 MB；只用于"能打开验证"，不是交付格式。
9. **颗粒变明显了**：上一版把 `Grain` 振幅乘了 0.5（隐藏的第二参数），格 9 改成按计划全幅——ISO800 是 ±3.4%。这是计划接管"信号损伤"的副作用，不是回归。
10. 4:2:0 是后处理里的一次 YCbCr 变换，不是真正的色度平面存储；边缘饱和色会往中性灰收缩（保亮度），和硬件编码器的取舍不完全一样。

**边界（用户明确）**：车不做。不建车模、不做车漆、不调车身材质；场景里的车保持占位。

## 跑

```powershell
cd crates\vf-raster
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test
cargo run --release --example night_rain   # 写 out\night_rain.png / night_rain_low.png / q9_plan.csv
```
