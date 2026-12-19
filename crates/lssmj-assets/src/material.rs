//! PBR 材质数据与材质库。
//!
//! 材质数值字段的合法范围：
//! - `base_color`（含 alpha）、`metallic`、`roughness`、`emissive`：有限且 0..=1；
//! - `emissive_strength`：有限且 `0..=`[`MAX_EMISSIVE_STRENGTH`]；
//! - `uv_scale`：有限且 `0 (不含) ..=`[`MAX_UV_SCALE`]；
//! - `normal_strength`：有限且 `0..=`[`MAX_NORMAL_STRENGTH`]；
//! - `alpha`：有限且 `0..=1`（`< 1` 表示半透明；`base_color[3] < 1` 同样视为透明，
//!   渲染器按透明批次排序绘制）；
//! - `ibl_scale`：有限且 `0..=`[`MAX_IBL_SCALE`]（环境光照/IBL 的逐材质缩放）。
//!
//! 非有限值（NaN/∞）一律拒绝，不参与截断。`base_color_texture` 与
//! `normal_texture` 引用的纹理允许暂时不存在（先建材质、后加载纹理），由
//! [`MaterialLibrary::validate_textures`] 做跨库校验。

use std::collections::HashMap;

use self::private::{check_positive, check_range, check_unit};
use crate::error::{AssetError, AssetResult};
use crate::texture::{TextureId, TextureLibrary};

/// 自发光强度上限。
pub const MAX_EMISSIVE_STRENGTH: f32 = 1024.0;

/// UV 缩放上限。
pub const MAX_UV_SCALE: f32 = 1024.0;

/// 法线贴图强度上限。
pub const MAX_NORMAL_STRENGTH: f32 = 4.0;

/// 逐材质 IBL 缩放上限。
pub const MAX_IBL_SCALE: f32 = 4.0;

/// 单个 PBR 材质。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialSpec {
    /// 基础色（线性空间 RGBA，各分量 0..=1）。
    pub base_color: [f32; 4],
    /// 金属度（0..=1）。
    pub metallic: f32,
    /// 粗糙度（0..=1）。
    pub roughness: f32,
    /// 自发光颜色（0..=1）。
    pub emissive: [f32; 3],
    /// 自发光强度（`0..=`[`MAX_EMISSIVE_STRENGTH`]）。
    pub emissive_strength: f32,
    /// 基础色纹理；允许引用尚未加载的纹理 ID。
    pub base_color_texture: Option<TextureId>,
    /// UV 缩放（`> 0` 且 `<=` [`MAX_UV_SCALE`]）。
    pub uv_scale: f32,
    /// 法线贴图（线性 RGBA8，切线空间，+Z 朝外）；允许引用尚未加载的纹理 ID。
    pub normal_texture: Option<TextureId>,
    /// 法线贴图强度（`0..=`[`MAX_NORMAL_STRENGTH`]，默认 `1.0`）。
    pub normal_strength: f32,
    /// 材质不透明度（`0..=1`，默认 `1.0`）；`< 1.0` 视为半透明。
    pub alpha: f32,
    /// IBL / 环境光照缩放（`0..=`[`MAX_IBL_SCALE`]，默认 `1.0`）。
    pub ibl_scale: f32,
}

impl Default for MaterialSpec {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0, 0.0, 0.0],
            emissive_strength: 0.0,
            base_color_texture: None,
            uv_scale: 1.0,
            normal_texture: None,
            normal_strength: 1.0,
            alpha: 1.0,
            ibl_scale: 1.0,
        }
    }
}

impl MaterialSpec {
    /// 校验全部数值字段；非有限值返回 [`AssetError::NonFiniteField`]，
    /// 越界返回 [`AssetError::OutOfRangeField`]。不检查纹理引用是否存在。
    pub fn validate(&self) -> AssetResult<()> {
        for &value in &self.base_color {
            check_unit("base_color", value)?;
        }
        check_unit("metallic", self.metallic)?;
        check_unit("roughness", self.roughness)?;
        for &value in &self.emissive {
            check_unit("emissive", value)?;
        }
        check_range(
            "emissive_strength",
            self.emissive_strength,
            0.0,
            MAX_EMISSIVE_STRENGTH,
        )?;
        check_positive("uv_scale", self.uv_scale, MAX_UV_SCALE)?;
        check_range(
            "normal_strength",
            self.normal_strength,
            0.0,
            MAX_NORMAL_STRENGTH,
        )?;
        check_unit("alpha", self.alpha)?;
        check_range("ibl_scale", self.ibl_scale, 0.0, MAX_IBL_SCALE)?;
        Ok(())
    }

