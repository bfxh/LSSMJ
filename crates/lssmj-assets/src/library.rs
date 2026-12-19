//! 纹理 + 材质 + 模型的组合资产库。

use std::collections::HashMap;
use std::path::Path;

use crate::error::{AssetError, AssetResult};
use crate::manifest::AssetManifest;
use crate::material::MaterialLibrary;
use crate::model::{ModelAsset, ModelId, ModelLibrary};
use crate::texture::{TextureId, TextureLibrary};

/// 组合资产库：纹理、材质与模型一起加载，最后统一做跨引用校验。
///
/// `Debug` 输出只含尺寸与计数（纹理像素、顶点/关键帧数据不会进入日志）。
#[derive(Debug, Clone, Default)]
pub struct AssetLibrary {
    /// 纹理库。
    pub textures: TextureLibrary,
    /// 材质库。
    pub materials: MaterialLibrary,
    /// 模型库（有界，默认 32 个 / 总顶点 1 000 000）。
    pub models: ModelLibrary,
    /// 资产 ID → 模型 ID 的绑定表；通过 [`AssetLibrary::bind_model`] 写入。
    pub model_bindings: HashMap<u64, ModelId>,
}

impl AssetLibrary {
    /// 用默认上限创建空库。
    pub fn new() -> Self {
        Self::default()
    }

    /// 校验材质对纹理、资产对模型的引用（数值与几何在写入时已校验）。
    ///
    /// 典型用法：先 `materials.insert(...)` / `bind_model(...)`（允许引用暂缺），
    /// 再加载纹理/模型，最后调用本方法确认闭环。多个缺失绑定按 `asset_id`
    /// 升序报告第一个。
    pub fn validate(&self) -> AssetResult<()> {
        self.materials.validate_textures(&self.textures)?;
        let mut bindings: Vec<(u64, ModelId)> = self
            .model_bindings
            .iter()
            .map(|(&asset_id, &model)| (asset_id, model))
            .collect();
        bindings.sort_unstable_by_key(|&(asset_id, _)| asset_id);
        for (asset_id, model) in bindings {
            if self.models.get(model).is_none() {
                return Err(AssetError::MissingModel { asset_id, model });
            }
        }
        Ok(())
    }

    /// 按内容清单从 `root` 加载纹理、模型与材质，并做跨引用闭环校验。
    ///
    /// 步骤（全部在局部库上执行；任何一步失败都返回对应错误，局部库被丢弃，
    /// 不会返回半成品库）：
    /// 1. [`AssetManifest::validate`]：条目上限、`id`/`asset > 0`、重复 ID、路径字符串
    ///    词法、材质数值范围（先于任何文件访问）；
    /// 2. 按清单顺序调用 [`AssetLibrary::load_png_under`] 加载全部纹理（词法 +
    ///    [`resolve_under_root`](crate::resolve_under_root) + canonicalize 约束）；
    /// 3. 按清单顺序调用 [`AssetLibrary::load_glb_under`] 加载全部模型；
    /// 4. 逐条 `materials.insert(asset, spec)`，`model` 为 `Some` 时再
    ///    `bind_model(asset, ModelId(model))`（先插入、后闭环）；
    /// 5. [`AssetLibrary::validate`] 确认材质引用的纹理与资产绑定的模型全部存在。
    ///
    /// 错误：清单语义错误（[`AssetError::ManifestInvalid`] /
    /// [`AssetError::ManifestDuplicate`] / [`AssetError::ManifestLimit`]）、材质数值错误
    /// （[`AssetError::NonFiniteField`] / [`AssetError::OutOfRangeField`] /
    /// [`AssetError::MaterialExists`]）、路径约束错误（[`AssetError::PathEscape`] /
    /// [`AssetError::AbsolutePath`] / [`AssetError::FileNotFound`] 等）、PNG/GLB 解码错误、
    /// 库容量上限，以及闭环错误（[`AssetError::MissingTexture`] /
    /// [`AssetError::MissingModel`]，多个缺失纹理按 `asset_id` 升序报告第一个）。
    pub fn from_manifest(root: impl AsRef<Path>, manifest: &AssetManifest) -> AssetResult<Self> {
        manifest.validate()?;
        let root = root.as_ref();
        let mut library = Self::new();
        for entry in &manifest.textures {
            library.load_png_under(root, TextureId(entry.id), Path::new(&entry.path))?;
        }
        for entry in &manifest.models {
            library.load_glb_under(root, ModelId(entry.id), Path::new(&entry.path))?;
        }
        for entry in &manifest.materials {
            library
                .materials
                .insert(entry.asset, entry.to_material_spec())?;
            if let Some(model) = entry.model {
                library.bind_model(entry.asset, ModelId(model))?;
            }
        }
        library.validate()?;
        Ok(library)
    }

