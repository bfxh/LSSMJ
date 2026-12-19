//! 蒙皮/动画：权重归一化、绑定姿态、LBS、slerp/step/cubic、循环与夹取、法线、错误。

mod support;

use lssmj_assets::{AssetError, ModelAsset, ModelLimits, ModelVertex};
use serde_json::json;
use support::glb::{GltfBuilder, U8, U16};

fn close(actual: f32, expected: f32, eps: f32) {
    assert!(
        (actual - expected).abs() <= eps,
        "expected {expected}, got {actual}"
    );
}

fn assert_pos(vertex: &ModelVertex, expected: [f32; 3]) {
    for axis in 0..3 {
        close(vertex.position[axis], expected[axis], 1e-4);
    }
}

fn assert_normal(vertex: &ModelVertex, expected: [f32; 3]) {
    for axis in 0..3 {
        close(vertex.normal[axis], expected[axis], 1e-4);
    }
}

fn assert_normal_unit(vertex: &ModelVertex) {
    let n = vertex.normal;
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    close(length, 1.0, 1e-4);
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

fn glb_json_len(glb: &[u8]) -> usize {
    u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize
}

fn glb_bin_start(glb: &[u8]) -> usize {
    12 + 8 + glb_json_len(glb) + 8
}

/// 单关节蒙皮三角形：3 顶点都 100% 绑定 joint 0，位置/法线可指定，节点 0 为关节、节点 1 为 mesh。
fn single_joint_builder(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    joint0: serde_json::Value,
) -> GltfBuilder {
    let count = positions.len();
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(positions);
    let norm = b.add_vec3_f32(normals);
    let joints = b.add_vec4_u8(&vec![[0u8, 0, 0, 0]; count]);
    let weights = b.add_vec4_f32(&vec![[1.0f32, 0.0, 0.0, 0.0]; count]);
    let idx = b.add_indices_u16(&(0..count as u16).collect::<Vec<_>>());
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "NORMAL": norm, "JOINTS_0": joints, "WEIGHTS_0": weights,
            },
            "indices": idx,
        }] }),
    );
    b.push("nodes", joint0);
    b.push("nodes", json!({ "mesh": 0, "skin": 0 }));
    // 无 inverseBindMatrices → 缺省单位阵。
    b.push("skins", json!({ "joints": [0] }));
    b.json["scenes"] = json!([{ "nodes": [0, 1] }]);
    b.json["scene"] = json!(0);
    b
}

/// 添加一个旋转动画通道（LINEAR，slerp）：keyframes = [(time, quat)]，目标节点 `node`。
fn add_rotation_animation(
    b: &mut GltfBuilder,
    name: Option<&str>,
    node: usize,
    keyframes: &[(f32, [f32; 4])],
) {
    let times: Vec<f32> = keyframes.iter().map(|&(time, _)| time).collect();
    let quats: Vec<[f32; 4]> = keyframes.iter().map(|&(_, quat)| quat).collect();
    let input = b.add_scalar_f32(&times);
    let output = b.add_vec4_f32(&quats);
    let mut animation = json!({
        "samplers": [{ "input": input, "output": output, "interpolation": "LINEAR" }],
        "channels": [{ "sampler": 0, "target": { "node": node, "path": "rotation" } }],
    });
    if let Some(name) = name {
        animation["name"] = json!(name);
    }
    b.push("animations", animation);
}

// ---------------------------------------------------------------------------
// 权重归一化 / 零权重和 / 属性类型
// ---------------------------------------------------------------------------