    /// 是否按半透明材质绘制：`alpha < 1.0` 或基础色 alpha（`base_color[3]`）
    /// `< 1.0` 即视为透明。
    ///
    /// 透明材质在渲染器中延后到不透明批次之后、按相机距离由远到近排序绘制，
    /// 不写深度、不写阴影贴图。
    pub fn is_transparent(&self) -> bool {
        self.alpha < 1.0 || self.base_color[3] < 1.0
    }

    /// 返回夹取到合法范围的新材质。
    ///
    /// 非有限值拒绝并返回错误（不做“NaN → 默认值”的静默替换）；
    /// 有限但越界的值被夹取：`base_color/metallic/roughness/emissive` 夹到
    /// 0..=1，`emissive_strength` 夹到 `0..=`[`MAX_EMISSIVE_STRENGTH`]，
    /// `uv_scale <= 0` 归一为 1.0、过大夹到 [`MAX_UV_SCALE`]；
    /// `normal_strength` 夹到 `0..=`[`MAX_NORMAL_STRENGTH`]，`alpha` 夹到
    /// `0..=1`，`ibl_scale` 夹到 `0..=`[`MAX_IBL_SCALE`]。
    pub fn clamped(&self) -> AssetResult<Self> {
        self.ensure_finite()?;
        let mut out = *self;
        for channel in &mut out.base_color {
            *channel = (*channel).clamp(0.0, 1.0);
        }
        out.metallic = out.metallic.clamp(0.0, 1.0);
        out.roughness = out.roughness.clamp(0.0, 1.0);
        for channel in &mut out.emissive {
            *channel = (*channel).clamp(0.0, 1.0);
        }
        out.emissive_strength = out.emissive_strength.clamp(0.0, MAX_EMISSIVE_STRENGTH);
        out.uv_scale = if self.uv_scale > 0.0 {
            self.uv_scale.min(MAX_UV_SCALE)
        } else {
            1.0
        };
        out.normal_strength = out.normal_strength.clamp(0.0, MAX_NORMAL_STRENGTH);
        out.alpha = out.alpha.clamp(0.0, 1.0);
        out.ibl_scale = out.ibl_scale.clamp(0.0, MAX_IBL_SCALE);
        Ok(out)
    }

    fn ensure_finite(&self) -> AssetResult<()> {
        if self.base_color.iter().any(|value| !value.is_finite()) {
            return Err(AssetError::NonFiniteField("base_color"));
        }
        if !self.metallic.is_finite() {
            return Err(AssetError::NonFiniteField("metallic"));
        }
        if !self.roughness.is_finite() {
            return Err(AssetError::NonFiniteField("roughness"));
        }
        if self.emissive.iter().any(|value| !value.is_finite()) {
            return Err(AssetError::NonFiniteField("emissive"));
        }
        if !self.emissive_strength.is_finite() {
            return Err(AssetError::NonFiniteField("emissive_strength"));
        }
        if !self.uv_scale.is_finite() {
            return Err(AssetError::NonFiniteField("uv_scale"));
        }
        if !self.normal_strength.is_finite() {
            return Err(AssetError::NonFiniteField("normal_strength"));
        }
        if !self.alpha.is_finite() {
            return Err(AssetError::NonFiniteField("alpha"));
        }
        if !self.ibl_scale.is_finite() {
            return Err(AssetError::NonFiniteField("ibl_scale"));
        }
        Ok(())
    }
}

/// 有界材质库（`asset_id -> MaterialSpec`），默认容量 1024。
///
/// `insert` 只新增（重复 ID 报错），替换请用 `upsert`。所有写入都会先校验数值。
#[derive(Debug, Clone)]
pub struct MaterialLibrary {
    materials: HashMap<u64, MaterialSpec>,
    default_material: MaterialSpec,
    max_materials: usize,
}

impl MaterialLibrary {
    /// 默认材质条数上限：1024。
    pub const DEFAULT_MAX_MATERIALS: usize = 1024;

    /// 用默认容量创建空库。
    pub fn new() -> Self {
        Self::default()
    }

    /// 用指定容量创建空库。
    pub fn with_capacity(max_materials: usize) -> Self {
        Self {
            materials: HashMap::new(),
            default_material: MaterialSpec::default(),
            max_materials,
        }
    }

    /// 容量上限。
    pub fn max_materials(&self) -> usize {
        self.max_materials
    }

    /// 材质条数。
    pub fn len(&self) -> usize {
        self.materials.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.materials.is_empty()
    }

    /// 按资产 ID 取材质。
    pub fn get(&self, asset_id: u64) -> Option<&MaterialSpec> {
        self.materials.get(&asset_id)
    }

