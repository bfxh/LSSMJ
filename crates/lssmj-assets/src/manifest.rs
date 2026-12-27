//! 内容清单（JSON）：声明式绑定 asset id → 纹理 / 模型 / 材质，并整体加载为
//! [`AssetLibrary`]。
//!
//! # 清单格式
//!
//! ```json
//! {"textures":[{"id":1,"path":"textures/floor.png"}],
//!  "models":[{"id":1,"path":"models/crystal_sentinel.glb"}],
//!  "materials":[{"asset":1,"base_color":[0.72,0.86,1.0,1.0],"metallic":0.15,"roughness":0.82,"emissive":[0,0,0],"emissive_strength":0.0,"texture":1,"model":null,"uv_scale":8.0}]}
//! ```
//!
//! - 顶层对象只允许 `textures` / `models` / `materials` 三个键，每个键可缺省
//!   （缺省等价于空数组）；所有对象都拒绝未知字段（`deny_unknown_fields`）。
//! - `textures` 条目：`id`（> 0，清单内唯一）与 `path`（资产根下的相对 PNG 路径）**必填**。
//! - `models` 条目：`id`（> 0，清单内唯一）与 `path`（资产根下的相对 GLB 路径）**必填**。
//! - `materials` 条目：`asset`（> 0，清单内唯一）、`base_color`（恰好 4 个数）、
//!   `metallic`、`roughness`、`emissive`（恰好 3 个数）、`emissive_strength`、
//!   `uv_scale` **全部必填**（数值范围为 [`MaterialSpec::validate`] 的合法区间）；
//!   `texture`、`model`、`normal_texture` 是可选引用（`#[serde(default)]`，缺省/`null`
//!   即 `None`），分别指向同清单声明的纹理 ID、模型 ID 与法线贴图纹理 ID，同时
//!   `model` 会写入资产→模型绑定；`normal_strength`（默认 `1.0`）、`alpha`
//!   （默认 `1.0`，`< 1.0` 走透明批次）与 `ibl_scale`（默认 `1.0`）也可缺省，
//!   缺省时取各自默认值。
//! - JSON 数字按 `f32` 解析；`null`、数组长度不符、类型不符、重复键、未知字段都属于
//!   [`AssetError::ManifestJson`]（诊断文本经 [`Detail`] 截断到 96 字节）。
//!
//! # 上限
//!
//! [`AssetManifest::MAX_JSON_BYTES`]（256 KiB）、[`AssetManifest::MAX_PATH_BYTES`]
//! （256 字节）、[`AssetManifest::MAX_TEXTURES`]（64）、[`AssetManifest::MAX_MODELS`]
//! （32）、[`AssetManifest::MAX_MATERIALS`]（1024）。条目上限与默认
//! [`AssetLibrary`] 的库容量一致。
//!
//! # 加载顺序与原子性
//!
//! [`AssetManifest::load_under`] 先经 [`resolve_under_root`] 与有界读取解析清单文件，
//! 再由 [`AssetLibrary::from_manifest`] 执行：
//! 1. [`AssetManifest::validate`]：条目上限、`id`/`asset > 0`、重复 ID、路径字符串词法
//!    （非空、长度、无 NUL）、材质数值范围——全部在触碰文件系统之前完成；
//! 2. 按清单顺序用 [`TextureLibrary::load_png_under`](crate::TextureLibrary::load_png_under)
//!    加载全部纹理（词法 + `resolve_under_root` + canonicalize 约束，拒绝 `..`、绝对路径
//!    与符号链接逃逸）；
//! 3. 按清单顺序用 [`ModelLibrary::load_glb_under`](crate::ModelLibrary::load_glb_under)
//!    加载全部模型；
//! 4. 逐条 `materials.insert(asset, spec)`（数值再校验），`model` 为 `Some` 时
//!    `bind_model(asset, ModelId(model))`；
//! 5. [`AssetLibrary::validate`] 闭环校验材质→纹理与资产→模型引用（缺失纹理按
//!    `asset_id` 升序报告）。
//!
//! 任何一步失败都返回对应错误：库只在局部构建，失败时整体丢弃，不会返回半成品库。
//! 与 [`resolve_under_root`] 相同，本流程不防御并发不可信写者（TOCTOU）。

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{AssetError, AssetResult, Detail};
use crate::library::AssetLibrary;
use crate::material::{MaterialLibrary, MaterialSpec};
use crate::model::ModelLibraryLimits;
use crate::path_guard::resolve_under_root;
use crate::texture::{TextureId, TextureLimits, read_file_capped};

