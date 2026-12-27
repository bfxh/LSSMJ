//! Deterministic motion presets, spring integration and a small playback
//! engine shared by the studio exhibition hall, UI transitions and AI
//! timeline sampling.
//!
//! The model is intentionally CPU-only and deterministic: a spring is
//! integrated with fixed sub-steps (semi-implicit Euler), so replaying the
//! same `update(dt)` sequence produces bit-identical values. Curves are
//! closed-form easings. [`MotionEngine`] supports interruption/retargeting,
//! reversing, time scaling, pausing, looping, reduced-motion fallback and
//! timeline scrubbing through [`MotionEngine::sample`].

/// Fixed integration sub-step for spring motion (seconds).
pub const SPRING_SUBSTEP_S: f32 = 1.0 / 240.0;
const TAU: f32 = core::f32::consts::TAU;

/// Built-in motion presets: three timed easing curves and three springs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MotionPresetId {
    /// Fast 140 ms ease-out for small hover/press feedback.
    Quick,
    /// Balanced 240 ms ease-in-out for standard transitions.
    Standard,
    /// Emphasized 420 ms ease-out for entrances and larger surfaces.
    Emphasized,
    /// Snappy low-overshoot spring (~220 ms response).
    Snappy,
    /// Gentle near-critically-damped spring (~450 ms response).
    Gentle,
    /// Bouncy underdamped spring with visible overshoot (~550 ms response).
    Bouncy,
}

impl MotionPresetId {
    /// All presets in showcase order.
    pub const ALL: [MotionPresetId; 6] = [
        Self::Quick,
        Self::Standard,
        Self::Emphasized,
        Self::Snappy,
        Self::Gentle,
        Self::Bouncy,
    ];

    /// Stable English label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Quick => "Quick",
            Self::Standard => "Standard",
            Self::Emphasized => "Emphasized",
            Self::Snappy => "Snappy",
            Self::Gentle => "Gentle",
            Self::Bouncy => "Bouncy",
        }
    }

    /// Whether the preset integrates a spring (otherwise a timed curve).
    pub fn is_spring(self) -> bool {
        matches!(self.mode(), MotionMode::Spring)
    }

    /// Integration model used by the preset.
    pub fn mode(self) -> MotionMode {
        match self.spec().mode {
            MotionMode::Curve(curve) => MotionMode::Curve(curve),
            MotionMode::Spring => MotionMode::Spring,
        }
    }

    /// Resolved preset parameters.
    pub fn spec(self) -> MotionSpec {
        match self {
            Self::Quick => MotionSpec {
                mode: MotionMode::Curve(MotionCurve::EaseOutCubic),
                duration_ms: 140.0,
                response_s: 0.14,
                damping_fraction: 0.85,
                initial_velocity: 0.0,
            },
            Self::Standard => MotionSpec {
                mode: MotionMode::Curve(MotionCurve::EaseInOutCubic),
                duration_ms: 240.0,
                response_s: 0.24,
                damping_fraction: 0.85,
                initial_velocity: 0.0,
            },
            Self::Emphasized => MotionSpec {
                mode: MotionMode::Curve(MotionCurve::EaseOutCubic),
                duration_ms: 420.0,
                response_s: 0.42,
                damping_fraction: 0.85,
                initial_velocity: 0.0,
            },
            Self::Snappy => MotionSpec {
                mode: MotionMode::Spring,
                duration_ms: 460.0,
                response_s: 0.22,
                damping_fraction: 0.72,
                initial_velocity: 0.0,
            },
            Self::Gentle => MotionSpec {
                mode: MotionMode::Spring,
                duration_ms: 760.0,
                response_s: 0.45,
                damping_fraction: 0.9,
                initial_velocity: 0.0,
            },
            Self::Bouncy => MotionSpec {
                mode: MotionMode::Spring,
                duration_ms: 900.0,
                response_s: 0.55,
                damping_fraction: 0.5,
                initial_velocity: 0.0,
            },
        }
    }

    /// Demo/transition duration in seconds for this preset.
    pub fn duration_s(self) -> f32 {
        self.spec().duration_ms / 1000.0
    }

    /// Default spring response in seconds (clamped non-negative).
    pub fn response_s(self) -> f32 {
        self.spec().response_s
    }

    /// Default spring damping fraction.
    pub fn damping_fraction(self) -> f32 {
        self.spec().damping_fraction
    }
}

