//! Log file `LOG.BIN`, written directly to flash
//!
//! `LOG.BIN` has a fixed place and size (see `layout`). Each start in robot
//! mode overwrites it: the part the previous run wrote is erased at start (the
//! rest is still erased), then records are programmed into the erased flash.
//! Nothing is erased while running, and nothing outside `LOG.BIN` is written.
//!
//! Format (little endian), read by `tools/read_log.py`:
//! - header: magic `3PIL`, version `u16` (2), reserved `u16` (0)
//! - records: time since boot in ms `u32`, kind `u8`, payload length `u8`, payload
//! - then erased flash (`0xFF`): kind `0xFF` ends the log
//!
//! Record kinds and payloads:
//! - 1, battery: battery voltage after the power switch in mV `u16` (not
//!   logged anymore; readers still know it)
//! - 2, motors (every `log_period_ms`): applied PWM duty cycle left, right `i16` (signed by
//!   direction, 10000 = full duty), encoder counts left, right `i32`
//!
//! Records are at most 256 bytes, so every 256-byte flash page holds the kind
//! byte of some record, which is never `0xFF`: only pages after the end of the
//! log are fully erased. That is how the next start finds the end.

use embassy_rp::flash::{self, ERASE_SIZE, PAGE_SIZE};
use embassy_time::{Duration, Instant};

use crate::flash_disk::FlashDisk;
use crate::layout::{LOG_OFFSET, LOG_SIZE};

const MAGIC: &[u8; 4] = b"3PIL";
const VERSION: u16 = 2;

/// Record time (`u32`), kind (`u8`), payload length (`u8`)
const RECORD_HEADER_SIZE: usize = 6;
const MAX_PAYLOAD: usize = PAGE_SIZE - RECORD_HEADER_SIZE;

const PAGE: u32 = PAGE_SIZE as u32;
const SECTOR: u32 = ERASE_SIZE as u32;
const BLOCK: u32 = 64 * 1024;

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Kind {
    Motors = 2,
}

#[derive(Debug)]
pub enum LogError {
    Flash,
    /// `LOG.BIN` is full
    Full,
    /// Payload longer than `MAX_PAYLOAD`
    TooLong,
}

impl From<flash::Error> for LogError {
    fn from(_: flash::Error) -> Self {
        LogError::Flash
    }
}

pub struct Logger<'d> {
    disk: &'d mut FlashDisk,
    /// Page being filled
    page: [u8; PAGE_SIZE],
    /// Log offset of `page`
    page_start: u32,
    /// Bytes in `page`
    filled: usize,
    /// Bytes of `page` already programmed to flash
    programmed: usize,
    flush_interval: Duration,
    next_flush: Instant,
}

impl<'d> Logger<'d> {
    /// Erases what the previous run wrote and starts a new log, written to
    /// flash every `flush_interval`
    pub fn start(disk: &'d mut FlashDisk, flush_interval: Duration) -> Result<Self, LogError> {
        erase_previous_log(disk)?;
        let mut logger = Self {
            disk,
            page: [0xFF; PAGE_SIZE],
            page_start: 0,
            filled: 0,
            programmed: 0,
            flush_interval,
            next_flush: Instant::now() + flush_interval,
        };
        let mut header = [0; 8];
        header[..4].copy_from_slice(MAGIC);
        header[4..6].copy_from_slice(&VERSION.to_le_bytes());
        logger.append(&header)?;
        logger.flush()?;
        Ok(logger)
    }

    /// Logs the motors: applied PWM `(left, right)` and encoder counts
    /// `(left, right)`
    pub fn motors(&mut self, pwm: (i16, i16), counts: (i32, i32)) -> Result<(), LogError> {
        let mut payload = [0; 12];
        payload[0..2].copy_from_slice(&pwm.0.to_le_bytes());
        payload[2..4].copy_from_slice(&pwm.1.to_le_bytes());
        payload[4..8].copy_from_slice(&counts.0.to_le_bytes());
        payload[8..12].copy_from_slice(&counts.1.to_le_bytes());
        self.record(Kind::Motors, &payload)
    }

    /// Appends a record, and writes to flash when due
    pub fn record(&mut self, kind: Kind, payload: &[u8]) -> Result<(), LogError> {
        if payload.len() > MAX_PAYLOAD {
            return Err(LogError::TooLong);
        }
        let size = RECORD_HEADER_SIZE + payload.len();
        let used = self.page_start as usize + self.filled;
        if used + size > LOG_SIZE as usize {
            return Err(LogError::Full);
        }

        let now = Instant::now();
        // Wraps after 49 days
        let time = now.as_millis() as u32;
        let mut header = [0; RECORD_HEADER_SIZE];
        header[..4].copy_from_slice(&time.to_le_bytes());
        header[4] = kind as u8;
        header[5] = payload.len() as u8;
        self.append(&header)?;
        self.append(payload)?;

        if now >= self.next_flush {
            self.flush()?;
        }
        Ok(())
    }

    /// Programs the logged data not yet in flash (a partly filled page is
    /// topped up later: programming only clears bits)
    pub fn flush(&mut self) -> Result<(), LogError> {
        self.next_flush = Instant::now() + self.flush_interval;
        if self.programmed < self.filled {
            let offset = LOG_OFFSET + self.page_start + self.programmed as u32;
            self.disk
                .program(offset, &self.page[self.programmed..self.filled])?;
            self.programmed = self.filled;
        }
        Ok(())
    }

    fn append(&mut self, mut bytes: &[u8]) -> Result<(), LogError> {
        while !bytes.is_empty() {
            let n = bytes.len().min(PAGE_SIZE - self.filled);
            self.page[self.filled..self.filled + n].copy_from_slice(&bytes[..n]);
            self.filled += n;
            bytes = &bytes[n..];
            if self.filled == PAGE_SIZE {
                self.flush()?;
                self.page = [0xFF; PAGE_SIZE];
                self.page_start += PAGE;
                self.filled = 0;
                self.programmed = 0;
            }
        }
        Ok(())
    }
}

/// Erases the pages the previous run wrote, from the end backwards: if power
/// fails meanwhile, the log is still "data, then erased" for the next start.
fn erase_previous_log(disk: &mut FlashDisk) -> Result<(), flash::Error> {
    let used = used_pages(disk)? * PAGE;
    let mut end = used.next_multiple_of(SECTOR);
    while end > 0 {
        let block_start = (end - 1) / BLOCK * BLOCK;
        // A block erase (~150 ms) is faster than more than three sector
        // erases (~45 ms each), and the rest of the block is erased anyway
        let chunk_end = if end - block_start > 3 * SECTOR {
            block_start + BLOCK
        } else {
            end
        };
        disk.erase(LOG_OFFSET + block_start, chunk_end - block_start)?;
        end = block_start;
    }
    Ok(())
}

/// Number of pages before the first erased one (binary search: written pages
/// come first)
fn used_pages(disk: &mut FlashDisk) -> Result<u32, flash::Error> {
    let (mut low, mut high) = (0, LOG_SIZE / PAGE);
    let mut page = [0; PAGE_SIZE];
    while low < high {
        let mid = low + (high - low) / 2;
        disk.read(LOG_OFFSET + mid * PAGE, &mut page)?;
        if page.iter().all(|&b| b == 0xFF) {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    Ok(low)
}
