# vf-raster —— 第一版 CPU 光栅器（一帧，只为出图）

不是渲染器，是**验收件**：把前几格的参数真正落到一张图上，证明相机/显影/色域/光照这条链能闭合。

```
Lens::project → 三角光栅（边函数 + 透视正确插值 + z-buffer + 法线 G-buffer）
→ 夜雨场景（点光 + 4 采样射线-盒体阴影 + 程序化材质 + GGX + 雾）
→ 显影：畸变 → 暗角 → 色差 → 曝光 → SSR → bloom → RGC → ACES 拟合 → sRGB → 雨痕 → 颗粒 → 8bit
→ 自写 PNG（stored deflate）
```

`out/night_rain.png`，输出 960×540，渲染在 2×（1920×1080）后盒式降采样，428 个三角形。

## 实测（单线程，release）

| 项 | 值 |
|---|---:|
| 光栅 + 着色（含 4× 超采样、阴影、GGX） | 600.5 ms |
| 显影（含 SSR + bloom） | 200.2 ms |
| PNG 编码 | 11.0 ms |
| 合计 | **811.7 ms（1.23 fps）** |
| 1080p60 预算 | 16.667 ms |

**这不是实时**：差 50 倍。超采样 4 倍像素 + 每像素 4 条阴影射线是 CPU 上一秒一帧的直接原因；GPU 上这两项都是常数级。

## 这一格加了什么

| 特性 | 做法 | 判据 |
|---|---|---|
| 阴影 | 4 采样射线-盒体求交（slab），灯按 0.64×0.44 面光源采样 | `scene::tests` 断言车下可见度 <0.3、开阔地 >0.9、阴影亮度 <0.8 倍 |
| SSR | 屏幕空间 40 步 march，`depth ± 0.9m` 命中；只对朝上的湿面 | 车尾灯在水洼里出现竖向红色倒影 |
| Bloom | 1/4 分辨率亮度阈值 1.0 + 两遍 5-tap 高斯 | 灯头出现溢出 |
| AA | 2×2 超采样 + 盒式降采样 | 边缘锯齿消失 |
| G-buffer | 额外存世界法线，供 SSR 用 | — |
| 程序化材质 | 世界坐标 value noise 调 albedo / roughness（沥青、水洼、墙、金属） | 沥青 roughness 0.080–0.651、均值 0.252；albedo 0.035–0.068 |
| GGX | Cook-Torrance `D*G*F/(4 N·L N·V)` 替换 Blinn；`1/(d²+0.35)` 衰减 | 正对峰值：r=.02 → 6.0（被 clamp），r=.2 → 1.99，r=.6 → 0.025 |

材质实测在 `out/q8_material.csv`（`cargo run --example measure_material`）。

## 已知局限（这张图能证明什么、不能证明什么）

1. **能证明**：投影/畸变/暗角/ACES/RGC/阴影/SSR/bloom/AA/GGX/程序化材质/颗粒/量化全链闭合，且每项都有数值判据。
2. **不能证明**：像不像现实。几何仍是盒子拼的：没有倒角、没有法线贴图、没有接触阴影、没有体积光；车是三个方块，水洼是矩形面片（车不做，见下）。
3. 材质是 **value noise 调参**，不是扫描贴图：没有纹理过滤、没有各向异性、没有污渍遮罩的层次。
4. GGX 是单次散射、无 multi-scatter；峰值 clamp 6.0 是防 firefly 的权宜，会压掉最亮的镜面中心。
5. 阴影是**解析盒体阴影**，不是 shadow map：只有盒子能挡光，窗户/薄片不投影；4 采样只够软边，不够半影渐变。
6. SSR 只在朝上的面做，40 步、无 hi-z、无粗糙度模糊；屏幕外的东西直接丢（回退天空色）。
7. Bloom 阈值常数 1.0，不随曝光变；没有镜头 dirt，也没有 anamorphic 拉丝。
8. PNG 是 stored block，1.5 MB；只用于"能打开验证"，不是交付格式。

**边界（用户明确）**：车不做。不建车模、不做车漆、不调车身材质；场景里的车保持占位。

## 跑

```powershell
cd crates\vf-raster
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test
cargo run --release --example night_rain   # 写 out\night_rain.png + out\q7_raster.csv
```
