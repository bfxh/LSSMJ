# vf-raster —— 第一版 CPU 光栅器（一帧，只为出图）

不是渲染器，是**验收件**：把前几格的参数真正落到一张图上，证明相机/显影/色域这条链能闭合。

```
Lens::project → 三角光栅（边函数 + 透视正确插值 + z-buffer）
→ 夜雨场景（点光 + 湿地面 + 雾）
→ 显影：畸变 → 暗角 → 色差 → 曝光 → RGC → ACES 拟合 → sRGB → 雨痕 → 颗粒 → 8bit
→ 自写 PNG（stored deflate）
```

`out/night_rain.png`，960×540，428 个三角形，commit 时同目录另有 `out/q7_raster.csv`。

## 实测（单线程，release）

| 项 | 值 |
|---|---:|
| 光栅 + 着色 | 56.9 ms |
| 显影 | 198.6 ms |
| PNG 编码 | 11.2 ms |
| 合计 | **266.6 ms（3.75 fps）** |
| 1080p60 预算 | 16.667 ms |

**这不是实时**：差 16 倍。瓶颈不是三角形（428 个），是每像素的 `undistort` 迭代、`powf` 与 `srgb_encode`——这些在 GPU 上就是一次采样或一条指令；CPU 版的意义是给出正确的参考像素，不是给出帧率。

## 已知局限（这张图能证明什么、不能证明什么）

1. **能证明**：投影/畸变/暗角/ACES/RGC/颗粒/量化这条链是通的，且色域压缩确实把负通道拉回来了（见 `q6_rgc.csv`）。
2. **不能证明**：像不像现实。几何是盒子拼的，没有倒角、没有真实材质、没有阴影（车底的暗块是水洼，不是影子）、没有 SSR（湿地面反射是镜像点光的假拉丝）、没有 bloom（灯的辉光是自发光面片）、雨是屏幕空间划痕。
3. 没有裁剪、没有背面剔除、没有多采样；相机后面的三角形直接丢弃。
4. 显影里的畸变用 24 次定点迭代（`Distortion::undistort`），是精度过剩，也是主要开销之一。
5. PNG 是 stored block，文件 1.5 MB；它只用于"能打开验证"，不是交付格式。

## 跑

```powershell
cd crates\vf-raster
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test
cargo run --release --example night_rain   # 写 out\night_rain.png + out\q7_raster.csv
```
