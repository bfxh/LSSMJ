//! 蒙皮骨架、动画片段与线性混合蒙皮（LBS）求值。
//!
//! 对外只暴露只读的 [`AnimationClip`] 元数据；骨架与通道数据保持 crate 私有，
//! 由 [`crate::ModelAsset`] 统一管理。

use std::fmt;

use crate::math::{Mat4, QUAT_IDENTITY, Quat, Vec3, normalize_quat, normalize3, slerp};
use crate::model::ModelVertex;

/// 单个顶点受影响的骨骼数上限（与 [`ModelVertex`] 的 4 元组一致）。
pub(crate) const MAX_INFLUENCES: usize = 4;

/// 静态回退法线（输入法线退化时使用）。
pub(crate) const FALLBACK_NORMAL: Vec3 = [0.0, 1.0, 0.0];

/// 节点的默认局部变换（来自 glTF 节点的 TRS 或由 `matrix` 分解）。
#[derive(Debug, Clone)]
pub(crate) struct NodeRest {
    /// 父节点索引；根节点为 `None`。
    pub(crate) parent: Option<usize>,
    /// 默认平移。
    pub(crate) translation: Vec3,
    /// 默认旋转（单位四元数，`xyzw`）。
    pub(crate) rotation: Quat,
    /// 默认缩放。
    pub(crate) scale: Vec3,
}

/// 动画通道的目标属性。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelPath {
    /// 节点平移。
    Translation,
    /// 节点旋转（四元数）。
    Rotation,
    /// 节点缩放。
    Scale,
}

impl ChannelPath {
    /// 每帧分量数。
    pub(crate) fn components(self) -> usize {
        match self {
            Self::Translation | Self::Scale => 3,
            Self::Rotation => 4,
        }
    }
}

/// 关键帧插值方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interpolation {
    /// 阶跃：保持前一个关键帧值。
    Step,
    /// 线性（旋转用球面线性插值）。
    Linear,
    /// 三次 Hermite 样条（glTF `CUBICSPLINE`）。
    CubicSpline,
}

/// 一条已解码的动画通道。
#[derive(Debug, Clone)]
pub(crate) struct AnimationChannel {
    /// 目标节点索引。
    pub(crate) node: usize,
    /// 目标属性。
    pub(crate) path: ChannelPath,
    /// 插值方式。
    pub(crate) interpolation: Interpolation,
    /// 关键帧时间（严格递增，单位秒）。
    pub(crate) times: Vec<f32>,
    /// 关键帧值（已按 `path.components()` 展平）。
    ///
    /// `Step`/`Linear` 长度为 `times.len() * stride`；`CubicSpline` 每个关键帧
    /// 依次为 `[入切线, 值, 出切线]`，长度为 `times.len() * 3 * stride`。
    pub(crate) values: Vec<f32>,
}

impl AnimationChannel {
    /// 该通道的关键帧数。
    pub(crate) fn keyframe_count(&self) -> usize {
        self.times.len()
    }
}

/// 一个动画片段（glTF `animation`）。
///
/// `evaluate` 使用第 0 个片段；其余片段可通过
/// [`ModelAsset::clips`](crate::ModelAsset::clips) 查看元数据。
#[derive(Clone)]
pub struct AnimationClip {
    /// 片段名（glTF 动画名；缺省为 `clip{index}`，最长 64 字节）。
    pub name: String,
    /// 片段时长（秒）：所有通道输入时间的最大值；无通道时为 0。
    pub duration: f32,
    pub(crate) channels: Vec<AnimationChannel>,
}

impl AnimationClip {
    /// 关键帧总数（所有通道求和）。
    pub fn keyframe_count(&self) -> usize {
        self.channels
            .iter()
            .map(AnimationChannel::keyframe_count)
            .sum()
    }
}

impl fmt::Debug for AnimationClip {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AnimationClip")
            .field("name", &self.name)
            .field("duration", &self.duration)
            .field("channels", &self.channels.len())
            .field("keyframes", &self.keyframe_count())
            .finish()
    }
}

