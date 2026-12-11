//! Demos selectable from the menu (see [`crate::menu`]).
//!
//! A demo is an `async fn(&mut Robot)` in a module of this folder. It runs
//! until it returns: when it is done, and by convention right away when
//! button B is pressed (see [`Robot::poll`]). Afterwards the menu stops the
//! motors, silences the buzzer, and turns off the RGB LEDs, so a demo need
//! not clean up.
//!
//! To add a demo: write the function in a new module (or an existing one),
//! declare the module below, and add a line to the [`demos!`] list. The menu
//! shows the demos in list order.

use crate::robot::Robot;

mod sensors;
mod spin;

/// Generates [`NAMES`] and [`run`] from a list of `"Menu name" => function`.
macro_rules! demos {
    ($($name:literal => $demo:path),+ $(,)?) => {
        /// Menu names of all demos, in menu order.
        pub const NAMES: &[&str] = &[$($name),+];

        /// Runs the demo with index `index` into [`NAMES`] until it returns.
        pub async fn run(index: usize, robot: &mut Robot) {
            let mut i = 0;
            $(
                if index == i {
                    return $demo(robot).await;
                }
                i += 1;
            )+
            let _ = i;
        }
    };
}

// Menu names are at most 20 characters, to fit the display.
demos! {
    "Spin slow" => spin::slow,
    "Spin fast" => spin::fast,
    "IR sensors" => sensors::ir_sensors,
}