#[test]
fn weights_are_normalized_zero_sum_binds_joint_zero_and_mesh_node_transform_is_ignored() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]);
    let joints = b.add_vec4_u8(&[[0, 1, 0, 0], [1, 1, 1, 1], [1, 0, 0, 0]]);
    let weights = b.add_vec4_f32(&[
        [3.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ]);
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
    // 节点 0/1 为关节（joint1 平移 +10），节点 2 为 mesh 节点并带自身变换（蒙皮时忽略）。
    let half = std::f32::consts::FRAC_1_SQRT_2;
    b.json["nodes"] = json!([
        { "translation": [0.0, 0.0, 0.0] },
        { "translation": [10.0, 0.0, 0.0] },
        {
            "mesh": 0,
            "skin": 0,
            "translation": [5.0, 5.0, 5.0],
            "rotation": [0.0, 0.0, half, half],
        },
    ]);
    // 无 inverseBindMatrices → 缺省单位阵。
    b.push("skins", json!({ "joints": [0, 1] }));
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b.json["scene"] = json!(0);

    let model = ModelAsset::from_glb(&b.finish()).expect("skinned triangle");
    assert!(model.is_skinned());
    assert_eq!(model.clip_count(), 0);
    assert_eq!(model.animation_seconds(), 0.0);
    assert_eq!(model.vertices().len(), 3);

    // 存储的绑定顶点：权重归一化、零权重和绑定 joint 0。
    let stored = model.vertices();
    close(stored[0].weights[0], 0.75, 1e-5);
    close(stored[0].weights[1], 0.25, 1e-5);
    assert_eq!(stored[0].joints, [0, 1, 0, 0]);
    assert_eq!(stored[1].weights, [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(stored[1].joints, [0, 0, 0, 0]);
    assert_eq!(stored[2].weights, [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(stored[2].joints, [1, 0, 0, 0]);

    // 不覆盖时间的静止求值（无动画通道）。
    for time in [0.0, 0.37, 12.5] {
        let posed = model.evaluate(time);
        // v0：0.75 * joint0 + 0.25 * joint1（平移 +10）→ x = 0.75*1 + 0.25*11 = 3.5。
        assert_pos(&posed[0], [3.5, 0.0, 0.0]);
        assert_normal(&posed[0], [1.0, 0.0, 0.0]);
        // v1：权重和 0 → 绑定 joint0（原点），不乘 10。
        assert_pos(&posed[1], [2.0, 0.0, 0.0]);
        assert_normal(&posed[1], [0.0, 0.0, 1.0]);
        // v2：joint1 → 平移 +10。
        assert_pos(&posed[2], [10.0, 3.0, 0.0]);
        assert_normal(&posed[2], [0.0, 1.0, 0.0]);
    }
}

#[test]
fn missing_weights_bind_joint_zero_and_u16_joints_work() {
    // 仅有 POSITION + JOINTS_0（u16），无 WEIGHTS_0 → 权重和 0 → 绑定 joint 0。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[1.0, 2.0, 3.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let joints = b.add_vec4_u16(&[[1, 1, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0]]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "JOINTS_0": joints },
        }] }),
    );
    b.json["nodes"] = json!([
        { "translation": [0.0, 0.0, 0.0] },
        { "translation": [10.0, 0.0, 0.0] },
        { "mesh": 0, "skin": 0 },
    ]);
    b.push("skins", json!({ "joints": [0, 1] }));
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("missing weights");
    for vertex in model.vertices() {
        assert_eq!(vertex.joints, [0, 0, 0, 0]);
        assert_eq!(vertex.weights, [1.0, 0.0, 0.0, 0.0]);
    }
    let posed = model.evaluate(0.0);
    assert_pos(&posed[0], [1.0, 2.0, 3.0]);
}

#[test]
fn normalized_u8_and_u16_weights_and_u16_joints_are_supported() {
    // u8 权重 [128, 128, 0, 0]（normalized）+ u16 关节 [0, 1, 0, 0]。
    let build_u8 = || {
        let mut b = GltfBuilder::new();
        let mut joint_bytes = Vec::new();
        for value in [[0u16, 1, 0, 0]; 3] {
            for component in value {
                joint_bytes.extend_from_slice(&component.to_le_bytes());
            }
        }
        let joints = b.add_accessor(&joint_bytes, U16, "VEC4", 3, false);
        let weights = b.add_accessor(
            &[128u8, 128, 0, 0, 128, 128, 0, 0, 128, 128, 0, 0],
            U8,
            "VEC4",
            3,
            true,
        );
        let pos = b.add_positions(&[[2.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        b.push(
            "meshes",
            json!({ "primitives": [{
                "attributes": { "POSITION": pos, "JOINTS_0": joints, "WEIGHTS_0": weights },
            }] }),
        );
        b.json["nodes"] = json!([
            {},
            { "translation": [10.0, 0.0, 0.0] },
            { "mesh": 0, "skin": 0 },
        ]);
        b.push("skins", json!({ "joints": [0, 1] }));
        b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
        b.json["scene"] = json!(0);
        b.finish()
    };
    let model = ModelAsset::from_glb(&build_u8()).expect("u8 normalized weights");
    close(model.vertices()[0].weights[0], 0.5, 1e-6);
    close(model.vertices()[0].weights[1], 0.5, 1e-6);
    assert_eq!(model.vertices()[0].joints, [0, 1, 0, 0]);
    let posed = model.evaluate(0.0);
    assert_pos(&posed[0], [7.0, 0.0, 0.0]);

    // u16 normalized 权重 [32768, 32768, 0, 0] + u16 关节。
    let mut b = GltfBuilder::new();
    let mut weight_bytes = Vec::new();
    for value in [[32768u16, 32768, 0, 0]; 3] {
        for component in value {
            weight_bytes.extend_from_slice(&component.to_le_bytes());
        }
    }
    let weights = b.add_accessor(&weight_bytes, U16, "VEC4", 3, true);
    let joints = b.add_vec4_u16(&[[0, 1, 0, 0]; 3]);
    let pos = b.add_positions(&[[2.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "JOINTS_0": joints, "WEIGHTS_0": weights },
        }] }),
    );
    b.json["nodes"] = json!([
        {},
        { "translation": [10.0, 0.0, 0.0] },
        { "mesh": 0, "skin": 0 },
    ]);
    b.push("skins", json!({ "joints": [0, 1] }));
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("u16 normalized weights");
    close(model.vertices()[0].weights[0], 0.5, 1e-4);
    close(model.vertices()[0].weights[1], 0.5, 1e-4);
    assert_pos(&model.evaluate(0.0)[0], [7.0, 0.0, 0.0]);
}

// ---------------------------------------------------------------------------
// 绑定姿态与逆绑定矩阵
// ---------------------------------------------------------------------------