/// 蒙皮数据：完整节点层级 + 关节列表 + 逆绑定矩阵 + 全部动画片段。
#[derive(Debug, Clone)]
pub(crate) struct SkinData {
    /// 文档中的全部节点（索引与 glTF 节点索引一致）。
    pub(crate) nodes: Vec<NodeRest>,
    /// 每个关节槽位对应的节点索引。
    pub(crate) joints: Vec<usize>,
    /// 每个关节槽位的逆绑定矩阵（与 `joints` 等长）。
    pub(crate) inverse_bind: Vec<Mat4>,
    /// 全部动画片段；`evaluate` 使用索引 0。
    pub(crate) clips: Vec<AnimationClip>,
}

impl SkinData {
    /// 在 `time_seconds` 时刻采样片段 `clip_index`，返回每个关节槽位的蒙皮矩阵
    /// `jointGlobal * inverseBind`（列主序，平移位于 `cols[3]`）。
    ///
    /// - `clip_index` 越界、片段时长为 0、或 `time_seconds` 非有限时返回静止姿态
    ///   （仅使用节点默认 TRS，不施加任何通道）。
    /// - 否则时间按 `rem_euclid(duration)` 循环到 `[0, duration)`，通道在自身
    ///   关键帧范围外夹取首/尾值。
    ///
    /// CPU LBS（[`SkinData::evaluate`]）与 GPU 蒙皮（`ModelAsset::gpu_skin_frame`）
    /// 共用本函数，保证两套求值的采样与矩阵结果完全一致。
    pub(crate) fn joint_matrices(&self, clip_index: usize, time_seconds: f32) -> Vec<Mat4> {
        let mut locals: Vec<(Vec3, Quat, Vec3)> = self
            .nodes
            .iter()
            .map(|node| (node.translation, node.rotation, node.scale))
            .collect();

        if let Some(clip) = self.clips.get(clip_index)
            && clip.duration > 0.0
            && time_seconds.is_finite()
        {
            let time = time_seconds.rem_euclid(clip.duration);
            for channel in &clip.channels {
                let sampled = sample_channel(channel, time);
                if let Some(local) = locals.get_mut(channel.node) {
                    match channel.path {
                        ChannelPath::Translation => {
                            local.0 = [sampled[0], sampled[1], sampled[2]];
                        }
                        ChannelPath::Rotation => {
                            local.1 = [sampled[0], sampled[1], sampled[2], sampled[3]];
                        }
                        ChannelPath::Scale => {
                            local.2 = [sampled[0], sampled[1], sampled[2]];
                        }
                    }
                }
            }
        }

        let globals = global_matrices(&self.nodes, &locals);
        self.joints
            .iter()
            .zip(self.inverse_bind.iter())
            .map(|(&node, inverse_bind)| globals[node].mul(inverse_bind))
            .collect()
    }

    /// 按片段 `clip_index` 在 `time_seconds` 时刻求值。
    ///
    /// 采样规则见 [`SkinData::joint_matrices`]（CPU 与 GPU 蒙皮共用）。
    pub(crate) fn evaluate(
        &self,
        base: &[ModelVertex],
        clip_index: usize,
        time_seconds: f32,
    ) -> Vec<ModelVertex> {
        let joint_matrices = self.joint_matrices(clip_index, time_seconds);
        let mut output = Vec::with_capacity(base.len());
        for vertex in base {
            let mut position = [0.0f32; 3];
            let mut normal = [0.0f32; 3];
            for slot in 0..MAX_INFLUENCES {
                let weight = vertex.weights[slot];
                if weight == 0.0 {
                    continue;
                }
                let Some(matrix) = joint_matrices.get(usize::from(vertex.joints[slot])) else {
                    continue;
                };
                let transformed_position = matrix.transform_point(vertex.position);
                let transformed_normal = matrix.transform_direction(vertex.normal);
                for axis in 0..3 {
                    position[axis] += transformed_position[axis] * weight;
                    normal[axis] += transformed_normal[axis] * weight;
                }
            }
            let normal = normalize3(normal).unwrap_or(FALLBACK_NORMAL);
            output.push(ModelVertex {
                position,
                normal,
                uv: vertex.uv,
                joints: vertex.joints,
                weights: vertex.weights,
            });
        }
        output
    }
}

