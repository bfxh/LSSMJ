//! glTF 2.0 / GLB 模型导入、蒙皮求值与有界模型库。
//!
//! # 选择规则（明确文档化）
//!
//! - **网格**：按默认场景（缺省取 `scenes[0]`；无场景则按节点索引）深度优先先序遍历
//!   节点，取第一个含三角 primitive（`TRIANGLES` / `TRIANGLE_STRIP` / `TRIANGLE_FAN`）
//!   的 mesh 节点；该 mesh 的**全部三角 primitive 依次合并**为一个索引网格（strip/fan
//!   转换为三角形列表，点/线 primitive 跳过）。非三角 primitive 不产生几何。
//! - **蒙皮**：仅使用所选 mesh 节点绑定的 `skin`（其 `joints` 顺序即
//!   [`ModelVertex::joints`] 的槽位语义）；多个 skin 时其余忽略。节点未绑定 skin
//!   则为静态模型，即使文档带 skin/animation 也不做蒙皮。
//! - **动画**：所选模型为蒙皮时读取文档全部 `animation` 为 [`AnimationClip`]，
//!   但 [`ModelAsset::evaluate`] 只采样第 0 个片段；静态模型不读取动画
//!   （`evaluate` 返回基础顶点拷贝）。
//! - **静态变换**：静态模型把所选 mesh 节点的全局变换烘焙进顶点（位置用仿射矩阵，
//!   法线用上 3x3 逆转置并归一化）；蒙皮模型按 glTF 规范忽略 mesh 节点自身变换，
//!   由关节全局矩阵 × 逆绑定矩阵求值，输出位于 glTF 模型空间（场景根空间）。
//! - **节点层级**：读取整个文档的节点（含 `matrix` 分解为 TRS），关节全局矩阵沿
//!   父链传播到根。未被子级引用的节点也是其自身层级的根。
//!
//! # 支持范围
//!
//! - GLB 2.0 容器（JSON 块 + 可选 BIN 块）优先；`from_gltf_json` 需调用方按
//!   `buffers[i]` 顺序提供原始缓冲字节（不解析外部 URI / data URI / base64）。
//! - 顶点属性：`POSITION`（VEC3 f32，必需）、`NORMAL`（VEC3 f32，缺失或出现零向量时
//!   计算平滑面法线）、`TANGENT`（VEC4 f32；存在时解析 xyz 并对法线正交化，w 记
//!   手性符号；缺失或出现零向量时按三角形 positions/uv 生成每顶点切线，见
//!   [`ModelAsset::tangents`]）、`TEXCOORD_0`（VEC2 f32 或 normalized u8/u16；缺失为 0）、
//!   `JOINTS_0`（VEC4 u8/u16）、`WEIGHTS_0`（VEC4 f32 或 normalized u8/u16；权重
//!   归一化，权重和 ≤ 0 时绑定 joint 0 且权重 1）。
//! - 索引：u8/u16/u32；无索引 primitive 按顺序生成；索引越界、数量非 3 的倍数
//!   （TRIANGLES）、NaN/∞ 一律拒绝。
//! - 动画：`translation` / `rotation` / `scale` 通道，`STEP` / `LINEAR`（旋转 slerp）/
//!   `CUBICSPLINE` 插值；`weights` 通道跳过。无通道覆盖的节点使用节点默认 TRS。
//! - 逆绑定矩阵缺省为单位阵；`inverseBindMatrices` 数量必须等于关节数。
//!
//! # 不支持（明确拒绝或忽略）
//!
//! - 稀疏（sparse）访问器、MAT2/MAT3 访问器 → 拒绝；未知/必需扩展（如 Draco 压缩、
//!   量化网格）→ 拒绝。
//! - morph targets / 多材质 / 纹理解码不处理：网格不含材质分组，纹理由已有
//!   [`crate::TextureLibrary`] / [`crate::AssetLibrary`] 管线加载。
//! - 点/线 primitive 跳过；`extensionsUsed` 忽略。

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use gltf::json::Root;
use gltf::json::accessor::{ComponentType, GenericComponentType, Type as AccessorType};
use gltf::json::animation::{Interpolation as GltfInterpolation, Property};
use gltf::json::mesh::{Mode, Semantic};
use gltf::json::validation::Checked;

use crate::error::{AssetError, AssetResult, Detail};
use crate::math::{
    Mat4, QUAT_IDENTITY, Vec3, decompose_matrix, mul_mat3_vec3, normal_matrix, normalize_quat,
    normalize3,
};
use crate::path_guard::resolve_under_root;
use crate::skin::{
    AnimationChannel, AnimationClip, ChannelPath, FALLBACK_NORMAL, Interpolation, MAX_INFLUENCES,
    NodeRest, SkinData,
};
use crate::texture::read_file_capped;

/// GLB 魔数。
const GLB_MAGIC: &[u8; 4] = b"glTF";
/// GLB 头部字节数（magic + version + length）。
const GLB_HEADER_LEN: usize = 12;
/// GLB 块头字节数（length + type）。
const GLB_CHUNK_HEADER_LEN: usize = 8;
/// GLB JSON 块类型。
const GLB_CHUNK_JSON: &[u8; 4] = b"JSON";
/// GLB BIN 块类型。
const GLB_CHUNK_BIN: &[u8; 4] = b"BIN\0";
/// 片段名保留的最大字节数。
const CLIP_NAME_MAX_BYTES: usize = 64;

/// 模型句柄。应用自定义的不透明 ID，本 crate 不解释其语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModelId(pub u64);

impl fmt::Display for ModelId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "model#{}", self.0)
    }
}

/// 统一后的模型顶点。
///
/// 非蒙皮顶点的 `joints`/`weights` 恒为 0。蒙皮顶点的 `joints` 是所选 skin
/// `joints` 数组的槽位索引（0..关节数），`weights` 已归一化且和为 1。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ModelVertex {
    /// 顶点位置（glTF 模型空间，右手系、+Y 向上、单位米）。
    pub position: [f32; 3],
    /// 单位法线。
    pub normal: [f32; 3],
    /// 第一套纹理坐标；缺失时为 `[0.0, 0.0]`。
    pub uv: [f32; 2],
    /// 4 个骨骼槽位索引（非蒙皮为 0）。
    pub joints: [u16; 4],
    /// 4 个骨骼权重（非蒙皮为 0；蒙皮归一化）。
    pub weights: [f32; 4],
}

/// 绑定姿态（rest pose）的轴对齐包围盒。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelBounds {
    /// 各轴最小值。
    pub min: [f32; 3],
    /// 各轴最大值。
    pub max: [f32; 3],
}

impl ModelBounds {
    /// 包围盒中心。
    pub fn center(&self) -> [f32; 3] {
        [
            0.5 * (self.min[0] + self.max[0]),
            0.5 * (self.min[1] + self.max[1]),
            0.5 * (self.min[2] + self.max[2]),
        ]
    }

    /// 包围盒尺寸（各轴 max - min）。
    pub fn size(&self) -> [f32; 3] {
        [
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
            self.max[2] - self.min[2],
        ]
    }
}

/// 模型解析上限。
///
/// 默认：20 万顶点、100 万索引、256 关节、64 动画、2048 通道、131072 关键帧、
/// 8192 节点、64 MiB 文件、256 MiB 缓冲数据。均可按需调整（例如测试用更小值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelLimits {
    /// 合并后的顶点数上限。
    pub max_vertices: usize,
    /// 合并后的索引数上限。
    pub max_indices: usize,
    /// 所选 skin 的关节数上限。
    pub max_joints: usize,
    /// 动画片段数上限。
    pub max_animations: usize,
    /// 动画通道总数上限（所有片段求和）。
    pub max_channels: usize,
    /// 关键帧总数上限（所有通道输入帧数求和）。
    pub max_keyframes: usize,
    /// 文档节点数上限。
    pub max_nodes: usize,
    /// 单个 GLB/JSON 输入字节数上限。
    pub max_file_bytes: u64,
    /// 缓冲数据总字节数上限。
    pub max_buffer_bytes: u64,
}

impl ModelLimits {
    /// 默认顶点上限：200 000。
    pub const DEFAULT_MAX_VERTICES: usize = 200_000;
    /// 默认索引上限：1 000 000。
    pub const DEFAULT_MAX_INDICES: usize = 1_000_000;
    /// 默认关节数上限：256。
    pub const DEFAULT_MAX_JOINTS: usize = 256;
    /// 默认动画片段上限：64。
    pub const DEFAULT_MAX_ANIMATIONS: usize = 64;
    /// 默认通道总数上限：2048。
    pub const DEFAULT_MAX_CHANNELS: usize = 2048;
    /// 默认关键帧总数上限：131 072。
    pub const DEFAULT_MAX_KEYFRAMES: usize = 131_072;
    /// 默认节点数上限：8192。
    pub const DEFAULT_MAX_NODES: usize = 8192;
    /// 默认文件字节上限：64 MiB。
    pub const DEFAULT_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
    /// 默认缓冲数据上限：256 MiB。
    pub const DEFAULT_MAX_BUFFER_BYTES: u64 = 256 * 1024 * 1024;
}

impl Default for ModelLimits {
    fn default() -> Self {
        Self {
            max_vertices: Self::DEFAULT_MAX_VERTICES,
            max_indices: Self::DEFAULT_MAX_INDICES,
            max_joints: Self::DEFAULT_MAX_JOINTS,
            max_animations: Self::DEFAULT_MAX_ANIMATIONS,
            max_channels: Self::DEFAULT_MAX_CHANNELS,
            max_keyframes: Self::DEFAULT_MAX_KEYFRAMES,
            max_nodes: Self::DEFAULT_MAX_NODES,
            max_file_bytes: Self::DEFAULT_MAX_FILE_BYTES,
            max_buffer_bytes: Self::DEFAULT_MAX_BUFFER_BYTES,
        }
    }
}

