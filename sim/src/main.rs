//! Headless simulation of a fixed spin in place. Writes the sequence of
//! states and actions into a Rerun recording.

use std::path::PathBuf;

use anyhow::{Context, bail};
use sim::{
    log::Logger,
    model::{Action, DiffDrive, Params, State},
};

/// Time step in seconds
const DT: f32 = 0.1;

/// Fixed wheel speeds in rad/s: opposite directions, so the robot spins in place.
const SPIN: Action = Action {
    left: 10.0,
    right: -10.0,
};

const USAGE: &str = "\
Usage: sim [OPTIONS]

Options:
  -o, --output <FILE>      Recording to write [default: sim.rrd]
  -d, --duration <SECONDS> Simulated time [default: 20]
  -h, --help               Print this help";

struct Args {
    output: PathBuf,
    duration: f32,
}

fn parse_args() -> anyhow::Result<Option<Args>> {
    let mut args = Args {
        output: PathBuf::from("sim.rrd"),
        duration: 20.0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "-o" | "--output" => args.output = value()?.into(),
            "-d" | "--duration" => {
                args.duration = value()?.parse().context("invalid duration")?;
            }
            "-h" | "--help" => return Ok(None),
            _ => bail!("unknown argument {arg}\n\n{USAGE}"),
        }
    }
    if !(args.duration.is_finite() && args.duration >= 0.0) {
        bail!("duration must be a non-negative number of seconds");
    }
    Ok(Some(args))
}

fn main() -> anyhow::Result<()> {
    let Some(args) = parse_args()? else {
        println!("{USAGE}");
        return Ok(());
    };

    let robot = DiffDrive::new(Params::POLOLU_3PIPLUS_HYPER);
    let logger = Logger::to_file(&args.output)
        .with_context(|| format!("cannot write {}", args.output.display()))?;

    let steps = (args.duration / DT).round() as u64;
    let mut state = State::default();
    for k in 0..steps {
        logger.log(k as f32 * DT, &state, &SPIN)?;
        state = robot.step(&state, SPIN, DT);
    }
    logger.flush()?;

    println!(
        "Simulated {:.3} s ({steps} steps), wrote {}",
        steps as f32 * DT,
        args.output.display()
    );
    Ok(())
}
