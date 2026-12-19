//! 示例资产 `fixtures/crystal_sentinel.glb`：可复现性 + 解析 + 动画位移/循环/法线测试。

mod support;

use std::path::{Path, PathBuf};

use lssmj_assets::{ModelAsset, ModelVertex};

const FIXTURE_BYTES: &[u8] = include_bytes!("../fixtures/crystal_sentinel.glb");

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("crystal_sentinel.glb")
}

fn position_distance(a: &ModelVertex, b: &ModelVertex) -> f32 {
    let d = [
        a.position[0] - b.position[0],
        a.position[1] - b.position[1],
        a.position[2] - b.position[2],
    ];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

fn normal_length(vertex: &ModelVertex) -> f32 {
    let n = vertex.normal;
    (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
}

fn max_displacement(a: &[ModelVertex], b: &[ModelVertex]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(left, right)| position_distance(left, right))
        .fold(0.0f32, f32::max)
}

#[test]
fn fixture_matches_generator() {
    let generated = support::crystal::crystal_sentinel_glb();
    let path = fixture_path();
    if std::env::var_os("LSSMJ_WRITE_FIXTURE").is_some() {
        std::fs::create_dir_all(path.parent().expect("fixtures dir")).expect("create dir");
        std::fs::write(&path, &generated).expect("write fixture");
    }
    let stored =
        std::fs::read(&path).expect("fixture exists; run with LSSMJ_WRITE_FIXTURE=1 to regenerate");
    assert_eq!(
        stored, generated,
        "fixture out of date: regenerate with LSSMJ_WRITE_FIXTURE=1"
    );
    assert_eq!(FIXTURE_BYTES, generated.as_slice());
}

#[test]
fn fixture_parses_with_expected_shape_and_bounds() {
    let model = ModelAsset::from_glb(FIXTURE_BYTES).expect("fixture parses");
    assert_eq!(model.vertices().len(), 6);
    assert_eq!(model.indices().len(), 24);
    assert_eq!(model.indices().len() % 3, 0);
    assert!(model.is_skinned());
    assert_eq!(model.clip_count(), 1);
    assert_eq!(model.clips().len(), 1);
    assert_eq!(model.clips()[0].name, "SentinelSway");
    assert!((model.animation_seconds() - 2.0).abs() < 1e-6);
    assert!(model.clips()[0].keyframe_count() >= 15);

    let bounds = model.bounds;
    assert_eq!(bounds, model.bounds());
    assert!(
        (bounds.min[1] + 0.3).abs() < 1e-6,
        "min y {}",
        bounds.min[1]
    );
    assert!(
        (bounds.max[1] - 0.3).abs() < 1e-6,
        "max y {}",
        bounds.max[1]
    );
    assert!(((bounds.max[1] - bounds.min[1]) - 0.6).abs() < 1e-5);
    for axis in 0..3 {
        assert!(bounds.center()[axis].abs() < 1e-6, "center on origin");
    }
    assert!((bounds.max[0] - 0.16).abs() < 1e-6);
    assert!((bounds.max[2] - 0.16).abs() < 1e-6);
    assert!((bounds.min[0] + 0.16).abs() < 1e-6);
    assert!((bounds.size()[1] - 0.6).abs() < 1e-5);

    // 所有顶点权重归一化、关节槽位在 3 个关节内。
    for vertex in model.vertices() {
        let sum: f32 = vertex.weights.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5, "weight sum {sum}");
        assert!(vertex.joints.iter().all(|&joint| joint < 3));
        assert!((normal_length(vertex) - 1.0).abs() < 1e-5);
    }

    // Debug 输出有界且不倾倒顶点数据。
    let debug = format!("{model:?}");
    assert!(debug.contains("vertices: 6"));
    assert!(debug.contains("skinned: true"));
    assert!(debug.len() < 512, "debug too long: {} bytes", debug.len());
}

#[test]
fn fixture_t0_is_rest_pose_and_later_times_move_vertices() {
    let model = ModelAsset::from_glb(FIXTURE_BYTES).expect("fixture parses");
    let rest = model.vertices();
    let t0 = model.evaluate(0.0);
    assert_eq!(t0.len(), rest.len());
    for (evaluated, base) in t0.iter().zip(rest) {
        assert!(
            position_distance(evaluated, base) < 1e-5,
            "t=0 should reproduce bind pose: {:?} vs {:?}",
            evaluated.position,
            base.position
        );
        for axis in 0..3 {
            assert!((evaluated.normal[axis] - base.normal[axis]).abs() < 1e-4);
        }
    }

    let t_quarter = model.evaluate(0.25);
    let t_half = model.evaluate(0.5);
    let t_three_quarter = model.evaluate(1.5);
    let displacement_half = max_displacement(&t0, &t_half);
    assert!(
        displacement_half > 0.05,
        "crystal should visibly move at t=0.5s, max displacement {displacement_half}"
    );
    assert!(max_displacement(&t0, &t_quarter) > 0.02);
    assert!(max_displacement(&t_half, &t_three_quarter) > 0.02);
    assert!(max_displacement(&t_half, &t_quarter) > 0.01);

    // 顶部（索引 0，Tip 权重 75%）位移远大于底部（索引 5，Base 权重 100%，
    // 仅受 Armature 轻摆影响）。
    let top_displacement = position_distance(&t_half[0], &t0[0]);
    let bottom_displacement = position_distance(&t_half[5], &t0[5]);
    assert!(
        top_displacement > bottom_displacement * 3.0,
        "top {top_displacement} vs bottom {bottom_displacement}"
    );
    assert!(
        bottom_displacement > 0.005,
        "armature sway moves even the base"
    );

    // 所有时刻法线保持单位长度。
    for time in [0.0, 0.13, 0.25, 0.5, 0.77, 1.0, 1.33, 1.75, 1.99] {
        let posed = model.evaluate(time);
        assert_eq!(posed.len(), 6);
        for vertex in &posed {
            assert!(
                (normal_length(vertex) - 1.0).abs() < 1e-4,
                "normal length at t={time}: {}",
                normal_length(vertex)
            );
            assert!(vertex.position.iter().all(|value| value.is_finite()));
            let sum: f32 = vertex.weights.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5);
        }
    }
}

#[test]
fn fixture_animation_loops_with_two_second_duration() {
    let model = ModelAsset::from_glb(FIXTURE_BYTES).expect("fixture parses");
    for time in [0.0, 0.1, 0.25, 0.5, 0.9, 1.37, 1.8] {
        let base = model.evaluate(time);
        for shifted in [
            time + model.animation_seconds(),
            time - model.animation_seconds(),
            time + 2.0 * model.animation_seconds(),
        ] {
            let other = model.evaluate(shifted);
            for (left, right) in base.iter().zip(&other) {
                assert!(
                    position_distance(left, right) < 1e-4,
                    "loop mismatch t={time} vs t={shifted}: {:?} vs {:?}",
                    left.position,
                    right.position
                );
                for axis in 0..3 {
                    assert!((left.normal[axis] - right.normal[axis]).abs() < 1e-4);
                }
            }
        }
    }
    let start = model.evaluate(0.0);
    let end = model.evaluate(2.0);
    for (left, right) in start.iter().zip(&end) {
        assert!(position_distance(left, right) < 1e-5);
    }
    // 非有限时间回退静止姿态。
    let rest = model.evaluate(f32::NAN);
    for (evaluated, base) in rest.iter().zip(model.vertices()) {
        assert!(position_distance(evaluated, base) < 1e-5);
    }
}
