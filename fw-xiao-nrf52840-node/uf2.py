#!/usr/bin/env python3
"""Converts a raw binary into a UF2 file for the nRF52840 UF2 bootloader.

Usage: uf2.py <in.bin> <out.uf2> <flash address of the first byte>
Format: https://github.com/microsoft/uf2
"""

import struct
import sys

FAMILY_NRF52840 = 0xADA52840
PAYLOAD = 256  # bytes per block, what the bootloader expects

src, dst, address = sys.argv[1], sys.argv[2], int(sys.argv[3], 0)
data = open(src, "rb").read()
blocks = [data[i:i + PAYLOAD] for i in range(0, len(data), PAYLOAD)]

with open(dst, "wb") as f:
    for i, chunk in enumerate(blocks):
        header = struct.pack(
            "<8I",
            0x0A324655, 0x9E5D5157,  # magic start
            0x00002000,              # flag: family ID present
            address + i * PAYLOAD, PAYLOAD, i, len(blocks), FAMILY_NRF52840,
        )
        # 32-byte header, 476 bytes of data, magic end = 512 bytes
        f.write(header + chunk.ljust(476, b"\0") + struct.pack("<I", 0x0AB16F30))
