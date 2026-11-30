//! 固定步长节拍器（SPEC-PHYSICS 批次 1，R1 时间统一）：把「每渲染帧 tick
//! 一次」改成「按真实时间积累、按 1/30 固定步消耗」。纯逻辑无时钟依赖，
//! core 单测可断言节拍律；app 内嵌泵与任何未来的真实传输泵共用。

/// 权威 tick 名义频率（Hz）。协议与 server pump 的 1/30 步长同源——改这里
/// 必须同步 PROTOCOL 文档与所有 `1.0/30.0` 字面量（grep 审核项）。
pub const TICK_RATE_HZ: f32 = 30.0;
/// 固定步长（秒）：sim 积分与节拍器共用同一常数
pub const TICK_DT: f32 = 1.0 / TICK_RATE_HZ;

/// 累积器节拍器：`advance(dt)` 吸收真实流逝时间，返回本帧应执行的 tick 数。
/// 单帧补帧上限防死亡螺旋（长卡顿后一口气追 50 tick 会把物理世界快进）——
/// 超限部分直接丢弃（时间倒退一瞬好过世界暴走）。
#[derive(Debug, Clone)]
pub struct TickClock {
    accum: f32,
    max_catchup: u32,
}

impl Default for TickClock {
    fn default() -> Self {
        // 补帧上限 5：单帧 1/6 秒预算，远超正常波动，又封死卡顿快进
        Self::new(5)
    }
}

impl TickClock {
    pub fn new(max_catchup: u32) -> Self {
        Self {
            accum: 0.0,
            max_catchup: max_catchup.max(1),
        }
    }

    /// 吸收 dt 秒，返回应执行的 tick 数（≤ max_catchup）。
    /// dt 非有限/负值按 0 处理（时钟毛刺不推进世界）。
    pub fn advance(&mut self, dt: f32) -> u32 {
        if dt.is_finite() && dt > 0.0 {
            self.accum += dt;
        }
        let mut steps = 0u32;
        while self.accum >= TICK_DT && steps < self.max_catchup {
            self.accum -= TICK_DT;
            steps += 1;
        }
        if steps == self.max_catchup {
            // 触顶：丢弃剩余积压（保留 ≤1 步余量，下一帧继续按节拍走）
            self.accum = self.accum.min(TICK_DT);
        }
        steps
    }

    /// 当前积压的未消费时间（测试/诊断用）
    pub fn backlog(&self) -> f32 {
        self.accum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 节拍律：1 秒真实时间（任意帧切分）= 恰好 30 tick
    #[test]
    fn one_second_yields_thirty_ticks_regardless_of_frame_split() {
        for fps in [24.0, 30.0, 60.0, 144.0, 240.0] {
            let mut clock = TickClock::new(10);
            let frame = 1.0 / fps;
            let mut total = 0;
            for _ in 0..(fps as u32) {
                total += clock.advance(frame);
            }
            // 240fps 时 1/240s×240 帧的浮点累积误差 < 半步，容忍 ±1
            assert!(
                (total as i32 - 30).abs() <= 1,
                "fps={fps} 得到 {total} tick"
            );
        }
    }

    /// 死亡螺旋防线：5 秒卡顿一次推进，最多补 5 tick，积压被丢弃
    #[test]
    fn catchup_capped_and_backlog_discarded() {
        let mut clock = TickClock::default();
        let got = clock.advance(5.0);
        assert_eq!(got, 5, "单帧最多补 max_catchup 步");
        assert!(clock.backlog() <= TICK_DT, "积压封顶不滚雪球");
        // 卡顿后恢复正常节拍：积压已封顶，下一帧至多再走 1 步，不滚雪球
        assert!(clock.advance(1.0 / 60.0) <= 1);
    }

    /// 60fps 逐帧推进：约每两帧出一 tick，1 秒总数 30（±1 浮点容差）
    #[test]
    fn sub_step_frames_accumulate() {
        let mut clock = TickClock::default();
        let frame = 1.0 / 60.0;
        let mut total = 0;
        for _ in 0..60 {
            total += clock.advance(frame);
        }
        assert!((total as i32 - 30).abs() <= 1);
    }

    /// 非有限/负 dt 不推进（时钟毛刺免疫）
    #[test]
    fn pathological_dt_is_ignored() {
        let mut clock = TickClock::default();
        assert_eq!(clock.advance(f32::NAN), 0);
        assert_eq!(clock.advance(-1.0), 0);
        assert_eq!(clock.advance(f32::INFINITY), 0);
        assert_eq!(clock.backlog(), 0.0);
    }
}
