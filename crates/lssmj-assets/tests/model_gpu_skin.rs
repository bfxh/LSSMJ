//! GPU 蒙皮只读接口：`gpu_skin_frame` 与 CPU LBS（`evaluate`）在多个时间点、
//! 关节数与非蒙皮模型上的一致性；`rest_vertices` / `skin_joint_count` /
//! `ModelLibrary::iter`。

mod support;

use lssmj_assets::{ModelAsset, ModelId, ModelLibrary, ModelVertex};
use serde_json::json;
use support::glb::GltfBuilder;

fn close(actual: f32, expected: f32, eps: f32) {
    assert!(
        (actual - expected).abs() <= eps,
        "expected {expected}, got {actual}"
    );
}

fn quat_z(degrees: f32) -> [f32; 4] {
    let half = degrees.to_radians() * 0.5;
    [0.0, 0.0, half.sin(), half.cos()]
}

fn translation(x: f32, y: f32, z: f32) -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        x, y, z, 1.0,
    ]
}

/// 列主序矩阵（`matrix[col][row]`）变换点，模拟 WGSL `m * vec4(p, 1)`。
fn transform_point(matrix: &[[f32; 4]; 4], point: [f32; 3]) -> [f32; 3] {
    [
        matrix[0][0] * point[0] + matrix[1][0] * point[1] + matrix[2][0] * point[2] + matrix[3][0],
        matrix[0][1] * point[0] + matrix[1][1] * point[1] + matrix[2][1] * point[2] + matrix[3][1],
        matrix[0][2] * point[0] + matrix[1][2] * point[1] + matrix[2][2] * point[2] + matrix[3][2],
    ]
}

/// 仅用上 3x3 线性部分变换方向。
fn transform_direction(matrix: &[[f32; 4]; 4], direction: [f32; 3]) -> [f32; 3] {
    [
        matrix[0][0] * direction[0] + matrix[1][0] * direction[1] + matrix[2][0] * direction[2],
        matrix[0][1] * direction[0] + matrix[1][1] * direction[1] + matrix[2][1] * direction[2],
        matrix[0][2] * direction[0] + matrix[1][2] * direction[1] + matrix[2][2] * direction[2],
    ]
}

/// 测试侧 GPU 语义的 LBS 参考实现：权重归一化（权重和 ≤ 0 时退回 rest），
/// 位置为 4 关节加权和，法线用各矩阵上 3x3 加权后归一化（退化回退 `(0, 1, 0)`）。
fn reference_lbs(frame: &[[[f32; 4]; 4]], vertex: &ModelVertex) -> ([f32; 3], [f32; 3]) {
    let sum: f32 = vertex.weights.iter().sum();
    if !sum.is_finite() || sum <= 1.0e-8 {
        return (vertex.position, vertex.normal);
    }
    let mut position = [0.0f32; 3];
    let mut normal = [0.0f32; 3];
    for slot in 0..4 {
        let weight = vertex.weights[slot] / sum;
        if weight == 0.0 {
            continue;
        }
        let joint = usize::from(vertex.joints[slot]);
        let Some(matrix) = frame.get(joint) else {
            continue;
        };
        let transformed_position = transform_point(matrix, vertex.position);
        let transformed_normal = transform_direction(matrix, vertex.normal);
        for axis in 0..3 {
            position[axis] += transformed_position[axis] * weight;
            normal[axis] += transformed_normal[axis] * weight;
        }
    }
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    let normal = if length > 1.0e-8 {
        [normal[0] / length, normal[1] / length, normal[2] / length]
    } else {
        [0.0, 1.0, 0.0]
    };
    (position, normal)
}

fn assert_frame_matches_evaluate(model: &ModelAsset, time: f32) {
    let frame = model
        .gpu_skin_frame(time)
        .expect("skinned model yields a skin frame");
    assert_eq!(frame.len(), model.skin_joint_count());
    let posed = model.evaluate(time);
    let rest = model.rest_vertices();
    assert_eq!(posed.len(), rest.len());
    for (index, (evaluated, base)) in posed.iter().zip(rest.iter()).enumerate() {
        let (position, normal) = reference_lbs(&frame, base);
        for axis in 0..3 {
            close(position[axis], evaluated.position[axis], 1e-4);
            close(normal[axis], evaluated.normal[axis], 1e-4);
        }
        assert_eq!(evaluated.uv, base.uv, "vertex {index} uv");
        assert_eq!(evaluated.joints, base.joints, "vertex {index} joints");
        assert_eq!(evaluated.weights, base.weights, "vertex {index} weights");
    }
}

