//! Fixed drive layout, made only by the firmware
//!
//! FAT12 on the 2 MiB flash with 512-byte sectors, 4 KiB clusters (one flash
//! erase sector) and a single FAT. The root directory size puts the data area
//! at 64 KiB, aligned for 64 KiB block erases. `LOG.BIN` fills the first
//! 1920 KiB of the data area (clusters 2 to 481, contiguous) at a fixed place;
//! files the PC adds use the rest (64 KiB).
//!
//! Every boot checks this layout. Anything else (formatted on a PC, `LOG.BIN`
//! deleted or moved) is formatted again: everything on the drive is lost.

use embedded_fatfs::{FatType, FormatVolumeOptions, format_volume};

use super::flash_disk::{self, BLOCK_SIZE, DISK_SIZE, DiskStream, FlashDisk};

const SECTOR_SIZE: u32 = 512;
const CLUSTER_SIZE: u32 = 4096;
const SECTORS_PER_CLUSTER: u32 = CLUSTER_SIZE / SECTOR_SIZE;
const TOTAL_SECTORS: u32 = DISK_SIZE / SECTOR_SIZE;
const RESERVED_SECTORS: u32 = 1;
/// What the formatter computes for this geometry (checked after formatting)
const SECTORS_PER_FAT: u32 = 2;
const ROOT_ENTRIES: u32 = 2000;
const DIR_ENTRY_SIZE: u32 = 32;
const ROOT_SECTORS: u32 = ROOT_ENTRIES * DIR_ENTRY_SIZE / SECTOR_SIZE;

const FAT_OFFSET: u32 = RESERVED_SECTORS * SECTOR_SIZE;
const ROOT_OFFSET: u32 = (RESERVED_SECTORS + SECTORS_PER_FAT) * SECTOR_SIZE;
const DATA_OFFSET: u32 = ROOT_OFFSET + ROOT_SECTORS * SECTOR_SIZE;
const CLUSTERS: u32 = (TOTAL_SECTORS * SECTOR_SIZE - DATA_OFFSET) / CLUSTER_SIZE;

/// Offset of `LOG.BIN` (its first cluster, 2, starts the data area)
pub const LOG_OFFSET: u32 = DATA_OFFSET;
pub const LOG_SIZE: u32 = 1920 * 1024;
const LOG_FIRST_CLUSTER: u32 = 2;
const LOG_CLUSTERS: u32 = LOG_SIZE / CLUSTER_SIZE;

const _: () = assert!((ROOT_ENTRIES * DIR_ENTRY_SIZE).is_multiple_of(SECTOR_SIZE));
const _: () = assert!(DATA_OFFSET == BLOCK_SIZE);
const _: () = assert!(LOG_SIZE.is_multiple_of(BLOCK_SIZE));
// FAT12 has fewer than 4085 clusters; leave room for files from the PC
const _: () = assert!(CLUSTERS < 4085);
const _: () = assert!(LOG_CLUSTERS + 16 <= CLUSTERS);

/// 8.3 names as stored in directory entries
const LOG_NAME: &[u8; 11] = b"LOG     BIN";
const VOLUME_LABEL: [u8; 11] = *b"XIAO LOG   ";

/// FAT12 entry for the last cluster of a chain
const END_OF_CHAIN: u16 = 0xFFF;

/// Directory entry date 1980-01-01 (no real-time clock)
const DATE_1980: u16 = (1 << 5) | 1;

const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_LONG_NAME: u8 = 0x0F;
const ATTR_ARCHIVE: u8 = 0x20;

#[derive(Debug)]
pub enum FormatError {
    Flash(flash_disk::Error),
    Fat,
    /// No free root directory entry for `LOG.BIN` (not expected after formatting)
    NoRootEntry,
    /// The formatted drive doesn't have the layout above
    Mismatch,
}

impl From<flash_disk::Error> for FormatError {
    fn from(error: flash_disk::Error) -> Self {
        FormatError::Flash(error)
    }
}

