//! Shows the raw IR sensor readings.

use embassy_time::{Duration, Instant, Ticker};
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::{Baseline, Text},
};

use crate::board::buttons::Event;
use crate::board::display::Display;
use crate::board::ir_sensors::{LINE_SENSOR_COUNT, TIMEOUT};
use crate::robot::{Button, Robot};
use crate::ui;

/// Shows the raw line sensor readings as bars (taller = darker surface) and
/// `L`/`R` while a bumper is pressed, and beeps on each bump, until button B
/// is pressed.
pub async fn ir_sensors(robot: &mut Robot) {
    const IR_PERIOD: Duration = Duration::from_millis(10);
    const DISPLAY_PERIOD: Duration = Duration::from_millis(100);

    let mut line = [0; LINE_SENSOR_COUNT];
    let mut next_read = Instant::now();
    let mut next_draw = Instant::now();
    let mut ticker = Ticker::every(Duration::from_millis(1));
    loop {
        ticker.next().await;
        if robot.poll() == Some(Button::B) {
            return;
        }

        let now = Instant::now();
        if now >= next_read {
            next_read += IR_PERIOD;
            // Each reading takes about 1.1 ms, the ticker catches up afterwards
            line = robot.line_sensors.read().await;
            robot.bump_sensors.read().await;
            if robot.bump_sensors.left.check() == Some(Event::Pressed) {
                robot.play_sound("!L16 V1 a");
            }
            if robot.bump_sensors.right.check() == Some(Event::Pressed) {
                robot.play_sound("!L16 V1 b");
            }
        }

        if now >= next_draw {
            next_draw += DISPLAY_PERIOD;
            let millivolts = robot.battery.millivolts().await;
            let bump = [
                robot.bump_sensors.left_is_pressed(),
                robot.bump_sensors.right_is_pressed(),
            ];
            let display = &mut robot.display;
            ui::clear(display);
            ui::draw_title(display, "IR sensors", millivolts);
            draw_ir_sensors(display, line, bump);
            ui::draw_row(display, ui::ROWS - 1, "B: stop", false);
            let _ = display.flush().await;
        }
    }
}

/// Draws the line sensor readings as bars and the bump sensor states into the
/// frame buffer, between y = 12 and y = 49.
fn draw_ir_sensors(display: &mut Display, line: [u16; LINE_SENSOR_COUNT], bump: [bool; 2]) {
    const TOP: i32 = 12;
    const HEIGHT: u32 = 36;
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    for (i, &value) in line.iter().enumerate() {
        let height = u32::from(value.min(TIMEOUT)) * HEIGHT / u32::from(TIMEOUT);
        Rectangle::new(
            Point::new(24 + 16 * i as i32, TOP + (HEIGHT - height) as i32),
            Size::new(12, height.max(1)),
        )
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
        .draw(&mut **display)
        .unwrap();
    }
    for (x, label, pressed) in [(4, "L", bump[0]), (118, "R", bump[1])] {
        if pressed {
            Text::with_baseline(label, Point::new(x, TOP + 13), style, Baseline::Top)
                .draw(&mut **display)
                .unwrap();
        }
    }
}