/// 3 关节层级 + 逆绑定矩阵 + 旋转/平移混合动画（4 权重、含零权重槽）。
fn rich_skinned_glb() -> Vec<u8> {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[
        [0.5, 1.0, 0.0],
        [-0.5, 0.0, 0.25],
        [1.0, -0.5, 0.0],
        [0.0, 0.5, -0.5],
    ]);
    let norm = b.add_vec3_f32(&[
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.6, 0.8, 0.0],
    ]);
    let joints = b.add_vec4_u8(&[[0, 1, 0, 0], [1, 2, 0, 0], [0, 2, 0, 0], [2, 1, 0, 0]]);
    let weights = b.add_vec4_f32(&[
        [0.75, 0.25, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [0.2, 0.8, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ]);
    let idx = b.add_indices_u16(&[0, 1, 2, 0, 2, 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "NORMAL": norm, "JOINTS_0": joints, "WEIGHTS_0": weights,
            },
            "indices": idx,
        }] }),
    );
    // 节点 0 → 1 → 2 为关节链（默认平移累积 (0.5, 0.5, 0.25)），节点 3 为 mesh。
    b.json["nodes"] = json!([
        { "translation": [0.5, 0.0, 0.0], "children": [1] },
        { "translation": [0.0, 0.5, 0.0], "children": [2] },
        { "translation": [0.0, 0.0, 0.25] },
        { "mesh": 0, "skin": 0, "translation": [9.0, 9.0, 9.0] },
    ]);
    // 逆绑定恰好抵消静止全局变换 → 静止姿态蒙皮矩阵为单位阵。
    let ibm = b.add_mat4_f32(&[
        translation(-0.5, 0.0, 0.0),
        translation(-0.5, -0.5, 0.0),
        translation(-0.5, -0.5, -0.25),
    ]);
    b.push(
        "skins",
        json!({ "joints": [0, 1, 2], "skeleton": 0, "inverseBindMatrices": ibm }),
    );
    // 片段时长 1.0s：节点 1 绕 Z 0→120°，节点 2 平移 x 0→0.5。
    let rot_input = b.add_scalar_f32(&[0.0, 1.0]);
    let rot_output = b.add_vec4_f32(&[quat_z(0.0), quat_z(120.0)]);
    let trans_input = b.add_scalar_f32(&[0.0, 1.0]);
    let trans_output = b.add_vec3_f32(&[[0.0, 0.0, 0.25], [0.5, 0.0, 0.25]]);
    b.push(
        "animations",
        json!({
            "name": "mix",
            "samplers": [
                { "input": rot_input, "output": rot_output, "interpolation": "LINEAR" },
                { "input": trans_input, "output": trans_output, "interpolation": "LINEAR" },
            ],
            "channels": [
                { "sampler": 0, "target": { "node": 1, "path": "rotation" } },
                { "sampler": 1, "target": { "node": 2, "path": "translation" } },
            ],
        }),
    );
    b.json["scenes"] = json!([{ "nodes": [0, 3] }]);
    b.json["scene"] = json!(0);
    b.finish()
}

/// `joint_count` 个关节的链（默认平移累积），第 0 个关节带 x 0→2 的平移动画（1s）。
fn chain_skinned_glb(joint_count: usize) -> Vec<u8> {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.5, 0.25, 0.0], [-0.5, 0.25, 0.0], [0.0, 0.75, 0.25]]);
    let norm = b.add_vec3_f32(&[[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let (joints_v, weights_v) = if joint_count == 1 {
        (vec![[0u8, 0, 0, 0]; 3], vec![[1.0f32, 0.0, 0.0, 0.0]; 3])
    } else {
        (
            vec![[0u8, 1, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0]],
            vec![
                [0.75, 0.25, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
                [0.5, 0.5, 0.0, 0.0],
            ],
        )
    };
    let joints = b.add_vec4_u8(&joints_v);
    let weights = b.add_vec4_f32(&weights_v);
    let idx = b.add_indices_u16(&[0, 1, 2]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "NORMAL": norm, "JOINTS_0": joints, "WEIGHTS_0": weights,
            },
            "indices": idx,
        }] }),
    );
    let mut nodes = Vec::with_capacity(joint_count + 1);
    for joint in 0..joint_count {
        if joint + 1 < joint_count {
            nodes.push(json!({ "translation": [0.5, 0.0, 0.0], "children": [joint + 1] }));
        } else {
            nodes.push(json!({ "translation": [0.25, 0.5, 0.0] }));
        }
    }
    nodes.push(json!({ "mesh": 0, "skin": 0 }));
    b.json["nodes"] = json!(nodes);
    b.push(
        "skins",
        json!({ "joints": (0..joint_count).collect::<Vec<_>>() }),
    );
    let input = b.add_scalar_f32(&[0.0, 1.0]);
    let output = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [2.0, 0.0, 0.0]]);
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input, "output": output, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
        }),
    );
    b.json["scenes"] = json!([{ "nodes": [0, joint_count] }]);
    b.json["scene"] = json!(0);
    b.finish()
}

