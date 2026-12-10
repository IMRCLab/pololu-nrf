//! Writes the simulation into a Rerun recording (`.rrd` file).
//!
//! Entities:
//! * `world/robot`: robot pose (with a static body and heading arrow)
//! * `state/{x,y,theta}`: state over time
//! * `action/{left,right}`: wheel angular velocities over time
//!
//! All time series use the `sim_time` timeline (seconds since start).

use std::path::Path;

use crate::model::{Action, State};

pub const APPLICATION_ID: &str = "pololu_sim";
pub const TIMELINE: &str = "sim_time";

pub struct Logger {
    rec: rerun::RecordingStream,
}

impl Logger {
    /// Starts a recording that is written to `path`.
    pub fn to_file(path: &Path) -> anyhow::Result<Self> {
        let rec = rerun::RecordingStreamBuilder::new(APPLICATION_ID).save(path)?;
        let logger = Self { rec };
        logger.log_static()?;
        Ok(logger)
    }

    /// Things that do not change over time: axes and the robot's shape.
    fn log_static(&self) -> anyhow::Result<()> {
        self.rec
            .log_static("world", &rerun::ViewCoordinates::RIGHT_HAND_Z_UP())?;
        // The 3pi+ is round with a diameter of about 97 mm.
        self.rec.log_static(
            "world/robot/body",
            &rerun::Ellipsoids3D::from_half_sizes([(0.0485, 0.0485, 0.01)])
                .with_centers([(0.0, 0.0, 0.01)])
                .with_colors([rerun::Color::from_rgb(40, 40, 40)])
                .with_fill_mode(rerun::FillMode::Solid),
        )?;
        self.rec.log_static(
            "world/robot/heading",
            &rerun::Arrows3D::from_vectors([(0.07, 0.0, 0.0)])
                .with_origins([(0.0, 0.0, 0.025)])
                .with_colors([rerun::Color::from_rgb(230, 60, 40)]),
        )?;
        Ok(())
    }

    /// Logs one sample: the state at time `t` and the action applied from `t` on.
    pub fn log(&self, t: f32, state: &State, action: &Action) -> anyhow::Result<()> {
        let rec = &self.rec;
        rec.set_duration_secs(TIMELINE, t);
        rec.log(
            "world/robot",
            &rerun::Transform3D::from_translation_rotation(
                (state.x, state.y, 0.0),
                rerun::RotationAxisAngle::new(
                    (0.0, 0.0, 1.0),
                    rerun::Angle::from_radians(state.theta),
                ),
            ),
        )?;
        for (path, value) in [
            ("state/x", state.x),
            ("state/y", state.y),
            ("state/theta", state.theta),
            ("action/left", action.left),
            ("action/right", action.right),
        ] {
            rec.log(path, &rerun::Scalars::single(value))?;
        }
        Ok(())
    }

    /// Writes everything still buffered to the file.
    pub fn flush(&self) -> anyhow::Result<()> {
        self.rec.flush_blocking()?;
        Ok(())
    }
}