#[test]
fn bind_pose_is_reproduced_with_inverse_bind_matrices_and_zero_duration_is_rest() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.5, 1.25, 0.0], [0.25, -0.5, 0.0], [0.0, 0.4, 0.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]);
    let joints = b.add_vec4_u8(&[[1, 0, 0, 0], [0, 0, 0, 0], [0, 1, 0, 0]]);
    let weights = b.add_vec4_f32(&[
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
    ]);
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
    let ibm = b.add_mat4_f32(&[translation(0.0, 1.0, 0.0), translation(0.0, -1.0, 0.0)]);
    // joint0 全局 (0,-1,0) → joint1 全局 (0,1,0)。
    b.json["nodes"] = json!([
        { "translation": [0.0, -1.0, 0.0], "children": [1] },
        { "translation": [0.0, 2.0, 0.0] },
        { "mesh": 0, "skin": 0 },
    ]);
    b.push(
        "skins",
        json!({ "joints": [0, 1], "skeleton": 0, "inverseBindMatrices": ibm }),
    );
    // 时长 0 的动画片段：单个 0 秒关键帧（90° 旋转）→ evaluate 必须回退静止姿态。
    let input = b.add_scalar_f32(&[0.0]);
    let output = b.add_vec4_f32(&[quat_z(90.0)]);
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input, "output": output, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 1, "path": "rotation" } }],
        }),
    );
    b.json["scenes"] = json!([{ "nodes": [0, 2] }]);
    b.json["scene"] = json!(0);

    let model = ModelAsset::from_glb(&b.finish()).expect("bind pose model");
    assert!(model.is_skinned());
    assert_eq!(model.clip_count(), 1);
    assert_eq!(model.animation_seconds(), 0.0);
    assert_eq!(model.clips()[0].name, "clip0");
    assert_eq!(model.clips()[0].keyframe_count(), 1);

    // 逆绑定矩阵正好抵消静止全局变换 → 蒙皮矩阵为单位阵，还原绑定姿态。
    for time in [0.0, 0.5, 7.0] {
        let posed = model.evaluate(time);
        for (evaluated, base) in posed.iter().zip(model.vertices()) {
            assert_pos(evaluated, base.position);
            assert_normal(evaluated, base.normal);
        }
    }
    // 权重 50/50 顶点也精确还原（两关节矩阵均为单位阵）。
    assert_pos(&model.evaluate(0.5)[2], [0.0, 0.4, 0.0]);
}

// ---------------------------------------------------------------------------
// 动画：slerp / step / cubic / 循环 / 夹取
// ---------------------------------------------------------------------------

#[test]
fn linear_rotation_uses_slerp_and_loops_modulo_duration() {
    let mut b = single_joint_builder(
        &[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        &[[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],
        json!({}),
    );
    add_rotation_animation(
        &mut b,
        Some("spin"),
        0,
        &[(0.0, quat_z(0.0)), (1.0, quat_z(120.0))],
    );
    let model = ModelAsset::from_glb(&b.finish()).expect("spin");
    assert_eq!(model.animation_seconds(), 1.0);
    assert_eq!(model.clips()[0].name, "spin");

    // 0 → 120° 的 LINEAR 旋转用 slerp：t=0.5 应为 60°（分量线性插值再归一化会得到
    // 不同角度/非单位四元数，且无法保持匀速）。
    let sin60 = 60.0f32.to_radians().sin();
    let cos60 = 60.0f32.to_radians().cos();
    let half = model.evaluate(0.5);
    assert_pos(&half[0], [cos60, sin60, 0.0]);
    assert_normal(&half[0], [cos60, sin60, 0.0]);
    assert_pos(&half[1], [0.0, 0.0, 0.0]);
    assert_normal(&half[1], [0.0, 0.0, 1.0]);
    assert_pos(&half[2], [-sin60, cos60, 0.0]);
    assert_normal(&half[2], [-sin60, cos60, 0.0]);
    for vertex in &half {
        assert_normal_unit(vertex);
    }

    // t=0.25 → 30°；t=0.75 → 90°。
    let sin30 = 30.0f32.to_radians().sin();
    let cos30 = 30.0f32.to_radians().cos();
    let quarter = model.evaluate(0.25);
    assert_pos(&quarter[0], [cos30, sin30, 0.0]);
    assert_pos(&quarter[0], [3.0f32.sqrt() / 2.0, 0.5, 0.0]);
    let three_quarter = model.evaluate(0.75);
    assert_pos(&three_quarter[0], [0.0, 1.0, 0.0]);
    assert_pos(&three_quarter[2], [-1.0, 0.0, 0.0]);

    // 循环：1.0 → 0.0，1.5 → 0.5，-0.5 → 0.5，2.5 → 0.5。
    assert_pos(&model.evaluate(1.0)[0], [1.0, 0.0, 0.0]);
    for time in [1.5, -0.5, 2.5] {
        let posed = model.evaluate(time);
        assert_pos(&posed[0], [cos60, sin60, 0.0]);
        assert_pos(&posed[2], [-sin60, cos60, 0.0]);
    }

    // 非有限时间回退静止姿态（Rz0）。
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let posed = model.evaluate(bad);
        assert_pos(&posed[0], [1.0, 0.0, 0.0]);
        assert_pos(&posed[2], [0.0, 1.0, 0.0]);
    }
}

#[test]
fn step_interpolation_holds_previous_keyframe() {
    let mut b = single_joint_builder(
        &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
        &[[0.0, 0.0, 1.0]; 3],
        json!({}),
    );
    let input = b.add_scalar_f32(&[0.0, 1.0, 2.0]);
    let output = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [5.0, 0.0, 0.0], [10.0, 0.0, 0.0]]);
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input, "output": output, "interpolation": "STEP" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
        }),
    );
    let model = ModelAsset::from_glb(&b.finish()).expect("step");
    assert_eq!(model.animation_seconds(), 2.0);
    for (time, expected_x) in [
        (0.0, 0.0),
        (0.5, 0.0),
        (0.999, 0.0),
        (1.0, 5.0),
        (1.5, 5.0),
        (1.999, 5.0),
        (2.0, 0.0),
        (2.5, 0.0),
        (3.0, 5.0),
    ] {
        let posed = model.evaluate(time);
        assert_pos(&posed[0], [expected_x, 0.0, 0.0]);
    }
}

