//! LSSMJ 资产管线：纹理、PBR 材质与网格/骨骼动画模型。
//!
//! 本 crate 只处理 CPU 侧数据，不依赖 scene/ui/view/app：
//! 1. [`ImageAsset`]：严格 PNG → RGBA8 解码（CRC/Adler-32 校验、尺寸/字节上限、有界错误）；
//! 2. [`TextureLibrary`]：有界纹理库（默认 64 张 / 256 MiB），提供包根约束的文件加载；
//! 3. [`MaterialSpec`] / [`MaterialLibrary`]：PBR 数值校验与夹取（含法线贴图强度、
//!    不透明度 alpha 与 IBL 缩放）、基础色/法线纹理引用交叉校验；
//! 4. [`ModelAsset`] / [`ModelLibrary`]：glTF 2.0 / GLB 网格与骨骼动画导入（LBS 求值）、
//!    有界模型库（默认 32 个 / 总顶点 1 000 000 / 文件 64 MiB）；
//! 5. [`AssetLibrary`]：纹理 + 材质 + 模型的组合入口与资产→模型绑定；
//! 6. [`AssetManifest`]：内容清单（JSON，`deny_unknown_fields` + 字节/条目/路径上限）
//!    声明式绑定 asset id → 纹理 / 模型 / 材质；[`AssetManifest::load_under`] 与
//!    [`AssetLibrary::from_manifest`] 先校验清单、再按清单顺序经 `*_under` 加载文件、
//!    后插入材质并闭环校验，失败整体 `Err` 不返回半成品库；
//! 7. [`AssetHotReload`]：清单 + 引用文件的内容指纹热重载（调用方轮询）。每次
//!    [`AssetHotReload::poll`] 重新哈希清单与全部引用 PNG/GLB（不只看 mtime）：
//!    无变化 `Ok(None)`；有变化且重载成功返回候选 [`ReloadCandidate`]（当前库不变），
//!    调用方应用到后端成功后再 [`AssetHotReload::commit`]；重载失败返回 `Err` 并保留
//!    旧库/旧指纹，下次 `poll` 继续重试。
//!
//! # 示例
//!
//! ```
//! use lssmj_assets::{AssetLibrary, ImageAsset, MaterialSpec, TextureId};
//!
//! let mut assets = AssetLibrary::new();
//! assets
//!     .materials
//!     .insert(
//!         7,
//!         MaterialSpec {
//!             base_color_texture: Some(TextureId(1)),
//!             ..MaterialSpec::default()
//!         },
//!     )
//!     .expect("material");
//! assert!(assets.validate().is_err()); // 纹理 1 尚未加载
//!
//! assets
//!     .textures
//!     .insert(TextureId(1), ImageAsset::new_rgba(1, 1, vec![255; 4]).unwrap())
//!     .unwrap();
//! assert!(assets.validate().is_ok());
//! ```
//!
//! 内容清单（JSON）解析与字段映射：
//!
//! ```
//! use lssmj_assets::{AssetManifest, MaterialSpec, TextureId};
//!
//! let manifest = AssetManifest::from_json(
//!     r#"{"materials":[{"asset":1,"base_color":[0.72,0.86,1.0,1.0],"metallic":0.15,
//!         "roughness":0.82,"emissive":[0,0,0],"emissive_strength":0.0,
//!         "texture":1,"model":null,"uv_scale":8.0}]}"#,
//! )
//! .expect("manifest");
//! assert_eq!(manifest.materials.len(), 1);
//! assert_eq!(
//!     manifest.materials[0].to_material_spec(),
//!     MaterialSpec {
//!         base_color: [0.72, 0.86, 1.0, 1.0],
//!         metallic: 0.15,
//!         roughness: 0.82,
//!         emissive: [0.0, 0.0, 0.0],
//!         emissive_strength: 0.0,
//!         base_color_texture: Some(TextureId(1)),
//!         uv_scale: 8.0,
//!         normal_texture: None,
//!         normal_strength: 1.0,
//!         alpha: 1.0,
//!         ibl_scale: 1.0,
//!     }
//! );
//! ```
//!
//! 典型热重载循环（详见 [`AssetHotReload`]）：
//!
//! ```no_run
//! use lssmj_assets::{AssetError, AssetHotReload};
//!
//! # fn apply_to_backend(_library: &lssmj_assets::AssetLibrary) -> Result<(), ()> { Ok(()) }
//! # fn frame(hot: &mut AssetHotReload) -> Result<(), AssetError> {
//! if let Some(candidate) = hot.poll()? {
//!     if apply_to_backend(candidate.library()).is_ok() {
//!         hot.commit(candidate); // 应用成功后才切换当前库
//!     }
//!     // 应用失败：丢弃候选，旧库与旧指纹保留，下次 poll 再次给出候选。
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # 模型支持范围
//!
//! [`ModelAsset::from_glb`] 只接受 **glTF 2.0 二进制（GLB 2.0）**；一个文件解析为
//! **一个索引网格**：按场景先序取**第一个可渲染 mesh 节点**，其全部三角 primitive
//! （TRIANGLES / STRIP / FAN）依次合并，点/线 primitive 跳过。蒙皮只使用该节点
//! 绑定的**第一个（唯一）skin**；动画读取全部片段存为 [`AnimationClip`]，但
//! [`ModelAsset::evaluate`] 只采样**第 0 个片段**（循环取模时长，通道在关键帧范围外
//! 夹取）。静态模型烘焙 mesh 节点全局变换；蒙皮模型按 glTF 规范忽略 mesh 节点
//! 自身变换，LBS 输出 glTF 模型空间顶点（最多 4 权重；法线用上 3x3 加权后归一化）。
//!
//! GPU 蒙皮只读接口：[`ModelAsset::gpu_skin_frame`] 返回每关节列主序蒙皮矩阵
//! （`jointGlobal * inverseBind`，与 [`ModelAsset::evaluate`] 共用同一时间采样），
//! [`ModelAsset::rest_vertices`] 暴露基础绑定顶点（含 `joints`/`weights`），
//! [`ModelAsset::skin_joint_count`] 给出关节槽位数（非蒙皮为 0 / `None`）；
//! [`ModelLibrary::iter`] 只读遍历全部已加载模型，供渲染器重建不可变 GPU 网格缓存。
//!
//! 明确不支持（详见 [`ModelAsset`]、[`ModelLibrary`] 文档）：**morph targets、
//! 多材质分组、纹理解码**（纹理由已有 [`TextureLibrary`] / [`AssetLibrary`] 加载并与
//! 材质绑定）、稀疏访问器、外部/data-URI 缓冲、Draco 等扩展、点/线图元。
//!
//! # 限制
//!
//! - 默认单图 4096×4096、解码后 64 MiB；纹理库默认 64 张、合计 256 MiB；
//!   材质库默认 1024 条；模型默认 20 万顶点 / 100 万索引 / 64 MiB 文件，模型库
//!   默认 32 个 / 总顶点 1 000 000。均可通过 `*Limits` / `with_*` 调整。
//! - 清单上限：JSON 文件/文本 256 KiB、单路径 256 字节、条目数与默认库容量一致
//!   （纹理 64 / 模型 32 / 材质 1024）；`AssetManifest::from_json` 只做结构与数值校验，
//!   引用闭环（材质→纹理、资产→模型）在加载时完成。
//! - `load_png_under` / `load_glb_under` / 清单加载做词法 + canonicalize 包根校验，防
//!   `..`、绝对路径与符号链接逃逸，但不防御并发不可信写者（TOCTOU）。
//! - 材质纹理引用与资产模型绑定允许“先引用后加载”，最终由
//!   [`AssetLibrary::validate`] 闭环；[`AssetManifest::load_under`] /
//!   [`AssetLibrary::from_manifest`] 整体加载，失败不返回半成品库。
//! - 热重载由调用方轮询（[`AssetHotReload::poll`]），无后台线程、无文件系统通知、
//!   无防抖；每次 `poll` 全量读取并哈希清单与引用文件（上限同默认库读取上限）。
//!   指纹为 FNV-1a 64 非加密摘要，仅用于变更检测；不做依赖图与增量 GPU 更新，
//!   任何变化都整体重载出新的 [`AssetLibrary`]，是否切换由候选/`commit` 控制。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod error;
mod hot_reload;
mod image;
mod library;
mod manifest;
mod material;
mod math;
mod model;
mod path_guard;
mod skin;
mod texture;

pub use error::{AssetError, AssetResult, Detail};
pub use hot_reload::{AssetFingerprint, AssetHotReload, ReloadCandidate};
pub use image::{ImageAsset, ImageLimits};
pub use library::AssetLibrary;
pub use manifest::{AssetManifest, MaterialEntry, ModelEntry, TextureEntry};
pub use material::{
    MAX_EMISSIVE_STRENGTH, MAX_IBL_SCALE, MAX_NORMAL_STRENGTH, MAX_UV_SCALE, MaterialLibrary,
    MaterialSpec,
};
pub use model::{
    ModelAsset, ModelBounds, ModelId, ModelLibrary, ModelLibraryLimits, ModelLimits, ModelVertex,
};
pub use path_guard::resolve_under_root;
pub use skin::AnimationClip;
pub use texture::{TextureId, TextureLibrary, TextureLimits};
