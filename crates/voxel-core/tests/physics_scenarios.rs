//! 场景化物理测试套件（SPEC-PHYSICS 批次 0）：按「现状行为锁」写断言，
//! 修复批次逐个改写为目标断言——每一步都有回归网。纯 core sim，无 avian。

use voxel_core::physics::VehicleSim;
use voxel_core::tick::TICK_DT;

fn vehicle_at(x: f32, z: f32) -> VehicleSim {
    VehicleSim::new(1, [x, 0.65, z], 0.0, 100.0, 4, 0.65)
}

fn run(sim: &mut VehicleSim, ticks: usize, input: (f32, f32, bool)) {
    for _ in 0..ticks {
        sim.step(TICK_DT, input, 0.0);
    }
}

/// 平地往返漂移上限（P1 判据的平地基准）：W 2s + S 2s。倒车油门先抵消
/// 前冲（0.42s）再反向加速，同长往返天然不对称——sim 现状漂移 ~2.15m，
/// 远在 8m 纠偏阈内；此锁防的是"位移爆炸级"回归（爬崖/瞬移在平地的影子）。
#[test]
fn flat_roundtrip_drift_stays_bounded() {
    let mut sim = vehicle_at(0.0, 0.0);
    run(&mut sim, 60, (1.0, 0.0, false));
    run(&mut sim, 60, (-1.0, 0.0, false));
    let drift = sim.position[0].hypot(sim.position[2]);
    assert!(
        drift < 3.0,
        "平地往返漂移 {drift:.3}m 超上限（P1 平地基准）"
    );
}

/// 刹车收敛：2s 满油后手刹，2 秒内停稳且滑行距离有界。
#[test]
fn brake_stops_within_envelope() {
    let mut sim = vehicle_at(0.0, 0.0);
    run(&mut sim, 60, (1.0, 0.0, false));
    let v_before = sim.velocity[0].hypot(sim.velocity[2]);
    let x_before = sim.position[0];
    run(&mut sim, 60, (0.0, 0.0, true));
    let v_after = sim.velocity[0].hypot(sim.velocity[2]);
    let dist = sim.position[0] - x_before;
    assert!(v_after < 0.01, "手刹 2s 后未停稳: {v_after:.3} m/s");
    // 理论刹车距离 ≈ v²/(2×6)，留一倍余量
    assert!(
        dist < v_before * v_before / 6.0 + 0.5,
        "刹车滑行 {dist:.2}m 超包络（v={v_before:.2}）"
    );
}

/// 落地不反弹：5m 抛落后触地即钳制，垂直速度不再为负。
#[test]
fn ground_clamp_never_bounces() {
    let mut sim = vehicle_at(0.0, 0.0);
    sim.position[1] = 5.65;
    let mut bounced = false;
    for _ in 0..300 {
        sim.step(TICK_DT, (0.0, 0.0, false), 0.0);
        let grounded = (sim.position[1] - 0.65).abs() < 1e-3;
        if grounded && sim.velocity[1] < -1e-4 {
            bounced = true;
        }
    }
    assert!(!bounced, "触地后出现向下速度（反弹/穿透）");
    assert!((sim.position[1] - 0.65).abs() < 1e-3, "未稳定贴地");
}

/// 转向包络：yaw_rate 速度比例（speed_factor = fwd/2 钳 ±1，>2m/s 饱和）、
/// 有上限；无输入硬归零。
#[test]
fn steering_is_speed_proportional_and_bounded() {
    let mut slow = vehicle_at(0.0, 0.0);
    let mut fast = vehicle_at(0.0, 0.0);
    // 速度差要落在 speed_factor 非饱和区（<2 m/s）才能验证"比例"：
    // 6 tick ≈ 1.77 m/s（factor 0.88）vs 12 tick ≈ 3.53 m/s（factor 1.0 饱和）
    run(&mut slow, 6, (1.0, 0.0, false));
    run(&mut fast, 12, (1.0, 0.0, false));
    run(&mut slow, 10, (0.0, 1.0, false));
    run(&mut fast, 10, (0.0, 1.0, false));
    assert!(
        fast.yaw_rate.abs() > slow.yaw_rate.abs(),
        "同转向输入下高速应转更快: fast={} slow={}",
        fast.yaw_rate,
        slow.yaw_rate
    );
    assert!(fast.yaw_rate.abs() <= 2.0 + 1e-3, "yaw_rate 超 TURN_RATE");
    // sim 侧松开转向 = 目标率硬零 + 指数收敛（blend 8/s）；1s 后应已贴零
    run(&mut fast, 30, (0.0, 0.0, false));
    assert!(
        fast.yaw_rate.abs() < 0.01,
        "松开转向 1s 未收敛: {}",
        fast.yaw_rate
    );
}

/// 分歧判定阈值表（纠偏网灵敏度契约）：水平 8m / 垂直 5m / 朝向 90°。
#[test]
fn divergence_thresholds_match_protocol() {
    let sim = vehicle_at(0.0, 0.0);
    // 水平
    assert!(!sim.diverges([7.9, 0.65, 0.0], 0.0));
    assert!(sim.diverges([8.1, 0.65, 0.0], 0.0));
    // 垂直
    assert!(!sim.diverges([0.0, 5.55, 0.0], 0.0));
    assert!(sim.diverges([0.0, 5.75, 0.0], 0.0));
    // 朝向（85° 容忍 / 95° 必判）
    let yaw85 = 85.0f32.to_radians();
    let yaw95 = 95.0f32.to_radians();
    assert!(!sim.diverges([0.0, 0.65, 0.0], yaw85));
    assert!(sim.diverges([0.0, 0.65, 0.0], yaw95));
}

/// 滑行衰减：松油门后速度单调不增（阻力恒在）。
#[test]
fn coast_decays_monotonically() {
    let mut sim = vehicle_at(0.0, 0.0);
    run(&mut sim, 60, (1.0, 0.0, false));
    let mut prev = sim.velocity[0].hypot(sim.velocity[2]);
    for _ in 0..120 {
        sim.step(TICK_DT, (0.0, 0.0, false), 0.0);
        let now = sim.velocity[0].hypot(sim.velocity[2]);
        assert!(now <= prev + 1e-6, "滑行中速度回升 {prev:.3} → {now:.3}");
        prev = now;
    }
    // 滑行阻力 0.4 m/s²：从 ~3.7 上限滑 4s ≈ 剩 2.1 m/s（正确物理，非失效）
    assert!(prev < 2.3, "4 秒滑行仍保持 {prev:.2} m/s？阻力失效");
}