fn static_glb() -> Vec<u8> {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[-1.0, -1.0, 0.0], [-1.0, 1.0, 0.0], [1.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 0.0, 1.0]; 3]);
    let uv = b.add_vec2_f32(&[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
    let idx = b.add_indices_u16(&[0, 1, 2]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "NORMAL": norm, "TEXCOORD_0": uv },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0, "translation": [2.0, 0.0, 0.0] }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    b.finish()
}

#[test]
fn gpu_skin_frame_matches_cpu_lbs_at_several_times_and_preserves_rest_vertices() {
    let model = ModelAsset::from_glb(&rich_skinned_glb()).expect("rich skinned model");
    assert!(model.is_skinned());
    assert_eq!(model.skin_joint_count(), 3);
    assert_eq!(model.animation_seconds(), 1.0);

    // rest_vertices 与 vertices 完全相同，保留 joints/weights 且权重已归一化。
    assert_eq!(model.rest_vertices(), model.vertices());
    for vertex in model.rest_vertices() {
        assert!(vertex.joints.iter().any(|&joint| joint != 0) || vertex.weights[0] == 1.0);
        let sum: f32 = vertex.weights.iter().sum();
        close(sum, 1.0, 1e-5);
    }

    // 覆盖循环前/中/后、取模回绕（含负时间）与非有限时间（回退静止姿态）。
    for time in [
        0.0,
        0.2,
        0.5,
        0.8,
        1.0,
        1.3,
        -0.4,
        2.75,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        assert_frame_matches_evaluate(&model, time);
    }

    // 静止姿态：逆绑定抵消关节全局变换 → 3 个蒙皮矩阵都是单位阵。
    let rest_frame = model.gpu_skin_frame(0.0).expect("rest frame");
    for (joint, matrix) in rest_frame.iter().enumerate() {
        for (col, column) in matrix.iter().enumerate() {
            for (row, value) in column.iter().enumerate() {
                let expected = f32::from(u8::from(col == row));
                close(*value, expected, 1e-5);
            }
        }
        let _ = joint;
    }

    // t = 0.5s：节点 1 旋转 Rz60（列主序验证：第 0 列 = (cos60, sin60, 0, 0)）。
    let half_frame = model.gpu_skin_frame(0.5).expect("half frame");
    let sin60 = 60.0f32.to_radians().sin();
    let cos60 = 60.0f32.to_radians().cos();
    close(half_frame[1][0][0], cos60, 1e-4);
    close(half_frame[1][0][1], sin60, 1e-4);
    close(half_frame[1][1][0], -sin60, 1e-4);
    close(half_frame[1][1][1], cos60, 1e-4);
    // 平移位于第 3 列；关节 0 未动画、逆绑定抵消默认平移 → 单位阵。
    close(half_frame[0][3][0], 0.0, 1e-5);
    close(half_frame[0][3][1], 0.0, 1e-5);
    close(half_frame[0][3][2], 0.0, 1e-5);

    // 帧确实随时间变化，且转置/行主序会破坏与 CPU evaluate 的一致性。
    let late_frame = model.gpu_skin_frame(0.8).expect("late frame");
    assert_ne!(half_frame, late_frame);
    assert_ne!(half_frame[1][0][0], half_frame[1][0][1]);
}

