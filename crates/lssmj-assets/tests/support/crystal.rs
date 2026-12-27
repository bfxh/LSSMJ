//! 示例资产 `fixtures/crystal_sentinel.glb` 的可复现生成器。
//!
//! 资产规格：
//! - 低多边形水晶：八面体 6 顶点 / 8 三角形，高 0.6 m（y ∈ [-0.3, +0.3]），中心在原点；
//! - 3 骨链蒙皮：Base（y=-0.3）→ Mid（y=0）→ Tip（y=+0.3），权重沿 y 轴渐变
//!   （底部 100% Base；腰环 Base/Mid 各 50%；顶部 Mid 25% / Tip 75%）；
//! - 动画 `SentinelSway`，时长 2.0 s 循环：Armature 摆动 ±4°、Mid 摆动 ±16°、
//!   Tip 摆动 ±20° 并绕 Y 轴整圈旋转 360°（相对于关节局部空间）。
#![allow(dead_code)]

use serde_json::json;

use super::glb::GltfBuilder;

/// 水晶总高（米）。
pub const CRYSTAL_HEIGHT_M: f32 = 0.6;
/// 动画时长（秒）。
pub const CRYSTAL_ANIMATION_SECONDS: f32 = 2.0;

fn quat_z(angle: f32) -> [f32; 4] {
    let half = angle * 0.5;
    [0.0, 0.0, half.sin(), half.cos()]
}

fn quat_y(angle: f32) -> [f32; 4] {
    let half = angle * 0.5;
    [0.0, half.sin(), 0.0, half.cos()]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn translation_matrix(x: f32, y: f32, z: f32) -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        x, y, z, 1.0,
    ]
}

