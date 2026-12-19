//! 静态 GLB/glTF 解析：属性、索引、变换、法线计算、合并、错误与上限。

mod support;

use lssmj_assets::{AssetError, ModelAsset, ModelLimits, ModelVertex};
use serde_json::json;
use support::glb::{GltfBuilder, U16, assemble_glb};

const Z: [f32; 3] = [0.0, 0.0, 1.0];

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

fn square_positions() -> Vec<[f32; 3]> {
    vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ]
}

fn square_normals() -> Vec<[f32; 3]> {
    vec![Z; 4]
}

fn square_uvs() -> Vec<[f32; 2]> {
    vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
}

fn square_indices() -> Vec<u16> {
    vec![0, 1, 2, 0, 2, 3]
}

/// 标准静态方形：位置/法线/UV/索引齐全，节点单位变换。
fn static_square_builder() -> GltfBuilder {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&square_positions());
    let norm = b.add_vec3_f32(&square_normals());
    let uv = b.add_vec2_f32(&square_uvs());
    let idx = b.add_indices_u16(&square_indices());
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "NORMAL": norm, "TEXCOORD_0": uv },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    b
}

fn static_square_glb() -> Vec<u8> {
    static_square_builder().finish()
}

/// 单个非索引三角形（无 NORMAL/UV），节点单位变换。
fn triangle_builder() -> GltfBuilder {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos } }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    b
}

/// 单个三角形，可指定索引值（u16）。
fn triangle_with_indices_builder(indices: &[u16]) -> GltfBuilder {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let idx = b.add_indices_u16(indices);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    b
}

fn assert_glb_error(bytes: &[u8]) {
    match ModelAsset::from_glb(bytes) {
        Err(AssetError::GlbFormat(_)) => {}
        other => panic!("expected GlbFormat error, got {other:?}"),
    }
}

fn assert_gltf_error(bytes: &[u8]) {
    match ModelAsset::from_glb(bytes) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat error, got {other:?}"),
    }
}

fn glb_json_len(glb: &[u8]) -> usize {
    u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize
}

/// BIN 块数据起点（12 字节头 + 8 字节 JSON 块头 + JSON 长度 + 8 字节 BIN 块头）。
fn glb_bin_start(glb: &[u8]) -> usize {
    12 + 8 + glb_json_len(glb) + 8
}

fn set_glb_length(glb: &mut [u8], length: usize) {
    glb[8..12].copy_from_slice(&(length as u32).to_le_bytes());
}

// ---------------------------------------------------------------------------
// 基础解析
// ---------------------------------------------------------------------------

#[test]
fn static_glb_parses_positions_normals_uv_indices() {
    let glb = static_square_glb();
    let model = ModelAsset::from_glb(&glb).expect("parse static square");

    assert_eq!(model.vertices().len(), 4);
    assert_eq!(model.indices(), &[0, 1, 2, 0, 2, 3]);
    assert!(!model.is_skinned());
    assert_eq!(model.clip_count(), 0);
    assert_eq!(model.clips().len(), 0);
    assert_eq!(model.animation_seconds(), 0.0);

    let positions = square_positions();
    let uvs = square_uvs();
    for (index, vertex) in model.vertices().iter().enumerate() {
        assert_pos(vertex, positions[index]);
        assert_normal(vertex, Z);
        close(vertex.uv[0], uvs[index][0], 1e-6);
        close(vertex.uv[1], uvs[index][1], 1e-6);
        assert_eq!(vertex.joints, [0; 4], "non-skinned joints are zero");
        assert_eq!(vertex.weights, [0.0; 4], "non-skinned weights are zero");
    }

    // bounds 字段与方法两种形式一致。
    let bounds = model.bounds;
    assert_eq!(bounds, model.bounds());
    assert_eq!(bounds.min, [0.0, 0.0, 0.0]);
    assert_eq!(bounds.max, [1.0, 1.0, 0.0]);
    assert_eq!(bounds.center(), [0.5, 0.5, 0.0]);
    assert_eq!(bounds.size(), [1.0, 1.0, 0.0]);

    // 静态模型忽略时间，返回基础顶点拷贝。
    for time in [-5.0, 0.0, 1.5, 100.0] {
        assert_eq!(model.evaluate(time), model.vertices());
    }
    assert_eq!(model.evaluate(0.5), model.vertices());

    // Debug 输出有界。
    let debug = format!("{model:?}");
    assert!(debug.contains("vertices: 4"));
    assert!(debug.contains("indices: 6"));
    assert!(debug.contains("skinned: false"));
    assert!(debug.len() < 512);
}

#[test]
fn missing_normals_are_computed_and_missing_uv_is_zero_and_indices_generated() {
    let model = ModelAsset::from_glb(&triangle_builder().finish()).expect("triangle");
    assert_eq!(model.vertices().len(), 3);
    assert_eq!(model.indices(), &[0, 1, 2]);
    for vertex in model.vertices() {
        assert_normal(vertex, Z);
        assert_eq!(vertex.uv, [0.0, 0.0]);
        assert_eq!(vertex.joints, [0; 4]);
        assert_eq!(vertex.weights, [0.0; 4]);
    }
    assert_eq!(model.bounds.min, [0.0, 0.0, 0.0]);
    assert_eq!(model.bounds.max, [1.0, 1.0, 0.0]);
}

