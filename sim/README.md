# Simulator

A simulator for the Pololu 3pi+ 2040 robot. It runs headless and
writes the sequence of states and actions into a [Rerun](https://rerun.io)
recording (`.rrd`), which the Rerun viewer plays back.

## Usage

Run the simulation (writes `sim.rrd`):

```bash
cargo run --release -- --duration 20 --output sim.rrd
```

View the file online at https://rerun.io/viewer, or play it back in the native Rerun viewer:

```bash
rerun sim.rrd axes.rbl
```

## Installing the Rerun viewer

The viewer must have the same version as the `rerun` crate in `Cargo.toml`
(currently 0.45.0); other versions may fail to open the recording. Check with
`rerun --version`. Install it with pip (ships a prebuilt binary):

```bash
pip install rerun-sdk==0.45.0
```

Building it from source with Cargo also works, but takes a long time:

```bash
cargo install rerun-cli --locked --version 0.45.0
```