#[test]
fn cubic_spline_interpolation_matches_hermite_formula() {
    let mut b = single_joint_builder(
        &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
        &[[0.0, 0.0, 1.0]; 3],
        json!({}),
    );
    let input = b.add_scalar_f32(&[0.0, 1.0]);
    // 每帧 [入切线, 值, 出切线]：p0=0（出切线 +1），p1=0（入切线 0）。
    let output = b.add_vec3_f32(&[
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
    ]);
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input, "output": output, "interpolation": "CUBICSPLINE" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
        }),
    );
    let model = ModelAsset::from_glb(&b.finish()).expect("cubic");
    assert_eq!(model.animation_seconds(), 1.0);
    // h10(s) = s^3 - 2s^2 + s，delta = 1。
    let h10 = |s: f32| s * s * s - 2.0 * s * s + s;
    for s in [0.0f32, 0.25, 0.5, 0.75, 0.999] {
        let posed = model.evaluate(s);
        assert_pos(&posed[0], [h10(s), 0.0, 0.0]);
    }
}

#[test]
fn channels_clamp_to_their_own_last_keyframe_when_clip_is_longer() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 0.0, 1.0]; 3]);
    let joints = b.add_vec4_u8(&[[0, 0, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0]]);
    let weights = b.add_vec4_f32(&[
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
    ]);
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
    b.json["nodes"] = json!([{}, {}, { "mesh": 0, "skin": 0 }]);
    b.push("skins", json!({ "joints": [0, 1] }));
    // 通道 A：0..1 s，x 0→10（片段总时长由通道 B 拉长到 2 s）。
    // 通道 B：0..2 s，x 0→20。
    let input_a = b.add_scalar_f32(&[0.0, 1.0]);
    let output_a = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]);
    let input_b = b.add_scalar_f32(&[0.0, 2.0]);
    let output_b = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [20.0, 0.0, 0.0]]);
    b.push(
        "animations",
        json!({
            "samplers": [
                { "input": input_a, "output": output_a, "interpolation": "LINEAR" },
                { "input": input_b, "output": output_b, "interpolation": "LINEAR" },
            ],
            "channels": [
                { "sampler": 0, "target": { "node": 0, "path": "translation" } },
                { "sampler": 1, "target": { "node": 1, "path": "translation" } },
            ],
        }),
    );
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("clamp");
    assert_eq!(model.animation_seconds(), 2.0);

    let mid = model.evaluate(0.5);
    assert_pos(&mid[0], [5.0, 0.0, 0.0]);
    assert_pos(&mid[1], [5.0, 1.0, 0.0]);
    assert_pos(&mid[2], [5.0, 0.0, 1.0]);

    // t=1.5：通道 A 夹取在 10（不继续增长），通道 B 线性到 15。
    let late = model.evaluate(1.5);
    assert_pos(&late[0], [10.0, 0.0, 0.0]);
    assert_pos(&late[1], [15.0, 1.0, 0.0]);
    assert_pos(&late[2], [12.5, 0.0, 1.0]);
    assert_pos(&model.evaluate(1.99)[0], [10.0, 0.0, 0.0]);
    // 2.0 → 0.0 循环回起点。
    assert_pos(&model.evaluate(2.0)[0], [0.0, 0.0, 0.0]);
    assert_pos(&model.evaluate(2.0)[1], [0.0, 1.0, 0.0]);
}

