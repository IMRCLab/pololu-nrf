//! Flash erase using 64 KiB block erases
//!
//! embassy-rp's `Flash::blocking_erase` erases sector by sector (4 KiB, ~45 ms
//! each). The boot ROM's `flash_range_erase` can also use the 64 KiB block
//! erase (~150 ms each, about 4x faster per byte) where the range is aligned.
//! This calls it the same way embassy-rp does, with block erase enabled.
//! Adapted from embassy-rp 0.10 `src/flash.rs` (MIT OR Apache-2.0).

use embassy_rp::flash::{self, ERASE_SIZE};
use embassy_rp::{pac, rom_data};

use crate::flash_disk::Flash;

const FLASH_BASE: *const u32 = 0x1000_0000 as _;
const SRAM_BASE: u32 = 0x2000_0000;

/// Number of DMA channels of the RP2040
const DMA_CHANNELS: usize = 12;

/// Block size and command for the ROM's block erase (64 KiB, SPI command 0xD8)
const BLOCK_SIZE: u32 = 1 << 16;
const BLOCK_ERASE_CMD: u8 = 0xD8;

/// Erases flash `[from, to)` (offsets from the start of the flash, multiples
/// of 4 KiB). Aligned 64 KiB blocks use the block erase, the rest 4 KiB sector
/// erases. Interrupts are disabled for each 64 KiB chunk, not for the whole
/// range. Taking `Flash` makes sure no other flash operation runs meanwhile.
pub fn erase(_flash: &mut Flash, from: u32, to: u32) -> Result<(), flash::Error> {
    let sector = ERASE_SIZE as u32;
    if !from.is_multiple_of(sector) || !to.is_multiple_of(sector) || from > to {
        return Err(flash::Error::Unaligned);
    }
    if to > crate::flash_disk::FLASH_SIZE as u32 {
        return Err(flash::Error::OutOfBounds);
    }
    // Erasing runs from RAM and must happen on core 0 (core 1 is paused)
    if pac::SIO.cpuid().read() != 0 {
        return Err(flash::Error::InvalidCore);
    }

    let mut start = from;
    while start < to {
        // Up to the next 64 KiB boundary, so each chunk is one block or a few sectors
        let end = ((start / BLOCK_SIZE + 1) * BLOCK_SIZE).min(to);
        erase_chunk(start, end - start);
        start = end;
    }
    Ok(())
}

fn erase_chunk(addr: u32, len: u32) {
    embassy_rp::multicore::pause_core1();
    critical_section::with(|_| {
        // Wait for DMA reads from flash and background XIP reads to finish
        for n in 0..DMA_CHANNELS {
            let ch = pac::DMA.ch(n);
            while ch.read_addr().read() < SRAM_BASE && ch.ctrl_trig().read().busy() {}
        }
        while pac::XIP_CTRL.stream_ctr().read().0 > 0 {}

        // The second stage boot loader, copied to RAM, restores the fast XIP mode
        let mut boot2 = [0u32; 256 / 4];
        // SAFETY: copies the first 256 bytes of flash (boot2) into `boot2`
        unsafe { rom_data::memcpy44(boot2.as_mut_ptr(), FLASH_BASE, 256) };
        // SAFETY: boot2 is position independent code; +1 selects the Thumb state
        let enter_xip: unsafe extern "C" fn() =
            unsafe { core::mem::transmute((boot2.as_ptr() as *const u8).wrapping_add(1)) };
        let ptrs = RomFunctions {
            connect_internal_flash: rom_data::connect_internal_flash::ptr(),
            flash_exit_xip: rom_data::flash_exit_xip::ptr(),
            flash_range_erase: rom_data::flash_range_erase::ptr(),
            flash_flush_cache: rom_data::flash_flush_cache::ptr(),
            flash_enter_cmd_xip: enter_xip,
        };
        // SAFETY: interrupts are disabled, core 1 is paused and no DMA reads
        // flash, so nothing accesses flash while XIP is off
        unsafe { erase_in_ram(addr, len, &ptrs) };
    });
    embassy_rp::multicore::resume_core1();
}

#[repr(C)]
struct RomFunctions {
    connect_internal_flash: unsafe extern "C" fn(),
    flash_exit_xip: unsafe extern "C" fn(),
    flash_range_erase:
        unsafe extern "C" fn(addr: u32, count: usize, block_size: u32, block_cmd: u8),
    flash_flush_cache: unsafe extern "C" fn(),
    flash_enter_cmd_xip: unsafe extern "C" fn(),
}

/// Runs from RAM: flash is not accessible while it erases.
///
/// # Safety
///
/// Nothing may access flash meanwhile (interrupts disabled, core 1 paused, no
/// DMA from flash). `addr` and `len` must be multiples of 4 KiB within the flash.
#[inline(never)]
#[unsafe(link_section = ".data.ram_func")]
unsafe fn erase_in_ram(addr: u32, len: u32, ptrs: *const RomFunctions) {
    // Assembly, as in embassy-rp, so that nothing (not even a compiler
    // generated call) runs from flash. `ptrs` ends up in a callee-saved
    // register: r0 to r4 are taken below.
    #[cfg(target_arch = "arm")]
    unsafe {
        core::arch::asm!(
            "mov r8, r0",
            "mov r10, r1",
            "ldr r4, [{ptrs}, #0]",
            "blx r4", // connect_internal_flash()

            "ldr r4, [{ptrs}, #4]",
            "blx r4", // flash_exit_xip()

            "mov r0, r8", // r0 = addr
            "mov r1, r10", // r1 = len
            "movs r2, #1",
            "lsls r2, r2, #{block_shift}", // r2 = BLOCK_SIZE
            "movs r3, #{block_cmd}", // r3 = BLOCK_ERASE_CMD
            "ldr r4, [{ptrs}, #8]",
            "blx r4", // flash_range_erase(addr, len, BLOCK_SIZE, BLOCK_ERASE_CMD)

            "ldr r4, [{ptrs}, #12]",
            "blx r4", // flash_flush_cache()

            "ldr r4, [{ptrs}, #16]",
            "blx r4", // flash_enter_cmd_xip() (boot2 copy)
            ptrs = in(reg) ptrs,
            block_shift = const BLOCK_SIZE.trailing_zeros(),
            block_cmd = const BLOCK_ERASE_CMD,
            in("r0") addr,
            in("r1") len,
            out("r2") _,
            out("r3") _,
            out("r4") _,
            lateout("r8") _,
            lateout("r10") _,
            clobber_abi("C"),
        );
    }
}
