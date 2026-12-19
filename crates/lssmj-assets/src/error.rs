//! 统一错误类型。
//!
//! 所有错误载荷都是有界的：数值字段是定长标量，诊断文本通过 [`Detail`]
//! 截断到 [`Detail::MAX_BYTES`] 字节，因此恶意输入无法让错误对象无限膨胀。

use std::fmt;
use std::io;

use crate::model::ModelId;
use crate::texture::TextureId;

/// 资产管线的统一结果类型。
pub type AssetResult<T> = Result<T, AssetError>;

/// 有界的诊断文本（最多 [`Detail::MAX_BYTES`] 字节）。
///
/// 构造时按 UTF-8 字符边界截断，不会包含半截字符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail(String);

impl Detail {
    /// 保留的最大字节数。
    pub const MAX_BYTES: usize = 96;

    /// 从任意文本构造；超长部分按字符边界截断丢弃。
    pub fn new(text: &str) -> Self {
        let mut end = text.len().min(Self::MAX_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        Self(text[..end].to_owned())
    }

    /// 截断后的文本。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Detail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// 纹理/材质/模型资产管线的全部错误。
#[derive(Debug, Clone, PartialEq)]
pub enum AssetError {
    /// 宽或高为 0（空图像）。
    InvalidDimensions {
        /// 请求的宽度。
        width: u32,
        /// 请求的高度。
        height: u32,
    },
    /// 图像超过 [`crate::ImageLimits`] 的尺寸上限。
    DimensionLimit {
        /// 实际宽度。
        width: u32,
        /// 实际高度。
        height: u32,
        /// 允许的最大宽度。
        max_width: u32,
        /// 允许的最大高度。
        max_height: u32,
    },
    /// 解码后的 RGBA8 字节数超过上限。
    ByteLimit {
        /// 需要的字节数。
        bytes: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 给定的 RGBA 缓冲区长度与 `width * height * 4` 不符。
    LengthMismatch {
        /// `width * height * 4` 计算出的期望长度。
        expected: usize,
        /// 实际长度。
        actual: usize,
    },
    /// 像素数或字节数在计算中溢出。
    Overflow,
    /// PNG 结构/校验失败（截断、坏 CRC、调色板缺失等），文本已截断。
    PngFormat(Detail),
    /// PNG 解码器参数错误（调用侧或数据侧），文本已截断。
    PngParameter(Detail),
    /// PNG 解码器的内部分配上限被触发。
    PngLimitExceeded,
    /// 变换后的 PNG 输出色彩类型不受支持（正常输入不会出现）。
    UnsupportedColor(Detail),
    /// 文件系统 I/O 错误，仅保留 [`io::ErrorKind`]。
    Io {
        /// 错误类别。
        kind: io::ErrorKind,
    },
    /// 相对路径为空。
    EmptyPath,
    /// 期望相对路径，但收到绝对路径（含 Windows 盘符前缀）。
    AbsolutePath,
    /// 路径逃出资产根（含 `..`、符号链接指向根外）。
    PathEscape,
    /// 资产根不存在或不是目录。
    RootUnavailable,
    /// 资产根内找不到目标文件。
    FileNotFound,
    /// 目标不是普通文件（目录、设备等）。
    NotRegularFile,
    /// PNG 文件本身超过体积上限。
    FileTooLarge {
        /// 文件字节数。
        bytes: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 纹理 ID 已存在，`insert` 不会覆盖。
    TextureExists(TextureId),
    /// 纹理 ID 不存在。
    TextureMissing(TextureId),
    /// 纹理数量达到库容量上限。
    TextureCountLimit {
        /// 允许的最大张数。
        max: usize,
    },
    /// 纹理总字节数将超过库上限。
    TextureByteLimit {
        /// 插入后需要的总字节数。
        bytes: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 材质 ID 已存在，`insert` 不会覆盖。
    MaterialExists(u64),
    /// 材质数量达到库容量上限。
    MaterialCountLimit {
        /// 允许的最大条数。
        max: usize,
    },
    /// 材质数值字段非有限（NaN/∞）。
    NonFiniteField(&'static str),
    /// 材质数值字段超出允许范围。
    OutOfRangeField {
        /// 字段名。
        field: &'static str,
        /// 实际值。
        value: f32,
        /// 允许下界。
        min: f32,
        /// 允许上界。
        max: f32,
    },
    /// 材质引用的纹理在纹理库中不存在。
    MissingTexture {
        /// 材质资产 ID。
        asset_id: u64,
        /// 缺失的纹理 ID。
        texture: TextureId,
    },
    /// GLB 容器结构错误（坏 magic、非 2.0 版本、长度不符、截断、未知块等）。
    GlbFormat(Detail),
    /// glTF JSON 结构或二进制数据引用错误（字段缺失、访问器/视图越界等）。
    GltfFormat(Detail),
    /// 模型内容不受支持（无三角网格、必需扩展、稀疏访问器、非法权重等）。
    UnsupportedModel(Detail),
    /// 模型数值字段非有限（NaN/∞）。
    ModelNonFinite(&'static str),
    /// 合并后的顶点数超过 [`crate::ModelLimits::max_vertices`]。
    ModelVertexLimit {
        /// 需要的顶点数。
        count: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 合并后的索引数超过 [`crate::ModelLimits::max_indices`]。
    ModelIndexLimit {
        /// 需要的索引数。
        count: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 三角形索引指向不存在的顶点。
    ModelIndexOutOfBounds {
        /// 越界的索引值。
        index: u32,
        /// 该 primitive 的顶点数。
        vertex_count: u32,
    },
    /// 模型其他计数（节点/关节/动画/通道/关键帧）超过限制。
    ModelLimit {
        /// 受限对象名称（如 `nodes`、`joints`、`animations`、`channels`、`keyframes`）。
        what: &'static str,
        /// 实际数量。
        count: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 模型 ID 已存在，`insert` 不会覆盖。
    ModelExists(ModelId),
    /// 模型数量达到库容量上限。
    ModelCountLimit {
        /// 允许的最大模型数。
        max: usize,
    },
    /// 模型库总顶点数将超过上限。
    ModelLibraryVertexLimit {
        /// 插入后需要的总顶点数。
        vertices: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 资产已绑定到其它模型，`bind_model` 不覆盖。
    ModelBindingExists {
        /// 资产 ID。
        asset_id: u64,
        /// 已绑定的模型 ID。
        model: ModelId,
    },
    /// 资产绑定的模型在模型库中不存在。
    MissingModel {
        /// 资产 ID。
        asset_id: u64,
        /// 缺失的模型 ID。
        model: ModelId,
    },
    /// 资产清单 JSON 结构错误（未知字段、类型不符、缺少必填字段、重复键等），文本已截断。
    ManifestJson(Detail),
    /// 资产清单超过上限（JSON 字节数或条目数；`what` 为 `json_bytes`/`textures`/`models`/`materials`）。
    ManifestLimit {
        /// 受限对象名称。
        what: &'static str,
        /// 实际字节数或条目数。
        count: u64,
        /// 允许的上限。
        max: u64,
    },
    /// 资产清单语义非法（`id`/`asset` 为 0、路径为空/过长/含 NUL 等），文本已截断。
    ManifestInvalid(Detail),
    /// 资产清单中同一命名空间内 ID 重复（`what` 为 `texture`/`model`/`material`）。
    ManifestDuplicate {
        /// 重复对象类别。
        what: &'static str,
        /// 重复的 ID 或资产 ID。
        id: u64,
    },
}

impl fmt::Display for AssetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions { width, height } => {
                write!(
                    formatter,
                    "image dimensions {width}x{height} must be non-zero"
                )
            }
            Self::DimensionLimit {
                width,
                height,
                max_width,
                max_height,
            } => write!(
                formatter,
                "image {width}x{height} exceeds limit {max_width}x{max_height}"
            ),
            Self::ByteLimit { bytes, max } => {
                write!(formatter, "decoded image needs {bytes} bytes, limit {max}")
            }
            Self::LengthMismatch { expected, actual } => write!(
                formatter,
                "rgba8 buffer length {actual} does not match expected {expected}"
            ),
            Self::Overflow => formatter.write_str("pixel or byte count overflow"),
            Self::PngFormat(detail) => write!(formatter, "invalid png: {detail}"),
            Self::PngParameter(detail) => {
                write!(formatter, "png decoder parameter error: {detail}")
            }
            Self::PngLimitExceeded => formatter.write_str("png decoder allocation limit exceeded"),
            Self::UnsupportedColor(detail) => {
                write!(formatter, "unsupported png output color: {detail}")
            }
            Self::Io { kind } => write!(formatter, "i/o error: {kind:?}"),
            Self::EmptyPath => formatter.write_str("path is empty"),
            Self::AbsolutePath => formatter.write_str("path must be relative"),
            Self::PathEscape => formatter.write_str("path escapes the asset root"),
            Self::RootUnavailable => {
                formatter.write_str("asset root is missing or not a directory")
            }
            Self::FileNotFound => formatter.write_str("file not found under the asset root"),
            Self::NotRegularFile => formatter.write_str("path is not a regular file"),
            Self::FileTooLarge { bytes, max } => {
                write!(formatter, "file is {bytes} bytes, limit {max}")
            }
            Self::TextureExists(id) => write!(formatter, "{id} already exists in texture library"),
            Self::TextureMissing(id) => write!(formatter, "{id} not found in texture library"),
            Self::TextureCountLimit { max } => {
                write!(formatter, "texture library count limit {max} reached")
            }
            Self::TextureByteLimit { bytes, max } => write!(
                formatter,
                "texture library would hold {bytes} bytes, limit {max}"
            ),
            Self::MaterialExists(asset_id) => {
                write!(formatter, "material {asset_id} already exists")
            }
            Self::MaterialCountLimit { max } => {
                write!(formatter, "material library count limit {max} reached")
            }
            Self::NonFiniteField(field) => {
                write!(formatter, "material field `{field}` must be finite")
            }
            Self::OutOfRangeField {
                field,
                value,
                min,
                max,
            } => write!(
                formatter,
                "material field `{field}` value {value} outside [{min}, {max}]"
            ),
            Self::MissingTexture { asset_id, texture } => {
                write!(
                    formatter,
                    "material {asset_id} references missing {texture}"
                )
            }
            Self::GlbFormat(detail) => write!(formatter, "invalid glb: {detail}"),
            Self::GltfFormat(detail) => write!(formatter, "invalid gltf: {detail}"),
            Self::UnsupportedModel(detail) => write!(formatter, "unsupported model: {detail}"),
            Self::ModelNonFinite(field) => {
                write!(formatter, "model field `{field}` must be finite")
            }
            Self::ModelVertexLimit { count, max } => {
                write!(formatter, "model needs {count} vertices, limit {max}")
            }
            Self::ModelIndexLimit { count, max } => {
                write!(formatter, "model needs {count} indices, limit {max}")
            }
            Self::ModelIndexOutOfBounds {
                index,
                vertex_count,
            } => write!(
                formatter,
                "index {index} is out of bounds for {vertex_count} vertices"
            ),
            Self::ModelLimit { what, count, max } => {
                write!(formatter, "model {what} count {count} exceeds limit {max}")
            }
            Self::ModelExists(id) => write!(formatter, "{id} already exists in model library"),
            Self::ModelCountLimit { max } => {
                write!(formatter, "model library count limit {max} reached")
            }
            Self::ModelLibraryVertexLimit { vertices, max } => write!(
                formatter,
                "model library would hold {vertices} vertices, limit {max}"
            ),
            Self::ModelBindingExists { asset_id, model } => {
                write!(formatter, "asset {asset_id} is already bound to {model}")
            }
            Self::MissingModel { asset_id, model } => {
                write!(formatter, "asset {asset_id} references missing {model}")
            }
            Self::ManifestJson(detail) => {
                write!(formatter, "invalid asset manifest json: {detail}")
            }
            Self::ManifestLimit { what, count, max } => {
                write!(
                    formatter,
                    "asset manifest {what} value {count} exceeds limit {max}"
                )
            }
            Self::ManifestInvalid(detail) => write!(formatter, "invalid asset manifest: {detail}"),
            Self::ManifestDuplicate { what, id } => {
                write!(formatter, "asset manifest has duplicate {what} id {id}")
            }
        }
    }
}

impl std::error::Error for AssetError {}