#[test]
fn missing_normals_are_smooth_averaged_across_shared_vertices() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ]);
    // 三角 1 (0,1,2) 法线 +Z；三角 2 (0,3,1) 法线 +Y。
    let idx = b.add_indices_u16(&[0, 1, 2, 0, 3, 1]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos }, "indices": idx }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("tent");

    let shared = std::f32::consts::FRAC_1_SQRT_2;
    assert_normal(&model.vertices()[0], [0.0, shared, shared]);
    assert_normal(&model.vertices()[1], [0.0, shared, shared]);
    assert_normal(&model.vertices()[2], [0.0, 0.0, 1.0]);
    assert_normal(&model.vertices()[3], [0.0, 1.0, 0.0]);
}

#[test]
fn zero_length_normals_fall_back_to_computed_face_normals() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 0.0, 0.0]; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "NORMAL": norm },
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("zero normals");
    for vertex in model.vertices() {
        assert_normal(vertex, Z);
    }
}

#[test]
fn normals_are_normalized_on_load() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[0.0, 0.0, 5.0]; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "NORMAL": norm },
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("unnormalized normals");
    for vertex in model.vertices() {
        assert_normal(vertex, Z);
    }
}

// ---------------------------------------------------------------------------
// 节点变换
// ---------------------------------------------------------------------------

#[test]
fn static_model_bakes_parent_and_child_trs_global_transform() {
    let mut b = static_square_builder();
    let half = std::f32::consts::FRAC_1_SQRT_2;
    // 父节点平移 [1,0,0]；子节点（mesh）T=[0,2,0]、Rz90、S=2。
    b.json["nodes"] = json!([
        { "translation": [1.0, 0.0, 0.0], "children": [1] },
        {
            "mesh": 0,
            "translation": [0.0, 2.0, 0.0],
            "rotation": [0.0, 0.0, half, half],
            "scale": [2.0, 2.0, 2.0],
        },
    ]);
    let model = ModelAsset::from_glb(&b.finish()).expect("transformed static");
    let expected = [
        [1.0, 2.0, 0.0],
        [1.0, 4.0, 0.0],
        [-1.0, 4.0, 0.0],
        [-1.0, 2.0, 0.0],
    ];
    for (vertex, position) in model.vertices().iter().zip(expected) {
        assert_pos(vertex, position);
        assert_normal(vertex, Z);
    }
    for (axis, expected) in [-1.0f32, 2.0, 0.0].into_iter().enumerate() {
        close(model.bounds.min[axis], expected, 1e-5);
    }
    for (axis, expected) in [1.0f32, 4.0, 0.0].into_iter().enumerate() {
        close(model.bounds.max[axis], expected, 1e-5);
    }
}

#[test]
fn static_model_applies_matrix_node_transform() {
    let mut b = static_square_builder();
    // 列主序：Rz90 * S(2) 后平移 (1,2,3)。
    b.json["nodes"] = json!([{
        "mesh": 0,
        "matrix": [
            0.0, 2.0, 0.0, 0.0,
            -2.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 2.0, 0.0,
            1.0, 2.0, 3.0, 1.0,
        ],
    }]);
    let model = ModelAsset::from_glb(&b.finish()).expect("matrix node");
    let expected = [
        [1.0, 2.0, 3.0],
        [1.0, 4.0, 3.0],
        [-1.0, 4.0, 3.0],
        [-1.0, 2.0, 3.0],
    ];
    for (vertex, position) in model.vertices().iter().zip(expected) {
        assert_pos(vertex, position);
        assert_normal(vertex, Z);
    }
}

#[test]
fn static_model_non_uniform_scale_uses_inverse_transpose_for_normals() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let diagonal = std::f32::consts::FRAC_1_SQRT_2;
    let norm = b.add_vec3_f32(&[[diagonal, diagonal, 0.0]; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "NORMAL": norm },
        }] }),
    );
    let half = std::f32::consts::FRAC_1_SQRT_2;
    // 子节点先缩放 (2,1,1) 再绕 Z 旋转 90°（T*R*S）。
    b.json["nodes"] = json!([
        { "translation": [0.5, 0.0, 0.0], "children": [1] },
        {
            "mesh": 0,
            "rotation": [0.0, 0.0, half, half],
            "scale": [2.0, 1.0, 1.0],
        },
    ]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("non-uniform scale");

    // 位置：S(2,1,1) 后 Rz90，再加父平移 (0.5,0,0)。
    assert_pos(&model.vertices()[0], [0.5, 0.0, 0.0]);
    assert_pos(&model.vertices()[1], [0.5, 2.0, 0.0]);
    assert_pos(&model.vertices()[2], [-0.5, 0.0, 0.0]);

    // 法线：N = (R*S)^{-T} = R * S^{-1}；n=(1,1,0)/√2 → S^-1 → (0.5,1,0)/√2
    // → Rz90 → (-1,0.5,0)/√2 → 归一化 (-0.8944, 0.4472, 0)。
    let inv_norm = 1.0 / 5.0f32.sqrt();
    let expected = [-2.0 * inv_norm, inv_norm, 0.0];
    for vertex in model.vertices() {
        assert_normal(vertex, expected);
    }
}

