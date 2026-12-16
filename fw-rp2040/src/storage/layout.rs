//! Fixed drive layout, made only by the robot
//!
//! FAT12 with 512-byte sectors, 4 KiB clusters (one flash erase sector) and a
//! single FAT. The root directory size puts the data area at 64 KiB, aligned
//! for 64 KiB block erases. `LOG.BIN` fills the first 13 MiB of the data area
//! (clusters 2 to 3329, contiguous) at a fixed place; `cfg.yml` and whatever
//! the PC adds use the rest (about 0.9 MiB).
//!
//! Every boot checks this layout. Anything else (formatted on a PC, `LOG.BIN`
//! deleted or moved) is formatted again, keeping the `cfg.yml` text.

use embassy_rp::flash;
use embedded_fatfs::{FatType, FormatVolumeOptions, format_volume};
use embedded_io_async::ErrorKind;

use super::config;
use super::flash_disk::{DISK_SIZE, DiskStream, FlashDisk, FsError, mount};

const SECTOR_SIZE: u32 = 512;
const CLUSTER_SIZE: u32 = 4096;
const SECTORS_PER_CLUSTER: u32 = CLUSTER_SIZE / SECTOR_SIZE;
const TOTAL_SECTORS: u32 = DISK_SIZE / SECTOR_SIZE;
const RESERVED_SECTORS: u32 = 1;
/// What the formatter computes for this geometry (checked after formatting)
const SECTORS_PER_FAT: u32 = 11;
const ROOT_ENTRIES: u32 = 1856;
const DIR_ENTRY_SIZE: u32 = 32;
const ROOT_SECTORS: u32 = ROOT_ENTRIES * DIR_ENTRY_SIZE / SECTOR_SIZE;

const FAT_OFFSET: u32 = RESERVED_SECTORS * SECTOR_SIZE;
const ROOT_OFFSET: u32 = (RESERVED_SECTORS + SECTORS_PER_FAT) * SECTOR_SIZE;
const DATA_OFFSET: u32 = ROOT_OFFSET + ROOT_SECTORS * SECTOR_SIZE;
const CLUSTERS: u32 = (TOTAL_SECTORS * SECTOR_SIZE - DATA_OFFSET) / CLUSTER_SIZE;

/// Size of the erase blocks the data area is aligned to
const BLOCK_SIZE: u32 = 64 * 1024;

/// Drive offset of `LOG.BIN` (its first cluster, 2, starts the data area)
pub const LOG_OFFSET: u32 = DATA_OFFSET;
pub const LOG_SIZE: u32 = 13 * 1024 * 1024;
const LOG_FIRST_CLUSTER: u32 = 2;
const LOG_CLUSTERS: u32 = LOG_SIZE / CLUSTER_SIZE;

const _: () = assert!(DATA_OFFSET.is_multiple_of(BLOCK_SIZE));
const _: () = assert!(super::flash_disk::DISK_OFFSET.is_multiple_of(BLOCK_SIZE));
const _: () = assert!(LOG_SIZE.is_multiple_of(BLOCK_SIZE));
// FAT12 has fewer than 4085 clusters; leave room for cfg.yml and PC files
const _: () = assert!(CLUSTERS < 4085);
const _: () = assert!(LOG_CLUSTERS + 16 < CLUSTERS);

/// 8.3 names as stored in directory entries
const LOG_NAME: &[u8; 11] = b"LOG     BIN";
const VOLUME_LABEL: [u8; 11] = *b"3PI DRIVE  ";

/// FAT12 entry for the last cluster of a chain
const END_OF_CHAIN: u16 = 0xFFF;

/// Directory entry date 1980-01-01 (no real-time clock)
const DATE_1980: u16 = (1 << 5) | 1;

const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_LONG_NAME: u8 = 0x0F;
const ATTR_ARCHIVE: u8 = 0x20;

/// Whether the drive has the layout above
pub fn is_valid(disk: &mut FlashDisk) -> bool {
    check(disk).unwrap_or(false)
}