    /// 遍历全部材质（顺序不确定）。
    pub fn iter(&self) -> impl Iterator<Item = (u64, &MaterialSpec)> + '_ {
        self.materials
            .iter()
            .map(|(&asset_id, material)| (asset_id, material))
    }

    /// 新增材质。
    ///
    /// 错误：数值非法（同 [`MaterialSpec::validate`]）、ID 已存在
    /// [`AssetError::MaterialExists`]、容量已满 [`AssetError::MaterialCountLimit`]。
    pub fn insert(&mut self, asset_id: u64, material: MaterialSpec) -> AssetResult<()> {
        material.validate()?;
        if self.materials.contains_key(&asset_id) {
            return Err(AssetError::MaterialExists(asset_id));
        }
        if self.materials.len() >= self.max_materials {
            return Err(AssetError::MaterialCountLimit {
                max: self.max_materials,
            });
        }
        self.materials.insert(asset_id, material);
        Ok(())
    }

    /// 插入或替换材质，返回被替换的旧值（新增时返回 `None`）。
    ///
    /// 替换已有 ID 不占用额外容量；新增仍受容量限制。
    pub fn upsert(
        &mut self,
        asset_id: u64,
        material: MaterialSpec,
    ) -> AssetResult<Option<MaterialSpec>> {
        material.validate()?;
        if !self.materials.contains_key(&asset_id) && self.materials.len() >= self.max_materials {
            return Err(AssetError::MaterialCountLimit {
                max: self.max_materials,
            });
        }
        Ok(self.materials.insert(asset_id, material))
    }

    /// 移除材质，返回旧值。
    pub fn remove(&mut self, asset_id: u64) -> Option<MaterialSpec> {
        self.materials.remove(&asset_id)
    }

    /// 库级默认材质（未命中 ID 时的回退）。
    pub fn default_material(&self) -> &MaterialSpec {
        &self.default_material
    }

    /// 替换库级默认材质；数值非法时拒绝且保持原值。
    pub fn set_default_material(&mut self, material: MaterialSpec) -> AssetResult<()> {
        material.validate()?;
        self.default_material = material;
        Ok(())
    }

    /// 校验所有材质引用的基础色纹理与法线贴图都存在于 `textures`。
    ///
    /// 缺失时报 [`AssetError::MissingTexture`]（带材质 ID 与纹理 ID）；多个缺失时按
    /// `asset_id` 升序报告第一个（同一材质先查 `base_color_texture` 再查
    /// `normal_texture`）。
    pub fn validate_textures(&self, textures: &TextureLibrary) -> AssetResult<()> {
        let mut entries: Vec<(u64, Option<TextureId>, Option<TextureId>)> = self
            .materials
            .iter()
            .map(|(&asset_id, material)| {
                (
                    asset_id,
                    material.base_color_texture,
                    material.normal_texture,
                )
            })
            .collect();
        entries.sort_unstable_by_key(|&(asset_id, _base, _normal)| asset_id);
        for (asset_id, base, normal) in entries {
            for texture in [base, normal].into_iter().flatten() {
                if textures.get(texture).is_none() {
                    return Err(AssetError::MissingTexture { asset_id, texture });
                }
            }
        }
        Ok(())
    }
}

impl Default for MaterialLibrary {
    fn default() -> Self {
        Self::with_capacity(Self::DEFAULT_MAX_MATERIALS)
    }
}

pub(crate) mod private {
    use crate::error::{AssetError, AssetResult};

    pub(crate) fn check_unit(field: &'static str, value: f32) -> AssetResult<()> {
        if !value.is_finite() {
            return Err(AssetError::NonFiniteField(field));
        }
        if !(0.0..=1.0).contains(&value) {
            return Err(AssetError::OutOfRangeField {
                field,
                value,
                min: 0.0,
                max: 1.0,
            });
        }
        Ok(())
    }

    pub(crate) fn check_range(
        field: &'static str,
        value: f32,
        min: f32,
        max: f32,
    ) -> AssetResult<()> {
        if !value.is_finite() {
            return Err(AssetError::NonFiniteField(field));
        }
        if value < min || value > max {
            return Err(AssetError::OutOfRangeField {
                field,
                value,
                min,
                max,
            });
        }
        Ok(())
    }

    pub(crate) fn check_positive(field: &'static str, value: f32, max: f32) -> AssetResult<()> {
        if !value.is_finite() {
            return Err(AssetError::NonFiniteField(field));
        }
        if value <= 0.0 || value > max {
            return Err(AssetError::OutOfRangeField {
                field,
                value,
                min: 0.0,
                max,
            });
        }
        Ok(())
    }
}