    /// 是否包含指定资产 ID 的材质。
    pub fn contains_material(&self, asset_id: u64) -> bool {
        self.materials.get(asset_id).is_some()
    }

    /// 已加载材质的资产 ID，升序排列。
    pub fn material_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .materials
            .iter()
            .map(|(asset_id, _material)| asset_id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// 读取任意路径的 PNG 并计入纹理库，语义同 [`TextureLibrary::load_png`]。
    pub fn load_png(&mut self, id: TextureId, path: impl AsRef<Path>) -> AssetResult<()> {
        self.textures.load_png(id, path)
    }

    /// 读取受资产根约束的 PNG，语义同 [`TextureLibrary::load_png_under`]。
    pub fn load_png_under(
        &mut self,
        root: impl AsRef<Path>,
        id: TextureId,
        relative: impl AsRef<Path>,
    ) -> AssetResult<()> {
        self.textures.load_png_under(root, id, relative)
    }

    /// 读取任意路径的 GLB 并计入模型库，语义同 [`ModelLibrary::load_glb`]。
    pub fn load_glb(&mut self, id: ModelId, path: impl AsRef<Path>) -> AssetResult<()> {
        self.models.load_glb(id, path)
    }

    /// 读取受资产根约束的 GLB 并计入模型库，语义同
    /// [`ModelLibrary::load_glb_under`]：路径约束复用
    /// [`resolve_under_root`](crate::resolve_under_root)，文件大小上限默认 64 MiB。
    pub fn load_glb_under(
        &mut self,
        root: impl AsRef<Path>,
        id: ModelId,
        relative: impl AsRef<Path>,
    ) -> AssetResult<()> {
        self.models.load_glb_under(root, id, relative)
    }

    /// 把资产绑定到模型：`asset_id -> model`。
    ///
    /// 允许模型尚未加载（最终由 [`AssetLibrary::validate`] 闭环校验）；同一
    /// `asset_id` 绑定到同一 `model` 是幂等的；绑定到不同模型返回
    /// [`AssetError::ModelBindingExists`]（不覆盖）。
    pub fn bind_model(&mut self, asset_id: u64, model: ModelId) -> AssetResult<()> {
        match self.model_bindings.get(&asset_id) {
            Some(&existing) if existing == model => Ok(()),
            Some(&existing) => Err(AssetError::ModelBindingExists {
                asset_id,
                model: existing,
            }),
            None => {
                self.model_bindings.insert(asset_id, model);
                Ok(())
            }
        }
    }

    /// 解除资产绑定，返回旧模型 ID。
    pub fn unbind_model(&mut self, asset_id: u64) -> Option<ModelId> {
        self.model_bindings.remove(&asset_id)
    }

    /// 资产绑定的模型 ID（不检查模型是否已加载）。
    pub fn model_id_for_asset(&self, asset_id: u64) -> Option<ModelId> {
        self.model_bindings.get(&asset_id).copied()
    }

    /// 资产绑定的模型（绑定缺失或模型未加载时返回 `None`）。
    pub fn model_for_asset(&self, asset_id: u64) -> Option<&ModelAsset> {
        let model = self.model_id_for_asset(asset_id)?;
        self.models.get(model)
    }
}