/// 导入后的单个模型资产：一个索引网格 + 可选蒙皮与动画片段。
///
/// `Debug` 输出只包含计数与包围盒，不打印顶点/关键帧数据。
/// 字段私有，外部只能通过 [`ModelAsset::from_glb`] /
/// [`ModelAsset::from_gltf_json`] 构造，保证内部不变量（索引不越界、权重归一化等）。
#[derive(Clone)]
pub struct ModelAsset {
    /// 绑定姿态顶点（静态模型已烘焙 mesh 节点全局变换；蒙皮模型为 mesh 空间）。
    vertices: Vec<ModelVertex>,
    /// 三角形索引列表（长度恒为 3 的倍数，指向 `vertices`）。
    indices: Vec<u32>,
    /// 绑定姿态顶点包围盒（字段与方法 [`ModelAsset::bounds`] 等价；可直接读
    /// `asset.bounds` 或调用 `asset.bounds()`）。
    pub bounds: ModelBounds,
    /// 每顶点切线 `[x, y, z, w]`（与 `vertices` 等长、一一对应；xyz 已对法线正交化
    /// 并归一化，`w ∈ {-1, +1}` 为副切线手性：`bitangent = cross(normal, tangent) * w`）。
    tangents: Vec<[f32; 4]>,
    /// 蒙皮/骨架/动画数据；静态模型为 `None`。
    skin: Option<SkinData>,
}

impl fmt::Debug for ModelAsset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelAsset")
            .field("vertices", &self.vertices.len())
            .field("indices", &self.indices.len())
            .field("skinned", &self.is_skinned())
            .field("clips", &self.clip_count())
            .field("animation_seconds", &self.animation_seconds())
            .field("bounds", &self.bounds)
            .finish()
    }
}

impl ModelAsset {
    /// 从 GLB 2.0 字节解析（默认 [`ModelLimits`]）。
    pub fn from_glb(bytes: &[u8]) -> AssetResult<Self> {
        Self::from_glb_with_limits(bytes, &ModelLimits::default())
    }

    /// 用指定上限从 GLB 2.0 字节解析。
    ///
    /// 只接受单缓冲 GLB（`buffers[0]` 无 `uri`，数据来自 BIN 块）；包含外部/内联
    /// URI 缓冲、未知块、长度不符或截断的输入返回 [`AssetError::GlbFormat`]。
    pub fn from_glb_with_limits(bytes: &[u8], limits: &ModelLimits) -> AssetResult<Self> {
        let (root, buffers) = parse_glb(bytes, limits)?;
        build_from_root(root, &buffers, limits)
    }

    /// 从 glTF 2.0 JSON 字节与外部缓冲数据解析（默认 [`ModelLimits`]）。
    ///
    /// `buffers[i]` 对应文档 `buffers[i]` 的原始字节（长度不得小于声明的
    /// `byteLength`）；`uri` 字段被忽略，不解析外部文件、data URI 或 base64。
    pub fn from_gltf_json(json: &[u8], buffers: &[&[u8]]) -> AssetResult<Self> {
        Self::from_gltf_json_with_limits(json, buffers, &ModelLimits::default())
    }

    /// 用指定上限从 glTF 2.0 JSON 字节与外部缓冲数据解析。
    pub fn from_gltf_json_with_limits(
        json: &[u8],
        buffers: &[&[u8]],
        limits: &ModelLimits,
    ) -> AssetResult<Self> {
        let json_size = u64::try_from(json.len()).map_err(|_| AssetError::Overflow)?;
        if json_size > limits.max_file_bytes {
            return Err(AssetError::FileTooLarge {
                bytes: json_size,
                max: limits.max_file_bytes,
            });
        }
        let root: Root = gltf::json::deserialize::from_slice(json)
            .map_err(|error| gltf_error(&error.to_string()))?;
        if root.buffers.len() > buffers.len() {
            return Err(gltf_error("missing buffer data for gltf buffer"));
        }
        let mut owned = Vec::with_capacity(root.buffers.len());
        for (index, buffer) in root.buffers.iter().enumerate() {
            let declared =
                usize::try_from(buffer.byte_length.0).map_err(|_| AssetError::Overflow)?;
            let data = buffers[index];
            if data.len() < declared {
                return Err(gltf_error("buffer data shorter than declared byteLength"));
            }
            owned.push(data[..declared].to_vec());
        }
        build_from_root(root, &owned, limits)
    }

    /// 在 `time_seconds` 时刻求值，返回模型空间顶点（长度等于 [`Self::vertices`]）。
    ///
    /// - 非蒙皮模型：忽略时间，直接返回基础顶点拷贝。
    /// - 蒙皮模型：时间按 `rem_euclid(duration)` 循环到 `[0, duration)`；片段时长
    ///   为 0、无片段或时间非有限时返回静止姿态（节点默认 TRS 的蒙皮结果）。
    ///   通道在自身关键帧范围外夹取首/尾值。
    ///
    /// 蒙皮采用线性混合蒙皮（LBS）：位置为 4 个关节矩阵（全局 × 逆绑定）加权和，
    /// 法线用各关节矩阵上 3x3 加权后归一化（退化时回退 `(0, 1, 0)`），UV 不变。
    /// 输出位于 glTF 模型空间，渲染器直接叠加实例平移/旋转即可。
    pub fn evaluate(&self, time_seconds: f32) -> Vec<ModelVertex> {
        match &self.skin {
            Some(skin) => skin.evaluate(&self.vertices, 0, time_seconds),
            None => self.vertices.clone(),
        }
    }

    /// GPU 蒙皮帧：`clip 0` 在 `time_seconds` 时刻每个关节槽位的蒙皮矩阵
    /// `jointGlobal * inverseBind`，列主序 `[[f32; 4]; 4]`（`matrix[col][row]`，
    /// 与 WGSL `mat4x4<f32>` 的内存布局一致，可直接作为 storage/uniform 上传）。
    ///
    /// - 非蒙皮模型返回 `None`（无关节、无需 palette）；蒙皮模型返回长度恒为
    ///   [`Self::skin_joint_count`] 的 `Some`（至少 1 个关节）。
    /// - 时间采样与 [`Self::evaluate`] **共用同一逻辑**（[`Self::evaluate`] 与
    ///   本方法都调用内部的 `SkinData::joint_matrices`）：只采样第 0 个片段、
    ///   时间按 `rem_euclid(duration)` 循环、通道在关键帧范围外夹取、片段时长为 0
    ///   或时间非有限时回退静止姿态。
    /// - 顶点侧 LBS 由调用方（着色器）完成：位置为 4 个关节矩阵加权和，法线用
    ///   各矩阵上 3×3 加权后归一化（权重和 ≤ 0 时使用 rest 位姿）。对合法蒙皮
    ///   模型（权重已归一化且和为 1），GPU 结果与 [`Self::evaluate`] 一致。
    ///
    /// 绑定姿态顶点仍通过 [`Self::rest_vertices`]（或 [`Self::vertices`]）读取，
    /// 索引通过 [`Self::indices`] 读取。
    pub fn gpu_skin_frame(&self, time_seconds: f32) -> Option<Vec<[[f32; 4]; 4]>> {
        let skin = self.skin.as_ref()?;
        Some(
            skin.joint_matrices(0, time_seconds)
                .into_iter()
                .map(|matrix| matrix.cols)
                .collect(),
        )
    }

    /// 基础绑定顶点（rest pose）原样只读切片：静态模型已烘焙 mesh 节点全局变换，
    /// 蒙皮模型为 mesh 空间；蒙皮顶点的 `joints` / `weights` 保留（非蒙皮恒为 0）。
    ///
    /// 供 GPU 蒙皮上传不可变顶点缓冲使用；[`Self::vertices`] 与其等价。
    pub fn rest_vertices(&self) -> &[ModelVertex] {
        &self.vertices
    }

    /// 每顶点切线 `[x, y, z, w]`，与 [`Self::rest_vertices`] / [`Self::vertices`]
    /// 等长且一一对应。
    ///
    /// 来源：primitive 带 `TANGENT` 访问器时解析并按顶点法线正交化（w 取原符号）；
    /// 否则按该 primitive 的三角形 positions/uv 累加生成（`w` 由
    /// `dot(cross(normal, tangent), bitangent)` 的符号决定）。静态模型的切线随 mesh
    /// 节点全局变换的法线矩阵旋转，蒙皮模型保持在 mesh 空间（与法线一致，由 GPU
    /// 着色器按与法线相同的 LBS 权重变换）。退化 UV 的顶点回退为与法线正交的任意
    /// 单位切线（`w = +1`）。
    pub fn tangents(&self) -> &[[f32; 4]] {
        &self.tangents
    }

    /// 蒙皮关节槽位数；非蒙皮模型为 0。
    ///
    /// 等于 [`Self::gpu_skin_frame`] 返回的矩阵数量，也是 GPU palette 所需的
    /// 蒙皮矩阵个数（上限由 [`ModelLimits::max_joints`] 控制，默认 256）。
    pub fn skin_joint_count(&self) -> usize {
        self.skin.as_ref().map_or(0, |skin| skin.joints.len())
    }

    /// 绑定姿态顶点（静态模型已应用 mesh 节点全局变换；蒙皮模型为 mesh 空间）。
    pub fn vertices(&self) -> &[ModelVertex] {
        &self.vertices
    }

    /// 三角形索引（长度恒为 3 的倍数）。
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// 是否带蒙皮。
    pub fn is_skinned(&self) -> bool {
        self.skin.is_some()
    }