#[test]
fn matrix_node_transform_handles_rotation_scale_and_negative_determinant() {
    let diag = std::f32::consts::FRAC_1_SQRT_2;

    // 矩阵 = Rz180 * S(2,3,4)（含平移 (1,2,3)）：行列式为正（24）。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[diag, diag, 0.0]; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos, "NORMAL": norm } }] }),
    );
    b.json["nodes"] = json!([{
        "mesh": 0,
        "matrix": [
            -2.0, 0.0, 0.0, 0.0,
            0.0, -3.0, 0.0, 0.0,
            0.0, 0.0, 4.0, 0.0,
            1.0, 2.0, 3.0, 1.0,
        ],
    }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("rotation + non-uniform matrix");
    assert_pos(&model.vertices()[0], [1.0, 2.0, 3.0]);
    assert_pos(&model.vertices()[1], [-1.0, 2.0, 3.0]);
    assert_pos(&model.vertices()[2], [1.0, -1.0, 3.0]);
    // 法线：N = diag(-0.5, -1/3, 0.25) → (-3, -2, 0)/√13。
    let inv13 = 1.0 / 13.0f32.sqrt();
    for vertex in model.vertices() {
        assert_normal(vertex, [-3.0 * inv13, -2.0 * inv13, 0.0]);
    }

    // 负行列式矩阵 = diag(-2, 3, 4)：分解为负 X 缩放 + 单位旋转。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[[diag, diag, 0.0]; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos, "NORMAL": norm } }] }),
    );
    b.json["nodes"] = json!([{
        "mesh": 0,
        "matrix": [
            -2.0, 0.0, 0.0, 0.0,
            0.0, 3.0, 0.0, 0.0,
            0.0, 0.0, 4.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ],
    }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("negative determinant matrix");
    assert_pos(&model.vertices()[0], [0.0, 0.0, 0.0]);
    assert_pos(&model.vertices()[1], [-2.0, 0.0, 0.0]);
    assert_pos(&model.vertices()[2], [0.0, 3.0, 0.0]);
    // 法线：N = diag(-0.5, 1/3, 0.25) → (-3, 2, 0)/√13。
    for vertex in model.vertices() {
        assert_normal(vertex, [-3.0 * inv13, 2.0 * inv13, 0.0]);
    }
}

// ---------------------------------------------------------------------------
// 多 primitive / 拓扑
// ---------------------------------------------------------------------------

#[test]
fn multiple_primitives_are_merged_and_points_lines_skipped() {
    let mut b = GltfBuilder::new();
    let tri = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let tri_norm = b.add_vec3_f32(&[Z; 3]);
    let tri_idx = b.add_indices_u16(&[0, 1, 2]);

    let quad = b.add_positions(&[
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [3.0, 1.0, 0.0],
        [2.0, 1.0, 0.0],
    ]);
    let quad_uv = b.add_vec2_f32(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    let quad_idx = b.add_indices_u32(&[0, 1, 2, 0, 2, 3]);

    let points = b.add_positions(&[[9.0, 9.0, 9.0]]);
    let lines = b.add_positions(&[[8.0, 8.0, 8.0], [7.0, 7.0, 7.0]]);

    b.push(
        "meshes",
        json!({ "primitives": [
            {
                "attributes": { "POSITION": tri, "NORMAL": tri_norm },
                "indices": tri_idx,
                "mode": 4,
            },
            {
                "attributes": { "POSITION": quad, "TEXCOORD_0": quad_uv },
                "indices": quad_idx,
                "mode": 4,
            },
            { "attributes": { "POSITION": points }, "mode": 0 },
            { "attributes": { "POSITION": lines }, "mode": 1 },
        ] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("merged");

    assert_eq!(model.vertices().len(), 7);
    assert_eq!(model.indices(), &[0, 1, 2, 3, 4, 5, 3, 5, 6]);
    assert_normal(&model.vertices()[0], Z);
    assert_normal(&model.vertices()[3], Z);
    assert_eq!(model.vertices()[0].uv, [0.0, 0.0], "prim1 has no uv");
    close(model.vertices()[3].uv[0], 0.0, 1e-6);
    close(model.vertices()[4].uv[1], 0.0, 1e-6);
    close(model.vertices()[5].uv[0], 1.0, 1e-6);
    close(model.vertices()[5].uv[1], 1.0, 1e-6);
    for vertex in model.vertices() {
        assert_eq!(vertex.joints, [0; 4]);
        assert_eq!(vertex.weights, [0.0; 4]);
    }
    assert_eq!(model.bounds.min, [0.0, 0.0, 0.0]);
    assert_eq!(model.bounds.max, [3.0, 1.0, 0.0]);
}

#[test]
fn triangle_strips_and_fans_are_converted_to_triangle_lists() {
    let mut b = GltfBuilder::new();
    let strip_pos = b.add_positions(&[
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ]);
    let strip_idx = b.add_indices_u16(&[0, 1, 2, 3]);
    let fan_pos = b.add_positions(&[
        [4.0, 0.0, 0.0],
        [5.0, 0.0, 0.0],
        [5.0, 1.0, 0.0],
        [4.0, 1.0, 0.0],
    ]);
    let fan_idx = b.add_indices_u16(&[0, 1, 2, 3]);
    b.push(
        "meshes",
        json!({ "primitives": [
            { "attributes": { "POSITION": strip_pos }, "indices": strip_idx, "mode": 5 },
            { "attributes": { "POSITION": fan_pos }, "indices": fan_idx, "mode": 6 },
        ] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("strip + fan");
    assert_eq!(model.vertices().len(), 8);
    assert_eq!(model.indices(), &[0, 1, 2, 2, 1, 3, 4, 5, 6, 4, 6, 7]);
}

#[test]
fn index_component_types_u8_u16_u32_are_supported() {
    let cases: [Vec<u8>; 3] = [
        {
            let mut b = GltfBuilder::new();
            let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
            let idx = b.add_indices_u8(&[0, 1, 2]);
            b.push(
                "meshes",
                json!({ "primitives": [{ "attributes": { "POSITION": pos }, "indices": idx }] }),
            );
            b.json["nodes"] = json!([{ "mesh": 0 }]);
            b.json["scenes"] = json!([{ "nodes": [0] }]);
            b.json["scene"] = json!(0);
            b.finish()
        },
        triangle_with_indices_builder(&[0, 1, 2]).finish(),
        {
            let mut b = GltfBuilder::new();
            let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
            let idx = b.add_indices_u32(&[0, 2, 1]);
            b.push(
                "meshes",
                json!({ "primitives": [{ "attributes": { "POSITION": pos }, "indices": idx }] }),
            );
            b.json["nodes"] = json!([{ "mesh": 0 }]);
            b.json["scenes"] = json!([{ "nodes": [0] }]);
            b.json["scene"] = json!(0);
            b.finish()
        },
    ];
    assert_eq!(
        ModelAsset::from_glb(&cases[0]).expect("u8").indices(),
        &[0, 1, 2]
    );
    assert_eq!(
        ModelAsset::from_glb(&cases[1]).expect("u16").indices(),
        &[0, 1, 2]
    );
    assert_eq!(
        ModelAsset::from_glb(&cases[2]).expect("u32").indices(),
        &[0, 2, 1]
    );
}

// ---------------------------------------------------------------------------
// 场景 / 节点选择
// ---------------------------------------------------------------------------

#[test]
fn first_renderable_mesh_node_is_selected_in_scene_order() {
    // 三个 mesh：mesh0 仅点，mesh1 三角形在原点，mesh2 三角形在 x≈10。
    let mut b = GltfBuilder::new();
    let points = b.add_positions(&[[0.0, 0.0, 0.0]]);
    let near = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let far = b.add_positions(&[[10.0, 0.0, 0.0], [11.0, 0.0, 0.0], [10.0, 1.0, 0.0]]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": points }, "mode": 0 }] }),
    );
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": near } }] }),
    );
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": far } }] }),
    );
    // 节点：0=mesh0(点)，1=mesh1(原点)，2=mesh2(远处)，3=父节点 -> 子节点 4=mesh2
    b.json["nodes"] = json!([
        { "mesh": 0 },
        { "mesh": 1 },
        { "mesh": 2 },
        { "children": [4] },
        { "mesh": 2 },
    ]);

    // 场景 0 根节点顺序 [0, 1, 2]：跳过仅含点的 mesh0，选中 mesh1（原点）。
    b.json["scenes"] = json!([
        { "nodes": [0, 1, 2] },
        { "nodes": [2] },
    ]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("scene 0");
    assert_eq!(model.bounds.max, [1.0, 1.0, 0.0]);
    assert_eq!(model.vertices().len(), 3);

    // 默认场景 = 1：只遍历节点 2（远处 mesh2）。
    b.json["scene"] = json!(1);
    let model = ModelAsset::from_glb(&b.finish()).expect("scene 1");
    assert_eq!(model.bounds.min[0], 10.0);
    assert_eq!(model.vertices().len(), 3);

    // 缺省 scene 字段时取 scenes[0]（原点）。
    b.json.as_object_mut().expect("object").remove("scene");
    let model = ModelAsset::from_glb(&b.finish()).expect("default first scene");
    assert_eq!(model.bounds.max, [1.0, 1.0, 0.0]);

    // DFS 先序：根节点 3 的子节点 [4] 先于后面的节点 2 被访问。
    b.json["scenes"] = json!([{ "nodes": [3] }]);
    let model = ModelAsset::from_glb(&b.finish()).expect("dfs child");
    assert_eq!(model.bounds.min[0], 10.0);

    // 子节点顺序优先：根 3 -> [1, 2] 先访问子节点 1（原点）。
    b.json["nodes"][3] = json!({ "children": [1, 2] });
    b.json["scenes"] = json!([{ "nodes": [3] }]);
    let model = ModelAsset::from_glb(&b.finish()).expect("dfs order");
    assert_eq!(model.bounds.max, [1.0, 1.0, 0.0]);
}

// ---------------------------------------------------------------------------
// from_gltf_json
// ---------------------------------------------------------------------------

#[test]
fn from_gltf_json_accepts_external_buffers() {
    let b = static_square_builder();
    let (mut json, bin) = b.finish_parts();
    let from_glb = ModelAsset::from_glb(&assemble_glb(&json, Some(&bin))).expect("glb");
    let from_json = ModelAsset::from_gltf_json(&json, &[bin.as_slice()]).expect("gltf json");
    assert_eq!(from_json.vertices(), from_glb.vertices());
    assert_eq!(from_json.indices(), from_glb.indices());
    assert_eq!(from_json.bounds, from_glb.bounds);

    // 缓冲数据可长于声明长度；uri 字段被忽略。
    let mut padded = bin.clone();
    padded.extend_from_slice(&[0u8; 16]);
    json_value_uri(&mut json);
    let from_padded =
        ModelAsset::from_gltf_json(&json, &[padded.as_slice()]).expect("padded buffer");
    assert_eq!(from_padded.indices(), &[0, 1, 2, 0, 2, 3]);

    // 缺少缓冲 / 缓冲过短。
    assert!(matches!(
        ModelAsset::from_gltf_json(&json, &[]),
        Err(AssetError::GltfFormat(_))
    ));
    assert!(matches!(
        ModelAsset::from_gltf_json(&json, &[&bin[..8]]),
        Err(AssetError::GltfFormat(_))
    ));
    // JSON 超限。
    let limits = ModelLimits {
        max_file_bytes: 8,
        ..ModelLimits::default()
    };
    assert!(matches!(
        ModelAsset::from_gltf_json_with_limits(&json, &[bin.as_slice()], &limits),
        Err(AssetError::FileTooLarge { max: 8, .. })
    ));
}

fn json_value_uri(json: &mut Vec<u8>) {
    // 在 JSON 的 buffers[0] 上附加一个被忽略的 uri 字段。
    let mut value: serde_json::Value = serde_json::from_slice(json).expect("json value");
    value["buffers"][0]["uri"] = json!("external.bin");
    *json = serde_json::to_vec(&value).expect("serialize json");
}

// ---------------------------------------------------------------------------
// GLB 容器错误
// ---------------------------------------------------------------------------

#[test]
fn glb_rejects_bad_magic_version_and_length() {
    let glb = static_square_glb();

    let mut bad_magic = glb.clone();
    bad_magic[0] = b'X';
    assert_glb_error(&bad_magic);

    let mut bad_version = glb.clone();
    bad_version[4..8].copy_from_slice(&1u32.to_le_bytes());
    assert_glb_error(&bad_version);

    let mut future_version = glb.clone();
    future_version[4..8].copy_from_slice(&3u32.to_le_bytes());
    assert_glb_error(&future_version);

    let mut too_long = glb.clone();
    set_glb_length(&mut too_long, glb.len() + 4);
    assert_glb_error(&too_long);

    let mut too_short = glb.clone();
    set_glb_length(&mut too_short, glb.len() - 4);
    assert_glb_error(&too_short);
}

#[test]
fn glb_rejects_truncated_inputs_at_every_boundary() {
    let glb = static_square_glb();
    let json_end = 12 + 8 + glb_json_len(&glb);
    let bin_data_start = json_end + 8;
    let mut cuts = vec![0, 1, 4, 8, 11, 12, 13, 19, 20, 28, json_end - 1, json_end];
    cuts.push(json_end + 1);
    cuts.push(json_end + 7);
    cuts.push(bin_data_start);
    cuts.push(bin_data_start + 5);
    cuts.push(glb.len() / 2);
    cuts.push(glb.len() - 1);
    cuts.sort_unstable();
    cuts.dedup();
    for cut in cuts {
        assert_glb_error(&glb[..cut]);
    }

    // JSON 块长度超出数据。
    let mut json_len_overflow = glb.clone();
    let json_len = (glb_json_len(&glb) + 64) as u32;
    json_len_overflow[12..16].copy_from_slice(&json_len.to_le_bytes());
    assert_glb_error(&json_len_overflow);

    // BIN 块长度超出数据。
    let mut bin_len_overflow = glb.clone();
    let bin_header = json_end;
    let bin_len = u32::from_le_bytes([
        glb[bin_header],
        glb[bin_header + 1],
        glb[bin_header + 2],
        glb[bin_header + 3],
    ]) + 64;
    bin_len_overflow[bin_header..bin_header + 4].copy_from_slice(&bin_len.to_le_bytes());
    assert_glb_error(&bin_len_overflow);
}

#[test]
fn glb_rejects_unknown_chunks_trailing_bytes_and_missing_bin() {
    let glb = static_square_glb();
    let json_len = glb_json_len(&glb);
    let json_end = 12 + 8 + json_len;

    // 首块不是 JSON。
    let mut first_not_json = glb.clone();
    first_not_json[16..20].copy_from_slice(b"BIN\0");
    assert_glb_error(&first_not_json);

    // 第二块类型未知。
    let mut unknown_chunk = glb.clone();
    unknown_chunk[json_end + 4..json_end + 8].copy_from_slice(b"PNG\0");
    assert_glb_error(&unknown_chunk);

    // BIN 块之后还有多余字节（长度字段同步增加，确保走到 trailing 检查）。
    let mut trailing = glb.clone();
    trailing.extend_from_slice(&[0u8; 4]);
    let new_len = trailing.len();
    set_glb_length(&mut trailing, new_len);
    assert_glb_error(&trailing);

    // JSON 块后仅有 3 字节的残缺块头。
    let (json, _) = static_square_builder().finish_parts();
    let mut stub = assemble_glb(&json, None);
    stub.extend_from_slice(&[1, 2, 3]);
    let new_len = stub.len();
    set_glb_length(&mut stub, new_len);
    assert_glb_error(&stub);

    // 缺少 BIN 块但 buffer 声明了长度。
    let (json, bin) = static_square_builder().finish_parts();
    assert_gltf_error(&assemble_glb(&json, None));

    // BIN 块短于声明的 byteLength。
    assert_glb_error(&assemble_glb(&json, Some(&bin[..bin.len() - 4])));
}

#[test]
fn glb_rejects_invalid_json_and_external_buffers() {
    assert_gltf_error(&assemble_glb(b"{ not json", None));
    assert_gltf_error(&assemble_glb(b"[]", None));
    assert_gltf_error(&assemble_glb(&[0xff, 0xfe, 0xfd], None));

    let mut b = static_square_builder();
    b.json["buffers"][0]["uri"] = json!("external.bin");
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for uri buffer, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 几何错误与上限
// ---------------------------------------------------------------------------

#[test]
fn index_out_of_bounds_and_bad_topology_are_rejected() {
    match ModelAsset::from_glb(&triangle_with_indices_builder(&[0, 1, 3]).finish()) {
        Err(AssetError::ModelIndexOutOfBounds {
            index,
            vertex_count,
        }) => {
            assert_eq!(index, 3);
            assert_eq!(vertex_count, 3);
        }
        other => panic!("expected ModelIndexOutOfBounds, got {other:?}"),
    }

    // 索引不是 3 的倍数。
    match ModelAsset::from_glb(&triangle_with_indices_builder(&[0, 1, 2, 0]).finish()) {
        Err(AssetError::GltfFormat(_)) => {}
        other => panic!("expected GltfFormat for non-multiple-of-3 indices, got {other:?}"),
    }

    // 浮点索引非法。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let idx = b.add_scalar_f32(&[0.0, 1.0, 2.0]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos }, "indices": idx }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    assert_gltf_error(&b.finish());

    // 超出 u32 顶点数范围的越界索引值。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let idx = b.add_indices_u32(&[0, 1, 70_000]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos }, "indices": idx }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::ModelIndexOutOfBounds {
            index,
            vertex_count,
        }) => {
            assert_eq!(index, 70_000);
            assert_eq!(vertex_count, 3);
        }
        other => panic!("expected ModelIndexOutOfBounds, got {other:?}"),
    }
}

#[test]
fn nan_and_infinite_vertex_data_are_rejected() {
    let glb = static_square_glb();
    let bin_start = glb_bin_start(&glb);

    // 位置 view 在 BIN 偏移 0（4 顶点 × 12 字节）；法线偏移 48；UV 偏移 96。
    for (offset, field) in [
        (0usize, "position"),
        (4, "position"),
        (48, "normal"),
        (96, "texcoord"),
    ] {
        let mut nan = glb.clone();
        nan[bin_start + offset..bin_start + offset + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        match ModelAsset::from_glb(&nan) {
            Err(AssetError::ModelNonFinite(name)) => assert_eq!(name, field),
            other => panic!("expected ModelNonFinite({field}) for NaN, got {other:?}"),
        }

        let mut inf = glb.clone();
        inf[bin_start + offset..bin_start + offset + 4]
            .copy_from_slice(&f32::INFINITY.to_le_bytes());
        match ModelAsset::from_glb(&inf) {
            Err(AssetError::ModelNonFinite(name)) => assert_eq!(name, field),
            other => panic!("expected ModelNonFinite({field}) for inf, got {other:?}"),
        }
    }
}

#[test]
fn vertex_index_file_and_other_limits_are_enforced() {
    let glb = static_square_glb();
    let bin_len = (glb.len() - glb_bin_start(&glb)) as u64;

    // 默认上限符合契约。
    let defaults = ModelLimits::default();
    assert_eq!(defaults.max_vertices, 200_000);
    assert_eq!(defaults.max_indices, 1_000_000);
    assert_eq!(defaults.max_file_bytes, 64 * 1024 * 1024);
    assert_eq!(ModelLimits::DEFAULT_MAX_VERTICES, 200_000);
    assert_eq!(ModelLimits::DEFAULT_MAX_INDICES, 1_000_000);

    // 顶点上限。
    let limits = ModelLimits {
        max_vertices: 3,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&glb, &limits) {
        Err(AssetError::ModelVertexLimit { count, max }) => {
            assert_eq!(count, 4);
            assert_eq!(max, 3);
        }
        other => panic!("expected ModelVertexLimit, got {other:?}"),
    }

    // 索引上限。
    let limits = ModelLimits {
        max_indices: 4,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&glb, &limits) {
        Err(AssetError::ModelIndexLimit { count, max }) => {
            assert_eq!(count, 6);
            assert_eq!(max, 4);
        }
        other => panic!("expected ModelIndexLimit, got {other:?}"),
    }

    // 文件大小上限。
    let limits = ModelLimits {
        max_file_bytes: 16,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&glb, &limits) {
        Err(AssetError::FileTooLarge { bytes, max }) => {
            assert_eq!(bytes, glb.len() as u64);
            assert_eq!(max, 16);
        }
        other => panic!("expected FileTooLarge, got {other:?}"),
    }

    // 缓冲总字节上限。
    let limits = ModelLimits {
        max_buffer_bytes: 4,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&glb, &limits) {
        Err(AssetError::ModelLimit {
            what: "buffer_bytes",
            count,
            max,
        }) => {
            assert_eq!(max, 4);
            assert!(count >= bin_len);
        }
        other => panic!("expected ModelLimit(buffer_bytes), got {other:?}"),
    }

    // 合并后顶点数超限：两个三角形 primitive 各 3 顶点，上限 5。
    let mut b = GltfBuilder::new();
    let pos_a = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let pos_b = b.add_positions(&[[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0]]);
    b.push(
        "meshes",
        json!({ "primitives": [
            { "attributes": { "POSITION": pos_a } },
            { "attributes": { "POSITION": pos_b } },
        ] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let merged = b.finish();
    let limits = ModelLimits {
        max_vertices: 5,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&merged, &limits) {
        Err(AssetError::ModelVertexLimit { count, max }) => {
            assert_eq!(count, 6);
            assert_eq!(max, 5);
        }
        other => panic!("expected merged ModelVertexLimit, got {other:?}"),
    }

    // 节点数上限。
    let limits = ModelLimits {
        max_nodes: 0,
        ..ModelLimits::default()
    };
    match ModelAsset::from_glb_with_limits(&glb, &limits) {
        Err(AssetError::ModelLimit {
            what: "nodes",
            count,
            max,
        }) => {
            assert_eq!(count, 1);
            assert_eq!(max, 0);
        }
        other => panic!("expected ModelLimit(nodes), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 节点层级与不支持内容
// ---------------------------------------------------------------------------

#[test]
fn node_hierarchy_errors_are_rejected() {
    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "children": [1] }, { "children": [0] }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "children": [0] }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "children": [1, 2] }, { "children": [2] }, { "mesh": 0 }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "children": [9] }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["scenes"] = json!([{ "nodes": [9] }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "mesh": 5 }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "mesh": 0, "skin": 3 }]);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["nodes"] = json!([{ "mesh": 0, "matrix": [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0], "translation": [1.0, 2.0, 3.0] }]);
    assert_gltf_error(&b.finish());
}

#[test]
fn unsupported_and_malformed_documents_are_rejected() {
    // 必需扩展。
    let mut b = static_square_builder();
    b.json["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for extension, got {other:?}"),
    }

    // 版本非 2.x / minVersion 过高。
    let mut b = static_square_builder();
    b.json["asset"]["version"] = json!("1.0");
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for version 1.0, got {other:?}"),
    }
    let mut b = static_square_builder();
    b.json["asset"]["minVersion"] = json!("2.1");
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for minVersion 2.1, got {other:?}"),
    }

    // 无三角网格：仅有节点 / 仅点图元 / 空索引。
    let mut b = static_square_builder();
    b.json["nodes"] = json!([]);
    b.json["scenes"] = json!([]);
    b.json.as_object_mut().expect("object").remove("scene");
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for no mesh, got {other:?}"),
    }

    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0]]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos }, "mode": 0 }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for points-only, got {other:?}"),
    }

    let empty_indices = triangle_with_indices_builder(&[]).finish();
    match ModelAsset::from_glb(&empty_indices) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for empty indices, got {other:?}"),
    }

    // 三角图元缺少 POSITION。
    let mut b = GltfBuilder::new();
    let norm = b.add_vec3_f32(&[Z; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "NORMAL": norm } }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    assert_gltf_error(&b.finish());

    // 非法 primitive mode（未知枚举值）。
    let mut b = static_square_builder();
    b.json["meshes"][0]["primitives"][0]["mode"] = json!(99);
    assert_gltf_error(&b.finish());

    // 稀疏访问器。
    let mut b = static_square_builder();
    b.json["accessors"][0]["sparse"] = json!({
        "count": 1,
        "indices": { "bufferView": 0, "componentType": 5123 },
        "values": { "bufferView": 0 },
    });
    match ModelAsset::from_glb(&b.finish()) {
        Err(AssetError::UnsupportedModel(_)) => {}
        other => panic!("expected UnsupportedModel for sparse, got {other:?}"),
    }

    // 访问器越界（count 大于视图容量）。
    let mut b = static_square_builder();
    b.json["accessors"][0]["count"] = json!(100);
    assert_gltf_error(&b.finish());

    // bufferView 超出 buffer 范围。
    let mut b = static_square_builder();
    b.json["bufferViews"][0]["byteLength"] = json!(1_000_000);
    assert_gltf_error(&b.finish());

    // 访问器 / 视图索引越界。
    let mut b = static_square_builder();
    b.json["accessors"][0]["bufferView"] = json!(99);
    assert_gltf_error(&b.finish());

    let mut b = static_square_builder();
    b.json["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(99);
    assert_gltf_error(&b.finish());

    // 非 normalized 的整数 UV。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let mut uv_bytes = Vec::new();
    for value in [0u16, 0, 65535, 0, 0, 65535] {
        uv_bytes.extend_from_slice(&value.to_le_bytes());
    }
    let uv = b.add_accessor(&uv_bytes, U16, "VEC2", 3, false);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos, "TEXCOORD_0": uv } }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    assert_gltf_error(&b.finish());

    // 顶点属性组件类型错误（POSITION 为 u16）。
    let mut b = GltfBuilder::new();
    let mut raw = Vec::new();
    for value in [0u16; 9] {
        raw.extend_from_slice(&value.to_le_bytes());
    }
    let pos = b.add_accessor(&raw, U16, "VEC3", 3, false);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos } }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    assert_gltf_error(&b.finish());

    // 访问器组件类型为 FLOAT 但缓冲区数据含 NaN（已由前面 NaN 测试覆盖），
    // 这里确认非 float 索引数组被拒绝。
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[[0.0, 0.0, 40.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let norm = b.add_vec3_f32(&[Z; 3]);
    let uv = b.add_vec2_f32(&[[0.0, 0.0]; 3]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos, "NORMAL": norm, "TEXCOORD_0": uv } }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let ok = ModelAsset::from_glb(&b.finish()).expect("valid non-indexed attributes");
    assert_eq!(ok.vertices().len(), 3);
}

