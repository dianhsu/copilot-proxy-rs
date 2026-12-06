"""Verify GUI subsystem and GPUI's group-icon resource in an installed PE32+ EXE."""
from pathlib import Path
import struct
import sys

image = Path(sys.argv[1]).read_bytes()


def u16(pos):
    return struct.unpack_from('<H', image, pos)[0]


def u32(pos):
    return struct.unpack_from('<I', image, pos)[0]


pe = u32(0x3c)
opt = pe + 24
assert image[pe:pe + 4] == b'PE\0\0' and u16(opt) == 0x20b
assert u16(opt + 68) == 2, 'expected Windows GUI subsystem, not console'
resource_rva = u32(opt + 112 + 2 * 8)
sections = opt + u16(pe + 20)
for i in range(u16(pe + 6)):
    sec = sections + 40 * i
    start = u32(sec + 12)
    if start <= resource_rva < start + u32(sec + 16):
        base = u32(sec + 20) + resource_rva - start
        break
else:
    raise ValueError('no resource section')


def directory(offset, ordinal):
    for i in range(u16(offset + 12) + u16(offset + 14)):
        entry = offset + 16 + i * 8
        if u32(entry) == ordinal:
            child = u32(entry + 4)
            assert child & 0x80000000
            return base + (child & 0x7fffffff)
    raise ValueError(f'missing resource directory {ordinal}')


directory(directory(base, 14), 1)  # RT_GROUP_ICON, ID used by GPUI
