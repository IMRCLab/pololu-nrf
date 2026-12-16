//! First-order differential drive dynamics, see
//! <https://imrclab.github.io/kidyco/1st_order/diffdrive.html>.
//!
//! * State `(x, y, θ)` in m, m, rad (world frame)
//! * Action `(u_l, u_r)`: angular velocity of the left and right wheel in rad/s
//!
//! ```text
//! ẋ = r/2 (u_l + u_r) cos θ
//! ẏ = r/2 (u_l + u_r) sin θ
//! θ̇ = r/L (u_r - u_l)
//! ```

/// Robot parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Wheel radius `r` in m
    pub wheel_radius: f32,
    /// Distance between the wheels `L` in m
    pub wheel_distance: f32,
    /// Largest wheel angular velocity in rad/s (the action space is symmetric)
    pub max_wheel_speed: f32,
}

impl Params {
    /// Pololu 3pi+ Hyper Edition ("pololu-3piplus-hyper")
    pub const POLOLU_3PIPLUS_HYPER: Self = Self {
        wheel_radius: 0.016,
        wheel_distance: 0.089,
        max_wheel_speed: 157.08,
    };
}

impl Default for Params {
    fn default() -> Self {
        Self::POLOLU_3PIPLUS_HYPER
    }
}

/// Position and orientation in the world frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    /// m
    pub x: f32,
    /// m
    pub y: f32,
    /// rad, wrapped to (-π, π]
    pub theta: f32,
}

/// Wheel angular velocities in rad/s.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Action {
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DiffDrive {
    pub params: Params,
}

impl DiffDrive {
    pub fn new(params: Params) -> Self {
        Self { params }
    }

    /// Clamps both wheel speeds to the action space.
    pub fn saturate(&self, action: Action) -> Action {
        let max = self.params.max_wheel_speed;
        Action {
            left: action.left.clamp(-max, max),
            right: action.right.clamp(-max, max),
        }
    }

    /// Advances `state` by `dt` seconds with one explicit Euler step,
    /// holding the action (clamped to the action space) constant.
    pub fn step(&self, state: &State, action: Action, dt: f32) -> State {
        let Params {
            wheel_radius: r,
            wheel_distance: l,
            ..
        } = self.params;
        let Action { left, right } = self.saturate(action);
        let v = r / 2.0 * (left + right);
        let omega = r / l * (right - left);
        let theta = state.theta + omega * dt;
        State {
            x: state.x + v * state.theta.cos() * dt,
            y: state.y + v * state.theta.sin() * dt,
            theta: wrap_angle(theta),
        }
    }
}

/// Wraps an angle to (-π, π] by adding or subtracting 2π once.
///
/// Only valid for angles in (-3π, 3π], which holds after a step: θ starts
/// wrapped and changes by less than 2π (at most 2 r/L · 157.08 rad/s · dt,
/// about 5.6 rad for dt = 0.1 s).
pub fn wrap_angle(angle: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    if angle > PI {
        angle - TAU
    } else if angle <= -PI {
        angle + TAU
    } else {
        angle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step() {
        let robot = DiffDrive::default();
        let eps = 1e-6;

        // equal wheel speeds: straight ahead
        let s = robot.step(
            &State::default(),
            Action {
                left: 10.0,
                right: 10.0,
            },
            0.5,
        );
        assert!((s.x - 0.016 * 10.0 * 0.5).abs() < eps && s.y.abs() < eps && s.theta.abs() < eps);

        // opposite wheel speeds: spin in place, counterclockwise for right > left
        let s = robot.step(
            &State::default(),
            Action {
                left: -5.0,
                right: 5.0,
            },
            0.1,
        );
        assert!(s.x.abs() < eps && s.y.abs() < eps);
        assert!((s.theta - 0.016 / 0.089 * 10.0 * 0.1).abs() < eps);
    }

    #[test]
    fn wraps() {
        use core::f32::consts::PI;
        assert!((wrap_angle(PI + 0.1) - (-PI + 0.1)).abs() < 1e-6);
        assert!((wrap_angle(-PI - 0.1) - (PI - 0.1)).abs() < 1e-6);
        assert_eq!(wrap_angle(-PI), PI);
        assert_eq!(wrap_angle(0.5), 0.5);
    }
}
