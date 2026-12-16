//! Robot configuration from `cfg.yml` on the drive
//!
//! A YAML subset (see [`super::yaml`]). Unknown keys and invalid values are
//! ignored (the default is used). Only the first `MAX_SIZE` bytes are read. A
//! missing file is created with the defaults, so it can be edited from the PC.

use embassy_time::Duration;
use embedded_io_async::{Read, Write};

use super::flash_disk::{FlashDisk, Fs, FsError, mount};
use super::yaml;

/// Lower case: stored with a long file name entry, so the PC shows it as is
const FILE_NAME: &str = "cfg.yml";

/// Longer files are only read up to this size
pub const MAX_SIZE: usize = 2048;

const DEFAULT_FILE: &str = "\
# 3pi+ 2040 configuration, read when the robot starts in robot mode.
# `key: value` per line, the keys of a section indented below it.
# `#` starts a comment. Unknown keys and invalid values are ignored (the
# default is used).

# Demo program
demo:
  sound: true       # startup jingle and a tone per button press
  spin_speed: 0.3   # spin left and right up to this motor speed (0 to 1)
  rgb_brightness: 4 # RGB LED brightness, 0 (off) to 31

# LOG.BIN, overwritten at each start in robot mode: motor PWM and encoder
# counts every period_ms, battery voltage once per second
log:
  enabled: true     # write LOG.BIN
  period_ms: 10     # time between motor entries (at least 1). Each takes
                    # 17 bytes: at 10 ms, LOG.BIN holds about 2.2 hours
  flush_ms: 200     # time between writes to flash (at least 100): at most
                    # this much is lost when the robot is switched off
";

pub struct Config {
    pub demo: Demo,
    pub log: Log,
}

pub struct Demo {
    /// Play the startup jingle and a tone per button press
    pub sound: bool,
    /// Largest motor speed of the test spin (0 to 1)
    pub spin_speed: f32,
    /// RGB LED brightness (0 to 31)
    pub rgb_brightness: u8,
}

pub struct Log {
    /// Write `LOG.BIN`
    pub enabled: bool,
    /// Time between motor log entries in ms
    pub period_ms: u64,
    /// Time between writes of the log to flash
    pub flush: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            demo: Demo {
                sound: true,
                spin_speed: 0.3,
                rgb_brightness: 4,
            },
            log: Log {
                enabled: true,
                period_ms: 10,
                flush: Duration::from_millis(200),
            },
        }
    }
}

impl Config {
    /// Reads `cfg.yml`, creating it with the defaults if it is missing.
    /// Without a readable file, returns the error (use the defaults then).
    pub async fn load(disk: &mut FlashDisk) -> Result<Self, FsError> {
        let fs = mount(disk).await?;
        let mut buf = [0; MAX_SIZE];
        let cfg = match read_text(&fs, &mut buf).await {
            Ok(len) => Self::parse(&buf[..len]),
            Err(FsError::NotFound) => {
                write_default(&fs).await?;
                Self::default()
            }
            Err(e) => return Err(e),
        };
        fs.unmount().await?;
        disk.flush()
            .map_err(|_| FsError::Io(embedded_io_async::ErrorKind::Other))?;
        Ok(cfg)
    }

    pub fn parse(text: &[u8]) -> Self {
        let mut cfg = Self::default();
        // Invalid UTF-8 (e.g. a truncated multi-byte character): use the valid start
        let text = match core::str::from_utf8(text) {
            Ok(text) => text,
            Err(e) => core::str::from_utf8(&text[..e.valid_up_to()]).unwrap_or(""),
        };
        // Byte order mark, as some Windows editors write it
        let text = text.trim_start_matches('\u{feff}');
        for yaml::Entry {
            section,
            key,
            value,
        } in yaml::entries(text)
        {
            match (section, key) {
                (Some("demo"), "sound") => set(&mut cfg.demo.sound, parse_bool(value)),
                (Some("demo"), "spin_speed") => set(
                    &mut cfg.demo.spin_speed,
                    value.parse().ok().filter(|v| (0.0..=1.0).contains(v)),
                ),
                (Some("demo"), "rgb_brightness") => set(
                    &mut cfg.demo.rgb_brightness,
                    value.parse().ok().filter(|&v| v <= 31),
                ),
                (Some("log"), "enabled") => set(&mut cfg.log.enabled, parse_bool(value)),
                (Some("log"), "period_ms") => set(
                    &mut cfg.log.period_ms,
                    value.parse().ok().filter(|&v| v >= 1),
                ),
                (Some("log"), "flush_ms") => set(
                    &mut cfg.log.flush,
                    value
                        .parse()
                        .ok()
                        .filter(|&v| v >= 100)
                        .map(Duration::from_millis),
                ),
                _ => {}
            }
        }
        cfg
    }
}

/// Sets `field` to a valid `value`, keeping the default otherwise
fn set<T>(field: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *field = value;
    }
}

/// Reads the config file into `buf` (at most its length), returning the number
/// of bytes read
pub async fn read_text(fs: &Fs<'_>, buf: &mut [u8]) -> Result<usize, FsError> {
    let mut file = fs.root_dir().open_file(FILE_NAME).await?;
    let mut len = 0;
    while len < buf.len() {
        match file.read(&mut buf[len..]).await? {
            0 => break,
            n => len += n,
        }
    }
    Ok(len)
}

/// Writes the config file with the defaults and explanations
pub async fn write_default(fs: &Fs<'_>) -> Result<(), FsError> {
    write_text(fs, DEFAULT_FILE.as_bytes()).await
}

/// Replaces the config file's content with `text`
pub async fn write_text(fs: &Fs<'_>, text: &[u8]) -> Result<(), FsError> {
    let mut file = fs.root_dir().create_file(FILE_NAME).await?;
    file.truncate().await?;
    file.write_all(text).await?;
    file.flush().await
}

/// YAML 1.2 booleans, plus the YAML 1.1 forms people still write
fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "True" | "TRUE" | "yes" | "on" => Some(true),
        "false" | "False" | "FALSE" | "no" | "off" => Some(false),
        _ => None,
    }
}