#[test]
fn multiple_clips_are_stored_but_evaluate_uses_clip_zero() {
    let mut b = single_joint_builder(
        &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
        &[[0.0, 0.0, 1.0]; 3],
        json!({}),
    );
    let input_a = b.add_scalar_f32(&[0.0, 1.0]);
    let output_a = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
    let input_b = b.add_scalar_f32(&[0.0, 2.0]);
    let output_b = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]);
    let input_c = b.add_scalar_f32(&[0.0, 0.5]);
    let output_c = b.add_vec3_f32(&[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]]);
    b.push(
        "animations",
        json!({
            "name": "First",
            "samplers": [{ "input": input_a, "output": output_a, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
        }),
    );
    b.push(
        "animations",
        json!({
            "name": "Second",
            "samplers": [{ "input": input_b, "output": output_b, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
        }),
    );
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input_c, "output": output_c, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
        }),
    );
    let model = ModelAsset::from_glb(&b.finish()).expect("multi clips");
    assert_eq!(model.clip_count(), 3);
    assert_eq!(model.clips().len(), 3);
    assert_eq!(model.animation_seconds(), 1.0, "clip 0 duration");
    assert_eq!(model.clips()[0].name, "First");
    assert_eq!(model.clips()[1].name, "Second");
    assert_eq!(model.clips()[2].name, "clip2");
    assert_eq!(model.clips()[0].keyframe_count(), 2);
    assert_eq!(model.clips()[1].duration, 2.0);
    assert_eq!(model.clips()[2].duration, 0.5);

    // 只采样第 0 个片段（x: 0→1，1 s 循环），不是 Second 的 0→10。
    assert_pos(&model.evaluate(0.5)[0], [0.5, 0.0, 0.0]);
    assert_pos(&model.evaluate(0.75)[0], [0.75, 0.0, 0.0]);
    assert_pos(&model.evaluate(1.25)[0], [0.25, 0.0, 0.0]);
    // 第 0 顶点位置（index 0）在节点平移下移动到 (x + 0, 0, 0)？顶点本身位于原点。
}

#[test]
fn non_animated_components_keep_node_default_trs_and_hierarchy_propagates() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]);
    let joints = b.add_vec4_u8(&[[1, 0, 0, 0], [0, 0, 0, 0], [1, 0, 0, 0]]);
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
    // joint0 静止平移 [4,0,0]；joint1 子节点静止平移 [0,3,0] 且仅 rotation 被动画驱动；
    // mesh 节点自带平移 [9,9,9]（蒙皮时忽略）。
    b.json["nodes"] = json!([
        { "translation": [4.0, 0.0, 0.0], "children": [1] },
        { "translation": [0.0, 3.0, 0.0] },
        { "mesh": 0, "skin": 0, "translation": [9.0, 9.0, 9.0] },
    ]);
    b.push("skins", json!({ "joints": [0, 1] }));
    add_rotation_animation(&mut b, None, 1, &[(0.0, quat_z(0.0)), (1.0, quat_z(90.0))]);
    b.json["scenes"] = json!([{ "nodes": [0, 2] }]);
    b.json["scene"] = json!(0);

    let model = ModelAsset::from_glb(&b.finish()).expect("defaults");
    let diag = std::f32::consts::FRAC_1_SQRT_2;

    // t=0：joint1 全局 = T(4,3,0)，顶点 (1,0,0) → (5,3,0)。
    let start = model.evaluate(0.0);
    assert_pos(&start[0], [5.0, 3.0, 0.0]);
    assert_normal(&start[0], [0.0, 1.0, 0.0]);
    // 顶点 1 仅绑定 joint0 → 恒为 T(4,0,0)。
    assert_pos(&start[1], [4.0, 0.0, 0.0]);
    assert_pos(&start[2], [4.0, 3.0, 0.0]);

    // t=0.5：joint1 局部旋转 Rz45，默认平移 [0,3,0] 保留；
    // 全局 = T(4,0,0) * T(0,3,0) * Rz45 → (1,0,0) → (4+0.7071, 3+0.7071, 0)。
    let half = model.evaluate(0.5);
    assert_pos(&half[0], [4.0 + diag, 3.0 + diag, 0.0]);
    assert_normal(&half[0], [-diag, diag, 0.0]);
    assert_normal_unit(&half[0]);
    // joint0 顶点不变（没有平移/旋转通道覆盖 joint0）。
    assert_pos(&half[1], [4.0, 0.0, 0.0]);
    // 位于原点的 100% joint1 顶点只受平移影响 → (4,3,0)。
    assert_pos(&half[2], [4.0, 3.0, 0.0]);
}

// ---------------------------------------------------------------------------
// 法线
// ---------------------------------------------------------------------------

