"""Identify VMA2 storage waits in Stela SUSPENSION reports (unslid fileset)."""

import argparse
import bisect
import re
import struct
from pathlib import Path


def commands(data, header):
    if data[header:header + 4] != b"\xcf\xfa\xed\xfe":
        raise ValueError("expected Mach-O 64")
    count, size = struct.unpack_from("<II", data, header + 16)
    pos = header + 32
    end = pos + size
    for _ in range(count):
        cmd, length = struct.unpack_from("<II", data, pos)
        if length < 8 or pos + length > end or end > len(data):
            raise ValueError("invalid load command")
        yield cmd, pos
        pos += length


def storage_symbols(data):
    # The loader prepends trust caches. Embedded file offsets are KC-relative.
    match = re.search(rb"\xcf\xfa\xed\xfe.{8}\x0c\x00\x00\x00", data, re.S)
    if not match:
        raise ValueError("no MH_FILESET in VMA2 boot image")
    base = match.start()
    modules = {}
    for cmd, pos in commands(data, base):
        if cmd != 0x80000035:  # LC_FILESET_ENTRY
            continue
        offset, label = struct.unpack_from("<QI", data, pos + 16)
        module = data[pos + label:data.index(b"\0", pos + label)].split(b".")[-1]
        if module not in (b"apfs", b"AppleVPKeyStore", b"AppleVirtualPlatform"):
            continue
        symbols = []
        text = None
        for kind, at in commands(data, base + offset):
            if kind == 25 and data[at + 8:at + 24].rstrip(b"\0") == b"__TEXT_EXEC":
                text = struct.unpack_from("<QQ", data, at + 24)
            if kind != 2:  # LC_SYMTAB
                continue
            table, count, strings, size = struct.unpack_from("<4I", data, at + 8)
            for i in range(base + table, base + table + count * 16, 16):
                idx, typ, address = struct.unpack_from("<IB3xQ", data, i)
                # Only defined section symbols, excluding debug entries.
                if (typ & 0xEE) != 0x0E or not 0 < idx < size:
                    continue
                start = base + strings + idx
                name = data[start:data.index(b"\0", start, base + strings + size)]
                symbols.append((address, name.decode(errors="replace")))
        if text and symbols:
            low, length = text
            modules[module.decode()] = sorted(
                s for s in symbols if low <= s[0] < low + length
            )
    if not modules:
        raise ValueError("missing storage symbols")
    return modules


def reports(lines, modules):
    # Nearest preceding symbols are estimates. Ignore distant matches in stripped code.
    index = {name: [s[0] for s in syms] for name, syms in modules.items()}
    sample = 0
    for line in lines:
        if line.startswith("SUSPENDED "):
            sample += 1
        wait = re.match(r"SUSPENSION x\d+ (age=\d+s) ", line)
        if not wait:
            continue
        frames = []
        for pc in reversed(re.findall(r"0x[0-9a-fA-F]+", line)):
            addr = int(pc, 16)
            for name, addresses in index.items():
                i = bisect.bisect_right(addresses, addr) - 1
                if i >= 0 and addr - addresses[i] < 0x400:
                    symbol = modules[name][i][1]
                    frames.append(f"{name}!{symbol}+{addr - addresses[i]:#x}")
        if frames:
            yield f"#{sample} {wait[1]} " + " -> ".join(frames)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("serial", type=Path)
    args = parser.parse_args()
    modules = storage_symbols(args.image.read_bytes())
    with args.serial.open(errors="replace") as stream:
        for report in reports(stream, modules):
            print(report)