#[test]
fn gpu_skin_frame_handles_one_to_four_joint_chains() {
    for joint_count in 1..=4 {
        let model = ModelAsset::from_glb(&chain_skinned_glb(joint_count)).expect("chain model");
        assert!(model.is_skinned());
        assert_eq!(model.skin_joint_count(), joint_count);
        for time in [0.0, 0.25, 0.5, 0.75, 1.5, -0.25, f32::NAN] {
            let frame = model.gpu_skin_frame(time).expect("skinned frame");
            assert_eq!(frame.len(), joint_count);
            assert_frame_matches_evaluate(&model, time);
        }
        // 关节 0 的平移动画随时间变化：t=0.5 时帧与 t=0 不同。
        assert_ne!(
            model.gpu_skin_frame(0.0).expect("t0"),
            model.gpu_skin_frame(0.5).expect("t0.5")
        );
    }
}

#[test]
fn gpu_skin_frame_is_none_for_non_skinned_models_and_zero_duration_clips() {
    // 非蒙皮模型：None / 0 关节 / rest 顶点保留零 joints 与零 weights。
    let static_model = ModelAsset::from_glb(&static_glb()).expect("static model");
    assert!(!static_model.is_skinned());
    assert_eq!(static_model.skin_joint_count(), 0);
    assert!(static_model.gpu_skin_frame(0.0).is_none());
    assert!(static_model.gpu_skin_frame(f32::NAN).is_none());
    assert_eq!(static_model.rest_vertices(), static_model.vertices());
    assert_eq!(static_model.evaluate(0.75), static_model.rest_vertices());
    for vertex in static_model.rest_vertices() {
        assert_eq!(vertex.joints, [0; 4]);
        assert_eq!(vertex.weights, [0.0; 4]);
    }
    // 静态模型烘焙节点平移（x + 2）。
    close(static_model.rest_vertices()[0].position[0], 1.0, 1e-5);

    // 时长为 0 的片段：gpu_skin_frame 与 evaluate 一样回退静止姿态。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]);
    let joints = b.add_vec4_u8(&[[0, 0, 0, 0]; 3]);
    let weights = b.add_vec4_f32(&[[1.0, 0.0, 0.0, 0.0]; 3]);
    let idx = b.add_indices_u16(&[0, 1, 2]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "NORMAL": norm, "JOINTS_0": joints, "WEIGHTS_0": weights,
            },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "rotation": quat_z(0.0) }, { "mesh": 0, "skin": 0 }]);
    b.push("skins", json!({ "joints": [0] }));
    let input = b.add_scalar_f32(&[0.0]);
    let output = b.add_vec4_f32(&[quat_z(90.0)]);
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input, "output": output, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "rotation" } }],
        }),
    );
    b.json["scenes"] = json!([{ "nodes": [0, 1] }]);
    b.json["scene"] = json!(0);
    let zero_duration = ModelAsset::from_glb(&b.finish()).expect("zero-duration model");
    assert_eq!(zero_duration.skin_joint_count(), 1);
    assert_eq!(zero_duration.animation_seconds(), 0.0);
    for time in [0.0, 0.5, 7.0, f32::NAN, f32::INFINITY] {
        let frame = zero_duration.gpu_skin_frame(time).expect("frame");
        assert_eq!(frame.len(), 1);
        for (col, column) in frame[0].iter().enumerate() {
            for (row, value) in column.iter().enumerate() {
                close(*value, f32::from(u8::from(col == row)), 1e-5);
            }
        }
        assert_frame_matches_evaluate(&zero_duration, time);
    }
}

#[test]
fn model_library_iter_visits_every_loaded_model() {
    let mut library = ModelLibrary::new();
    assert_eq!(library.iter().count(), 0);
    let static_model = ModelAsset::from_glb(&static_glb()).expect("static");
    let skinned_model = ModelAsset::from_glb(&rich_skinned_glb()).expect("skinned");
    library
        .insert(ModelId(9), static_model)
        .expect("insert static");
    library
        .insert(ModelId(4), skinned_model)
        .expect("insert skinned");
    let mut ids: Vec<u64> = library.iter().map(|(id, _)| id.0).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![4, 9]);
    for (id, model) in library.iter() {
        let stored = library.get(id).expect("iter id resolves");
        assert_eq!(model.rest_vertices(), stored.rest_vertices());
        assert_eq!(model.is_skinned(), stored.is_skinned());
        assert_eq!(model.skin_joint_count(), stored.skin_joint_count());
    }
    let skinned = library
        .iter()
        .find(|(id, _)| id.0 == 4)
        .map(|(_, model)| model)
        .expect("skinned entry");
    assert_eq!(skinned.skin_joint_count(), 3);
}
