//! Log file `LOG.BIN`, written directly to flash
//!
//! `LOG.BIN` has a fixed place and size (see `layout`). Each start in logging
//! mode overwrites it: the part the previous run wrote is erased at start (the
//! rest is still erased), then entries are programmed into the erased flash.
//! Nothing is erased while running, and nothing outside `LOG.BIN` is written.
//!
//! The log describes itself, like the Crazyflie's uSD deck event log: the
//! header lists the event types with their variable names and types, so a
//! reader (`tools/read_log.py`) parses any log without knowing which events the
//! firmware had. Format (little endian, no padding):
//! - header: magic `XNRF`, format version `u16` (1), number of event types `u8`
//! - per event type: id `u8`, name, number of variables `u8`, then each
//!   variable as `name(T)`; every string ends with a NUL byte. `T` is a Python
//!   `struct` type character: `b`/`B` (i8/u8), `h`/`H` (i16/u16), `i`/`I`
//!   (i32/u32), `f` (f32)
//! - entries: event id `u8`, time since boot in µs `u32`, then the variables
//!   in header order (fixed size per event type). The time wraps every
//!   2^32 µs (71.6 minutes): readers add 2^32 when it goes back. Log some
//!   event more often than that (the heartbeat does).
//! - then erased flash (`0xFF`): event id `0xFF` ends the log
//!
//! Unlike the Crazyflie format there is no CRC at the end: the log has no end
//! that is written, it is cut off where the board was switched off.
//!
//! Entries are at most 256 bytes and event ids are below 255, so every 256-byte
//! flash page holds the id of some entry, which is never `0xFF`
//! (header pages hold text and small numbers): only pages after the end of the
//! log are fully erased. That is how the next start finds the end.
//!
//! Event types are declared in [`events!`] below; each gets a method on
//! [`Logger`] that writes one entry.
//!
//! The format is the same as the 3pi+ 2040's (`fw-rp2040`, branch `usb-msc`)
//! apart from the magic, so `tools/read_log.py` reads both.

use embassy_time::{Duration, Instant};

use super::flash_disk::{self, BLOCK_SIZE, FlashDisk, PAGE_SIZE, SECTOR_SIZE};
use super::layout::{LOG_OFFSET, LOG_SIZE};

const MAGIC: &[u8; 4] = b"XNRF";
const VERSION: u16 = 1;

/// Event id (`u8`), time (`u32`)
const ENTRY_HEADER_SIZE: usize = 5;
const MAX_PAYLOAD: usize = PAGE_SIZE - ENTRY_HEADER_SIZE;

const PAGE: u32 = PAGE_SIZE as u32;
const SECTOR: u32 = SECTOR_SIZE as u32;
const BLOCK: u32 = BLOCK_SIZE;

/// Declares the event types: for each, `id method { variable: type, ... }`
/// adds `Logger::method(variable, ...)`, which logs one entry, and the event's
/// description in the log header (name = method name).
macro_rules! events {
    ($(
        $(#[$doc:meta])*
        $id:literal $name:ident { $($variable:ident : $type:ty),* $(,)? }
    )*) => {
        const EVENTS: &[Event] = &[$(
            Event {
                id: $id,
                name: stringify!($name),
                variables: &[$((stringify!($variable), <$type as Variable>::TYPE)),*],
                size: 0 $(+ <$type as Variable>::SIZE)*,
            },
        )*];

        impl Logger<'_> {
            $(
                $(#[$doc])*
                #[allow(clippy::too_many_arguments)]
                pub async fn $name(&mut self, $($variable: $type),*) -> Result<(), LogError> {
                    const SIZE: usize = 0 $(+ <$type as Variable>::SIZE)*;
                    let mut payload = [0u8; SIZE];
                    let mut _at = 0;
                    $(
                        $variable.write(&mut payload[_at..]);
                        _at += <$type as Variable>::SIZE;
                    )*
                    self.entry($id, &payload).await
                }
            )*
        }
    };
}

events! {
    /// Example event: a counter, logged at a fixed rate. Also keeps the gaps
    /// between entries far below the 71.6 minutes after which the time wraps.
    1 heartbeat { count: u32 }
}

struct Event {
    id: u8,
    name: &'static str,
    /// Name and type character of each variable
    variables: &'static [(&'static str, u8)],
    /// Payload size in bytes
    size: usize,
}

// Checked at compile time: ids unique and below 255, counts fit a `u8`,
// entries fit a page
const _: () = {
    assert!(EVENTS.len() < 0xFF, "too many event types");
    let mut i = 0;
    while i < EVENTS.len() {
        assert!(EVENTS[i].variables.len() <= 0xFF, "too many variables");
        assert!(EVENTS[i].id < 0xFF, "event ids must be below 255");
        assert!(EVENTS[i].size <= MAX_PAYLOAD, "event payload too large");
        let mut j = i + 1;
        while j < EVENTS.len() {
            assert!(EVENTS[i].id != EVENTS[j].id, "duplicate event id");
            j += 1;
        }
        i += 1;
    }
};