/// Whether the drive has the layout above
pub async fn is_valid(disk: &mut FlashDisk) -> bool {
    check(disk).await.unwrap_or(false)
}

async fn check(disk: &mut FlashDisk) -> Result<bool, flash_disk::Error> {
    let mut boot = [0; 32];
    disk.read(0, &mut boot).await?;
    let mut signature = [0; 2];
    disk.read(510, &mut signature).await?;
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

    let Some(entry) = find_root_entry(disk, LOG_NAME).await? else {
        return Ok(false);
    };
    let first_cluster = u32::from(u16::from_le_bytes([entry[26], entry[27]]));
    let size = u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]);
    if first_cluster != LOG_FIRST_CLUSTER || size != LOG_SIZE {
        return Ok(false);
    }

    for cluster in log_clusters() {
        if fat_entry(disk, cluster).await? != next_log_cluster(cluster) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Formats the drive with the layout above. Takes well under a second: the
/// log area is erased with 64 KiB block erases (~8 ms each).
pub async fn format(disk: &mut FlashDisk) -> Result<(), FormatError> {
    // The log area first: if power fails before LOG.BIN exists, the next boot
    // formats again
    disk.erase(LOG_OFFSET, LOG_SIZE).await?;

    let options = FormatVolumeOptions::new()
        .bytes_per_sector(SECTOR_SIZE as u16)
        .total_sectors(TOTAL_SECTORS)
        .bytes_per_cluster(CLUSTER_SIZE)
        .fat_type(FatType::Fat12)
        .fats(1)
        .max_root_dir_entries(ROOT_ENTRIES as u16)
        .volume_label(VOLUME_LABEL);
    format_volume(&mut DiskStream::new(disk), options)
        .await
        .map_err(|_| FormatError::Fat)?;

    // LOG.BIN: contiguous cluster chain, then its directory entry
    for cluster in log_clusters() {
        set_fat_entry(disk, cluster, next_log_cluster(cluster)).await?;
    }
    let slot = free_root_slot(disk)
        .await?
        .ok_or(FormatError::NoRootEntry)?;
    disk.write(slot, &log_entry()).await?;
    disk.flush().await?;

    if is_valid(disk).await {
        Ok(())
    } else {
        Err(FormatError::Mismatch)
    }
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
async fn find_root_entry(
    disk: &mut FlashDisk,
    name: &[u8; 11],
) -> Result<Option<[u8; DIR_ENTRY_SIZE as usize]>, flash_disk::Error> {
    let mut entry = [0; DIR_ENTRY_SIZE as usize];
    for i in 0..ROOT_ENTRIES {
        disk.read(ROOT_OFFSET + i * DIR_ENTRY_SIZE, &mut entry)
            .await?;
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

/// Offset of the first unused root directory entry
async fn free_root_slot(disk: &mut FlashDisk) -> Result<Option<u32>, flash_disk::Error> {
    let mut first = [0; 1];
    for i in 0..ROOT_ENTRIES {
        let offset = ROOT_OFFSET + i * DIR_ENTRY_SIZE;
        disk.read(offset, &mut first).await?;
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

async fn fat_entry(disk: &mut FlashDisk, cluster: u32) -> Result<u16, flash_disk::Error> {
    let mut bytes = [0; 2];
    disk.read(fat_entry_offset(cluster), &mut bytes).await?;
    let value = u16::from_le_bytes(bytes);
    Ok(if cluster.is_multiple_of(2) {
        value & 0x0FFF
    } else {
        value >> 4
    })
}

async fn set_fat_entry(
    disk: &mut FlashDisk,
    cluster: u32,
    value: u16,
) -> Result<(), flash_disk::Error> {
    let offset = fat_entry_offset(cluster);
    let mut bytes = [0; 2];
    disk.read(offset, &mut bytes).await?;
    let old = u16::from_le_bytes(bytes);
    let new = if cluster.is_multiple_of(2) {
        (old & 0xF000) | (value & 0x0FFF)
    } else {
        (old & 0x000F) | (value << 4)
    };
    disk.write(offset, &new.to_le_bytes()).await
}