/// 计算全部节点的全局变换（父链传播；无环由加载阶段保证，此处仍带步数防护）。
fn global_matrices(nodes: &[NodeRest], locals: &[(Vec3, Quat, Vec3)]) -> Vec<Mat4> {
    let count = nodes.len();
    let mut globals: Vec<Option<Mat4>> = vec![None; count];
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..count {
        if globals[start].is_some() {
            continue;
        }
        stack.clear();
        let mut current = Some(start);
        while let Some(index) = current {
            if globals[index].is_some() || stack.len() >= count {
                break;
            }
            stack.push(index);
            current = nodes[index].parent;
        }
        while let Some(index) = stack.pop() {
            let (translation, rotation, scale) = locals[index];
            let local = Mat4::from_trs(translation, rotation, scale);
            let global = match nodes[index].parent {
                Some(parent) => {
                    globals[parent].map_or(local, |parent_global| parent_global.mul(&local))
                }
                None => local,
            };
            globals[index] = Some(global);
        }
    }
    globals
        .into_iter()
        .map(|global| global.unwrap_or(Mat4::IDENTITY))
        .collect()
}

/// 在通道自身关键帧范围内读取第 `key` 个关键帧的值（`CubicSpline` 取样条顶点）。
fn key_value(channel: &AnimationChannel, key: usize) -> [f32; 4] {
    let stride = channel.path.components();
    let base = match channel.interpolation {
        Interpolation::Step | Interpolation::Linear => key * stride,
        Interpolation::CubicSpline => (key * 3 + 1) * stride,
    };
    let mut value = [0.0f32; 4];
    if let Some(slice) = channel.values.get(base..base + stride) {
        value[..stride].copy_from_slice(slice);
    }
    value
}

/// 读取 `CubicSpline` 的切线：`side` 为 0（入切线）或 2（出切线）。
fn tangent_value(channel: &AnimationChannel, key: usize, side: usize) -> [f32; 4] {
    let stride = channel.path.components();
    let base = (key * 3 + side) * stride;
    let mut value = [0.0f32; 4];
    if let Some(slice) = channel.values.get(base..base + stride) {
        value[..stride].copy_from_slice(slice);
    }
    value
}

/// 采样单条通道：`time` 已循环到片段时长内；超出通道范围时夹取首/尾值。
pub(crate) fn sample_channel(channel: &AnimationChannel, time: f32) -> [f32; 4] {
    let Some(&first_time) = channel.times.first() else {
        return [0.0, 0.0, 0.0, 0.0];
    };
    let last_index = channel.times.len() - 1;
    let last_time = channel.times[last_index];
    if time <= first_time {
        return key_value(channel, 0);
    }
    if time >= last_time {
        return key_value(channel, last_index);
    }

    // `next` 是首个时间严格大于 `time` 的关键帧；`index = next - 1`。
    let next = channel.times.partition_point(|&key_time| key_time <= time);
    let index = next.saturating_sub(1).min(last_index.saturating_sub(1));
    let start_time = channel.times[index];
    let end_time = channel.times[index + 1];
    let delta = end_time - start_time;
    let progress = if delta > 0.0 {
        ((time - start_time) / delta).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let sampled = match channel.interpolation {
        Interpolation::Step => key_value(channel, index),
        Interpolation::Linear => {
            let start = key_value(channel, index);
            let end = key_value(channel, index + 1);
            if channel.path == ChannelPath::Rotation {
                slerp(start, end, progress)
            } else {
                let mut value = [0.0f32; 4];
                for component in 0..channel.path.components() {
                    value[component] =
                        start[component] + (end[component] - start[component]) * progress;
                }
                value
            }
        }
        Interpolation::CubicSpline => {
            let start = key_value(channel, index);
            let end = key_value(channel, index + 1);
            let out_tangent = tangent_value(channel, index, 2);
            let in_tangent = tangent_value(channel, index + 1, 0);
            let s = progress;
            let s2 = s * s;
            let s3 = s2 * s;
            let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
            let h10 = s3 - 2.0 * s2 + s;
            let h01 = -2.0 * s3 + 3.0 * s2;
            let h11 = s3 - s2;
            let mut value = [0.0f32; 4];
            for component in 0..channel.path.components() {
                value[component] = h00 * start[component]
                    + h10 * delta * out_tangent[component]
                    + h01 * end[component]
                    + h11 * delta * in_tangent[component];
            }
            value
        }
    };

    match channel.path {
        ChannelPath::Rotation => normalize_quat(sampled).unwrap_or(QUAT_IDENTITY),
        ChannelPath::Translation | ChannelPath::Scale => sampled,
    }
}