#[test]
fn skinned_normals_use_upper_3x3_and_are_normalized() {
    let diag = std::f32::consts::FRAC_1_SQRT_2;
    let b = single_joint_builder(
        &[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        &[[diag, diag, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
        json!({ "scale": [2.0, 1.0, 1.0] }),
    );
    let model = ModelAsset::from_glb(&b.finish()).expect("scaled joint");
    assert_eq!(model.clip_count(), 0);
    let posed = model.evaluate(0.0);
    // 位置按 M = diag(2,1,1) 变换。
    assert_pos(&posed[0], [2.0, 0.0, 0.0]);
    assert_pos(&posed[2], [0.0, 1.0, 0.0]);
    // 法线按上 3x3 变换后归一化：diag(2,1,1)*(1,1,0)/√2 → 归一化 (2,1,0)/√5。
    let inv = 1.0 / 5.0f32.sqrt();
    assert_normal(&posed[0], [2.0 * inv, inv, 0.0]);
    assert_normal(&posed[1], [0.0, 0.0, 1.0]);
    for vertex in &posed {
        assert_normal_unit(vertex);
    }
}

// ---------------------------------------------------------------------------
// 选择规则与错误
// ---------------------------------------------------------------------------

#[test]
fn first_renderable_mesh_node_decides_static_or_skinned_and_uses_its_skin() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 0.0, 1.0]; 3]);
    let joints = b.add_vec4_u8(&[[0, 0, 0, 0]; 3]);
    let weights = b.add_vec4_f32(&[[1.0, 0.0, 0.0, 0.0]; 3]);
    let idx = b.add_indices_u16(&[0, 1, 2]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos, "NORMAL": norm }, "indices": idx }] }),
    );
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": {
            "POSITION": pos, "NORMAL": norm, "JOINTS_0": joints, "WEIGHTS_0": weights,
        }, "indices": idx }] }),
    );
    // 节点 0 静态 mesh0（无 skin）；节点 1 蒙皮 mesh1（引用 skin 0 = joint10）；
    // 节点 2 joint10；节点 3 joint20。
    b.json["nodes"] = json!([
        { "mesh": 0 },
        { "mesh": 1, "skin": 0 },
        { "translation": [10.0, 0.0, 0.0] },
        { "translation": [20.0, 0.0, 0.0] },
    ]);
    b.push("skins", json!({ "joints": [2] }));
    b.push("skins", json!({ "joints": [3] }));
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2, 3] }]);
    b.json["scene"] = json!(0);

    // 先序第一个 mesh 节点是静态节点 0 → 静态模型，不读取 skin/animation。
    let static_model = ModelAsset::from_glb(&b.finish()).expect("static first");
    assert!(!static_model.is_skinned());
    assert_eq!(static_model.clip_count(), 0);
    assert_eq!(static_model.bounds.max, [1.0, 1.0, 0.0]);

    // 场景只看节点 1（蒙皮）→ 使用该节点绑定的 skin 0（joint10）。
    b.json["scenes"] = json!([{ "nodes": [1, 2, 3] }]);
    let skinned = ModelAsset::from_glb(&b.finish()).expect("skinned node");
    assert!(skinned.is_skinned());
    let posed = skinned.evaluate(0.0);
    // 位于原点的顶点都被平移 +10；位于 (1,0,0) 的顶点 → (11,0,0)。
    assert_pos(&posed[0], [10.0, 0.0, 0.0]);
    assert_pos(&posed[1], [11.0, 0.0, 0.0]);
    assert_pos(&posed[2], [10.0, 1.0, 0.0]);

    // 节点 1 改绑 skin 1（joint20）→ 使用第二个 skin。
    b.json["nodes"][1]["skin"] = json!(1);
    let skinned_b = ModelAsset::from_glb(&b.finish()).expect("skin 1");
    assert_pos(&skinned_b.evaluate(0.0)[1], [21.0, 0.0, 0.0]);
}

#[test]
fn weights_path_channels_are_skipped_and_do_not_extend_duration() {
    let mut b = single_joint_builder(
        &[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        &[[0.0, 0.0, 1.0]; 3],
        json!({}),
    );
    let input = b.add_scalar_f32(&[0.0, 1.5]);
    let output = b.add_scalar_f32(&[0.0, 1.0]);
    b.push(
        "animations",
        json!({
            "samplers": [{ "input": input, "output": output, "interpolation": "LINEAR" }],
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "weights" } }],
        }),
    );
    let model = ModelAsset::from_glb(&b.finish()).expect("weights channel skipped");
    assert_eq!(model.clip_count(), 1);
    assert_eq!(model.animation_seconds(), 0.0);
    assert_eq!(model.clips()[0].keyframe_count(), 0);
    assert_pos(&model.evaluate(0.7)[0], [1.0, 0.0, 0.0]);
}

/// 两关节蒙皮三角形构建器，用于错误用例；可注入动画 JSON。
fn two_joint_builder(joints_u8: &[[u8; 4]], weights_f32: &[[f32; 4]]) -> GltfBuilder {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let j = b.add_vec4_u8(joints_u8);
    let w = b.add_vec4_f32(weights_f32);
    let idx = b.add_indices_u16(&[0, 1, 2]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "JOINTS_0": j, "WEIGHTS_0": w },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{}, { "translation": [5.0, 0.0, 0.0] }, { "mesh": 0, "skin": 0 }]);
    b.push("skins", json!({ "joints": [0, 1] }));
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b.json["scene"] = json!(0);
    b
}