/// 清单中的纹理条目。
///
/// `id` 必须 > 0 且在清单内唯一；`path` 为资产根下的相对 PNG 路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureEntry {
    /// 纹理 ID（> 0，清单内唯一）。
    pub id: u64,
    /// 资产根下的相对路径（1 到 [`AssetManifest::MAX_PATH_BYTES`] 字节，不含 NUL）。
    pub path: String,
}

/// 清单中的模型条目。
///
/// `id` 必须 > 0 且在清单内唯一；`path` 为资产根下的相对 GLB 路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    /// 模型 ID（> 0，清单内唯一）。
    pub id: u64,
    /// 资产根下的相对路径（1 到 [`AssetManifest::MAX_PATH_BYTES`] 字节，不含 NUL）。
    pub path: String,
}

/// 清单中的材质条目。
///
/// 既有数值字段全部必填（缺省报 [`AssetError::ManifestJson`]）；`texture` / `model`
/// / `normal_texture` 可缺省或为 `null`（即 `None`），`normal_strength` /
/// `alpha` / `ibl_scale` 可缺省（分别默认 `1.0`）。`texture` 对应
/// [`MaterialSpec::base_color_texture`]，`normal_texture` 对应
/// [`MaterialSpec::normal_texture`]，`model` 对应资产→模型绑定
/// （`AssetLibrary::bind_model`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialEntry {
    /// 材质资产 ID（> 0，清单内唯一）。
    pub asset: u64,
    /// 基础色（线性 RGBA，各分量 0..=1）。
    pub base_color: [f32; 4],
    /// 金属度（0..=1）。
    pub metallic: f32,
    /// 粗糙度（0..=1）。
    pub roughness: f32,
    /// 自发光颜色（各分量 0..=1）。
    pub emissive: [f32; 3],
    /// 自发光强度（`0..=`[`crate::MAX_EMISSIVE_STRENGTH`]）。
    pub emissive_strength: f32,
    /// 可选基础色纹理引用（必须指向清单声明的纹理 ID，由加载闭环校验）。
    #[serde(default)]
    pub texture: Option<u64>,
    /// 可选模型绑定（必须指向清单声明的模型 ID，由加载闭环校验）。
    #[serde(default)]
    pub model: Option<u64>,
    /// UV 缩放（`> 0` 且 `<=` [`crate::MAX_UV_SCALE`]）。
    pub uv_scale: f32,
    /// 可选法线贴图引用（线性纹理，指向同清单声明的纹理 ID）。
    #[serde(default)]
    pub normal_texture: Option<u64>,
    /// 法线贴图强度（`0..=`[`crate::MAX_NORMAL_STRENGTH`]，缺省 `1.0`）。
    #[serde(default = "default_normal_strength")]
    pub normal_strength: f32,
    /// 不透明度（`0..=1`，缺省 `1.0`）；`< 1.0` 视为半透明。
    #[serde(default = "default_unit")]
    pub alpha: f32,
    /// IBL / 环境光照缩放（`0..=`[`crate::MAX_IBL_SCALE`]，缺省 `1.0`）。
    #[serde(default = "default_unit")]
    pub ibl_scale: f32,
}

fn default_normal_strength() -> f32 {
    1.0
}

fn default_unit() -> f32 {
    1.0
}

impl MaterialEntry {
    /// 转换为 [`MaterialSpec`]（`texture` → `base_color_texture`；`model` 不在其中）。
    pub fn to_material_spec(&self) -> MaterialSpec {
        MaterialSpec {
            base_color: self.base_color,
            metallic: self.metallic,
            roughness: self.roughness,
            emissive: self.emissive,
            emissive_strength: self.emissive_strength,
            base_color_texture: self.texture.map(TextureId),
            uv_scale: self.uv_scale,
            normal_texture: self.normal_texture.map(TextureId),
            normal_strength: self.normal_strength,
            alpha: self.alpha,
            ibl_scale: self.ibl_scale,
        }
    }
}