    /// 第 0 个动画片段的时长（秒）；无动画或静态模型为 0。
    pub fn animation_seconds(&self) -> f32 {
        self.skin
            .as_ref()
            .and_then(|skin| skin.clips.first())
            .map_or(0.0, |clip| clip.duration)
    }

    /// 动画片段数；静态模型为 0。
    pub fn clip_count(&self) -> usize {
        self.skin.as_ref().map_or(0, |skin| skin.clips.len())
    }

    /// 全部动画片段元数据；静态模型返回空切片。
    pub fn clips(&self) -> &[AnimationClip] {
        self.skin.as_ref().map_or(&[], |skin| skin.clips.as_slice())
    }

    /// 绑定姿态包围盒（`asset.bounds` 字段的方法形式，二者等价）。
    pub fn bounds(&self) -> ModelBounds {
        self.bounds
    }
}

/// 模型库上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelLibraryLimits {
    /// 最多允许的模型数。
    pub max_models: usize,
    /// 库内模型顶点总数上限（按绑定姿态顶点数计）。
    pub max_total_vertices: u64,
    /// 解析/加载单个模型时的限制（含文件大小上限）。
    pub model_limits: ModelLimits,
}

impl ModelLibraryLimits {
    /// 默认模型数上限：32。
    pub const DEFAULT_MAX_MODELS: usize = 32;
    /// 默认总顶点上限：1 000 000。
    pub const DEFAULT_MAX_TOTAL_VERTICES: u64 = 1_000_000;
}

impl Default for ModelLibraryLimits {
    fn default() -> Self {
        Self {
            max_models: Self::DEFAULT_MAX_MODELS,
            max_total_vertices: Self::DEFAULT_MAX_TOTAL_VERTICES,
            model_limits: ModelLimits::default(),
        }
    }
}

/// 有界模型库（`ModelId -> ModelAsset`），默认最多 32 个、总顶点 1 000 000。
///
/// `insert` 只新增不覆盖（重复 ID 报 [`AssetError::ModelExists`]）；替换请先
/// `remove`。加载入口 [`ModelLibrary::load_glb_under`] 复用资产根路径约束
/// （[`resolve_under_root`]）并限制文件体积（`model_limits.max_file_bytes`，默认 64 MiB）。
///
/// `Debug` 只输出计数与关键上限，不打印模型内容。
#[derive(Clone)]
pub struct ModelLibrary {
    models: HashMap<ModelId, ModelAsset>,
    total_vertices: u64,
    limits: ModelLibraryLimits,
}

impl fmt::Debug for ModelLibrary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelLibrary")
            .field("models", &self.models.len())
            .field("total_vertices", &self.total_vertices)
            .field("max_models", &self.limits.max_models)
            .field("max_total_vertices", &self.limits.max_total_vertices)
            .finish()
    }
}

impl ModelLibrary {
    /// 用默认上限创建空库。
    pub fn new() -> Self {
        Self::default()
    }

    /// 用自定义上限创建空库。
    pub fn with_limits(limits: ModelLibraryLimits) -> Self {
        Self {
            models: HashMap::new(),
            total_vertices: 0,
            limits,
        }
    }

    /// 当前上限配置。
    pub fn limits(&self) -> ModelLibraryLimits {
        self.limits
    }

