//! Turning in place, at two speeds.

use embassy_time::{Duration, Instant, Ticker};

use crate::robot::{Button, Robot};
use crate::ui;

/// Spins in place at 20 % motor power for 15 s.
pub async fn slow(robot: &mut Robot) {
    spin(robot, "Spin slow", 0.2).await;
}

/// Spins in place at 60 % motor power for 15 s.
pub async fn fast(robot: &mut Robot) {
    spin(robot, "Spin fast", 0.6).await;
}

/// Turns counterclockwise in place at `speed` (fraction of full motor power)
/// for [`RUN_TIME`], or until button B is pressed. Waits a second first, so
/// the finger is off the button. The speed ramps up over the first half
/// second and winds down over the last. The display shows the remaining time
/// and the encoder counts.
async fn spin(robot: &mut Robot, title: &str, speed: f32) {
    const START_DELAY: Duration = Duration::from_millis(1000);
    /// How long the motors run, including ramping up and winding down.
    const RUN_TIME: Duration = Duration::from_secs(15);
    const RAMP: Duration = Duration::from_millis(500);
    const DISPLAY_PERIOD: Duration = Duration::from_millis(100);

    let start = Instant::now();
    let mut next_draw = start;
    let mut ticker = Ticker::every(Duration::from_millis(1));
    loop {
        ticker.next().await;
        if robot.poll() == Some(Button::B) {
            return;
        }

        let elapsed = start.elapsed();
        let running = elapsed.checked_sub(START_DELAY);
        let remaining = running.map(|running| RUN_TIME.checked_sub(running));
        let current = match (running, remaining) {
            (None, _) => 0.0,
            // Done: the menu stops the motors (already at zero)
            (Some(_), None | Some(None)) => return,
            (Some(running), Some(Some(remaining))) => {
                let ramp = RAMP.as_micros() as f32;
                let up = running.as_micros() as f32 / ramp;
                let down = remaining.as_micros() as f32 / ramp;
                speed * up.min(down).min(1.0)
            }
        };
        robot.motors.set_speed(-current, current);

        let now = Instant::now();
        if now >= next_draw {
            next_draw += DISPLAY_PERIOD;
            let millivolts = robot.battery.millivolts().await;
            let display = &mut robot.display;
            ui::clear(display);
            ui::draw_title(display, title, millivolts);
            let status = if elapsed < START_DELAY {
                ui::format(format_args!("Starting..."))
            } else {
                ui::format(format_args!("Power: {}%", (current * 100.0 + 0.5) as i32))
            };
            ui::draw_row(display, 1, status.as_str(), false);
            let seconds_left = remaining
                .flatten()
                .unwrap_or(RUN_TIME)
                .as_millis()
                .div_ceil(1000);
            ui::draw_row(
                display,
                2,
                ui::format(format_args!("Time left: {seconds_left} s")).as_str(),
                false,
            );
            let (left, right) = robot.encoders.counts();
            ui::draw_row(
                display,
                3,
                ui::format(format_args!("L: {left}")).as_str(),
                false,
            );
            ui::draw_row(
                display,
                4,
                ui::format(format_args!("R: {right}")).as_str(),
                false,
            );
            ui::draw_row(display, 5, "B: stop", false);
            // 1 KiB at 20 MHz SPI: roughly 0.5 ms, the ticker catches up afterwards
            let _ = display.flush().await;
        }
    }
}
