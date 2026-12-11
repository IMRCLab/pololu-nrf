//! Drive (FAT volume) on the XIAO's external 2 MiB QSPI flash (Puya P25Q16H)
//!
//! The drive is the whole chip. Flash is erased in 4 KiB sectors, but USB and
//! the FAT library write smaller pieces. Writes therefore go to a one-sector
//! cache that is written to flash when another sector is touched or on
//! `flush()`. The log bypasses the cache: it erases and programs flash directly
//! ([`FlashDisk::erase`], [`FlashDisk::program`]).
//!
//! The nRF52840 QSPI peripheral moves data by DMA: flash addresses, lengths and
//! RAM buffers must be 4-byte aligned. Unaligned accesses go through a small
//! aligned buffer.

use embassy_nrf::pac;
use embassy_nrf::pac::qspi::vals::Len;
use embassy_nrf::peripherals::QSPI;
use embassy_nrf::qspi::{self, Frequency, Qspi, ReadOpcode, WriteOpcode};
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::Timer;
use embedded_io_async::{ErrorKind, ErrorType, Read, Seek, SeekFrom, Write};

bind_interrupts!(struct Irqs {
    QSPI => qspi::InterruptHandler<QSPI>;
});

/// Flash chip size
pub const DISK_SIZE: u32 = 2 * 1024 * 1024;

/// Erase sector
pub const SECTOR_SIZE: usize = 4096;
/// Program page: one program operation must not cross a page boundary
pub const PAGE_SIZE: usize = 256;
/// Erase block (one 64 KiB erase takes as long as one 4 KiB erase: ~8 ms)
pub const BLOCK_SIZE: u32 = 64 * 1024;

/// JEDEC ID of the P25Q16H: Puya, 16 Mbit
const JEDEC_ID: [u8; 3] = [0x85, 0x60, 0x15];

const CMD_READ_ID: u8 = 0x9F;
const CMD_READ_STATUS_1: u8 = 0x05;
const CMD_READ_STATUS_2: u8 = 0x35;
const CMD_WRITE_STATUS: u8 = 0x01;
/// Status register 1: block protect bits BP0-BP4 (S2-S6) and SRP0 (S7).
/// Protected blocks silently ignore erases and programs.
const STATUS_1_PROTECT: u8 = 0xFC;
/// Status register 2: quad enable (S9), non-volatile. Unused for transfers
/// (single data line), but it turns the chip's WP# and HOLD# functions off
/// (pins IO2 and IO3), so they can't block anything.
const STATUS_2_QE: u8 = 1 << 1;
/// Status register 2: SRP1 (S8) and CMP (S14, inverts the block protection)
const STATUS_2_PROTECT: u8 = (1 << 0) | (1 << 6);

/// The drive, shared between USB and the firmware
pub type SharedDisk = Mutex<CriticalSectionRawMutex, FlashDisk>;

pub type Error = qspi::Error;

#[repr(C, align(4))]
struct Aligned<const N: usize>([u8; N]);

pub struct FlashDisk {
    qspi: Qspi<'static>,
    /// Copy of sector `cached`, possibly with changes not yet in flash
    cache: Aligned<SECTOR_SIZE>,
    /// Index of the cached sector
    cached: Option<u32>,
    /// The cache has changes not yet in flash
    dirty: bool,
    /// For unaligned reads and programs
    bounce: Aligned<PAGE_SIZE>,
}

/// Why the flash couldn't be set up
#[derive(Debug)]
pub enum InitError {
    /// Not the expected chip (or none): the JEDEC ID didn't match
    WrongChip,
    Qspi(Error),
}

impl From<Error> for InitError {
    fn from(error: Error) -> Self {
        InitError::Qspi(error)
    }
}