#[test]
fn tangents_are_generated_from_positions_uv_and_are_orthonormal() {
    let model = ModelAsset::from_glb(&static_square_glb()).expect("static square");
    let tangents = model.tangents();
    assert_eq!(tangents.len(), model.vertices().len());
    // Square lies in z = 0, +Z normal, U along +X: generated tangent must be +X
    // with positive handedness (bitangent +Y).
    for (tangent, vertex) in tangents.iter().zip(model.vertices()) {
        close(tangent[0], 1.0, 1e-4);
        close(tangent[1], 0.0, 1e-4);
        close(tangent[2], 0.0, 1e-4);
        assert_eq!(tangent[3], 1.0);
        let dot = tangent[0] * vertex.normal[0]
            + tangent[1] * vertex.normal[1]
            + tangent[2] * vertex.normal[2];
        assert!(dot.abs() < 1e-4, "tangent not orthogonal to normal: {dot}");
    }

    // Missing UVs produce a deterministic unit tangent orthogonal to the normal.
    let model = ModelAsset::from_glb(&triangle_builder().finish()).expect("triangle");
    assert_eq!(model.tangents().len(), 3);
    for (tangent, vertex) in model.tangents().iter().zip(model.vertices()) {
        let length =
            (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2]).sqrt();
        close(length, 1.0, 1e-4);
        let dot = tangent[0] * vertex.normal[0]
            + tangent[1] * vertex.normal[1]
            + tangent[2] * vertex.normal[2];
        assert!(dot.abs() < 1e-4, "degenerate tangent not orthogonal: {dot}");
        assert!(tangent[3] == 1.0 || tangent[3] == -1.0);
    }
}

