use embassy_rp::{
    gpio::Output,
    pwm::{PwmOutput, SetDutyCycle},
};

/// Full duty cycle in the units of [`Motor::pwm`]
pub const PWM_FULL: i16 = 10_000;

pub struct Motor<'a> {
    pwm: PwmOutput<'a>,
    direction: Output<'a>,
    /// Applied duty cycle, signed by direction, in 1/[`PWM_FULL`]
    applied: i16,
}

impl<'a> Motor<'a> {
    pub fn new(pwm: PwmOutput<'a>, direction: Output<'a>) -> Self {
        Self {
            pwm,
            direction,
            applied: 0,
        }
    }

    /// Applied duty cycle, signed by direction (positive: direction pin high),
    /// in 1/[`PWM_FULL`] of the full duty cycle
    pub fn pwm(&self) -> i16 {
        self.applied
    }

    pub fn set_speed(&mut self, speed: f32) {
        let speed = speed.clamp(-1.0, 1.0);

        if speed >= 0.0 {
            self.direction.set_high();
        } else {
            self.direction.set_low();
        }

        let max_duty = self.pwm.max_duty_cycle();
        let duty = (speed.abs() * max_duty as f32) as u16;

        self.pwm.set_duty_cycle(duty).unwrap();

        let fraction = (u32::from(duty) * PWM_FULL as u32 / u32::from(max_duty.max(1))) as i16;
        self.applied = if speed >= 0.0 { fraction } else { -fraction };
    }

    pub fn stop(&mut self) {
        self.pwm.set_duty_cycle(0).unwrap();
        self.applied = 0;
    }
}

pub struct MotorController {
    left: Motor<'static>,
    right: Motor<'static>,
}

impl MotorController {
    pub fn new(left: Motor<'static>, right: Motor<'static>) -> Self {
        Self { left, right }
    }

    pub fn set_speed(&mut self, left_speed: f32, right_speed: f32) {
        self.left.set_speed(left_speed);
        self.right.set_speed(right_speed);
    }

    pub fn stop(&mut self) {
        self.left.stop();
        self.right.stop();
    }

    /// Applied duty cycles `(left, right)`, see [`Motor::pwm`]
    pub fn pwm(&self) -> (i16, i16) {
        (self.left.pwm(), self.right.pwm())
    }
}

pub fn init_motors(
    pwm_left: PwmOutput<'static>,
    pwm_right: PwmOutput<'static>,
    direction_left: Output<'static>,
    direction_right: Output<'static>,
) -> MotorController {
    let left = Motor::new(pwm_left, direction_left);
    let right = Motor::new(pwm_right, direction_right);

    MotorController::new(left, right)
}
