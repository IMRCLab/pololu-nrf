//! Demo menu, like the program menu of Pololu's MicroPython firmware.
//!
//! Button A moves the selection up, C moves it down (both wrap around), and B
//! runs the selected demo. When the demo returns (when it is done, or on
//! button B), the menu comes back with the same demo selected.

use embassy_time::{Duration, Instant, Ticker};

use crate::demos;
use crate::robot::{Button, Robot};
use crate::ui;

/// Demo names fit in rows 1–4; row 0 is the title, row 5 the button help.
const VISIBLE: usize = 4;

/// Shows the menu and runs the chosen demos, forever.
pub async fn run(robot: &mut Robot) -> ! {
    let mut selected = 0;
    loop {
        selected = choose(robot, selected).await;
        demos::run(selected, robot).await;
        robot.stop_all();
    }
}

/// Lets the user pick a demo, starting with `selected`; returns its index.
async fn choose(robot: &mut Robot, mut selected: usize) -> usize {
    // The battery voltage in the title bar is refreshed this often
    const REDRAW_PERIOD: Duration = Duration::from_millis(500);

    let count = demos::NAMES.len();
    let mut top = selected.saturating_sub(VISIBLE - 1);
    let mut next_draw = Instant::now();
    let mut ticker = Ticker::every(Duration::from_millis(1));
    loop {
        ticker.next().await;
        match robot.poll() {
            Some(Button::A) => {
                selected = (selected + count - 1) % count;
                robot.buzzer.play_in_background("!L16 V1 c");
            }
            Some(Button::C) => {
                selected = (selected + 1) % count;
                robot.buzzer.play_in_background("!L16 V1 e");
            }
            Some(Button::B) => {
                robot.buzzer.play_in_background("!L16 V1 g");
                return selected;
            }
            None => {
                if Instant::now() < next_draw {
                    continue;
                }
            }
        }

        // Scroll just enough to keep the selection visible
        if selected < top {
            top = selected;
        } else if selected >= top + VISIBLE {
            top = selected + 1 - VISIBLE;
        }

        let display = &mut robot.display;
        ui::clear(display);
        ui::draw_title(display, "Demos", robot.battery.millivolts());
        for (row, (index, name)) in demos::NAMES
            .iter()
            .enumerate()
            .skip(top)
            .take(VISIBLE)
            .enumerate()
        {
            ui::draw_row(display, 1 + row as i32, name, index == selected);
        }
        ui::draw_row(display, ui::ROWS - 1, "A:up  B:run  C:down", false);
        let _ = display.flush().await;
        next_draw = Instant::now() + REDRAW_PERIOD;
    }
}
