//! Simulator for the Pololu 3pi+ 2040 robot.
//!
//! * [`model`]: first-order differential drive dynamics
//! * [`log`]: writes states and actions into a Rerun recording

pub mod log;
pub mod model;