/// A type that can be a logged variable
trait Variable {
    /// Python `struct` type character
    const TYPE: u8;
    const SIZE: usize;
    /// Writes the value (little endian) to the start of `out`
    fn write(self, out: &mut [u8]);
}

macro_rules! variable {
    ($($type:ty => $char:literal),*) => {$(
        impl Variable for $type {
            const TYPE: u8 = $char;
            const SIZE: usize = core::mem::size_of::<$type>();
            fn write(self, out: &mut [u8]) {
                out[..Self::SIZE].copy_from_slice(&self.to_le_bytes());
            }
        }
    )*};
}

variable!(i8 => b'b', u8 => b'B', i16 => b'h', u16 => b'H', i32 => b'i', u32 => b'I', f32 => b'f');

#[derive(Debug)]
pub enum LogError {
    Flash,
    /// `LOG.BIN` is full
    Full,
}

impl From<flash_disk::Error> for LogError {
    fn from(_: flash_disk::Error) -> Self {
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
    pub async fn start(
        disk: &'d mut FlashDisk,
        flush_interval: Duration,
    ) -> Result<Self, LogError> {
        erase_previous_log(disk).await?;
        let mut logger = Self {
            disk,
            page: [0xFF; PAGE_SIZE],
            page_start: 0,
            filled: 0,
            programmed: 0,
            flush_interval,
            next_flush: Instant::now() + flush_interval,
        };
        logger.write_header().await?;
        logger.flush().await?;
        Ok(logger)
    }

    async fn write_header(&mut self) -> Result<(), LogError> {
        self.append(MAGIC).await?;
        self.append(&VERSION.to_le_bytes()).await?;
        self.append(&[EVENTS.len() as u8]).await?;
        for event in EVENTS {
            self.append(&[event.id]).await?;
            self.append(event.name.as_bytes()).await?;
            self.append(&[0, event.variables.len() as u8]).await?;
            for &(name, type_char) in event.variables {
                self.append(name.as_bytes()).await?;
                self.append(&[b'(', type_char, b')', 0]).await?;
            }
        }
        Ok(())
    }

    /// Appends an entry, and writes to flash when due
    async fn entry(&mut self, id: u8, payload: &[u8]) -> Result<(), LogError> {
        let size = ENTRY_HEADER_SIZE + payload.len();
        let used = self.page_start as usize + self.filled;
        if used + size > LOG_SIZE as usize {
            return Err(LogError::Full);
        }

        let now = Instant::now();
        let mut header = [0; ENTRY_HEADER_SIZE];
        header[0] = id;
        // Wraps every 71.6 minutes, see the format above
        header[1..].copy_from_slice(&(now.as_micros() as u32).to_le_bytes());
        self.append(&header).await?;
        self.append(payload).await?;

        if now >= self.next_flush {
            self.flush().await?;
        }
        Ok(())
    }

    /// Programs the logged data not yet in flash (a partly filled page is
    /// topped up later, see [`FlashDisk::program`])
    pub async fn flush(&mut self) -> Result<(), LogError> {
        self.next_flush = Instant::now() + self.flush_interval;
        if self.programmed < self.filled {
            let offset = LOG_OFFSET + self.page_start + self.programmed as u32;
            self.disk
                .program(offset, &self.page[self.programmed..self.filled])
                .await?;
            self.programmed = self.filled;
        }
        Ok(())
    }

    async fn append(&mut self, mut bytes: &[u8]) -> Result<(), LogError> {
        while !bytes.is_empty() {
            let n = bytes.len().min(PAGE_SIZE - self.filled);
            self.page[self.filled..self.filled + n].copy_from_slice(&bytes[..n]);
            self.filled += n;
            bytes = &bytes[n..];
            if self.filled == PAGE_SIZE {
                self.flush().await?;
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
async fn erase_previous_log(disk: &mut FlashDisk) -> Result<(), flash_disk::Error> {
    let used = used_pages(disk).await? * PAGE;
    let mut end = used.next_multiple_of(SECTOR);
    while end > 0 {
        let block_start = (end - 1) / BLOCK * BLOCK;
        // A block erase takes as long as a sector erase (~8 ms), and the rest
        // of the block is erased anyway
        let chunk_end = if end - block_start > SECTOR {
            block_start + BLOCK
        } else {
            end
        };
        disk.erase(LOG_OFFSET + block_start, chunk_end - block_start)
            .await?;
        end = block_start;
    }
    Ok(())
}

/// Number of pages before the first erased one (binary search: written pages
/// come first)
async fn used_pages(disk: &mut FlashDisk) -> Result<u32, flash_disk::Error> {
    let (mut low, mut high) = (0, LOG_SIZE / PAGE);
    let mut page = [0; PAGE_SIZE];
    while low < high {
        let mid = low + (high - low) / 2;
        disk.read(LOG_OFFSET + mid * PAGE, &mut page).await?;
        if page.iter().all(|&b| b == 0xFF) {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    Ok(low)
}