    /// 模型数量。
    pub fn len(&self) -> usize {
        self.models.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// 库内模型顶点总数。
    pub fn total_vertices(&self) -> u64 {
        self.total_vertices
    }

    /// 按 ID 取模型。
    pub fn get(&self, id: ModelId) -> Option<&ModelAsset> {
        self.models.get(&id)
    }

    /// 只读遍历全部已加载模型 `(ModelId, &ModelAsset)`。
    ///
    /// 遍历顺序跟随内部哈希表、不保证稳定；需要确定性顺序（例如 GPU 网格缓存
    /// 分配与哈希）时请按 `ModelId` 排序。
    pub fn iter(&self) -> impl Iterator<Item = (ModelId, &ModelAsset)> {
        self.models.iter().map(|(&id, model)| (id, model))
    }

    /// 插入模型。
    ///
    /// 错误：ID 已存在 [`AssetError::ModelExists`]（不覆盖）、数量上限
    /// [`AssetError::ModelCountLimit`]、总顶点上限
    /// [`AssetError::ModelLibraryVertexLimit`]。
    pub fn insert(&mut self, id: ModelId, model: ModelAsset) -> AssetResult<()> {
        if self.models.contains_key(&id) {
            return Err(AssetError::ModelExists(id));
        }
        if self.models.len() >= self.limits.max_models {
            return Err(AssetError::ModelCountLimit {
                max: self.limits.max_models,
            });
        }
        let vertices = u64::try_from(model.vertices.len()).map_err(|_| AssetError::Overflow)?;
        let total = self
            .total_vertices
            .checked_add(vertices)
            .ok_or(AssetError::Overflow)?;
        if total > self.limits.max_total_vertices {
            return Err(AssetError::ModelLibraryVertexLimit {
                vertices: total,
                max: self.limits.max_total_vertices,
            });
        }
        self.total_vertices = total;
        self.models.insert(id, model);
        Ok(())
    }

    /// 移除模型，返回旧值；不存在时返回 `None`。
    pub fn remove(&mut self, id: ModelId) -> Option<ModelAsset> {
        let removed = self.models.remove(&id);
        if let Some(model) = &removed {
            self.total_vertices = self
                .total_vertices
                .saturating_sub(u64::try_from(model.vertices.len()).unwrap_or(u64::MAX));
        }
        removed
    }

    /// 读取并解析 GLB 文件（任意路径，调用方自担信任边界）。
    ///
    /// 文件必须是普通文件且不超过 `model_limits.max_file_bytes`；解析上限取自
    /// [`ModelLibraryLimits::model_limits`]。需要包根约束时请用
    /// [`ModelLibrary::load_glb_under`]。
    pub fn load_glb(&mut self, id: ModelId, path: impl AsRef<Path>) -> AssetResult<()> {
        let raw = read_file_capped(path.as_ref(), self.limits.model_limits.max_file_bytes)?;
        let model = ModelAsset::from_glb_with_limits(&raw, &self.limits.model_limits)?;
        self.insert(id, model)
    }

    /// 读取 `root` 之下 `relative` 的 GLB 并解析入册。
    ///
    /// 路径约束同 [`resolve_under_root`]：拒绝空路径、绝对路径、`..` 与符号链接
    /// 逃逸；文件大小上限默认 64 MiB。解析失败不会占用库容量。
    pub fn load_glb_under(
        &mut self,
        root: impl AsRef<Path>,
        id: ModelId,
        relative: impl AsRef<Path>,
    ) -> AssetResult<()> {
        let resolved = resolve_under_root(root.as_ref(), relative.as_ref())?;
        self.load_glb(id, resolved)
    }
}

impl Default for ModelLibrary {
    fn default() -> Self {
        Self::with_limits(ModelLibraryLimits::default())
    }
}

fn glb_error(message: &str) -> AssetError {
    AssetError::GlbFormat(Detail::new(message))
}

fn gltf_error(message: &str) -> AssetError {
    AssetError::GltfFormat(Detail::new(message))
}

fn unsupported_model(message: &str) -> AssetError {
    AssetError::UnsupportedModel(Detail::new(message))
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// 解析 GLB 2.0 容器，返回 glTF JSON 根与缓冲数据。
fn parse_glb(bytes: &[u8], limits: &ModelLimits) -> AssetResult<(Root, Vec<Vec<u8>>)> {
    let file_size = u64::try_from(bytes.len()).map_err(|_| AssetError::Overflow)?;
    if file_size > limits.max_file_bytes {
        return Err(AssetError::FileTooLarge {
            bytes: file_size,
            max: limits.max_file_bytes,
        });
    }
    if bytes.len() < GLB_HEADER_LEN {
        return Err(glb_error("truncated header"));
    }
    if &bytes[0..4] != GLB_MAGIC {
        return Err(glb_error("bad magic"));
    }
    if read_u32_le(&bytes[4..8]) != 2 {
        return Err(glb_error("unsupported glb version (expected 2)"));
    }
    let declared = read_u32_le(&bytes[8..12]) as usize;
    if declared != bytes.len() {
        return Err(if declared > bytes.len() {
            glb_error("truncated file (length field exceeds data)")
        } else {
            glb_error("length field smaller than data")
        });
    }

    let mut offset = GLB_HEADER_LEN;
    if bytes.len() - offset < GLB_CHUNK_HEADER_LEN {
        return Err(glb_error("truncated json chunk header"));
    }
    let json_len = read_u32_le(&bytes[offset..offset + 4]) as usize;
    if &bytes[offset + 4..offset + 8] != GLB_CHUNK_JSON {
        return Err(glb_error("first chunk is not JSON"));
    }
    offset += GLB_CHUNK_HEADER_LEN;
    let json_end = offset.checked_add(json_len).ok_or(AssetError::Overflow)?;
    if json_end > bytes.len() {
        return Err(glb_error("truncated json chunk"));
    }
    let json_bytes = &bytes[offset..json_end];
    offset = json_end;

    let mut bin: Option<&[u8]> = None;
    if offset < bytes.len() {
        if bytes.len() - offset < GLB_CHUNK_HEADER_LEN {
            return Err(glb_error("truncated bin chunk header"));
        }
        let chunk_len = read_u32_le(&bytes[offset..offset + 4]) as usize;
        if &bytes[offset + 4..offset + 8] != GLB_CHUNK_BIN {
            return Err(glb_error("unexpected chunk type"));
        }
        offset += GLB_CHUNK_HEADER_LEN;
        let chunk_end = offset.checked_add(chunk_len).ok_or(AssetError::Overflow)?;
        if chunk_end > bytes.len() {
            return Err(glb_error("truncated bin chunk"));
        }
        bin = Some(&bytes[offset..chunk_end]);
        offset = chunk_end;
        if offset != bytes.len() {
            return Err(glb_error("trailing bytes after bin chunk"));
        }
    }

    let root: Root = gltf::json::deserialize::from_slice(json_bytes)
        .map_err(|error| gltf_error(&error.to_string()))?;

    let mut buffers = Vec::with_capacity(root.buffers.len());
    for (index, buffer) in root.buffers.iter().enumerate() {
        if buffer.uri.is_some() {
            return Err(unsupported_model(
                "external or data-uri buffers are not supported",
            ));
        }
        if index != 0 {
            return Err(gltf_error("only buffer 0 may omit uri in a glb"));
        }
        let Some(bin_data) = bin else {
            return Err(gltf_error("missing BIN chunk for buffer 0"));
        };
        let declared_len =
            usize::try_from(buffer.byte_length.0).map_err(|_| AssetError::Overflow)?;
        if declared_len > bin_data.len() {
            return Err(glb_error("BIN chunk smaller than buffer byteLength"));
        }
        buffers.push(bin_data[..declared_len].to_vec());
    }
    Ok((root, buffers))
}

/// 版本元数据检查：只接受 glTF 2.x，且 `minVersion` 不得高于 2.0。
fn check_asset_version(root: &Root) -> AssetResult<()> {
    let version = root.asset.version.trim();
    if version.split('.').next() != Some("2") {
        return Err(unsupported_model("only glTF 2.x is supported"));
    }
    if let Some(min_version) = &root.asset.min_version {
        let mut parts = min_version.trim().split('.');
        let major = parts.next().and_then(|part| part.parse::<u32>().ok());
        let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
        match (major, minor) {
            (Some(major), Some(minor)) if major > 2 || (major == 2 && minor > 0) => {
                return Err(unsupported_model("minimum glTF version above 2.0"));
            }
            (Some(major), None) if major > 2 => {
                return Err(unsupported_model("minimum glTF version above 2.0"));
            }
            _ => {}
        }
    }
    if let Some(required) = root.extensions_required.first() {
        return Err(unsupported_model(&format!(
            "required extension `{required}` is not supported"
        )));
    }
    Ok(())
}

/// 由已解析的 glTF JSON 与缓冲数据构造模型。
fn build_from_root(
    root: Root,
    buffers: &[Vec<u8>],
    limits: &ModelLimits,
) -> AssetResult<ModelAsset> {
    check_asset_version(&root)?;

    let mut total_buffer_bytes: u64 = 0;
    for buffer in buffers {
        let len = u64::try_from(buffer.len()).map_err(|_| AssetError::Overflow)?;
        total_buffer_bytes = total_buffer_bytes
            .checked_add(len)
            .ok_or(AssetError::Overflow)?;
    }
    if total_buffer_bytes > limits.max_buffer_bytes {
        return Err(AssetError::ModelLimit {
            what: "buffer_bytes",
            count: total_buffer_bytes,
            max: limits.max_buffer_bytes,
        });
    }

    let node_count = root.nodes.len();
    if node_count > limits.max_nodes {
        return Err(AssetError::ModelLimit {
            what: "nodes",
            count: u64::try_from(node_count).unwrap_or(u64::MAX),
            max: u64::try_from(limits.max_nodes).unwrap_or(u64::MAX),
        });
    }

    // 1. 全部节点转为默认 TRS，并建立父指针与环检查。
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    let mut nodes: Vec<NodeRest> = Vec::with_capacity(node_count);
    for (index, node) in root.nodes.iter().enumerate() {
        let (translation, rotation, scale) = if let Some(matrix) = &node.matrix {
            if node.translation.is_some() || node.rotation.is_some() || node.scale.is_some() {
                return Err(gltf_error("node must not define both matrix and TRS"));
            }
            decompose_matrix(*matrix).ok_or(AssetError::ModelNonFinite("node matrix"))?
        } else {
            let translation = node.translation.unwrap_or([0.0; 3]);
            let rotation = node.rotation.map(|value| value.0).unwrap_or(QUAT_IDENTITY);
            let scale = node.scale.unwrap_or([1.0; 3]);
            if translation.iter().any(|value| !value.is_finite()) {
                return Err(AssetError::ModelNonFinite("node translation"));
            }
            if rotation.iter().any(|value| !value.is_finite()) {
                return Err(AssetError::ModelNonFinite("node rotation"));
            }
            if scale.iter().any(|value| !value.is_finite()) {
                return Err(AssetError::ModelNonFinite("node scale"));
            }
            let rotation = normalize_quat(rotation)
                .ok_or_else(|| gltf_error("node rotation is not a unit quaternion"))?;
            (translation, rotation, scale)
        };
        if let Some(children) = &node.children {
            for child in children {
                let child_index = child.value();
                if child_index >= node_count {
                    return Err(gltf_error("node child index out of range"));
                }
                match parents[child_index] {
                    None => parents[child_index] = Some(index),
                    Some(existing) if existing == index => {}
                    Some(_) => return Err(gltf_error("node has multiple parents")),
                }
            }
        }
        nodes.push(NodeRest {
            parent: None,
            translation,
            rotation,
            scale,
        });
    }
    for (index, parent) in parents.into_iter().enumerate() {
        nodes[index].parent = parent;
    }
    check_node_cycles(&nodes)?;

    // 2. 场景根节点列表（默认场景 > 首个场景 > 全部节点）。
    let scene_roots: Vec<usize> = if let Some(scene_index) = root.scene {
        let index = scene_index.value();
        let scene = root
            .scenes
            .get(index)
            .ok_or_else(|| gltf_error("default scene index out of range"))?;
        scene.nodes.iter().map(|node| node.value()).collect()
    } else if let Some(scene) = root.scenes.first() {
        scene.nodes.iter().map(|node| node.value()).collect()
    } else {
        (0..node_count).collect()
    };

    // 3. 先序遍历，找第一个可渲染 mesh 节点。
    let mut visited = vec![false; node_count];
    let mut stack: Vec<usize> = Vec::new();
    for &root_index in scene_roots.iter().rev() {
        if root_index >= node_count {
            return Err(gltf_error("scene node index out of range"));
        }
        stack.push(root_index);
    }
    let mut selected: Option<(usize, usize)> = None;
    while let Some(node_index) = stack.pop() {
        if visited[node_index] {
            continue;
        }
        visited[node_index] = true;
        let node = &root.nodes[node_index];
        if let Some(mesh_index) = node.mesh {
            let mesh_idx = mesh_index.value();
            let mesh = root
                .meshes
                .get(mesh_idx)
                .ok_or_else(|| gltf_error("mesh index out of range"))?;
            if mesh_is_renderable(&root, mesh)? {
                selected = Some((node_index, mesh_idx));
                break;
            }
        }
        if let Some(children) = &node.children {
            for child in children.iter().rev() {
                stack.push(child.value());
            }
        }
    }
    let Some((node_index, mesh_idx)) = selected else {
        return Err(unsupported_model("no triangle mesh found"));
    };

    let reader = Reader {
        root: &root,
        buffers,
    };
    let selected_node = &root.nodes[node_index];
    let skin_index = match selected_node.skin {
        Some(index) => {
            if index.value() >= root.skins.len() {
                return Err(gltf_error("skin index out of range"));
            }
            Some(index.value())
        }
        None => None,
    };
    let skin_data = match skin_index {
        Some(index) => Some(load_skin(&reader, &root, &nodes, index, limits)?),
        None => None,
    };
    let joint_count = skin_data.as_ref().map(|skin| skin.joints.len());
    let mut mesh = load_mesh(&reader, &root.meshes[mesh_idx], joint_count, limits)?;

    // 4. 静态模型烘焙 mesh 节点全局变换；蒙皮模型保持 mesh 空间（glTF 规范）。
    if skin_data.is_none() {
        let global = node_global_matrix(&nodes, node_index);
        let normal_mat = normal_matrix(&global);
        for vertex in &mut mesh.vertices {
            vertex.position = global.transform_point(vertex.position);
            vertex.normal =
                normalize3(mul_mat3_vec3(&normal_mat, vertex.normal)).unwrap_or(FALLBACK_NORMAL);
            vertex.joints = [0; 4];
            vertex.weights = [0.0; 4];
        }
        for tangent in &mut mesh.tangents {
            let rotated = normalize3(mul_mat3_vec3(
                &normal_mat,
                [tangent[0], tangent[1], tangent[2]],
            ))
            .unwrap_or([1.0, 0.0, 0.0]);
            tangent[0] = rotated[0];
            tangent[1] = rotated[1];
            tangent[2] = rotated[2];
        }
    }

    let bounds = compute_bounds(&mesh.vertices);
    Ok(ModelAsset {
        vertices: mesh.vertices,
        indices: mesh.indices,
        bounds,
        tangents: mesh.tangents,
        skin: skin_data,
    })
}

/// 检查节点父链无环（迭代三色标记）。
fn check_node_cycles(nodes: &[NodeRest]) -> AssetResult<()> {
    let mut state = vec![0u8; nodes.len()];
    for start in 0..nodes.len() {
        if state[start] == 2 {
            continue;
        }
        let mut path = Vec::new();
        let mut current = Some(start);
        while let Some(index) = current {
            match state[index] {
                1 => return Err(gltf_error("node hierarchy contains a cycle")),
                2 => break,
                _ => {
                    state[index] = 1;
                    path.push(index);
                    current = nodes[index].parent;
                }
            }
        }
        for index in path {
            state[index] = 2;
        }
    }
    Ok(())
}

/// 计算节点的全局矩阵（沿父链从根向下累乘）。
fn node_global_matrix(nodes: &[NodeRest], index: usize) -> Mat4 {
    let mut chain = Vec::new();
    let mut current = Some(index);
    while let Some(node_index) = current {
        chain.push(node_index);
        if chain.len() > nodes.len() {
            break;
        }
        current = nodes[node_index].parent;
    }
    let mut global = Mat4::IDENTITY;
    for &node_index in chain.iter().rev() {
        let node = &nodes[node_index];
        let local = Mat4::from_trs(node.translation, node.rotation, node.scale);
        global = global.mul(&local);
    }
    global
}

/// 粗判 mesh 是否含至少一个能产生三角形的 primitive（不读取二进制数据）。
fn mesh_is_renderable(root: &Root, mesh: &gltf::json::Mesh) -> AssetResult<bool> {
    for primitive in &mesh.primitives {
        let mode = match &primitive.mode {
            Checked::Valid(mode) => *mode,
            Checked::Invalid => return Err(gltf_error("invalid primitive mode")),
        };
        if !matches!(
            mode,
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            continue;
        }
        let Some(position_index) = primitive
            .attributes
            .get(&Checked::Valid(Semantic::Positions))
        else {
            return Err(gltf_error("triangle primitive missing POSITION"));
        };
        let position_count = root
            .accessors
            .get(position_index.value())
            .map(|accessor| accessor.count.0)
            .ok_or_else(|| gltf_error("accessor index out of range"))?;
        let element_count = match &primitive.indices {
            Some(index) => root
                .accessors
                .get(index.value())
                .map(|accessor| accessor.count.0)
                .ok_or_else(|| gltf_error("accessor index out of range"))?,
            None => position_count,
        };
        if element_count >= 3 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 合并后的 mesh 数据（静态模型尚未烘焙节点变换）。
struct LoadedMesh {
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
    tangents: Vec<[f32; 4]>,
}

/// 读取 skin：关节列表、逆绑定矩阵（缺省单位阵）以及全部动画片段。
fn load_skin(
    reader: &Reader<'_>,
    root: &Root,
    nodes: &[NodeRest],
    skin_index: usize,
    limits: &ModelLimits,
) -> AssetResult<SkinData> {
    let skin = root
        .skins
        .get(skin_index)
        .ok_or_else(|| gltf_error("skin index out of range"))?;
    let joint_count = skin.joints.len();
    if joint_count == 0 {
        return Err(gltf_error("skin has no joints"));
    }
    if joint_count > limits.max_joints {
        return Err(AssetError::ModelLimit {
            what: "joints",
            count: u64::try_from(joint_count).unwrap_or(u64::MAX),
            max: u64::try_from(limits.max_joints).unwrap_or(u64::MAX),
        });
    }
    let mut joints = Vec::with_capacity(joint_count);
    for joint in &skin.joints {
        let node_index = joint.value();
        if node_index >= nodes.len() {
            return Err(gltf_error("skin joint node index out of range"));
        }
        joints.push(node_index);
    }
    let inverse_bind = match skin.inverse_bind_matrices {
        Some(accessor_index) => {
            let info = reader.accessor_info(accessor_index.value())?;
            if info.comp != Component::F32 || info.dims != 16 {
                return Err(gltf_error("inverseBindMatrices must be MAT4 float"));
            }
            if info.count != joint_count {
                return Err(gltf_error(
                    "inverseBindMatrices count must equal skin joint count",
                ));
            }
            let flat = reader.read_flat_f32(&info, 16, "inverse_bind_matrix")?;
            flat.as_chunks::<16>()
                .0
                .iter()
                .map(|chunk| Mat4::from_cols_array(*chunk))
                .collect()
        }
        None => vec![Mat4::IDENTITY; joint_count],
    };
    let clips = load_animations(reader, root, nodes.len(), limits)?;
    Ok(SkinData {
        nodes: nodes.to_vec(),
        joints,
        inverse_bind,
        clips,
    })
}

/// 片段名按 UTF-8 字符边界截断到 [`CLIP_NAME_MAX_BYTES`] 字节。
fn clip_name(name: Option<&str>, index: usize) -> String {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        return format!("clip{index}");
    };
    if name.len() <= CLIP_NAME_MAX_BYTES {
        return name.to_owned();
    }
    let mut end = CLIP_NAME_MAX_BYTES;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_owned()
}

/// 读取全部动画为片段（`translation`/`rotation`/`scale` 通道；`weights` 跳过）。
fn load_animations(
    reader: &Reader<'_>,
    root: &Root,
    node_count: usize,
    limits: &ModelLimits,
) -> AssetResult<Vec<AnimationClip>> {
    if root.animations.len() > limits.max_animations {
        return Err(AssetError::ModelLimit {
            what: "animations",
            count: u64::try_from(root.animations.len()).unwrap_or(u64::MAX),
            max: u64::try_from(limits.max_animations).unwrap_or(u64::MAX),
        });
    }
    let mut clips = Vec::with_capacity(root.animations.len());
    let mut total_channels: usize = 0;
    let mut total_keyframes: usize = 0;
    for (animation_index, animation) in root.animations.iter().enumerate() {
        let name = clip_name(animation.name.as_deref(), animation_index);
        let mut channels = Vec::new();
        let mut duration = 0.0f32;
        for channel in &animation.channels {
            total_channels = total_channels.saturating_add(1);
            if total_channels > limits.max_channels {
                return Err(AssetError::ModelLimit {
                    what: "channels",
                    count: u64::try_from(total_channels).unwrap_or(u64::MAX),
                    max: u64::try_from(limits.max_channels).unwrap_or(u64::MAX),
                });
            }
            let sampler = animation
                .samplers
                .get(channel.sampler.value())
                .ok_or_else(|| gltf_error("animation sampler index out of range"))?;
            let path = match &channel.target.path {
                Checked::Valid(Property::Translation) => ChannelPath::Translation,
                Checked::Valid(Property::Rotation) => ChannelPath::Rotation,
                Checked::Valid(Property::Scale) => ChannelPath::Scale,
                Checked::Valid(Property::MorphTargetWeights) => continue,
                Checked::Invalid => return Err(gltf_error("invalid animation target path")),
            };
            let target_node = channel.target.node.value();
            if target_node >= node_count {
                return Err(gltf_error("animation target node out of range"));
            }
            let interpolation = match &sampler.interpolation {
                Checked::Valid(GltfInterpolation::Linear) => Interpolation::Linear,
                Checked::Valid(GltfInterpolation::Step) => Interpolation::Step,
                Checked::Valid(GltfInterpolation::CubicSpline) => Interpolation::CubicSpline,
                Checked::Invalid => return Err(gltf_error("invalid animation interpolation")),
            };

            let input = reader.accessor_info(sampler.input.value())?;
            if input.comp != Component::F32 || input.dims != 1 {
                return Err(gltf_error("animation input must be SCALAR float"));
            }
            let keys = input.count;
            if keys == 0 {
                return Err(gltf_error("animation input has no keyframes"));
            }
            total_keyframes = total_keyframes
                .checked_add(keys)
                .ok_or(AssetError::Overflow)?;
            if total_keyframes > limits.max_keyframes {
                return Err(AssetError::ModelLimit {
                    what: "keyframes",
                    count: u64::try_from(total_keyframes).unwrap_or(u64::MAX),
                    max: u64::try_from(limits.max_keyframes).unwrap_or(u64::MAX),
                });
            }
            let times = reader.read_flat_f32(&input, 1, "animation_time")?;
            if times[0] < 0.0 {
                return Err(gltf_error("animation input times must be non-negative"));
            }
            for pair in times.windows(2) {
                if pair[1] <= pair[0] {
                    return Err(gltf_error(
                        "animation input times must be strictly increasing",
                    ));
                }
            }

            let stride = path.components();
            let output = reader.accessor_info(sampler.output.value())?;
            if output.comp != Component::F32 || output.dims != stride {
                return Err(gltf_error("animation output accessor type mismatch"));
            }
            let element_count = match interpolation {
                Interpolation::CubicSpline => keys.checked_mul(3).ok_or(AssetError::Overflow)?,
                Interpolation::Step | Interpolation::Linear => keys,
            };
            if output.count != element_count {
                return Err(gltf_error("animation output count mismatch"));
            }
            let mut values = reader.read_flat_f32(&output, stride, "animation_value")?;
            if path == ChannelPath::Rotation {
                // 归一化每个关键帧的四元数本体（CubicSpline 的切线不归一化）。
                let value_slots: Vec<usize> = match interpolation {
                    Interpolation::CubicSpline => (0..keys).map(|key| key * 3 + 1).collect(),
                    Interpolation::Step | Interpolation::Linear => (0..keys).collect(),
                };
                for slot in value_slots {
                    let base = slot * stride;
                    let raw = [
                        values[base],
                        values[base + 1],
                        values[base + 2],
                        values[base + 3],
                    ];
                    let normalized = normalize_quat(raw)
                        .ok_or_else(|| gltf_error("animation rotation quaternion is zero"))?;
                    values[base..base + 4].copy_from_slice(&normalized);
                }
            }
            let last_time = times[keys - 1];
            if last_time > duration {
                duration = last_time;
            }
            channels.push(AnimationChannel {
                node: target_node,
                path,
                interpolation,
                times,
                values,
            });
        }
        clips.push(AnimationClip {
            name,
            duration,
            channels,
        });
    }
    Ok(clips)
}

/// 读取并合并所选 mesh 的全部三角 primitive。
///
/// `joint_count` 为 `None` 表示静态模型；`Some(n)` 表示蒙皮模型（顶点需带蒙皮属性）。
fn load_mesh(
    reader: &Reader<'_>,
    mesh: &gltf::json::Mesh,
    joint_count: Option<usize>,
    limits: &ModelLimits,
) -> AssetResult<LoadedMesh> {
    let mut vertices: Vec<ModelVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut tangents: Vec<[f32; 4]> = Vec::new();
    let max_vertices = u64::try_from(limits.max_vertices).unwrap_or(u64::MAX);
    let max_indices = u64::try_from(limits.max_indices).unwrap_or(u64::MAX);

    for primitive in &mesh.primitives {
        let mode = match &primitive.mode {
            Checked::Valid(mode) => *mode,
            Checked::Invalid => return Err(gltf_error("invalid primitive mode")),
        };
        if !matches!(
            mode,
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            continue;
        }
        let position_index = primitive
            .attributes
            .get(&Checked::Valid(Semantic::Positions))
            .ok_or_else(|| gltf_error("triangle primitive missing POSITION"))?;
        let position_info = reader.accessor_info(position_index.value())?;
        if position_info.comp != Component::F32 || position_info.dims != 3 {
            return Err(gltf_error("POSITION must be VEC3 float"));
        }
        let vertex_count = position_info.count;
        if vertex_count == 0 {
            continue;
        }
        // 顶点槽位在索引与输出中为 u32；超出 u32 范围（需要 > 48 GiB 位置数据，
        // 正常会被缓冲/文件上限先拦截）直接拒绝，避免索引截断。
        let Ok(vertex_count_u32) = u32::try_from(vertex_count) else {
            return Err(AssetError::ModelVertexLimit {
                count: u64::try_from(vertex_count).unwrap_or(u64::MAX),
                max: u64::from(u32::MAX),
            });
        };

        // 1. 读取原始索引（或顺序索引），并计算所需三角形索引数量。
        enum RawIndices {
            Explicit(Vec<u32>),
            Sequential(usize),
        }
        let raw = match &primitive.indices {
            Some(accessor_index) => {
                let info = reader.accessor_info(accessor_index.value())?;
                if info.dims != 1
                    || info.normalized
                    || !matches!(info.comp, Component::U8 | Component::U16 | Component::U32)
                {
                    return Err(gltf_error(
                        "indices must be non-normalized unsigned integer scalar",
                    ));
                }
                if info.count == 0 {
                    continue;
                }
                if mode == Mode::Triangles && info.count % 3 != 0 {
                    return Err(gltf_error("triangle index count is not a multiple of 3"));
                }
                let raw_count = u64::try_from(info.count).unwrap_or(u64::MAX);
                let needed = match mode {
                    Mode::Triangles => raw_count,
                    _ => raw_count.saturating_sub(2).saturating_mul(3),
                };
                let available = max_indices.saturating_sub(indices.len() as u64);
                if needed > available {
                    return Err(AssetError::ModelIndexLimit {
                        count: (indices.len() as u64).saturating_add(needed),
                        max: limits.max_indices as u64,
                    });
                }
                RawIndices::Explicit(reader.read_indices(&info)?)
            }
            None => {
                if mode == Mode::Triangles && vertex_count % 3 != 0 {
                    return Err(gltf_error("triangle vertex count is not a multiple of 3"));
                }
                RawIndices::Sequential(vertex_count)
            }
        };
        let raw_len = match &raw {
            RawIndices::Explicit(list) => list.len(),
            RawIndices::Sequential(count) => *count,
        };
        if raw_len == 0 {
            continue;
        }
        if mode != Mode::Triangles && raw_len < 3 {
            continue;
        }
        let raw_index = |position: usize| -> u32 {
            match &raw {
                RawIndices::Explicit(list) => list[position],
                // `position < vertex_count <= u32::MAX`。
                RawIndices::Sequential(_) => position as u32,
            }
        };
        let triangle_index_count = if mode == Mode::Triangles {
            raw_len
        } else {
            (raw_len - 2).saturating_mul(3)
        };
        let needed = u64::try_from(triangle_index_count).unwrap_or(u64::MAX);
        let available = max_indices.saturating_sub(indices.len() as u64);
        if needed > available {
            return Err(AssetError::ModelIndexLimit {
                count: (indices.len() as u64).saturating_add(needed),
                max: limits.max_indices as u64,
            });
        }

        // 2. 顶点总数检查（在分配/读取前）。
        let merged_vertices = vertices
            .len()
            .checked_add(vertex_count)
            .ok_or(AssetError::Overflow)?;
        if u64::try_from(merged_vertices).unwrap_or(u64::MAX) > max_vertices {
            return Err(AssetError::ModelVertexLimit {
                count: u64::try_from(merged_vertices).unwrap_or(u64::MAX),
                max: limits.max_vertices as u64,
            });
        }

        // 3. 三角形列表（统一为三角形拓扑并检查越界）。
        let mut triangles: Vec<u32> = Vec::with_capacity(triangle_index_count);
        let vertex_limit = u64::from(vertex_count_u32);
        let mut push_triangle = |a: u32, b: u32, c: u32| -> AssetResult<()> {
            for index in [a, b, c] {
                if u64::from(index) >= vertex_limit {
                    return Err(AssetError::ModelIndexOutOfBounds {
                        index,
                        vertex_count: vertex_count_u32,
                    });
                }
                triangles.push(index);
            }
            Ok(())
        };
        match mode {
            Mode::Triangles => {
                for chunk in (0..raw_len).step_by(3) {
                    push_triangle(raw_index(chunk), raw_index(chunk + 1), raw_index(chunk + 2))?;
                }
            }
            Mode::TriangleStrip => {
                for first in 0..raw_len - 2 {
                    if first % 2 == 0 {
                        push_triangle(
                            raw_index(first),
                            raw_index(first + 1),
                            raw_index(first + 2),
                        )?;
                    } else {
                        push_triangle(
                            raw_index(first + 1),
                            raw_index(first),
                            raw_index(first + 2),
                        )?;
                    }
                }
            }
            Mode::TriangleFan => {
                for first in 0..raw_len - 2 {
                    push_triangle(raw_index(0), raw_index(first + 1), raw_index(first + 2))?;
                }
            }
            _ => continue,
        }
        if triangles.is_empty() {
            continue;
        }

        // 4. 位置 / 法线 / UV。
        let positions = reader.read_flat_f32(&position_info, 3, "position")?;
        let mut normals: Option<Vec<Vec3>> = None;
        if let Some(accessor_index) = primitive.attributes.get(&Checked::Valid(Semantic::Normals)) {
            let info = reader.accessor_info(accessor_index.value())?;
            if info.comp != Component::F32 || info.dims != 3 {
                return Err(gltf_error("NORMAL must be VEC3 float"));
            }
            if info.count != vertex_count {
                return Err(gltf_error("NORMAL count mismatch"));
            }
            let raw_normals = reader.read_flat_f32(&info, 3, "normal")?;
            let mut list = Vec::with_capacity(vertex_count);
            let mut all_valid = true;
            for vertex in 0..vertex_count {
                let normal = [
                    raw_normals[vertex * 3],
                    raw_normals[vertex * 3 + 1],
                    raw_normals[vertex * 3 + 2],
                ];
                match normalize3(normal) {
                    Some(unit) => list.push(unit),
                    None => {
                        all_valid = false;
                        list.push(FALLBACK_NORMAL);
                    }
                }
            }
            if all_valid {
                normals = Some(list);
            }
        }
        let normals = match normals {
            Some(list) => list,
            None => compute_smooth_normals(&positions, &triangles),
        };

        let mut uvs = vec![[0.0f32; 2]; vertex_count];
        if let Some(accessor_index) = primitive
            .attributes
            .get(&Checked::Valid(Semantic::TexCoords(0)))
        {
            let info = reader.accessor_info(accessor_index.value())?;
            if info.dims != 2 {
                return Err(gltf_error("TEXCOORD_0 must be VEC2"));
            }
            match info.comp {
                Component::F32 => {}
                Component::U8 | Component::U16 => {
                    if !info.normalized {
                        return Err(gltf_error("integer TEXCOORD_0 must be normalized"));
                    }
                }
                _ => return Err(gltf_error("TEXCOORD_0 has unsupported component type")),
            }
            if info.count != vertex_count {
                return Err(gltf_error("TEXCOORD_0 count mismatch"));
            }
            let raw_uvs = reader.read_flat_f32(&info, 2, "texcoord")?;
            for vertex in 0..vertex_count {
                uvs[vertex] = [raw_uvs[vertex * 2], raw_uvs[vertex * 2 + 1]];
            }
        }

        // 4b. 切线：优先解析 TANGENT（VEC4 f32），缺失或退化时按 positions/uv 生成。
        let parsed_tangents = match primitive
            .attributes
            .get(&Checked::Valid(Semantic::Tangents))
        {
            Some(accessor_index) => {
                let info = reader.accessor_info(accessor_index.value())?;
                if info.dims != 4 || info.comp != Component::F32 {
                    return Err(gltf_error("TANGENT must be VEC4 float"));
                }
                if info.count != vertex_count {
                    return Err(gltf_error("TANGENT count mismatch"));
                }
                let raw = reader.read_flat_f32(&info, 4, "tangent")?;
                let mut list = Vec::with_capacity(vertex_count);
                let mut all_valid = true;
                for vertex in 0..vertex_count {
                    let xyz = [raw[vertex * 4], raw[vertex * 4 + 1], raw[vertex * 4 + 2]];
                    let sign = if raw[vertex * 4 + 3] < 0.0 { -1.0 } else { 1.0 };
                    match normalize3(xyz) {
                        Some(unit) => list.push(orthogonalize_tangent(normals[vertex], unit, sign)),
                        None => {
                            all_valid = false;
                            list.push([1.0, 0.0, 0.0, 1.0]);
                        }
                    }
                }
                all_valid.then_some(list)
            }
            None => None,
        };
        let primitive_tangents = parsed_tangents
            .unwrap_or_else(|| compute_tangents(&positions, &uvs, &normals, &triangles));

        // 5. 蒙皮属性（仅蒙皮模型读取；缺失权重 → 权重和 0 → 绑定 joint 0）。
        let mut joints_list = vec![[0u16; MAX_INFLUENCES]; vertex_count];
        let mut weights_list = vec![[0.0f32; MAX_INFLUENCES]; vertex_count];
        if let Some(joint_count) = joint_count {
            let mut raw_joints = vec![[0u16; MAX_INFLUENCES]; vertex_count];
            if let Some(accessor_index) = primitive
                .attributes
                .get(&Checked::Valid(Semantic::Joints(0)))
            {
                let info = reader.accessor_info(accessor_index.value())?;
                if info.dims != MAX_INFLUENCES {
                    return Err(gltf_error("JOINTS_0 must be VEC4"));
                }
                if !matches!(info.comp, Component::U8 | Component::U16) {
                    return Err(gltf_error("JOINTS_0 must be unsigned byte or short"));
                }
                if info.count != vertex_count {
                    return Err(gltf_error("JOINTS_0 count mismatch"));
                }
                raw_joints = reader.read_joints_u16(&info)?;
            }
            if let Some(accessor_index) = primitive
                .attributes
                .get(&Checked::Valid(Semantic::Weights(0)))
            {
                let info = reader.accessor_info(accessor_index.value())?;
                if info.dims != MAX_INFLUENCES {
                    return Err(gltf_error("WEIGHTS_0 must be VEC4"));
                }
                match info.comp {
                    Component::F32 => {}
                    Component::U8 | Component::U16 => {
                        if !info.normalized {
                            return Err(gltf_error("integer WEIGHTS_0 must be normalized"));
                        }
                    }
                    _ => {
                        return Err(gltf_error(
                            "WEIGHTS_0 must be float or normalized unsigned byte/short",
                        ));
                    }
                }
                if info.count != vertex_count {
                    return Err(gltf_error("WEIGHTS_0 count mismatch"));
                }
                let raw_weights = reader.read_flat_f32(&info, MAX_INFLUENCES, "weight")?;
                for vertex in 0..vertex_count {
                    let weights = [
                        raw_weights[vertex * MAX_INFLUENCES],
                        raw_weights[vertex * MAX_INFLUENCES + 1],
                        raw_weights[vertex * MAX_INFLUENCES + 2],
                        raw_weights[vertex * MAX_INFLUENCES + 3],
                    ];
                    if weights.iter().any(|&weight| weight < 0.0) {
                        return Err(unsupported_model("negative skin weight"));
                    }
                    let sum: f32 = weights.iter().sum();
                    let (mut normalized, joints) = if sum > 1.0e-8 && sum.is_finite() {
                        (
                            [
                                weights[0] / sum,
                                weights[1] / sum,
                                weights[2] / sum,
                                weights[3] / sum,
                            ],
                            raw_joints[vertex],
                        )
                    } else {
                        // 权重和为 0：绑定 joint 0。
                        ([1.0, 0.0, 0.0, 0.0], [0u16; MAX_INFLUENCES])
                    };
                    // 归一化后的微小浮点误差不改变和；再次校正确保严格归一。
                    let normalized_sum: f32 = normalized.iter().sum();
                    if normalized_sum > 0.0 && normalized_sum.is_finite() {
                        for weight in &mut normalized {
                            *weight /= normalized_sum;
                        }
                    }
                    for &joint in &joints {
                        if usize::from(joint) >= joint_count {
                            return Err(gltf_error("JOINTS_0 index out of range for skin"));
                        }
                    }
                    joints_list[vertex] = joints;
                    weights_list[vertex] = normalized;
                }
            } else {
                // 缺少 WEIGHTS_0：权重和为 0 → 绑定 joint 0。
                for vertex in 0..vertex_count {
                    joints_list[vertex] = [0u16; MAX_INFLUENCES];
                    weights_list[vertex] = [1.0, 0.0, 0.0, 0.0];
                }
            }
        }

        // 6. 合并写入。
        let base = u32::try_from(vertices.len()).map_err(|_| AssetError::Overflow)?;
        tangents.extend_from_slice(&primitive_tangents);
        for vertex in 0..vertex_count {
            vertices.push(ModelVertex {
                position: [
                    positions[vertex * 3],
                    positions[vertex * 3 + 1],
                    positions[vertex * 3 + 2],
                ],
                normal: normals[vertex],
                uv: uvs[vertex],
                joints: joints_list[vertex],
                weights: weights_list[vertex],
            });
        }
        for index in triangles {
            indices.push(base.checked_add(index).ok_or(AssetError::Overflow)?);
        }
    }

    if vertices.is_empty() || indices.is_empty() {
        return Err(unsupported_model("mesh has no triangle geometry"));
    }
    Ok(LoadedMesh {
        vertices,
        indices,
        tangents,
    })
}

/// 把切线投影到法线正交平面并归一化；退化时回退为与法线正交的任意单位向量。
fn orthogonalize_tangent(normal: Vec3, tangent: Vec3, sign: f32) -> [f32; 4] {
    let dot = normal[0] * tangent[0] + normal[1] * tangent[1] + normal[2] * tangent[2];
    let projected = [
        tangent[0] - normal[0] * dot,
        tangent[1] - normal[1] * dot,
        tangent[2] - normal[2] * dot,
    ];
    let unit = normalize3(projected).unwrap_or_else(|| {
        let axis = if normal[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let fallback = [
            normal[1] * axis[2] - normal[2] * axis[1],
            normal[2] * axis[0] - normal[0] * axis[2],
            normal[0] * axis[1] - normal[1] * axis[0],
        ];
        normalize3(fallback).unwrap_or([1.0, 0.0, 0.0])
    });
    let weight = if sign < 0.0 { -1.0 } else { 1.0 };
    [unit[0], unit[1], unit[2], weight]
}

/// 按三角形 positions/uv 生成每顶点切线（与法线正交化，w 为手性符号）。
///
/// 对每个三角形解出 `dP/du` 与 `dP/dv` 并累加到三个顶点；UV 退化（行列式接近 0）
/// 的三角形跳过。最终逐顶点去掉沿法线的分量、归一化，并用
/// `dot(cross(normal, tangent), accumulated_bitangent)` 的符号决定 `w`。
fn compute_tangents(
    positions: &[f32],
    uvs: &[[f32; 2]],
    normals: &[Vec3],
    triangles: &[u32],
) -> Vec<[f32; 4]> {
    let vertex_count = normals.len();
    let mut tangent_accum = vec![[0.0f32; 3]; vertex_count];
    let mut bitangent_accum = vec![[0.0f32; 3]; vertex_count];
    let position = |index: usize| -> Vec3 {
        [
            positions[index * 3],
            positions[index * 3 + 1],
            positions[index * 3 + 2],
        ]
    };
    for triangle in triangles.as_chunks::<3>().0 {
        let (i0, i1, i2) = (
            triangle[0] as usize,
            triangle[1] as usize,
            triangle[2] as usize,
        );
        let p0 = position(i0);
        let p1 = position(i1);
        let p2 = position(i2);
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let du1 = uvs[i1][0] - uvs[i0][0];
        let dv1 = uvs[i1][1] - uvs[i0][1];
        let du2 = uvs[i2][0] - uvs[i0][0];
        let dv2 = uvs[i2][1] - uvs[i0][1];
        let determinant = du1 * dv2 - du2 * dv1;
        if !determinant.is_finite() || determinant.abs() < 1.0e-12 {
            continue;
        }
        let r = 1.0 / determinant;
        let tangent = [
            (e1[0] * dv2 - e2[0] * dv1) * r,
            (e1[1] * dv2 - e2[1] * dv1) * r,
            (e1[2] * dv2 - e2[2] * dv1) * r,
        ];
        let bitangent = [
            (e2[0] * du1 - e1[0] * du2) * r,
            (e2[1] * du1 - e1[1] * du2) * r,
            (e2[2] * du1 - e1[2] * du2) * r,
        ];
        if tangent.iter().any(|value| !value.is_finite())
            || bitangent.iter().any(|value| !value.is_finite())
        {
            continue;
        }
        for index in [i0, i1, i2] {
            for axis in 0..3 {
                tangent_accum[index][axis] += tangent[axis];
                bitangent_accum[index][axis] += bitangent[axis];
            }
        }
    }
    let mut out = Vec::with_capacity(vertex_count);
    for vertex in 0..vertex_count {
        let normal = normals[vertex];
        let bitangent = bitangent_accum[vertex];
        let mut flat = orthogonalize_tangent(normal, tangent_accum[vertex], 1.0);
        let cross = [
            normal[1] * flat[2] - normal[2] * flat[1],
            normal[2] * flat[0] - normal[0] * flat[2],
            normal[0] * flat[1] - normal[1] * flat[0],
        ];
        let handedness =
            cross[0] * bitangent[0] + cross[1] * bitangent[1] + cross[2] * bitangent[2];
        flat[3] = if handedness < 0.0 { -1.0 } else { 1.0 };
        out.push(flat);
    }
    out
}

/// 计算平滑顶点法线（面积加权面法线累加后归一化；退化顶点回退 `(0, 1, 0)`）。
fn compute_smooth_normals(positions: &[f32], triangles: &[u32]) -> Vec<Vec3> {
    let vertex_count = positions.len() / 3;
    let mut accum = vec![[0.0f32; 3]; vertex_count];
    let position = |index: usize| -> Vec3 {
        [
            positions[index * 3],
            positions[index * 3 + 1],
            positions[index * 3 + 2],
        ]
    };
    for triangle in triangles.as_chunks::<3>().0 {
        let (i0, i1, i2) = (
            triangle[0] as usize,
            triangle[1] as usize,
            triangle[2] as usize,
        );
        let p0 = position(i0);
        let p1 = position(i1);
        let p2 = position(i2);
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let face = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        if face.iter().any(|value| !value.is_finite()) {
            continue;
        }
        for index in [i0, i1, i2] {
            for axis in 0..3 {
                accum[index][axis] += face[axis];
            }
        }
    }
    accum
        .into_iter()
        .map(|normal| normalize3(normal).unwrap_or(FALLBACK_NORMAL))
        .collect()
}

/// 计算顶点位置 AABB；空顶点集返回零盒（加载器保证非空）。
fn compute_bounds(vertices: &[ModelVertex]) -> ModelBounds {
    if vertices.is_empty() {
        return ModelBounds {
            min: [0.0; 3],
            max: [0.0; 3],
        };
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in vertices {
        for axis in 0..3 {
            min[axis] = min[axis].min(vertex.position[axis]);
            max[axis] = max[axis].max(vertex.position[axis]);
        }
    }
    ModelBounds { min, max }
}

/// 顶点分量的原始类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Component {
    I8,
    U8,
    I16,
    U16,
    U32,
    F32,
}

impl Component {
    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::U32 | Self::F32 => 4,
        }
    }

    fn from_json(value: &Checked<GenericComponentType>) -> AssetResult<Self> {
        match value {
            Checked::Valid(GenericComponentType(ComponentType::I8)) => Ok(Self::I8),
            Checked::Valid(GenericComponentType(ComponentType::U8)) => Ok(Self::U8),
            Checked::Valid(GenericComponentType(ComponentType::I16)) => Ok(Self::I16),
            Checked::Valid(GenericComponentType(ComponentType::U16)) => Ok(Self::U16),
            Checked::Valid(GenericComponentType(ComponentType::U32)) => Ok(Self::U32),
            Checked::Valid(GenericComponentType(ComponentType::F32)) => Ok(Self::F32),
            Checked::Invalid => Err(gltf_error("invalid accessor component type")),
        }
    }
}

/// 已完成越界校验的访问器视图。
struct AccessorInfo<'a> {
    view: &'a [u8],
    offset: usize,
    stride: usize,
    count: usize,
    comp: Component,
    dims: usize,
    normalized: bool,
    elem_size: usize,
}

impl AccessorInfo<'_> {
    fn element(&self, index: usize) -> &[u8] {
        let start = self.offset + index * self.stride;
        &self.view[start..start + self.elem_size]
    }
}

