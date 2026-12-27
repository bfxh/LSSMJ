//! 有界纹理库。
//!
//! 默认最多 64 张、解码后总字节 256 MiB。`insert` 不覆盖已有 ID，重复必须显式
//! `remove` 后再插入。纹理加载入口：
//! - [`TextureLibrary::load_png`]：直接路径（调用方自担信任边界）；
//! - [`TextureLibrary::load_png_under`]：推荐，路径必须落在给定资产根内。
//!
//! Debug 输出只包含尺寸/计数，不会打印像素。

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::error::{AssetError, AssetResult};
use crate::image::{ImageAsset, ImageLimits};
use crate::path_guard::resolve_under_root;

/// 纹理句柄。应用自定义的不透明 ID，本 crate 不解释其语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextureId(pub u64);

impl fmt::Display for TextureId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "texture#{}", self.0)
    }
}

/// 纹理库上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureLimits {
    /// 最多允许的纹理张数。
    pub max_textures: usize,
    /// 所有纹理解码后 RGBA8 字节数之和的上限。
    pub max_total_bytes: u64,
    /// 单张图片解码上限（由 `load_png*` 使用）。
    pub image_limits: ImageLimits,
}

impl TextureLimits {
    /// 默认纹理张数上限：64。
    pub const DEFAULT_MAX_TEXTURES: usize = 64;
    /// 默认总字节上限：256 MiB。
    pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

    /// 构造自定义上限。
    pub const fn new(max_textures: usize, max_total_bytes: u64, image_limits: ImageLimits) -> Self {
        Self {
            max_textures,
            max_total_bytes,
            image_limits,
        }
    }
}

impl Default for TextureLimits {
    fn default() -> Self {
        Self {
            max_textures: Self::DEFAULT_MAX_TEXTURES,
            max_total_bytes: Self::DEFAULT_MAX_TOTAL_BYTES,
            image_limits: ImageLimits::default(),
        }
    }
}

/// 有界纹理库。
#[derive(Debug, Clone)]
pub struct TextureLibrary {
    textures: HashMap<TextureId, ImageAsset>,
    bytes: u64,
    limits: TextureLimits,
}

impl TextureLibrary {
    /// 用默认上限创建空库。
    pub fn new() -> Self {
        Self::default()
    }

    /// 用自定义上限创建空库。
    pub fn with_limits(limits: TextureLimits) -> Self {
        Self {
            textures: HashMap::new(),
            bytes: 0,
            limits,
        }
    }

    /// 当前上限配置。
    pub fn limits(&self) -> TextureLimits {
        self.limits
    }

    /// 纹理张数。
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// 所有纹理解码后的 RGBA8 总字节数。
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 按 ID 取纹理。
    pub fn get(&self, id: TextureId) -> Option<&ImageAsset> {
        self.textures.get(&id)
    }

    /// 插入纹理。
    ///
    /// 错误：ID 已存在 [`AssetError::TextureExists`]（不覆盖）、图像结构不一致、
    /// 张数上限 [`AssetError::TextureCountLimit`]、总字节上限
    /// [`AssetError::TextureByteLimit`]。
    pub fn insert(&mut self, id: TextureId, image: ImageAsset) -> AssetResult<()> {
        image.validate()?;
        if self.textures.contains_key(&id) {
            return Err(AssetError::TextureExists(id));
        }
        if self.textures.len() >= self.limits.max_textures {
            return Err(AssetError::TextureCountLimit {
                max: self.limits.max_textures,
            });
        }
        let len = u64::try_from(image.rgba8.len()).map_err(|_| AssetError::Overflow)?;
        let total = self.bytes.checked_add(len).ok_or(AssetError::Overflow)?;
        if total > self.limits.max_total_bytes {
            return Err(AssetError::TextureByteLimit {
                bytes: total,
                max: self.limits.max_total_bytes,
            });
        }
        self.bytes = total;
        self.textures.insert(id, image);
        Ok(())
    }

    /// 移除纹理，返回被移除的图像；不存在时返回 `None`。
    pub fn remove(&mut self, id: TextureId) -> Option<ImageAsset> {
        let removed = self.textures.remove(&id);
        if let Some(image) = &removed {
            self.bytes = self
                .bytes
                .saturating_sub(u64::try_from(image.rgba8.len()).unwrap_or(u64::MAX));
        }
        removed
    }

    /// 读取并解码 PNG 文件（任意路径）。
    ///
    /// 文件必须存在且为普通文件，体积不超过库的总字节上限；解码上限取自
    /// [`TextureLimits::image_limits`]。需要包根约束时请用
    /// [`TextureLibrary::load_png_under`]。
    pub fn load_png(&mut self, id: TextureId, path: impl AsRef<Path>) -> AssetResult<()> {
        let raw = read_file_capped(path.as_ref(), self.limits.max_total_bytes)?;
        self.insert_decoded(id, &raw)
    }

    /// 读取 `root` 之下 `relative` 的 PNG 文件并解码。
    ///
    /// `relative` 必须是相对路径且不含 `..`；canonicalize 后必须仍位于 `root` 内，
    /// 否则报 [`AssetError::PathEscape`]（防符号链接逃逸）。详见
    /// [`resolve_under_root`]。不防御并发不可信写者（TOCTOU）。
    pub fn load_png_under(
        &mut self,
        root: impl AsRef<Path>,
        id: TextureId,
        relative: impl AsRef<Path>,
    ) -> AssetResult<()> {
        let resolved = resolve_under_root(root.as_ref(), relative.as_ref())?;
        let raw = read_file_capped(&resolved, self.limits.max_total_bytes)?;
        self.insert_decoded(id, &raw)
    }

    fn insert_decoded(&mut self, id: TextureId, bytes: &[u8]) -> AssetResult<()> {
        let image = ImageAsset::from_png_with_limits(bytes, &self.limits.image_limits)?;
        self.insert(id, image)
    }
}

impl Default for TextureLibrary {
    fn default() -> Self {
        Self::with_limits(TextureLimits::default())
    }
}

pub(crate) fn read_file_capped(path: &Path, max_bytes: u64) -> AssetResult<Vec<u8>> {
    let metadata = fs::metadata(path).map_err(map_io_error)?;
    if !metadata.is_file() {
        return Err(AssetError::NotRegularFile);
    }
    if metadata.len() > max_bytes {
        return Err(AssetError::FileTooLarge {
            bytes: metadata.len(),
            max: max_bytes,
        });
    }
    let initial = usize::try_from(metadata.len())
        .unwrap_or(0)
        .min(1024 * 1024);
    let file = File::open(path).map_err(map_io_error)?;
    let mut limited = file.take(max_bytes.saturating_add(1));
    let mut buffer = Vec::with_capacity(initial);
    limited.read_to_end(&mut buffer).map_err(map_io_error)?;
    let actual = u64::try_from(buffer.len()).map_err(|_| AssetError::Overflow)?;
    if actual > max_bytes {
        return Err(AssetError::FileTooLarge {
            bytes: actual,
            max: max_bytes,
        });
    }
    Ok(buffer)
}

fn map_io_error(error: io::Error) -> AssetError {
    AssetError::Io { kind: error.kind() }
}
