//! 确定性金样基线（SPEC-PHYSICS 批次 0）：固定输入脚本跑参考真值 sim，
//! 逐 tick 状态哈希必须与落档基线一致——任何物理改动的行为漂移在这里
//! 显式现形。**重录基线 = 行为变化，必须在提交说明里写明原因**（流程门禁）。
//!
//! 场景设计（平地，ground=0）：前进 3s → 左转 1.5s → 回正前进 1.5s →
//! 刹车 2.5s → 滑行 2s → 倒车 4s → 松开滑行 3s。覆盖推进/包络钳制/转向
//! 混合/刹车/滑行死区/倒车全路径。

use voxel_core::physics::VehicleSim;
use voxel_core::tick::TICK_DT;

/// 基线哈希（FNV-1a 64）：逐 tick 追加 pos/vel/yaw/yaw_rate 的 f32 位模式。
/// 2026-09-06 初录 = 物理插件 v1 动工前行为（批次 1 时间统一不动 step 公式，
/// 基线应保持不变；批次 3 坡度限值在平地斜率为 0 亦不变——是回归网不是枷锁）。
const BASELINE: u64 = 0x78c7_c4d9_dd37_a926;

const TICKS: usize = 525;

fn script(tick: usize) -> (f32, f32, bool) {
    match tick {
        0..=89 => (1.0, 0.0, false),     // 前进 3s
        90..=134 => (1.0, 1.0, false),   // 左转 1.5s
        135..=179 => (1.0, 0.0, false),  // 回正 1.5s
        180..=254 => (0.0, 0.0, true),   // 手刹 2.5s
        255..=314 => (0.0, 0.0, false),  // 滑行 2s
        315..=434 => (-1.0, 0.0, false), // 倒车 4s
        _ => (0.0, 0.0, false),          // 滑行 3s
    }
}

fn hash_sim(sim: &VehicleSim, h: &mut u64) {
    let feed = |v: f32, h: &mut u64| {
        for b in v.to_bits().to_le_bytes() {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x100_0000_01B3);
        }
    };
    feed(sim.position[0], h);
    feed(sim.position[1], h);
    feed(sim.position[2], h);
    feed(sim.velocity[0], h);
    feed(sim.velocity[1], h);
    feed(sim.velocity[2], h);
    feed(sim.yaw, h);
    feed(sim.yaw_rate, h);
}

#[test]
fn fixed_input_script_matches_golden_baseline() {
    let mut sim = VehicleSim::new(1, [0.0, 0.65, 0.0], 0.0, 100.0, 4, 0.65);
    let mut h: u64 = 0x_CBF2_9CE4_8422_2325;
    for t in 0..TICKS {
        sim.step(TICK_DT, script(t), 0.0);
        hash_sim(&sim, &mut h);
    }
    assert_eq!(
        h, BASELINE,
        "sim 行为漂移：如属有意变更，重录基线并在提交说明写明物理行为差异"
    );
    // 场景收尾合理性（哈希之外的语义锚）：停在地面、速度归零域
    assert!(
        (sim.position[1] - 0.65).abs() < 1e-4,
        "终态应贴地: y={}",
        sim.position[1]
    );
    assert!(
        sim.velocity[0].hypot(sim.velocity[2]) < 3.7 + 1e-3,
        "终态速度超轮数包络: {:?}",
        sim.velocity
    );
}