fn decode_component(comp: Component, normalized: bool, bytes: &[u8]) -> f32 {
    match comp {
        Component::F32 => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        Component::U8 => {
            let value = f32::from(bytes[0]);
            if normalized { value / 255.0 } else { value }
        }
        Component::U16 => {
            let value = f32::from(u16::from_le_bytes([bytes[0], bytes[1]]));
            if normalized { value / 65535.0 } else { value }
        }
        Component::I8 => {
            let value = f32::from(bytes[0] as i8);
            if normalized {
                (value / 127.0).max(-1.0)
            } else {
                value
            }
        }
        Component::I16 => {
            let value = f32::from(i16::from_le_bytes([bytes[0], bytes[1]]));
            if normalized {
                (value / 32767.0).max(-1.0)
            } else {
                value
            }
        }
        Component::U32 => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32,
    }
}

/// glTF JSON + 缓冲数据的访问器读取器（全部边界检查，无 panic 路径）。
struct Reader<'a> {
    root: &'a Root,
    buffers: &'a [Vec<u8>],
}

impl<'a> Reader<'a> {
    fn accessor_info(&self, index: usize) -> AssetResult<AccessorInfo<'a>> {
        let accessor = self
            .root
            .accessors
            .get(index)
            .ok_or_else(|| gltf_error("accessor index out of range"))?;
        if accessor.sparse.is_some() {
            return Err(unsupported_model("sparse accessors are not supported"));
        }
        let comp = Component::from_json(&accessor.component_type)?;
        let dims = match &accessor.type_ {
            Checked::Valid(AccessorType::Scalar) => 1,
            Checked::Valid(AccessorType::Vec2) => 2,
            Checked::Valid(AccessorType::Vec3) => 3,
            Checked::Valid(AccessorType::Vec4) => 4,
            Checked::Valid(AccessorType::Mat2) | Checked::Valid(AccessorType::Mat3) => {
                return Err(unsupported_model("MAT2/MAT3 accessors are not supported"));
            }
            Checked::Valid(AccessorType::Mat4) => {
                if comp != Component::F32 {
                    return Err(unsupported_model("only float MAT4 accessors are supported"));
                }
                16
            }
            Checked::Invalid => return Err(gltf_error("invalid accessor type")),
        };
        let elem_size = comp.size() * dims;
        let count = usize::try_from(accessor.count.0).map_err(|_| AssetError::Overflow)?;
        let normalized = accessor.normalized;

