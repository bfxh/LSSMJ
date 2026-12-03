# vf-frame —— 帧构造核（相机/色彩/近场光照）

404 的"像被拍下来"那一层。**零 bevy、零 GPU、零第三方渲染依赖**（只有 glam 做向量）。

拆的是三件在引擎里通常被混在一起的事：

| 模块 | 回答什么 | 关键 API |
|---|---|---|
| `camera` | 这台机器（焦距/画幅/光圈/快门/ISO）会拍出什么几何与曝光 | `Lens`、`Distortion`、`Vignette`、`LateralCa`、`RollingShutter`、`ev_scene`/`ev_camera`、`AutoExposure` |
| `color` | 线性场景怎么变成"一段视频" | `aces_filmic`、`aces_fitted`、`shoulder_filmic`、`srgb_encode`、`quantize8`、`Grain`、`chroma_subsample_420` |
| `light` | 阴影为什么该是软的 | `pcss_penumbra_world`、`DepthTile::blocker_avg`、`contact_ao`、`HeightField::gtao`、`march_ssr` |
| `gamut` | 越界像素怎么修，而不是硬 clamp | `GamutCompress::compress`（ACES 参考色域压缩 RGC） |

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



## 格 5：中灰校准与真实 ACES（`out/q4-q5_measure.csv`、`out/q5b_aces.csv`）

ACES 近似（Narkowicz）把 18% 灰抬到 0.553，比标准 0.461 亮 **+0.263 档**；换成 Hill 的 RRT+ODT 拟合（两个 3×3 + 逐通道有理式，见 `ACES_INPUT`/`ACES_OUTPUT`），18% 灰反倒落到 0.358，比标准**暗 −0.364 档**。所以"ACES 偏亮 20%"是**近似**的锅，真实 ACES 是偏暗的（它有真正的 S 形对比）。

| 曲线 | 18% 灰（sRGB） | 1.0 输入 | 4.0 输入 |
|---|---:|---:|---:|
| 目标（线性→sRGB） | 0.4614 | 1.000 | 1.000 |
| Narkowicz 近似 | 0.5535（+0.263 EV） | 0.9082 | 0.9882 |
| Hill 真实拟合 | 0.3585（−0.364 EV） | 0.8090 | 0.9589 |
| Hill 拟合 + 增益 1.4619（+0.548 EV） | **0.4614** | 0.8708 | 0.9746 |
| 校准 shoulder（knee .75 / white 4） | **0.4614** | 0.9008 | 0.9877 |

用法：`aces_fitted(rgb)` 是真实拟合；要让中灰对上，就在曝光侧乘 `ACES_MID_GREY_GAIN`（或给 `CameraPlan::exposure_stops` 加 0.548）。中性灰过完整矩阵路径的偏色量实测 `1.07e-6`，可忽略。

**为什么不做 3D LUT**：这套拟合是「两个 3×3 + 逐通道有理式」，本质可分离；3D LUT 只是把同一函数重新采样，精度不升，反多 1 MB 文件与采样噪声。需要 LUT 的是 gamut mapping（ACES 2 的 JMh 压缩），那是另一条线。

## 格 6：ACES 参考色域压缩（`out/q6_rgc.csv`）

按 ACES RGC 官方规范实现（`GamutCompress`，默认参数 l=[1.147, 1.264, 1.312] / t=[0.815, 0.803, 0.880] / p=1.2），逐通道按"离中性轴距离"压缩，不做感知色域映射。已在 `CameraPlan` 里默认开启（`gamut_compress: Some(ACES_REFERENCE)`）。

合成 4096 个 HDR 高饱和样本（含负通道）实测：

| 指标 | 裸 clamp | RGC |
|---|---:|---:|
| 仍有负通道的像素 | — | 1679 → **1088**（−35%） |
| 最负通道 | −3.1125 | **−0.3272** |
| 色相漂移 最大 / 平均 | **59.54° / 17.83°** | **21.99° / 3.01°** |

RGC 不把全部像素拉回域内：官方设计的 `l` 只保证"limit 值映射到 1.0"，**超过 limit 的仍留在域外**（规范原话）。它买的是色相稳定性，不是"零越界"。

## 已知局限（别当结论用）

1. **Hill 拟合不是 ACES 官方 RRT+ODT**：官方是 CTL 里的复杂模块（含 highlight roll-off、gamut compress），Hill 只把中性轴与整体对比拟合到一条有理式。18% 灰、白点、S 形对比都对上了，但**没做 gamut mapping**，高饱和色会偏。
2. **中灰校准是曝光侧的**：`ACES_MID_GREY_GAIN` 等于把曝光抬高 0.548 档，会连噪声基底一起抬；真机靠 EI 与 ODT 白点定义解决，不是乘常数。
3. **GTAO 是 CPU 核算版**，用于定判据与回归，不是 GPU 实现；真实版本要加双边滤波与半分辨率。
4. **SSR 是一维厚度判定核**，验证"何时算命中、何时该拒"，不含法线/粗糙度门限与二分修正。
5. **PCSS 只算了半影宽度与遮挡均值**，没有做方差过滤（blocker 深度方差决定过滤核大小），那一步要等有真实深度缓冲再补。
6. **卷帘只有行时间差**，没有做真实的多时刻采样；高速横摇时的"果冻"要靠多帧子采样或后处理位移。
7. **RGC 参数是在 ACEScg 上统计的**，这里在工作线性 RGB 上按同一公式执行：算子对，阈值不再有 AP1 下的原始含义；要严格对账先转 AP1。
8. **RGC 不保证零越界**：超过 `limit` 的像素仍为负，8bit 编码时仍会被 clamp；要彻底消掉得再叠软裁或真正的 gamut mapping。

## 跑

```powershell
cd crates\vf-frame
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test
cargo run --example measure   # 输出 csv 到 stdout
cargo run --example measure_aces  # 真实 ACES 拟合，写 out\q5b_aces.csv
cargo run --example measure_rgc   # 色域压缩，写 out\q6_rgc.csv
```

格 4/5 的测量件在 `crates/vf-gfx`：

```powershell
cd crates\vf-gfx
$env:CARGO_TARGET_DIR = 'D:\KF\.target-vf-frame'
cargo test                     # 41 个（含相机计划 3 个）
cargo run --example measure_camera   # 写 out\q4-q5_measure.csv
```