fn check(disk: &mut FlashDisk) -> Result<bool, flash::Error> {
    let mut boot = [0; 32];
    disk.read(0, &mut boot)?;
    let mut signature = [0; 2];
    disk.read(510, &mut signature)?;
    let u16_at = |i: usize| u32::from(u16::from_le_bytes([boot[i], boot[i + 1]]));
    let geometry_ok = signature == [0x55, 0xAA]
        && u16_at(11) == SECTOR_SIZE
        && u32::from(boot[13]) == SECTORS_PER_CLUSTER
        && u16_at(14) == RESERVED_SECTORS
        && boot[16] == 1 // number of FATs
        && u16_at(17) == ROOT_ENTRIES
        && u16_at(19) == TOTAL_SECTORS
        && u16_at(22) == SECTORS_PER_FAT;
    if !geometry_ok {
        return Ok(false);
    }

    let Some(entry) = find_root_entry(disk, LOG_NAME)? else {
        return Ok(false);
    };
    let first_cluster = u32::from(u16::from_le_bytes([entry[26], entry[27]]));
    let size = u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]);
    if first_cluster != LOG_FIRST_CLUSTER || size != LOG_SIZE {
        return Ok(false);
    }

    for cluster in log_clusters() {
        if fat_entry(disk, cluster)? != next_log_cluster(cluster) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Steps of [`format`], for showing its progress
#[derive(Clone, Copy)]
pub enum FormatStep {
    /// Erasing 64 KiB block `block` (from 1) of `blocks` in the `LOG.BIN`
    /// area (about 150 ms each, 30 s in all)
    Erasing { block: u32, blocks: u32 },
    /// Writing the filesystem (well below a second)
    Formatting,
}

/// Formats the drive with the layout above, keeping the `cfg.yml` text (or
/// writing the default). Takes about 30 s: all of `LOG.BIN` is erased.
/// `progress` is awaited before each step. Flash operations block, so it must
/// finish its output (e.g. flush a display) before it returns.
pub async fn format(
    disk: &mut FlashDisk,
    mut progress: impl AsyncFnMut(FormatStep),
) -> Result<(), FsError> {
    let mut config_text = [0; config::MAX_SIZE];
    let config_len = match mount(disk).await {
        Ok(fs) => config::read_text(&fs, &mut config_text).await.ok(),
        Err(_) => None,
    };

    // The log area first: if power fails before LOG.BIN exists, the next boot
    // formats again
    let blocks = LOG_SIZE / BLOCK_SIZE;
    for block in 0..blocks {
        let step = FormatStep::Erasing {
            block: block + 1,
            blocks,
        };
        progress(step).await;
        let offset = LOG_OFFSET + block * BLOCK_SIZE;
        disk.erase(offset, BLOCK_SIZE).map_err(io_error)?;
    }

    progress(FormatStep::Formatting).await;
    let options = FormatVolumeOptions::new()
        .bytes_per_sector(SECTOR_SIZE as u16)
        .total_sectors(TOTAL_SECTORS)
        .bytes_per_cluster(CLUSTER_SIZE)
        .fat_type(FatType::Fat12)
        .fats(1)
        .max_root_dir_entries(ROOT_ENTRIES as u16)
        .volume_label(VOLUME_LABEL);
    format_volume(&mut DiskStream::new(disk), options).await?;

    // LOG.BIN: contiguous cluster chain, then its directory entry
    for cluster in log_clusters() {
        set_fat_entry(disk, cluster, next_log_cluster(cluster)).map_err(io_error)?;
    }
    let slot = free_root_slot(disk)
        .map_err(io_error)?
        .ok_or(FsError::NotEnoughSpace)?;
    disk.write(slot, &log_entry()).map_err(io_error)?;
    disk.flush().map_err(io_error)?;

    let fs = mount(disk).await?;
    match config_len {
        Some(len) => config::write_text(&fs, &config_text[..len]).await?,
        None => config::write_default(&fs).await?,
    }
    fs.unmount().await?;
    disk.flush().map_err(io_error)?;

    if is_valid(disk) {
        Ok(())
    } else {
        Err(FsError::CorruptedFileSystem)
    }
}

fn io_error(_: flash::Error) -> FsError {
    FsError::Io(ErrorKind::Other)
}

fn log_clusters() -> core::ops::Range<u32> {
    LOG_FIRST_CLUSTER..LOG_FIRST_CLUSTER + LOG_CLUSTERS
}

fn next_log_cluster(cluster: u32) -> u16 {
    if cluster + 1 == LOG_FIRST_CLUSTER + LOG_CLUSTERS {
        END_OF_CHAIN
    } else {
        (cluster + 1) as u16
    }
}

/// Directory entry of `LOG.BIN`
fn log_entry() -> [u8; DIR_ENTRY_SIZE as usize] {
    let mut entry = [0; DIR_ENTRY_SIZE as usize];
    entry[..11].copy_from_slice(LOG_NAME);
    entry[11] = ATTR_ARCHIVE;
    for date in [16, 18, 24] {
        // creation, access and modification date
        entry[date..date + 2].copy_from_slice(&DATE_1980.to_le_bytes());
    }
    entry[26..28].copy_from_slice(&(LOG_FIRST_CLUSTER as u16).to_le_bytes());
    entry[28..32].copy_from_slice(&LOG_SIZE.to_le_bytes());
    entry
}

/// Root directory entry with the 8.3 name `name`
fn find_root_entry(
    disk: &mut FlashDisk,
    name: &[u8; 11],
) -> Result<Option<[u8; DIR_ENTRY_SIZE as usize]>, flash::Error> {
    let mut entry = [0; DIR_ENTRY_SIZE as usize];
    for i in 0..ROOT_ENTRIES {
        disk.read(ROOT_OFFSET + i * DIR_ENTRY_SIZE, &mut entry)?;
        match entry[0] {
            0x00 => return Ok(None), // end of the directory
            0xE5 => continue,        // deleted
            _ => {}
        }
        let attributes = entry[11];
        if attributes == ATTR_LONG_NAME || attributes & ATTR_VOLUME_ID != 0 {
            continue;
        }
        if &entry[..11] == name {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

/// Drive offset of the first unused root directory entry
fn free_root_slot(disk: &mut FlashDisk) -> Result<Option<u32>, flash::Error> {
    let mut first = [0; 1];
    for i in 0..ROOT_ENTRIES {
        let offset = ROOT_OFFSET + i * DIR_ENTRY_SIZE;
        disk.read(offset, &mut first)?;
        if first[0] == 0x00 || first[0] == 0xE5 {
            return Ok(Some(offset));
        }
    }
    Ok(None)
}

/// FAT12 entries are 12 bits: entry n starts at byte n * 1.5
fn fat_entry_offset(cluster: u32) -> u32 {
    FAT_OFFSET + cluster * 3 / 2
}

fn fat_entry(disk: &mut FlashDisk, cluster: u32) -> Result<u16, flash::Error> {
    let mut bytes = [0; 2];
    disk.read(fat_entry_offset(cluster), &mut bytes)?;
    let value = u16::from_le_bytes(bytes);
    Ok(if cluster.is_multiple_of(2) {
        value & 0x0FFF
    } else {
        value >> 4
    })
}

fn set_fat_entry(disk: &mut FlashDisk, cluster: u32, value: u16) -> Result<(), flash::Error> {
    let offset = fat_entry_offset(cluster);
    let mut bytes = [0; 2];
    disk.read(offset, &mut bytes)?;
    let old = u16::from_le_bytes(bytes);
    let new = if cluster.is_multiple_of(2) {
        (old & 0xF000) | (value & 0x0FFF)
    } else {
        (old & 0x000F) | (value << 4)
    };
    disk.write(offset, &new.to_le_bytes())
}