        let view_index = accessor
            .buffer_view
            .ok_or_else(|| gltf_error("accessor missing bufferView"))?;
        let view = self
            .root
            .buffer_views
            .get(view_index.value())
            .ok_or_else(|| gltf_error("bufferView index out of range"))?;
        let buffer_index = view.buffer.value();
        if buffer_index >= self.root.buffers.len() {
            return Err(gltf_error("bufferView references missing buffer"));
        }
        let data = self
            .buffers
            .get(buffer_index)
            .ok_or_else(|| gltf_error("buffer data missing"))?;

        let view_offset = usize::try_from(view.byte_offset.map(|value| value.0).unwrap_or(0))
            .map_err(|_| AssetError::Overflow)?;
        let view_len = usize::try_from(view.byte_length.0).map_err(|_| AssetError::Overflow)?;
        let view_end = view_offset
            .checked_add(view_len)
            .ok_or(AssetError::Overflow)?;
        if view_end > data.len() {
            return Err(gltf_error("bufferView out of buffer bounds"));
        }
        let view_bytes = &data[view_offset..view_end];

        let stride = match view.byte_stride {
            Some(stride) => stride.0,
            None => elem_size,
        };
        if stride < elem_size {
            return Err(gltf_error("byteStride smaller than element size"));
        }
        let offset = usize::try_from(accessor.byte_offset.map(|value| value.0).unwrap_or(0))
            .map_err(|_| AssetError::Overflow)?;
        if count > 0 {
            let span = count
                .checked_sub(1)
                .and_then(|value| value.checked_mul(stride))
                .and_then(|value| value.checked_add(elem_size))
                .and_then(|value| value.checked_add(offset))
                .ok_or(AssetError::Overflow)?;
            if span > view_bytes.len() {
                return Err(gltf_error("accessor out of bufferView bounds"));
            }
        } else if offset > view_bytes.len() {
            return Err(gltf_error("accessor offset out of bufferView bounds"));
        }