impl FlashDisk {
    /// Sets up QSPI on the XIAO's flash pins, checks the chip and clears its
    /// write protection
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        qspi: Peri<'static, QSPI>,
        sck: Peri<'static, peripherals::P0_21>,
        csn: Peri<'static, peripherals::P0_25>,
        io0: Peri<'static, peripherals::P0_20>,
        io1: Peri<'static, peripherals::P0_24>,
        io2: Peri<'static, peripherals::P0_22>,
        io3: Peri<'static, peripherals::P0_23>,
    ) -> Result<Self, InitError> {
        let mut config = qspi::Config::default();
        config.capacity = DISK_SIZE;
        config.frequency = Frequency::M32;
        // Single data line (0x0B, 0x02): 4 MB/s at 32 MHz is plenty for
        // full-speed USB (at most ~1 MB/s), and programming a page takes ~2 ms
        // anyway. Quad mode (`Read4io` 0xEB, `Pp4o` 0x32) was tried on a
        // XIAO nRF52840 Plus: the drive read back wrong.
        config.read_opcode = ReadOpcode::Fastread;
        config.write_opcode = WriteOpcode::Pp;
        let mut qspi = Qspi::new(qspi, Irqs, sck, csn, io0, io1, io2, io3, config);

        let mut id = [0; 3];
        qspi.custom_instruction(CMD_READ_ID, &[], &mut id).await?;
        if id != JEDEC_ID {
            return Err(InitError::WrongChip);
        }

        // No write protection, QE set. The bits are non-volatile: written
        // once per board. Status registers 1 and 2 are written together.
        let mut status_1 = [0; 1];
        let mut status_2 = [0; 1];
        qspi.custom_instruction(CMD_READ_STATUS_1, &[], &mut status_1)
            .await?;
        qspi.custom_instruction(CMD_READ_STATUS_2, &[], &mut status_2)
            .await?;
        if status_1[0] & STATUS_1_PROTECT != 0
            || status_2[0] & STATUS_2_PROTECT != 0
            || status_2[0] & STATUS_2_QE == 0
        {
            let status = [0, STATUS_2_QE];
            qspi.custom_instruction(CMD_WRITE_STATUS, &status, &mut [])
                .await?;
            // The next instruction waits until the write is done (WIP)
            qspi.custom_instruction(CMD_READ_STATUS_2, &[], &mut status_2)
                .await?;
        }

        Ok(Self {
            qspi,
            cache: Aligned([0; SECTOR_SIZE]),
            cached: None,
            dirty: false,
            bounce: Aligned([0; PAGE_SIZE]),
        })
    }

    /// Reads `buf.len()` bytes from offset `offset`
    pub async fn read(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Error> {
        check_range(offset, buf.len())?;
        let mut done = 0;
        while done < buf.len() {
            let pos = offset + done as u32;
            let (sector, start, len) = split(pos, buf.len() - done);
            let part = &mut buf[done..done + len];
            if self.cached == Some(sector) {
                part.copy_from_slice(&self.cache.0[start..start + len]);
            } else {
                self.read_flash(pos, part).await?;
            }
            done += len;
        }
        Ok(())
    }

    /// Writes `data` to offset `offset` (into the cache)
    pub async fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Error> {
        check_range(offset, data.len())?;
        let mut done = 0;
        while done < data.len() {
            let (sector, start, len) = split(offset + done as u32, data.len() - done);
            if self.cached != Some(sector) {
                self.flush().await?;
                // A partly written sector keeps the rest of its contents
                if len < SECTOR_SIZE {
                    let base = sector * SECTOR_SIZE as u32;
                    self.qspi.read(base, &mut self.cache.0).await?;
                }
                self.cached = Some(sector);
            }
            self.cache.0[start..start + len].copy_from_slice(&data[done..done + len]);
            self.dirty = true;
            done += len;
        }
        Ok(())
    }

    /// Writes the cached sector to flash, if it has changes
    pub async fn flush(&mut self) -> Result<(), Error> {
        let Some(sector) = self.cached.filter(|_| self.dirty) else {
            return Ok(());
        };
        let base = sector * SECTOR_SIZE as u32;
        // Hosts often rewrite unchanged data: save the erase (time and wear)
        if !self.flash_matches_cache(base).await? {
            self.qspi.erase(base).await?;
            for (i, page) in self.cache.0.chunks(PAGE_SIZE).enumerate() {
                self.qspi.write(base + (i * PAGE_SIZE) as u32, page).await?;
            }
        }
        self.dirty = false;
        Ok(())
    }

    /// Erases `len` bytes at offset `offset` (multiples of 4 KiB), bypassing
    /// the cache. Aligned 64 KiB blocks use the block erase.
    pub async fn erase(&mut self, offset: u32, len: u32) -> Result<(), Error> {
        check_range(offset, len as usize)?;
        assert!(
            offset.is_multiple_of(SECTOR_SIZE as u32) && len.is_multiple_of(SECTOR_SIZE as u32)
        );
        self.drop_cached(offset, len).await?;
        let end = offset + len;
        let mut pos = offset;
        while pos < end {
            if pos.is_multiple_of(BLOCK_SIZE) && end - pos >= BLOCK_SIZE {
                self.erase_block(pos).await?;
                pos += BLOCK_SIZE;
            } else {
                self.qspi.erase(pos).await?;
                pos += SECTOR_SIZE as u32;
            }
        }
        Ok(())
    }

    /// Programs `data` at offset `offset` without erasing, bypassing the cache.
    /// The area must be erased (bytes before `offset` may be programmed).
    ///
    /// Programs move whole words, so unaligned data is padded. The P25Q16H
    /// doesn't leave programmed bytes alone when they are programmed with
    /// `0xFF` (they read back as `0xFF`), unlike common NOR flash. So the bytes
    /// before `offset` in its first word are padded with what flash holds;
    /// only the bytes after the end of `data` (still erased) with `0xFF`.
    pub async fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), Error> {
        check_range(offset, data.len())?;
        self.drop_cached(offset, data.len() as u32).await?;
        let end = offset + data.len() as u32;
        let mut pos = offset;
        while pos < end {
            // Up to the end of the page or of `data`, in whole words
            let start = pos & !3;
            let page_end = (start / PAGE_SIZE as u32 + 1) * PAGE_SIZE as u32;
            let chunk_end = end.min(page_end);
            let words_end = chunk_end.next_multiple_of(4);
            let buf = &mut self.bounce.0[..(words_end - start) as usize];
            buf.fill(0xFF);
            let skip = (pos - start) as usize;
            if skip > 0 {
                self.qspi.read(start, &mut buf[..4]).await?;
                buf[skip..4].fill(0xFF);
            }
            let len = (chunk_end - pos) as usize;
            let from = (pos - offset) as usize;
            buf[skip..skip + len].copy_from_slice(&data[from..from + len]);
            self.qspi.write(start, buf).await?;
            pos = chunk_end;
        }
        Ok(())
    }

    /// 64 KiB block erase. The embassy driver only offers 4 KiB erases (16x
    /// slower for a block), so this starts the erase on the peripheral directly.
    /// The driver isn't busy: it waits for its own operations to end.
    async fn erase_block(&mut self, address: u32) -> Result<(), Error> {
        let r = pac::QSPI;
        r.erase().ptr().write_value(address);
        r.erase().len().write(|w| w.set_len(Len::_64kb));
        r.events_ready().write_value(0);
        r.tasks_erasestart().write_value(1);
        while r.events_ready().read() == 0 {
            Timer::after_micros(500).await;
        }
        // The erase command is out, the erase itself takes ~8 ms (at most
        // 20 ms). This instruction waits for it (write in progress bit).
        let mut status = [0; 1];
        self.qspi
            .custom_instruction(CMD_READ_STATUS_1, &[], &mut status)
            .await
    }

    /// Reads flash (no cache) into `buf`, through the aligned buffer if needed
    async fn read_flash(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Error> {
        let aligned = offset.is_multiple_of(4)
            && buf.len().is_multiple_of(4)
            && (buf.as_ptr() as usize).is_multiple_of(4);
        if aligned {
            return self.qspi.read(offset, buf).await;
        }
        let mut done = 0;
        while done < buf.len() {
            let pos = offset + done as u32;
            let start = pos & !3;
            let skip = (pos - start) as usize;
            let len = (buf.len() - done).min(PAGE_SIZE - skip);
            let words = (skip + len).next_multiple_of(4);
            self.qspi.read(start, &mut self.bounce.0[..words]).await?;
            buf[done..done + len].copy_from_slice(&self.bounce.0[skip..skip + len]);
            done += len;
        }
        Ok(())
    }

    /// Writes out and forgets the cached sector if it overlaps `len` bytes at
    /// offset `offset`
    async fn drop_cached(&mut self, offset: u32, len: u32) -> Result<(), Error> {
        if let Some(sector) = self.cached {
            let start = sector * SECTOR_SIZE as u32;
            if start < offset + len && offset < start + SECTOR_SIZE as u32 {
                self.flush().await?;
                self.cached = None;
            }
        }
        Ok(())
    }

    async fn flash_matches_cache(&mut self, base: u32) -> Result<bool, Error> {
        for i in 0..SECTOR_SIZE / PAGE_SIZE {
            let at = i * PAGE_SIZE;
            self.qspi.read(base + at as u32, &mut self.bounce.0).await?;
            if self.bounce.0 != self.cache.0[at..at + PAGE_SIZE] {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn check_range(offset: u32, len: usize) -> Result<(), Error> {
    match offset.checked_add(len as u32) {
        Some(end) if end <= DISK_SIZE => Ok(()),
        _ => Err(Error::OutOfBounds),
    }
}

/// For offset `pos` and up to `len` bytes: (sector, offset in sector, bytes
/// until the end of that sector or of `len`)
fn split(pos: u32, len: usize) -> (u32, usize, usize) {
    let sector = pos / SECTOR_SIZE as u32;
    let start = pos as usize % SECTOR_SIZE;
    (sector, start, len.min(SECTOR_SIZE - start))
}

/// Byte stream over the drive, for the FAT formatter
pub struct DiskStream<'a> {
    disk: &'a mut FlashDisk,
    pos: u64,
}

impl<'a> DiskStream<'a> {
    pub fn new(disk: &'a mut FlashDisk) -> Self {
        Self { disk, pos: 0 }
    }

    /// Bytes from the current position to the end of the drive, at most `len`
    fn available(&self, len: usize) -> usize {
        len.min((DISK_SIZE as u64).saturating_sub(self.pos) as usize)
    }
}

impl ErrorType for DiskStream<'_> {
    type Error = ErrorKind;
}

impl Read for DiskStream<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let n = self.available(buf.len());
        self.disk
            .read(self.pos as u32, &mut buf[..n])
            .await
            .map_err(|_| ErrorKind::Other)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Write for DiskStream<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        let n = self.available(buf.len());
        if n == 0 && !buf.is_empty() {
            return Err(ErrorKind::WriteZero);
        }
        self.disk
            .write(self.pos as u32, &buf[..n])
            .await
            .map_err(|_| ErrorKind::Other)?;
        self.pos += n as u64;
        Ok(n)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.disk.flush().await.map_err(|_| ErrorKind::Other)
    }
}

impl Seek for DiskStream<'_> {
    async fn seek(&mut self, pos: SeekFrom) -> Result<u64, Self::Error> {
        let new = match pos {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => (DISK_SIZE as u64).checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = new.ok_or(ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