/// 内容清单：纹理 / 模型 / 材质的声明式绑定。
///
/// 字段公开，可直接在代码中构造；无论通过 [`AssetManifest::from_json`] 还是手工构造，
/// 都建议经 [`AssetManifest::validate`] 或 [`AssetManifest::load_under`] /
/// [`AssetLibrary::from_manifest`] 校验后再使用。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetManifest {
    /// 纹理条目（缺省为空数组）。
    #[serde(default)]
    pub textures: Vec<TextureEntry>,
    /// 模型条目（缺省为空数组）。
    #[serde(default)]
    pub models: Vec<ModelEntry>,
    /// 材质条目（缺省为空数组）。
    #[serde(default)]
    pub materials: Vec<MaterialEntry>,
}

impl AssetManifest {
    /// JSON 文本/清单文件的最大字节数：256 KiB。
    pub const MAX_JSON_BYTES: usize = 256 * 1024;
    /// 单个路径字符串的最大字节数：256 字节。
    pub const MAX_PATH_BYTES: usize = 256;
    /// 纹理条目上限（等于默认 [`TextureLimits::DEFAULT_MAX_TEXTURES`] = 64）。
    pub const MAX_TEXTURES: usize = TextureLimits::DEFAULT_MAX_TEXTURES;
    /// 模型条目上限（等于默认 [`ModelLibraryLimits::DEFAULT_MAX_MODELS`] = 32）。
    pub const MAX_MODELS: usize = ModelLibraryLimits::DEFAULT_MAX_MODELS;
    /// 材质条目上限（等于默认 [`MaterialLibrary::DEFAULT_MAX_MATERIALS`] = 1024）。
    pub const MAX_MATERIALS: usize = MaterialLibrary::DEFAULT_MAX_MATERIALS;

    /// 从 JSON 文本解析并校验清单。
    ///
    /// 依次检查：字节数上限（[`AssetError::ManifestLimit`]）、UTF-8 与 JSON 结构
    /// （[`AssetError::ManifestJson`]）、清单语义（[`AssetError::ManifestInvalid`] /
    /// [`AssetError::ManifestDuplicate`] / 材质数值的 [`AssetError::NonFiniteField`] /
    /// [`AssetError::OutOfRangeField`]）。开头的 UTF-8 BOM 会被忽略。
    ///
    /// 只校验清单自身；材质引用的纹理/模型是否存在于清单与文件系统中，由
    /// [`AssetManifest::load_under`] / [`AssetLibrary::from_manifest`] 闭环校验。
    pub fn from_json(json: &str) -> AssetResult<Self> {
        Self::from_bytes(json.as_bytes())
    }

