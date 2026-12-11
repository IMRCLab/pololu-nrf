/* Seeed XIAO nRF52840 (Plus) with its factory UF2 bootloader:
   MBR + SoftDevice S140 below 0x27000, bootloader from 0xF4000 */
MEMORY {
  FLASH : ORIGIN = 0x00027000, LENGTH = 0xF4000 - 0x27000
  RAM   : ORIGIN = 0x20000008, LENGTH = 0x3FFF8
}
