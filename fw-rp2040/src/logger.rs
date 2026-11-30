//! Binary log file for each run in robot mode: `LOG001.BIN`, `LOG002.BIN`, ...
//!
//! Format (little endian), read by `tools/read_log.py`:
//! - header: magic `3PIL`, version `u16` (1), reserved `u16` (0)
//! - records: time since boot in ms `u32`, kind `u8`, payload length `u8`, payload
//!
//! Record kinds and payloads:
//! - 1, battery: battery voltage after the power switch in mV `u16`
//!
//! The file is written to flash every `flush_interval`, so a power-off loses
//! at most that much of the log.

use embassy_time::{Duration, Instant};
use embedded_io_async::Write;

use crate::flash_disk::{Fs, FsError, FsFile};

const MAGIC: &[u8; 4] = b"3PIL";
const VERSION: u16 = 1;

/// Highest log file number (3 digits)
const MAX_NUMBER: u16 = 999;

/// Record time (`u32`), kind (`u8`), payload length (`u8`)
const RECORD_HEADER_SIZE: usize = 6;

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Kind {
    Battery = 1,
}

pub struct Logger<'f, 'a> {
    file: FsFile<'f, 'a>,
    flush_interval: Duration,
    next_flush: Instant,
}

impl<'f, 'a> Logger<'f, 'a> {
    /// Creates the next log file (one number above the highest existing one)
    pub async fn create(fs: &'f Fs<'a>, flush_interval: Duration) -> Result<Self, FsError> {
        let number = highest_number(fs).await? + 1;
        if number > MAX_NUMBER {
            return Err(FsError::AlreadyExists);
        }
        let name = file_name(number);
        let name = core::str::from_utf8(&name).map_err(|_| FsError::InvalidInput)?;
        let mut file = fs.root_dir().create_file(name).await?;

        let mut header = [0; 8];
        header[..4].copy_from_slice(MAGIC);
        header[4..6].copy_from_slice(&VERSION.to_le_bytes());
        file.write_all(&header).await?;
        file.flush().await?;

        Ok(Self {
            file,
            flush_interval,
            next_flush: Instant::now() + flush_interval,
        })
    }

    /// Logs the battery voltage
    pub async fn battery(&mut self, millivolts: u32) -> Result<(), FsError> {
        let millivolts = millivolts.min(u16::MAX.into()) as u16;
        self.record(Kind::Battery, &millivolts.to_le_bytes()).await
    }

    /// Appends a record, and writes the file to flash when due
    pub async fn record(&mut self, kind: Kind, payload: &[u8]) -> Result<(), FsError> {
        let len = u8::try_from(payload.len()).map_err(|_| FsError::InvalidInput)?;
        let now = Instant::now();
        // Wraps after 49 days
        let time = now.as_millis() as u32;

        let mut record = [0; RECORD_HEADER_SIZE + u8::MAX as usize];
        record[..4].copy_from_slice(&time.to_le_bytes());
        record[4] = kind as u8;
        record[5] = len;
        record[RECORD_HEADER_SIZE..][..payload.len()].copy_from_slice(payload);
        self.file
            .write_all(&record[..RECORD_HEADER_SIZE + payload.len()])
            .await?;

        if now >= self.next_flush {
            self.flush().await?;
        }
        Ok(())
    }

    /// Writes the file (data and size) to flash
    pub async fn flush(&mut self) -> Result<(), FsError> {
        self.next_flush = Instant::now() + self.flush_interval;
        self.file.flush().await
    }
}

/// Highest number of an existing log file, 0 if there is none
async fn highest_number(fs: &Fs<'_>) -> Result<u16, FsError> {
    let mut highest = 0;
    let mut entries = fs.root_dir().iter();
    while let Some(entry) = entries.next().await {
        if let Some(number) = parse_file_name(entry?.short_file_name_as_bytes()) {
            highest = highest.max(number);
        }
    }
    Ok(highest)
}

/// `LOGnnn.BIN` for `number` (at most 999)
fn file_name(number: u16) -> [u8; 10] {
    let mut name = *b"LOG000.BIN";
    let mut value = number;
    for digit in name[3..6].iter_mut().rev() {
        *digit = b'0' + (value % 10) as u8;
        value /= 10;
    }
    name
}

/// Number of a `LOGnnn.BIN` file name (8.3 names are upper case)
fn parse_file_name(name: &[u8]) -> Option<u16> {
    let digits = name.strip_prefix(b"LOG")?.strip_suffix(b".BIN")?;
    if digits.len() != 3 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(
        digits
            .iter()
            .fold(0, |n, digit| n * 10 + u16::from(digit - b'0')),
    )
}