    /// 从 JSON 字节解析并校验清单（同 [`AssetManifest::from_json`]，额外把非法 UTF-8
    /// 报告为 [`AssetError::ManifestJson`]）。
    fn from_bytes(bytes: &[u8]) -> AssetResult<Self> {
        if bytes.len() > Self::MAX_JSON_BYTES {
            return Err(AssetError::ManifestLimit {
                what: "json_bytes",
                count: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                max: Self::MAX_JSON_BYTES as u64,
            });
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| AssetError::ManifestJson(Detail::new("manifest is not valid utf-8")))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let manifest: Self = serde_json::from_str(text)
            .map_err(|error| AssetError::ManifestJson(Detail::new(&error.to_string())))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// 校验清单结构（不访问文件系统）：
    ///
    /// - 条目数不超过 [`Self::MAX_TEXTURES`] / [`Self::MAX_MODELS`] / [`Self::MAX_MATERIALS`]
    ///   （[`AssetError::ManifestLimit`]）；
    /// - 纹理/模型 `id > 0`、材质 `asset > 0`，同命名空间内不得重复
    ///   （[`AssetError::ManifestDuplicate`]；纹理、模型、材质各自独立计数，跨类可同号）；
    /// - 路径非空、不含 NUL、不超过 [`Self::MAX_PATH_BYTES`] 字节
    ///   （[`AssetError::ManifestInvalid`]）；`..`/绝对路径/符号链接逃逸在加载时由
    ///   [`resolve_under_root`] 拒绝；
    /// - 材质数值满足 [`MaterialSpec::validate`]（[`AssetError::NonFiniteField`] /
    ///   [`AssetError::OutOfRangeField`]）。
    ///
    /// 不检查 `texture` / `model` 引用是否存在——那是加载闭环的职责。
    pub fn validate(&self) -> AssetResult<()> {
        check_count("textures", self.textures.len(), Self::MAX_TEXTURES)?;
        check_count("models", self.models.len(), Self::MAX_MODELS)?;
        check_count("materials", self.materials.len(), Self::MAX_MATERIALS)?;

        let mut texture_ids = HashSet::with_capacity(self.textures.len());
        for entry in &self.textures {
            if entry.id == 0 {
                return Err(AssetError::ManifestInvalid(Detail::new(
                    "texture id 0 is not allowed",
                )));
            }
            if !texture_ids.insert(entry.id) {
                return Err(AssetError::ManifestDuplicate {
                    what: "texture",
                    id: entry.id,
                });
            }
            check_path("texture", entry.id, &entry.path)?;
        }

        let mut model_ids = HashSet::with_capacity(self.models.len());
        for entry in &self.models {
            if entry.id == 0 {
                return Err(AssetError::ManifestInvalid(Detail::new(
                    "model id 0 is not allowed",
                )));
            }
            if !model_ids.insert(entry.id) {
                return Err(AssetError::ManifestDuplicate {
                    what: "model",
                    id: entry.id,
                });
            }
            check_path("model", entry.id, &entry.path)?;
        }

        let mut asset_ids = HashSet::with_capacity(self.materials.len());
        for entry in &self.materials {
            if entry.asset == 0 {
                return Err(AssetError::ManifestInvalid(Detail::new(
                    "material asset 0 is not allowed",
                )));
            }
            if !asset_ids.insert(entry.asset) {
                return Err(AssetError::ManifestDuplicate {
                    what: "material",
                    id: entry.asset,
                });
            }
            entry.to_material_spec().validate()?;
        }
        Ok(())
    }

    /// 从 `root` 之下读取并加载 `relative` 指向的清单文件，返回完整资产库。
    ///
    /// 步骤：清单路径经 [`resolve_under_root`] 约束并做有界读取（[`Self::MAX_JSON_BYTES`]，
    /// 超限报 [`AssetError::ManifestLimit`] `json_bytes`），解析校验后调用
    /// [`AssetLibrary::from_manifest`] 加载全部引用文件并闭环校验。
    ///
    /// 错误：清单路径越界/缺失/过大/非法、任一资产文件加载失败、引用闭环失败，或库容量
    /// 上限；失败时不会返回半成品库。
    pub fn load_under(
        root: impl AsRef<Path>,
        relative: impl AsRef<Path>,
    ) -> AssetResult<AssetLibrary> {
        let root = root.as_ref();
        let resolved = resolve_under_root(root, relative.as_ref())?;
        let bytes = match read_file_capped(&resolved, Self::MAX_JSON_BYTES as u64) {
            Ok(bytes) => bytes,
            Err(AssetError::FileTooLarge { bytes, .. }) => {
                return Err(AssetError::ManifestLimit {
                    what: "json_bytes",
                    count: bytes,
                    max: Self::MAX_JSON_BYTES as u64,
                });
            }
            Err(error) => return Err(error),
        };
        let manifest = Self::from_bytes(&bytes)?;
        AssetLibrary::from_manifest(root, &manifest)
    }
}

fn check_count(what: &'static str, len: usize, max: usize) -> AssetResult<()> {
    if len > max {
        return Err(AssetError::ManifestLimit {
            what,
            count: u64::try_from(len).unwrap_or(u64::MAX),
            max: max as u64,
        });
    }
    Ok(())
}

fn check_path(kind: &'static str, id: u64, path: &str) -> AssetResult<()> {
    if path.is_empty() {
        return Err(AssetError::ManifestInvalid(Detail::new(&format!(
            "{kind} {id} path is empty"
        ))));
    }
    if path.len() > AssetManifest::MAX_PATH_BYTES {
        return Err(AssetError::ManifestInvalid(Detail::new(&format!(
            "{kind} {id} path exceeds {} bytes",
            AssetManifest::MAX_PATH_BYTES
        ))));
    }
    if path.contains('\0') {
        return Err(AssetError::ManifestInvalid(Detail::new(&format!(
            "{kind} {id} path contains NUL"
        ))));
    }
    Ok(())
}