#[test]
fn invalid_skin_data_is_rejected() {
    let good_joints = [[0u8, 1, 0, 0]; 3];
    let good_weights = [[1.0f32, 0.0, 0.0, 0.0]; 3];
    assert!(ModelAsset::from_glb(&two_joint_builder(&good_joints, &good_weights).finish()).is_ok());

    // 关节槽位越界。
    let bad_joints = [[0u8, 2, 0, 0], [0, 1, 0, 0], [0, 1, 0, 0]];
    let b = two_joint_builder(&bad_joints, &good_weights);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for joint out of range, got {other:?}"),
    }

    // 负权重。
    let negative = [
        [-1.0f32, 2.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ];
    let b = two_joint_builder(&good_joints, &negative);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for negative weight, got {other:?}"),
    }

    // JOINTS_0 为 u32（不支持）。
    let mut b = two_joint_builder(&good_joints, &good_weights);
    let mut raw = Vec::new();
    for value in [[0u32, 1, 0, 0]; 3] {
        for component in value {
            raw.extend_from_slice(&component.to_le_bytes());
            // 4 字节 × 4 = 16 字节每顶点，与 VEC4 u32 对应。
        }
    }
    let bad = b.add_accessor(&raw, 5125, "VEC4", 3, false);
    b.json["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"] = json!(bad);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for u32 joints, got {other:?}"),
    }

    // 整数权重未标记 normalized。
    let mut b = two_joint_builder(&good_joints, &good_weights);
    let raw: Vec<u8> = [255u8, 0, 0, 0].repeat(3);
    let bad = b.add_accessor(&raw, U8, "VEC4", 3, false);
    b.json["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = json!(bad);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for non-normalized u8 weights, got {other:?}"),
    }

    // 权重含 NaN：把权重访问器放到最前面以获得 BIN 偏移 0。
    let mut b2 = GltfBuilder::new();
    let weights_acc = b2.add_vec4_f32(&good_weights);
    let pos = b2.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let joints_acc = b2.add_vec4_u8(&good_joints);
    let idx = b2.add_indices_u16(&[0, 1, 2]);
    b2.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "JOINTS_0": joints_acc, "WEIGHTS_0": weights_acc },
            "indices": idx,
        }] }),
    );
    b2.json["nodes"] = json!([{}, { "translation": [5.0, 0.0, 0.0] }, { "mesh": 0, "skin": 0 }]);
    b2.push("skins", json!({ "joints": [0, 1] }));
    b2.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b2.json["scene"] = json!(0);
    let mut glb = b2.finish();
    let bin_start = glb_bin_start(&glb);
    glb[bin_start..bin_start + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    match ModelAsset::from_glb(&glb) {
        Err(AssetError::ModelNonFinite("weight")) => {}
        other => panic!("expected ModelNonFinite(weight), got {other:?}"),
    }
}

#[test]
fn invalid_skin_and_inverse_bind_matrices_are_rejected() {
    // skin 无关节。
    let mut b = two_joint_builder(&[[0u8; 4]; 3], &[[1.0, 0.0, 0.0, 0.0]; 3]);
    b.json["skins"][0]["joints"] = json!([]);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for empty joints, got {other:?}"),
    }

    // 关节节点索引越界。
    let mut b = two_joint_builder(&[[0u8; 4]; 3], &[[1.0, 0.0, 0.0, 0.0]; 3]);
    b.json["skins"][0]["joints"] = json!([0, 9]);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for joint node out of range, got {other:?}"),
    }

    // inverseBindMatrices 数量与关节数不符。
    let mut b = two_joint_builder(&[[0u8; 4]; 3], &[[1.0, 0.0, 0.0, 0.0]; 3]);
    let ibm = b.add_mat4_f32(&[translation(0.0, 0.0, 0.0); 3]);
    b.json["skins"][0]["inverseBindMatrices"] = json!(ibm);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for ibm count mismatch, got {other:?}"),
    }

    // inverseBindMatrices 类型错误（VEC3 而非 MAT4）。
    let mut b = two_joint_builder(&[[0u8; 4]; 3], &[[1.0, 0.0, 0.0, 0.0]; 3]);
    let ibm = b.add_vec3_f32(&[[0.0, 0.0, 0.0]; 2]);
    b.json["skins"][0]["inverseBindMatrices"] = json!(ibm);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for ibm type, got {other:?}"),
    }

    // inverseBindMatrices 含 NaN（访问器放在 BIN 偏移 0）。
    let mut b = GltfBuilder::new();
    let mut identity = [0.0f32; 16];
    for (index, value) in identity.iter_mut().enumerate() {
        if index % 5 == 0 {
            *value = 1.0;
        }
    }
    let ibm = b.add_mat4_f32(&[identity, identity]);
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let joints = b.add_vec4_u8(&[[0u8; 4]; 3]);
    let weights = b.add_vec4_f32(&[[1.0, 0.0, 0.0, 0.0]; 3]);
    let idx = b.add_indices_u16(&[0, 1, 2]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "JOINTS_0": joints, "WEIGHTS_0": weights,
            },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{}, { "translation": [5.0, 0.0, 0.0] }, { "mesh": 0, "skin": 0 }]);
    b.push(
        "skins",
        json!({ "joints": [0, 1], "inverseBindMatrices": ibm }),
    );
    b.json["scenes"] = json!([{ "nodes": [0, 1, 2] }]);
    b.json["scene"] = json!(0);
    let mut glb = b.finish();
    let bin_start = glb_bin_start(&glb);
    glb[bin_start..bin_start + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
    match ModelAsset::from_glb(&glb) {
        Err(AssetError::ModelNonFinite("inverse_bind_matrix")) => {}
        other => panic!("expected ModelNonFinite(inverse_bind_matrix), got {other:?}"),
    }
}