/// Closed-form easing curves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MotionCurve {
    /// Decelerating cubic: `1 - (1 - p)^3`.
    EaseOutCubic,
    /// Symmetric cubic: slow-fast-slow.
    EaseInOutCubic,
}

/// Integration model of a preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MotionMode {
    /// Timed easing curve over `duration_ms`.
    Curve(MotionCurve),
    /// Damped spring integrated with fixed sub-steps.
    Spring,
}

/// Resolved parameters for a motion preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionSpec {
    /// Curve or spring.
    pub mode: MotionMode,
    /// Total demo/transition duration in milliseconds.
    pub duration_ms: f32,
    /// Spring natural response time in seconds (time to first settle).
    pub response_s: f32,
    /// Spring damping fraction (`1` = critically damped, `< 1` overshoots).
    pub damping_fraction: f32,
    /// Initial spring velocity in value units per second.
    pub initial_velocity: f32,
}

/// Evaluates an easing curve for normalized progress `p` in `0..=1`.
pub fn ease(curve: MotionCurve, progress: f32) -> f32 {
    let p = clamp_unit(progress);
    match curve {
        MotionCurve::EaseOutCubic => 1.0 - (1.0 - p).powi(3),
        MotionCurve::EaseInOutCubic => {
            if p < 0.5 {
                4.0 * p * p * p
            } else {
                1.0 - (-2.0 * p + 2.0).powi(3) * 0.5
            }
        }
    }
}

/// Mutable state of a single damped-spring channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringState {
    value: f32,
    velocity: f32,
    target: f32,
}

impl SpringState {
    /// Creates a spring at `value` targeting `target` with zero velocity.
    pub fn new(value: f32, target: f32) -> Self {
        Self {
            value: finite_or(value, 0.0),
            velocity: 0.0,
            target: finite_or(target, 0.0),
        }
    }

    /// Current value.
    pub fn value(&self) -> f32 {
        self.value
    }

    /// Current velocity (value units per second).
    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// Current target.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Changes the target while preserving value and velocity (interruptible).
    pub fn retarget(&mut self, target: f32) {
        self.target = finite_or(target, self.target);
    }

