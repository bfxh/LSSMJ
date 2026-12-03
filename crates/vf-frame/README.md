# vf-frame —— 帧构造核（相机/色彩/近场光照）

404 的"像被拍下来"那一层。**零 bevy、零 GPU、零第三方渲染依赖**（只有 glam 做向量）。

拆的是三件在引擎里通常被混在一起的事：

| 模块 | 回答什么 | 关键 API |
|---|---|---|
| `camera` | 这台机器（焦距/画幅/光圈/快门/ISO）会拍出什么几何与曝光 | `Lens`、`Distortion`、`Vignette`、`LateralCa`、`RollingShutter`、`ev_scene`/`ev_camera`、`AutoExposure` |
| `color` | 线性场景怎么变成"一段视频" | `aces_filmic`、`shoulder_filmic`、`srgb_encode`、`quantize8`、`Grain`、`chroma_subsample_420` |
| `light` | 阴影为什么该是软的 | `pcss_penumbra_world`、`DepthTile::blocker_avg`、`contact_ao`、`HeightField::gtao`、`march_ssr` |

## 实测（`out/q1-3_measure.csv`，`cargo run --example measure`）

| 指标 | 值 | 判据 |
|---|---:|---|
| 24mm 全画幅横向视场 | 73.74° | — |
| 1920 宽像素焦距 | 1280 px | — |
| 畸变往返残差（k1=.12/k2=-.03/k3=.004, r≤.8） | < 1e-6 | < 1e-5 |
| 90% 半对角暗角 | −1.459 EV | −1.7±0.3 |
| 横向色差（r=900px, 1.5e-3） | 1.35 px | — |
| 卷帘斜移（1 rad/s, 20 ms） | ±12.8 px | 线性 |
| 晴天 16 偏差 | −0.234 档 | \|bias\|<0.3 |
| 自动曝光 0.3 s 收敛量 | 1.264 档（目标 1.26） | ±0.15 |
| 自动曝光 0.3 s 释放量 | 0.280 档 | <0.8 |
| ACES 近似：18% 灰 | 0.2669 | 0.2–0.32 |
| 全链 18% 灰（ACES→sRGB） | 0.5535 | 0.45–0.62 |
| 8 bit 量化最大误差 | 0.001961 | ≤1/510 |
| ISO400 颗粒 std | 0.013844 | √(a²/3) |
| PCSS 半影（blocker=2m, r=0.5m, gap 1/2/4m） | 0.5 / 1.0 / 2.0 m | 线性 |
| 接触阴影（falloff=0.1m） | gap0→0；0.05→0.393；0.1→0.632；0.3→0.950 | e 指数 |
| GTAO 平地 / 坑底 | 1.000 / 0.419 | 平地=1，坑<0.75 |
| SSR 命中步（厚度 1.5）/ 厚度 0.5 拒绝 | 10 / 0（拒） | 位置与厚度 |

## 格 4：相机进入计划（在 `vf-gfx`）

`vf_gfx::RenderPlan` 新增 `camera: CameraPlan`（镜头/机身/信号的一次性快照），`BackendCaps` 新增 `lens_model` 能力位。关掉镜头只置 `camera.enabled=false`，**不动** ISO / 曝光 / 颗粒 / 8bit——那些是传感器与记录仪，不是镜片。装配入口 `assemble_with_camera(...)`，老 `assemble(...)` 用默认 bodycam(ISO100)。



ACES 近似把 18% 灰抬到 0.553，比标准 0.461 亮 0.263 档——这不是"风格"，是错。新增 `shoulder_filmic(x, knee, white)`：`knee` 以下**严格线性**，只有高光进 shoulder。

| 曲线 | 18% 灰（sRGB） | 1.0 输入 | 4.0 输入 |
|---|---:|---:|---:|
| 目标（线性→sRGB） | 0.4614 | 1.000 | 1.000 |
| ACES 近似（Narkowicz） | 0.5535（+19.96%，+0.263 EV） | 0.9082 | 0.9882 |
| 校准 shoulder（knee .75 / white 4） | **0.4614（精确）** | 0.9008 | 0.9877 |

高光压缩量几乎一致（差 <0.01），差别全在中灰。结论：**要"像视频"，先钉中灰再谈 film look**；ACES 近似保留给"故意要电影感"的档。

## 已知局限（别当结论用）

1. **ACES 仍是解析近似**（Narkowicz），不是 RRT+ODT；它偏亮 20% 的问题已由 `shoulder_filmic` 给出可对账的替代，但真正的 RRT+ODT 48-nodule 拟合 / LUT 还没做。
2. **GTAO 是 CPU 核算版**，用于定判据与回归，不是 GPU 实现；真实版本要加双边滤波与半分辨率。
3. **SSR 是一维厚度判定核**，验证"何时算命中、何时该拒"，不含法线/粗糙度门限与二分修正。
4. **PCSS 只算了半影宽度与遮挡均值**，没有做方差过滤（blocker 深度方差决定过滤核大小），那一步要等有真实深度缓冲再补。
5. **卷帘只有行时间差**，没有做真实的多时刻采样；高速横摇时的"果冻"要靠多帧子采样或后处理位移。

## 跑

```powershell
cd crates\vf-frame
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test
cargo run --example measure   # 输出 csv 到 stdout
```

格 4/5 的测量件在 `crates/vf-gfx`：

```powershell
cd crates\vf-gfx
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test                     # 41 个（含相机计划 3 个）
cargo run --example measure_camera   # 写 out\q4-q5_measure.csv
```
