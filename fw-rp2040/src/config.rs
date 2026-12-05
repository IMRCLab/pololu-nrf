//! Robot configuration from `CONFIG.TXT` on the drive
//!
//! One `key = value` per line; `#` starts a comment. Unknown keys and invalid
//! values are ignored (the default is used). Only the first `MAX_SIZE` bytes are
//! read. A missing file is created with the defaults, so it can be edited from
//! the PC.

use embassy_time::Duration;
use embedded_io_async::{Read, Write};

use crate::flash_disk::{Fs, FsError};

/// 8.3 name (upper case: no long file name entry needed)
const FILE_NAME: &str = "CONFIG.TXT";

/// Longer files are only read up to this size
pub const MAX_SIZE: usize = 2048;

const DEFAULT_FILE: &str = "\
# 3pi+ 2040 configuration, read when the robot starts in robot mode.
# One `key = value` per line; `#` starts a comment.
# Unknown keys and invalid values are ignored (the default is used).

# Write LOG.BIN (overwritten at each start in robot mode): motor PWM and
# encoder counts, battery voltage once per second. on or off
log = on

# Time between motor log entries in ms (10 = 100 Hz, at least 1). Each entry
# takes 17 bytes: at 10 ms, LOG.BIN holds about 2.2 hours.
log_period_ms = 10

# Time between writes of the log to flash, in ms. At most this much of the log
# is lost when the robot is switched off.
log_flush_ms = 200
";

pub struct Config {
    /// Write a log file
    pub log: bool,
    /// Time between motor log entries
    pub log_period: Duration,
    /// Time between writes of the log to flash
    pub log_flush: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            log: true,
            log_period: Duration::from_millis(10),
            log_flush: Duration::from_millis(200),
        }
    }
}

impl Config {
    /// Reads `CONFIG.TXT`, creating it with the defaults if it is missing.
    /// Without a readable file, the defaults are used.
    pub async fn load(fs: &Fs<'_>) -> Self {
        let mut buf = [0; MAX_SIZE];
        match read_text(fs, &mut buf).await {
            Ok(len) => Self::parse(&buf[..len]),
            Err(FsError::NotFound) => {
                let _ = write_default(fs).await;
                Self::default()
            }
            Err(_) => Self::default(),
        }
    }

    pub fn parse(text: &[u8]) -> Self {
        let mut config = Self::default();
        // Invalid UTF-8 (e.g. a truncated multi-byte character): use the valid start
        let text = match core::str::from_utf8(text) {
            Ok(text) => text,
            Err(e) => core::str::from_utf8(&text[..e.valid_up_to()]).unwrap_or(""),
        };
        // Byte order mark, as some Windows editors write it
        let text = text.trim_start_matches('\u{feff}');
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("");
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "log" => config.log = parse_bool(value).unwrap_or(config.log),
                "log_period_ms" => {
                    config.log_period = parse_millis(value, 1).unwrap_or(config.log_period)
                }
                "log_flush_ms" => {
                    config.log_flush = parse_millis(value, 100).unwrap_or(config.log_flush)
                }
                _ => {}
            }
        }
        config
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

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// Parses a time in ms of at least `min`
fn parse_millis(value: &str, min: u64) -> Option<Duration> {
    let millis: u64 = value.parse().ok()?;
    (millis >= min).then(|| Duration::from_millis(millis))
}