    /// Jumps to `value` and stops (target becomes `value`).
    pub fn jump_to(&mut self, value: f32) {
        let v = finite_or(value, 0.0);
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    /// Whether value and velocity are close enough to the target.
    pub fn is_settled(&self, eps: f32) -> bool {
        (self.value - self.target).abs() <= eps && self.velocity.abs() <= eps
    }

    /// Advances the spring by `dt_s` seconds using fixed sub-steps.
    ///
    /// `response_s` is clamped to `0.05..=2.0` and `damping_fraction` to
    /// `0.05..=2.0`. Non-finite or non-positive `dt_s` is ignored.
    pub fn step(&mut self, dt_s: f32, response_s: f32, damping_fraction: f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        let response = clamp_finite(response_s, 0.05, 2.0, 0.3);
        let damping_fraction = clamp_finite(damping_fraction, 0.05, 2.0, 0.8);
        let omega = TAU / response;
        let stiffness = omega * omega;
        let damping = 2.0 * damping_fraction * omega;
        let mut remaining = dt_s.min(0.25);
        while remaining > 0.0 {
            let h = remaining.min(SPRING_SUBSTEP_S);
            let accel = -stiffness * (self.value - self.target) - damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            remaining -= h;
        }
    }
}

/// Deterministic pure sample of a preset at normalized `progress` (`0..=1`).
///
/// Curves evaluate closed-form; springs integrate from rest toward `1.0` for
/// `progress * duration`. Progress `0` returns `0` and `1` returns `1`.
pub fn sample_motion(preset: MotionPresetId, progress: f32) -> f32 {
    let spec = preset.spec();
    sample_motion_with(
        preset,
        progress,
        spec.response_s,
        spec.damping_fraction,
        spec.initial_velocity,
    )
}

/// Pure sample with explicit spring tuning (curves ignore the tuning values).
///
/// Used by the spring inspector sliders and timeline scrub so the graph and
/// the scrub value match what the live engine will play.
pub fn sample_motion_with(
    preset: MotionPresetId,
    progress: f32,
    response_s: f32,
    damping_fraction: f32,
    initial_velocity: f32,
) -> f32 {
    let p = clamp_unit(progress);
    let spec = preset.spec();
    match spec.mode {
        MotionMode::Curve(curve) => ease(curve, p),
        MotionMode::Spring => {
            if p <= 0.0 {
                return 0.0;
            }
            if p >= 1.0 {
                return 1.0;
            }
            // Integrate from rest with the sample's initial velocity. The
            // small closed-form startup kick is applied to velocity before the
            // first sub-step so the pure sample matches `MotionEngine`.
            let mut value = 0.0_f32;
            let mut velocity = finite_or(initial_velocity, 0.0);
            let response = clamp_finite(response_s, 0.05, 2.0, spec.response_s);
            let damping_fraction = clamp_finite(damping_fraction, 0.05, 2.0, spec.damping_fraction);
            let omega = TAU / response;
            let stiffness = omega * omega;
            let damping = 2.0 * damping_fraction * omega;
            let mut remaining = p * spec.duration_ms / 1000.0;
            while remaining > 0.0 {
                let h = remaining.min(SPRING_SUBSTEP_S);
                let accel = -stiffness * (value - 1.0) - damping * velocity;
                velocity += accel * h;
                value += velocity * h;
                remaining -= h;
            }
            value
        }
    }
}

/// Live motion playback: curve or spring driving a single `0..=1` channel.
///
/// * `trigger(to)` retargets without resetting the current value; springs keep
///   their velocity so motion is interruptible and can reverse mid-flight.
/// * `update(dt)` advances time and integrates fixed sub-steps.
/// * `looped` ping-pongs between `0` and `1` (forward when the target was `1`,
///   backwards when it was `0`).
/// * `reduce_motion` jumps to the target and skips integration; transitions
///   stay instantaneous instead of animating.
/// * `sample(progress)` returns the deterministic timeline value (used for
///   scrubbing and graphs) without mutating live state.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionEngine {
    preset: MotionPresetId,
    start_value: f32,
    value: f32,
    velocity: f32,
    target: f32,
    elapsed_s: f32,
    time_scale: f32,
    paused: bool,
    looped: bool,
    reduce_motion: bool,
    response_s: f32,
    damping_fraction: f32,
}

impl MotionEngine {
    /// Creates an engine for `preset`, starting at `0` and targeting `1`.
    pub fn new(preset: MotionPresetId) -> Self {
        let spec = preset.spec();
        Self {
            preset,
            start_value: 0.0,
            value: 0.0,
            velocity: finite_or(spec.initial_velocity, 0.0),
            target: 1.0,
            elapsed_s: 0.0,
            time_scale: 1.0,
            paused: false,
            looped: false,
            reduce_motion: false,
            response_s: spec.response_s,
            damping_fraction: spec.damping_fraction,
        }
    }

    /// Active preset.
    pub fn preset(&self) -> MotionPresetId {
        self.preset
    }

    /// Switches preset and resets the demo to `0 -> 1` with default tuning.
    pub fn set_preset(&mut self, preset: MotionPresetId) {
        *self = Self::new(preset);
    }

    /// Whether the active preset integrates a spring.
    pub fn is_spring(&self) -> bool {
        self.preset.is_spring()
    }

    /// Full demo/transition duration in seconds for the active preset.
    pub fn duration_s(&self) -> f32 {
        self.preset.duration_s().max(0.001)
    }

    /// Current live value.
    pub fn value(&self) -> f32 {
        self.value
    }

    /// Current spring velocity (0 for curves).
    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// Current target (`0` or `1`, or any finite value passed to `trigger`).
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Value at the start of the current transition.
    pub fn start_value(&self) -> f32 {
        self.start_value
    }

    /// Elapsed time in the current transition (scaled seconds).
    pub fn elapsed_s(&self) -> f32 {
        self.elapsed_s
    }

    /// Normalized progress of the current transition (`0..=1`).
    pub fn progress(&self) -> f32 {
        clamp_unit(self.elapsed_s / self.duration_s())
    }

    /// Whether the current transition reached the end of its timeline.
    pub fn is_complete(&self) -> bool {
        self.elapsed_s >= self.duration_s() - 1e-4
    }

