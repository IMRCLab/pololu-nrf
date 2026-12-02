//! Wheel speed control: turns a body velocity target (v, ω) into motor duty cycles.
//! Uses only `core`, so the same code can run on the robot and in simulation.

use core::f32::consts::PI;

use super::params::Params;

/// Controller tuning
pub struct Tuning {
    pub kp: f32,
    pub ki: f32,
    /// Cutoff frequency of the speed low-pass filter in Hz
    pub filter_hz: f32,
}

pub struct Control {
    wheel_radius: f32,
    wheel_base: f32,
    left: Wheel,
    right: Wheel,
}

impl Control {
    /// `dt`: time between `update` calls in s. `counts`: current encoder counts `(left, right)`.
    pub fn new(params: &Params, tuning: &Tuning, dt: f32, counts: (i32, i32)) -> Self {
        Self {
            wheel_radius: params.wheel_radius,
            wheel_base: params.wheel_base,
            left: Wheel::new(params, tuning, dt, counts.0),
            right: Wheel::new(params, tuning, dt, counts.1),
        }
    }

    /// Call every `dt` with forward speed `v` in m/s, turn rate `omega` in rad/s and the
    /// encoder counts `(left, right)`. Returns the duty cycles `(left, right)` in `[-1, 1]`.
    pub fn update(&mut self, v: f32, omega: f32, counts: (i32, i32)) -> (f32, f32) {
        let (target_left, target_right) = self.wheel_targets(v, omega);
        (
            self.left.update(target_left, counts.0),
            self.right.update(target_right, counts.1),
        )
    }

    /// Measured, low-pass filtered wheel speeds `(left, right)` in rad/s
    pub fn speeds(&self) -> (f32, f32) {
        (self.left.speed, self.right.speed)
    }

    /// Wheel speeds in rad/s for a body velocity
    fn wheel_targets(&self, v: f32, omega: f32) -> (f32, f32) {
        let w_left = (v - omega * self.wheel_base / 2.0) / self.wheel_radius;
        let w_right = (v + omega * self.wheel_base / 2.0) / self.wheel_radius;
        (w_left, w_right)
    }
}

/// Speed measurement and PI controller of one wheel
struct Wheel {
    /// Wheel speed in rad/s that one count per `dt` corresponds to
    speed_per_count: f32,
    /// Weight of each new measurement: `dt / (tau + dt)` with `tau = 1 / (2π f)`
    alpha: f32,
    kp: f32,
    /// `ki * dt`
    ki_dt: f32,

    // State
    previous_count: i32,
    speed: f32,    // rad/s, low-pass filtered
    integral: f32, // accumulated `ki * error * dt`
}

impl Wheel {
    fn new(params: &Params, tuning: &Tuning, dt: f32, count: i32) -> Self {
        Self {
            speed_per_count: 2.0 * PI / params.counts_per_rev / dt,
            alpha: dt / (1.0 / (2.0 * PI * tuning.filter_hz) + dt),
            kp: tuning.kp,
            ki_dt: tuning.ki * dt,
            previous_count: count,
            speed: 0.0,
            integral: 0.0,
        }
    }

    fn measure(&mut self, count: i32) -> f32 {
        let delta = count.wrapping_sub(self.previous_count);
        self.previous_count = count;
        delta as f32 * self.speed_per_count
    }

    /// Returns the duty cycle in `[-1, 1]` that drives it towards `target` (rad/s).
    fn update(&mut self, target: f32, count: i32) -> f32 {
        self.speed += self.alpha * (self.measure(count) - self.speed);

        let error = target - self.speed;
        // Anti-windup clamp
        self.integral = (self.integral + self.ki_dt * error).clamp(-1.0, 1.0);
        (self.kp * error + self.integral).clamp(-1.0, 1.0)
    }
}