        Ok(AccessorInfo {
            view: view_bytes,
            offset,
            stride,
            count,
            comp,
            dims,
            normalized,
            elem_size,
        })
    }

    /// 读取为 `count * stride_components` 个 f32（`dims` 不足部分补 0），检查有限性。
    ///
    /// 调用方必须先按 [`ModelLimits`] 约束 `count` 再调用。
    fn read_flat_f32(
        &self,
        info: &AccessorInfo<'_>,
        stride_components: usize,
        field: &'static str,
    ) -> AssetResult<Vec<f32>> {
        let capacity = info
            .count
            .checked_mul(stride_components)
            .ok_or(AssetError::Overflow)?;
        let mut out = Vec::with_capacity(capacity);
        let comp_size = info.comp.size();
        for index in 0..info.count {
            let bytes = info.element(index);
            for component in 0..stride_components {
                let value = if component < info.dims {
                    let start = component * comp_size;
                    decode_component(info.comp, info.normalized, &bytes[start..start + comp_size])
                } else {
                    0.0
                };
                if !value.is_finite() {
                    return Err(AssetError::ModelNonFinite(field));
                }
                out.push(value);
            }
        }
        Ok(out)
    }

    /// 读取无符号整数索引（u8/u16/u32）。
    fn read_indices(&self, info: &AccessorInfo<'_>) -> AssetResult<Vec<u32>> {
        let mut out = Vec::with_capacity(info.count);
        for index in 0..info.count {
            let bytes = info.element(index);
            let value = match info.comp {
                Component::U8 => u32::from(bytes[0]),
                Component::U16 => u32::from(u16::from_le_bytes([bytes[0], bytes[1]])),
                Component::U32 => read_u32_le(&bytes[0..4]),
                _ => return Err(gltf_error("unsupported index component type")),
            };
            out.push(value);
        }
        Ok(out)
    }

    /// 读取 VEC4 关节索引（u8/u16），扩展为 u16。
    fn read_joints_u16(&self, info: &AccessorInfo<'_>) -> AssetResult<Vec<[u16; MAX_INFLUENCES]>> {
        let mut out = Vec::with_capacity(info.count);
        for index in 0..info.count {
            let bytes = info.element(index);
            let mut joints = [0u16; MAX_INFLUENCES];
            match info.comp {
                Component::U8 => {
                    for (slot, value) in joints.iter_mut().enumerate() {
                        *value = u16::from(bytes[slot]);
                    }
                }
                Component::U16 => {
                    for (slot, value) in joints.iter_mut().enumerate() {
                        *value = u16::from_le_bytes([bytes[slot * 2], bytes[slot * 2 + 1]]);
                    }
                }
                _ => return Err(gltf_error("JOINTS_0 must be unsigned byte or short")),
            }
            out.push(joints);
        }
        Ok(out)
    }
}