    /// Paused playback (independent of time scale).
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Pauses or resumes updates.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Time scale multiplier (`0.1..=4.0`).
    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    /// Sets time scale, clamped to `0.1..=4.0`.
    pub fn set_time_scale(&mut self, scale: f32) {
        self.time_scale = clamp_finite(scale, 0.1, 4.0, 1.0);
    }

    /// Whether the transition ping-pongs between `0` and `1` at completion.
    pub fn looped(&self) -> bool {
        self.looped
    }

    /// Enables or disables ping-pong looping.
    pub fn set_looped(&mut self, looped: bool) {
        self.looped = looped;
    }

    /// Reduced-motion mode: values jump to the target instead of animating.
    pub fn reduce_motion(&self) -> bool {
        self.reduce_motion
    }

    /// Enables or disables reduced-motion fallback.
    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
        if reduce {
            self.value = self.target;
            self.start_value = self.target;
            self.velocity = 0.0;
        }
    }

    /// Active spring tuning `(response_s, damping_fraction)`.
    pub fn spring_tuning(&self) -> (f32, f32) {
        (self.response_s, self.damping_fraction)
    }

    /// Overrides spring tuning (clamped; curves ignore these values).
    pub fn set_spring_tuning(&mut self, response_s: f32, damping_fraction: f32) {
        self.response_s = clamp_finite(response_s, 0.08, 1.5, self.response_s);
        self.damping_fraction = clamp_finite(damping_fraction, 0.1, 1.5, self.damping_fraction);
    }

    /// Starts a fresh `0 -> 1` cycle from rest.
    pub fn restart(&mut self) {
        self.start_value = 0.0;
        self.value = 0.0;
        self.velocity = 0.0;
        self.target = 1.0;
        self.elapsed_s = 0.0;
        self.paused = false;
    }

    /// Retargets the live transition from the current value.
    ///
    /// Curves restart their easing from the current value; springs preserve
    /// velocity so they can be interrupted and reversed smoothly.
    pub fn trigger(&mut self, to: f32) {
        let target = finite_or(to, self.target);
        self.start_value = self.value;
        self.target = target;
        self.elapsed_s = 0.0;
        if !self.preset.is_spring() {
            self.velocity = 0.0;
        }
    }

    /// Reverses the current target (`0 <-> 1`).
    pub fn reverse(&mut self) {
        let next = if self.target > 0.5 { 0.0 } else { 1.0 };
        self.trigger(next);
    }

    /// Jumps to `value` and stops (target becomes `value`, elapsed resets).
    pub fn jump_to(&mut self, value: f32) {
        let v = finite_or(value, 0.0);
        self.value = v;
        self.start_value = v;
        self.target = v;
        self.velocity = 0.0;
        self.elapsed_s = 0.0;
    }

    /// Deterministic timeline sample for the current preset/tuning.
    pub fn sample(&self, progress: f32) -> f32 {
        let initial_velocity = if self.preset.is_spring() {
            self.preset.spec().initial_velocity
        } else {
            0.0
        };
        sample_motion_with(
            self.preset,
            progress,
            self.response_s,
            self.damping_fraction,
            initial_velocity,
        )
    }

    /// Advances playback by `dt_s` seconds.
    ///
    /// Non-finite or non-positive deltas are ignored. `paused` freezes the
    /// engine; `time_scale` scales the delta; `reduce_motion` jumps to the
    /// target instead of integrating.
    pub fn update(&mut self, dt_s: f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 || self.paused {
            return;
        }
        let dt = (dt_s * self.time_scale).clamp(0.0, 0.25);
        if dt <= 0.0 {
            return;
        }
        let duration = self.duration_s();
        if self.reduce_motion {
            self.elapsed_s += dt;
            self.value = self.target;
            self.velocity = 0.0;
            if self.elapsed_s >= duration {
                if self.looped {
                    self.start_next_cycle();
                    self.value = self.target;
                } else {
                    self.elapsed_s = duration;
                }
            }
            return;
        }
        match self.preset.mode() {
            MotionMode::Curve(curve) => {
                self.elapsed_s = (self.elapsed_s + dt).min(duration);
                let p = clamp_unit(self.elapsed_s / duration);
                self.value = self.start_value + (self.target - self.start_value) * ease(curve, p);
                self.velocity = 0.0;
                if p >= 1.0 {
                    self.value = self.target;
                    if self.looped {
                        self.start_next_cycle();
                    }
                }
            }
            MotionMode::Spring => {
                let mut remaining = dt.min((duration - self.elapsed_s).max(0.0));
                let omega = TAU / self.response_s.max(0.05);
                let stiffness = omega * omega;
                let damping = 2.0 * self.damping_fraction.max(0.05) * omega;
                while remaining > 0.0 {
                    let h = remaining.min(SPRING_SUBSTEP_S);
                    let accel = -stiffness * (self.value - self.target) - damping * self.velocity;
                    self.velocity += accel * h;
                    self.value += self.velocity * h;
                    self.elapsed_s += h;
                    remaining -= h;
                }
                if self.elapsed_s >= duration - 1e-4 {
                    self.value = self.target;
                    self.velocity = 0.0;
                    self.elapsed_s = duration;
                    if self.looped {
                        self.start_next_cycle();
                    }
                }
            }
        }
    }

    fn start_next_cycle(&mut self) {
        let next = if self.target > 0.5 { 0.0 } else { 1.0 };
        self.start_value = self.value;
        self.target = next;
        self.elapsed_s = 0.0;
        self.velocity = 0.0;
    }
}

fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn clamp_finite(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_table_is_complete_and_clamped() {
        assert_eq!(MotionPresetId::ALL.len(), 6);
        for preset in MotionPresetId::ALL {
            let spec = preset.spec();
            assert!(spec.duration_ms >= 100.0);
            assert!(spec.response_s > 0.0);
            assert!(spec.damping_fraction > 0.0);
            assert!(!preset.label().is_empty());
        }
        assert!(MotionPresetId::Snappy.is_spring());
        assert!(!MotionPresetId::Quick.is_spring());
    }

    #[test]
    fn curves_are_monotonic_and_hit_endpoints() {
        for preset in [
            MotionPresetId::Quick,
            MotionPresetId::Standard,
            MotionPresetId::Emphasized,
        ] {
            let mut last = 0.0;
            assert_eq!(sample_motion(preset, 0.0), 0.0);
            assert!((sample_motion(preset, 1.0) - 1.0).abs() < 1e-6);
            for step in 1..=32 {
                let value = sample_motion(preset, step as f32 / 32.0);
                assert!(
                    value >= last - 1e-6,
                    "{preset:?} regressed: {value} < {last}"
                );
                assert!(value <= 1.0001);
                last = value;
            }
        }
    }

    #[test]
    fn springs_agree_between_sample_and_engine() {
        for preset in [
            MotionPresetId::Snappy,
            MotionPresetId::Gentle,
            MotionPresetId::Bouncy,
        ] {
            let duration = preset.duration_s();
            let mut engine = MotionEngine::new(preset);
            let mut elapsed = 0.0;
            while elapsed + 0.016 < duration {
                engine.update(0.016);
                elapsed += 0.016;
                let expected = engine.sample(engine.progress());
                assert!(
                    (engine.value() - expected).abs() < 5e-3,
                    "{preset:?} sample mismatch at {elapsed:.3}: live={} sample={expected}",
                    engine.value()
                );
            }
        }
    }

    #[test]
    fn bouncy_spring_overshoots_and_gentle_spring_does_not() {
        let mut peak_bouncy = 0.0_f32;
        let mut peak_gentle = 0.0_f32;
        for step in 0..=200 {
            let p = step as f32 / 200.0;
            peak_bouncy = peak_bouncy.max(sample_motion(MotionPresetId::Bouncy, p));
            peak_gentle = peak_gentle.max(sample_motion(MotionPresetId::Gentle, p));
        }
        assert!(peak_bouncy > 1.05, "bouncy peak={peak_bouncy}");
        assert!(peak_gentle < 1.02, "gentle peak={peak_gentle}");
        assert!((sample_motion(MotionPresetId::Bouncy, 1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn engine_is_deterministic_and_loops_by_ping_ponging() {
        let mut a = MotionEngine::new(MotionPresetId::Snappy);
        let mut b = MotionEngine::new(MotionPresetId::Snappy);
        a.set_looped(true);
        b.set_looped(true);
        let mut saw_down = false;
        let mut previous_target = 1.0;
        for _ in 0..160 {
            a.update(0.016);
            b.update(0.016);
            assert_eq!(a.value().to_bits(), b.value().to_bits());
            if a.target() < previous_target {
                saw_down = true;
            }
            previous_target = a.target();
        }
        assert!(saw_down, "ping-pong should reverse after reaching 1");
        assert!(a.progress() >= 0.0 && a.progress() <= 1.0);
    }

    #[test]
    fn trigger_interrupts_and_preserves_spring_velocity() {
        let mut engine = MotionEngine::new(MotionPresetId::Gentle);
        for _ in 0..18 {
            engine.update(0.016);
        }
        let mid = engine.value();
        let velocity = engine.velocity();
        assert!(mid > 0.05 && mid < 0.98, "mid={mid}");
        assert!(velocity > 0.0);
        engine.trigger(0.0);
        assert_eq!(engine.value(), mid, "starts from current value");
        assert_eq!(engine.target(), 0.0);
        assert_eq!(engine.velocity(), velocity, "spring keeps velocity");
        assert_eq!(engine.elapsed_s(), 0.0);
        engine.update(0.016);
        assert!(engine.value() < mid || engine.velocity() < velocity);
        engine.reverse();
        assert_eq!(engine.target(), 1.0);
    }

    #[test]
    fn pause_and_time_scale_control_progress() {
        let mut engine = MotionEngine::new(MotionPresetId::Standard);
        engine.set_paused(true);
        engine.update(0.1);
        assert_eq!(engine.value(), 0.0);
        engine.set_paused(false);
        engine.set_time_scale(2.0);
        engine.update(0.06);
        let fast = engine.value();
        let mut normal = MotionEngine::new(MotionPresetId::Standard);
        normal.update(0.06);
        assert!(fast > normal.value(), "2x time scale advances faster");
        engine.set_time_scale(100.0);
        assert_eq!(engine.time_scale(), 4.0);
    }

    #[test]
    fn reduced_motion_jumps_to_target_and_keeps_looping() {
        let mut engine = MotionEngine::new(MotionPresetId::Bouncy);
        engine.set_looped(true);
        engine.set_reduce_motion(true);
        engine.update(0.016);
        assert_eq!(engine.value(), 1.0);
        assert_eq!(engine.velocity(), 0.0);
        let mut jumped_back = false;
        for _ in 0..120 {
            engine.update(0.016);
            if engine.target() == 0.0 && engine.value() == 0.0 {
                jumped_back = true;
                break;
            }
        }
        assert!(jumped_back, "reduced motion still ping-pongs instantly");
    }

    #[test]
    fn spring_tuning_slider_changes_sample_and_engine() {
        let preset = MotionPresetId::Snappy;
        let default_sample = sample_motion(preset, 0.25);
        let softer = sample_motion_with(preset, 0.25, 0.6, 0.9, 0.0);
        assert!((default_sample - softer).abs() > 0.01);
        let mut engine = MotionEngine::new(preset);
        engine.set_spring_tuning(0.6, 0.9);
        let (response, damping) = engine.spring_tuning();
        assert!((response - 0.6).abs() < 1e-6);
        assert!((damping - 0.9).abs() < 1e-6);
        engine.update(0.15);
        let expected = sample_motion_with(preset, engine.progress(), 0.6, 0.9, 0.0);
        assert!((engine.value() - expected).abs() < 1e-3);
    }

    #[test]
    fn non_finite_inputs_never_poison_state() {
        let mut engine = MotionEngine::new(MotionPresetId::Quick);
        engine.update(f32::NAN);
        engine.update(f32::INFINITY);
        engine.trigger(f32::NAN);
        engine.set_spring_tuning(f32::NAN, f32::NEG_INFINITY);
        engine.set_time_scale(f32::NAN);
        assert!(engine.value().is_finite());
        assert!(engine.target().is_finite());
        let (response, damping) = engine.spring_tuning();
        assert!(response.is_finite() && damping.is_finite());
        let mut spring = SpringState::new(f32::NAN, 1.0);
        spring.retarget(f32::INFINITY);
        spring.step(f32::NAN, f32::NAN, f32::NAN);
        assert!(spring.value().is_finite() && spring.target().is_finite());
    }
}