#[test]
fn invalid_animation_data_and_limits_are_rejected() {
    let make = |input: &[f32],
                output: &[[f32; 4]],
                node: usize,
                path: &str,
                interpolation: &str|
     -> Vec<u8> {
        let mut b = single_joint_builder(
            &[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[[0.0, 0.0, 1.0]; 3],
            json!({}),
        );
        let input_acc = b.add_scalar_f32(input);
        let output_acc = b.add_vec4_f32(output);
        b.push(
            "animations",
            json!({
                "samplers": [{ "input": input_acc, "output": output_acc, "interpolation": interpolation }],
                "channels": [{ "sampler": 0, "target": { "node": node, "path": path } }],
            }),
        );
        b.finish()
    };

    // 时间非严格递增（重复）。
    match ModelAsset::from_glb(&make(
        &[0.0, 0.5, 0.5],
        &[[0.0, 0.0, 0.0, 1.0]; 3],
        0,
        "rotation",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for repeated times, got {other:?}"),
    }

    // 时间递减。
    match ModelAsset::from_glb(&make(
        &[0.0, 1.0, 0.5],
        &[[0.0, 0.0, 0.0, 1.0]; 3],
        0,
        "rotation",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for decreasing times, got {other:?}"),
    }

    // 负时间。
    match ModelAsset::from_glb(&make(
        &[-0.5, 1.0],
        &[[0.0, 0.0, 0.0, 1.0]; 2],
        0,
        "rotation",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for negative time, got {other:?}"),
    }

    // 目标节点越界（只有节点 0/1）。
    match ModelAsset::from_glb(&make(
        &[0.0, 1.0],
        &[[0.0, 0.0, 0.0, 1.0]; 2],
        5,
        "rotation",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for target node, got {other:?}"),
    }

    // 输出元素数与关键帧数不匹配（VEC4 用于 translation 也不匹配）。
    match ModelAsset::from_glb(&make(
        &[0.0, 1.0],
        &[[0.0, 0.0, 0.0, 1.0]; 3],
        0,
        "rotation",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for output count, got {other:?}"),
    }

    // 旋转关键帧为零四元数。
    match ModelAsset::from_glb(&make(
        &[0.0, 1.0],
        &[[0.0, 0.0, 0.0, 0.0]; 2],
        0,
        "rotation",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for zero quaternion, got {other:?}"),
    }

    // 非法插值方式 / 非法路径。
    match ModelAsset::from_glb(&make(
        &[0.0, 1.0],
        &[[0.0, 0.0, 0.0, 1.0]; 2],
        0,
        "rotation",
        "BOGUS",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for bad interpolation, got {other:?}"),
    }
    match ModelAsset::from_glb(&make(
        &[0.0, 1.0],
        &[[0.0, 0.0, 0.0, 1.0]; 2],
        0,
        "bogus",
        "LINEAR",
    )) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for bad path, got {other:?}"),
    }

    // 有效基准可解析。
    assert!(
        ModelAsset::from_glb(&make(
            &[0.0, 1.0],
            &[[0.0, 0.0, 0.0, 1.0]; 2],
            0,
            "rotation",
            "LINEAR",
        ))
        .is_ok()
    );

    // 关节数上限。
    let glb = two_joint_builder(&[[0u8; 4]; 3], &[[1.0, 0.0, 0.0, 0.0]; 3]).finish();
    let limits = ModelLimits {
        max_joints: 1,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&glb, &limits) {
        Err(AssetError::ModelLimit {
            what: "joints",
            count,
            max,
        }) => {
            assert_eq!(count, 2);
            assert_eq!(max, 1);
        }
        other => panic!("expected ModelLimit(joints), got {other:?}"),
    }

    // max_animations = 0：即使动画仅含 weights 通道也先受片段数限制。
    let valid_anim = make(
        &[0.0, 1.0],
        &[[0.0, 0.0, 0.0, 1.0]; 2],
        0,
        "rotation",
        "LINEAR",
    );
    let limits = ModelLimits {
        max_animations: 0,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&valid_anim, &limits) {
        Err(AssetError::ModelLimit {
            what: "animations",
            count,
            max,
        }) => {
            assert_eq!(count, 1);
            assert_eq!(max, 0);
        }
        other => panic!("expected ModelLimit(animations), got {other:?}"),
    }

    // max_keyframes = 1。
    let limits = ModelLimits {
        max_keyframes: 1,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&valid_anim, &limits) {
        Err(AssetError::ModelLimit {
            what: "keyframes",
            count,
            max,
        }) => {
            assert_eq!(count, 2);
            assert_eq!(max, 1);
        }
        other => panic!("expected ModelLimit(keyframes), got {other:?}"),
    }

    // max_channels = 0。
    let limits = ModelLimits {
        max_channels: 0,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&valid_anim, &limits) {
        Err(AssetError::ModelLimit {
            what: "channels",
            count,
            max,
        }) => {
            assert_eq!(count, 1);
            assert_eq!(max, 0);
        }
        other => panic!("expected ModelLimit(channels), got {other:?}"),
    }
}