#[test]
fn explicit_gltf_tangents_are_parsed_orthogonalized_and_baked() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&square_positions());
    let norm = b.add_vec3_f32(&square_normals());
    let uv = b.add_vec2_f32(&square_uvs());
    // Deliberately not orthogonal to +Z and handedness -1 on every vertex.
    let tan = b.add_vec4_f32(&[[1.0, 0.0, 1.0, -1.0]; 4]);
    let idx = b.add_indices_u16(&square_indices());
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "NORMAL": norm, "TEXCOORD_0": uv, "TANGENT": tan
            },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0, "rotation": [0.0, 0.0, 0.0, 1.0] }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("explicit tangents");
    for (tangent, vertex) in model.tangents().iter().zip(model.vertices()) {
        // (1, 0, 1) projected onto the plane orthogonal to (0, 0, 1) is +X.
        close(tangent[0], 1.0, 1e-4);
        close(tangent[1], 0.0, 1e-4);
        close(tangent[2], 0.0, 1e-4);
        assert_eq!(tangent[3], -1.0);
        let dot = tangent[0] * vertex.normal[0]
            + tangent[1] * vertex.normal[1]
            + tangent[2] * vertex.normal[2];
        assert!(dot.abs() < 1e-4, "tangent not orthogonal: {dot}");
    }

    // A zero TANGENT falls back to generated tangents instead of failing.
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&square_positions());
    let norm = b.add_vec3_f32(&square_normals());
    let uv = b.add_vec2_f32(&square_uvs());
    let tan = b.add_vec4_f32(&[[0.0, 0.0, 0.0, 1.0]; 4]);
    let idx = b.add_indices_u16(&square_indices());
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": {
                "POSITION": pos, "NORMAL": norm, "TEXCOORD_0": uv, "TANGENT": tan
            },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let model = ModelAsset::from_glb(&b.finish()).expect("zero tangents fall back");
    for tangent in model.tangents() {
        close(tangent[0], 1.0, 1e-4);
        assert_eq!(tangent[3], 1.0);
    }
}

#[test]
fn malformed_tangent_accessor_is_rejected() {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&square_positions());
    let tan = b.add_vec3_f32(&[[1.0, 0.0, 0.0]; 4]);
    let idx = b.add_indices_u16(&square_indices());
    b.push(
        "meshes",
        json!({ "primitives": [{
            "attributes": { "POSITION": pos, "TANGENT": tan },
            "indices": idx,
        }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    let error = ModelAsset::from_glb(&b.finish()).expect_err("VEC3 tangent rejected");
    assert!(matches!(error, AssetError::GltfFormat(_)), "{error:?}");
}