/// 生成 `crystal_sentinel.glb` 的完整字节。
pub fn crystal_sentinel_glb() -> Vec<u8> {
    let mut builder = GltfBuilder::new();

    // --- 几何：八面体水晶（6 顶点 / 8 三角），y 向总高 0.6 m、中心原点。
    let half_height = 0.3f32;
    let radius = 0.16f32;
    let positions: [[f32; 3]; 6] = [
        [0.0, half_height, 0.0],  // 0: 顶部尖端
        [radius, 0.0, 0.0],       // 1: 腰环 +X
        [0.0, 0.0, radius],       // 2: 腰环 +Z
        [-radius, 0.0, 0.0],      // 3: 腰环 -X
        [0.0, 0.0, -radius],      // 4: 腰环 -Z
        [0.0, -half_height, 0.0], // 5: 底部尖端
    ];
    // 平滑法线：八面体对称，面积加权平滑法线恰好等于归一化位置方向。
    let normals: Vec<[f32; 3]> = positions
        .iter()
        .map(|position| {
            let length =
                (position[0] * position[0] + position[1] * position[1] + position[2] * position[2])
                    .sqrt();
            [
                position[0] / length,
                position[1] / length,
                position[2] / length,
            ]
        })
        .collect();
    let uvs: [[f32; 2]; 6] = [
        [0.5, 1.0],  // 顶部
        [0.0, 0.5],  // +X
        [0.25, 0.5], // +Z
        [0.5, 0.5],  // -X
        [0.75, 0.5], // -Z
        [0.5, 0.0],  // 底部
    ];
    // 逆时针外向绕序（右手系，CCW 正面）。
    let indices: [u16; 24] = [
        0, 2, 1, // 顶部 +X/+Z 面
        0, 3, 2, // 顶部 -X/+Z 面
        0, 4, 3, // 顶部 -X/-Z 面
        0, 1, 4, // 顶部 +X/-Z 面
        5, 1, 2, // 底部 +X/+Z 面
        5, 2, 3, // 底部 -X/+Z 面
        5, 3, 4, // 底部 -X/-Z 面
        5, 4, 1, // 底部 +X/-Z 面
    ];

    // --- 蒙皮：3 骨链 Base(y=-0.3) → Mid(y=0) → Tip(y=+0.3)，权重沿 y 渐变。
    // 顶点顺序：0 顶部、1..4 腰环、5 底部。
    let joints: [[u8; 4]; 6] = [
        [1, 2, 0, 0], // 顶部：Mid 25% + Tip 75%
        [0, 1, 0, 0], // 腰环：Base 50% + Mid 50%
        [0, 1, 0, 0],
        [0, 1, 0, 0],
        [0, 1, 0, 0],
        [0, 0, 0, 0], // 底部：Base 100%
    ];
    let weights: [[f32; 4]; 6] = [
        [0.25, 0.75, 0.0, 0.0], // 顶部：Mid 25% + Tip 75%
        [0.5, 0.5, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ];
    // 静止姿态关节全局变换：Base=(0,-0.3,0), Mid=(0,0,0), Tip=(0,0.3,0)；
    // 逆绑定矩阵为其逆。
    let inverse_bind: [[f32; 16]; 3] = [
        translation_matrix(0.0, 0.3, 0.0),
        translation_matrix(0.0, 0.0, 0.0),
        translation_matrix(0.0, -0.3, 0.0),
    ];

    // --- 动画：2 秒循环摆动/旋转。
    let armature_times: [f32; 5] = [0.0, 0.5, 1.0, 1.5, 2.0];
    let armature_quats: Vec<[f32; 4]> = armature_times
        .iter()
        .map(|&time| {
            let angle = 4.0f32.to_radians() * (std::f32::consts::PI * time).sin();
            quat_z(angle)
        })
        .collect();
    let mid_quats: Vec<[f32; 4]> = armature_times
        .iter()
        .map(|&time| {
            let angle = 16.0f32.to_radians() * (std::f32::consts::PI * time).sin();
            quat_z(angle)
        })
        .collect();
    let tip_times: Vec<f32> = (0..9).map(|index| index as f32 * 0.25).collect();
    let tip_quats: Vec<[f32; 4]> = tip_times
        .iter()
        .map(|&time| {
            let sway = 20.0f32.to_radians() * (std::f32::consts::PI * time).sin();
            let twist = std::f32::consts::TAU * time / CRYSTAL_ANIMATION_SECONDS;
            quat_mul(quat_z(sway), quat_y(twist))
        })
        .collect();

    // --- 写入二进制并建立访问器。
    let position_accessor = builder.add_positions(&positions);
    let normal_accessor = builder.add_vec3_f32(&normals);
    let uv_accessor = builder.add_vec2_f32(&uvs);
    let joints_accessor = builder.add_vec4_u8(&joints);
    let weights_accessor = builder.add_vec4_f32(&weights);
    let index_accessor = builder.add_indices_u16(&indices);
    let inverse_bind_accessor = builder.add_mat4_f32(&inverse_bind);
    let armature_input = builder.add_scalar_f32(&armature_times);
    let armature_output = builder.add_vec4_f32(&armature_quats);
    let mid_input = builder.add_scalar_f32(&armature_times);
    let mid_output = builder.add_vec4_f32(&mid_quats);
    let tip_input = builder.add_scalar_f32(&tip_times);
    let tip_output = builder.add_vec4_f32(&tip_quats);

    // --- 节点 / 场景。
    // 0 CrystalSentinel(root) -> [1 CrystalMesh, 2 Armature -> 3 Base -> 4 Mid -> 5 Tip]
    let root = builder.push(
        "nodes",
        json!({ "name": "CrystalSentinel", "children": [1, 2] }),
    );
    let mesh_node = builder.push(
        "nodes",
        json!({ "name": "CrystalMesh", "mesh": 0, "skin": 0 }),
    );
    let armature_node = builder.push("nodes", json!({ "name": "Armature", "children": [3] }));
    let base_joint = builder.push(
        "nodes",
        json!({
            "name": "Base",
            "translation": [0.0, -0.3, 0.0],
            "children": [4],
        }),
    );
    let mid_joint = builder.push(
        "nodes",
        json!({
            "name": "Mid",
            "translation": [0.0, 0.3, 0.0],
            "children": [5],
        }),
    );
    let tip_joint = builder.push(
        "nodes",
        json!({ "name": "Tip", "translation": [0.0, 0.3, 0.0] }),
    );
    assert_eq!(
        (
            root,
            mesh_node,
            armature_node,
            base_joint,
            mid_joint,
            tip_joint
        ),
        (0, 1, 2, 3, 4, 5)
    );

    let mesh = builder.push(
        "meshes",
        json!({
            "name": "CrystalSentinelMesh",
            "primitives": [{
                "attributes": {
                    "POSITION": position_accessor,
                    "NORMAL": normal_accessor,
                    "TEXCOORD_0": uv_accessor,
                    "JOINTS_0": joints_accessor,
                    "WEIGHTS_0": weights_accessor,
                },
                "indices": index_accessor,
                "mode": 4,
            }],
        }),
    );
    assert_eq!(mesh, 0);

    builder.push(
        "skins",
        json!({
            "name": "SentinelRig",
            "joints": [base_joint, mid_joint, tip_joint],
            "skeleton": armature_node,
            "inverseBindMatrices": inverse_bind_accessor,
        }),
    );
    builder.json["scenes"] = json!([{ "name": "CrystalSentinelScene", "nodes": [root] }]);
    builder.json["scene"] = json!(0);
    builder.push(
        "animations",
        json!({
            "name": "SentinelSway",
            "samplers": [
                { "input": armature_input, "output": armature_output, "interpolation": "LINEAR" },
                { "input": mid_input, "output": mid_output, "interpolation": "LINEAR" },
                { "input": tip_input, "output": tip_output, "interpolation": "LINEAR" },
            ],
            "channels": [
                { "sampler": 0, "target": { "node": armature_node, "path": "rotation" } },
                { "sampler": 1, "target": { "node": mid_joint, "path": "rotation" } },
                { "sampler": 2, "target": { "node": tip_joint, "path": "rotation" } },
            ],
        }),
    );

    builder.finish()
}
