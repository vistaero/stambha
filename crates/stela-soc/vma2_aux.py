"""Build a disposable GPT overlay with a separate 32 MiB VMA2 AUX partition.

The raw parent must stay offline and unchanged while the overlay is in use.
Pass a previously exported AUX image to carry its state to a fresh overlay.
With --blank-gib omit the base. Both root and AUX are new and independent.
"""
import argparse
import struct
import subprocess
import tempfile
import uuid
import zlib
from pathlib import Path


# Golden Gate 26B131, VMA2 device tree "util" region 6.
EAN_OFFSET = 26 << 20
EAN_SIZE = 6 << 20


def initialize_ean(aux):
    """Format only a pristine EAN region, in the overlay's private copy."""
    if len(aux) != 32 << 20 or any(memoryview(aux)[EAN_OFFSET:]):
        raise ValueError("expected an empty Golden Gate EAN region")
    header = bytearray(4096)
    # Version, signature, zero images, region length and first free byte.
    struct.pack_into("<5I", header, 0, 1, 0xeaeaeaea, 0, EAN_SIZE, len(header))
    struct.pack_into("<I", header, 4092, zlib.crc32(header[:4092]))
    return aux[:EAN_OFFSET] + header + aux[EAN_OFFSET + len(header):]


def blank_gpt(gib):
    if not 32 <= gib <= 1024:
        raise ValueError("expected 32 to 1024 GiB")
    old = (gib << 21) + 2048
    mbr, header, table = bytearray(512), bytearray(512), bytearray(16384)
    mbr[510:] = b"\x55\xaa"
    mbr[450] = 0xee
    struct.pack_into("<II", mbr, 454, 1, old-1)
    root = uuid.uuid4()
    struct.pack_into("<16s16sQQQ72s", table, 0,
                     uuid.UUID("9280bf53-d1a5-47ec-bd32-65d34262ee84").bytes_le,
                     root.bytes_le, 2048, old-34, 0, "Stambha root".encode("utf-16le"))
    struct.pack_into("<8sIIIIQQQQ16sQIII", header, 0, b"EFI PART", 65536,
                     92, 0, 0, 1, old-1, 34, old-34, uuid.uuid4().bytes_le,
                     2, 128, 128, zlib.crc32(table))
    struct.pack_into("<I", header, 16, zlib.crc32(header[:92]))
    return old * 512, mbr, header, table, root


def build(args):
    if (args.base is None) == (args.blank_gib is None):
        raise ValueError("supply either a base or --blank-gib")
    base = args.base.resolve(strict=True) if args.base else None
    dest = args.overlay.absolute()
    if dest.exists() or dest.is_symlink() or dest.suffix != ".qcow2":
        raise ValueError("expected a new qcow2 file")
    if args.aux and args.aux.stat().st_size != 32 << 20:
        raise ValueError("expected a 32 MiB auxiliary image")
    if base:
        size = base.stat().st_size
        with base.open("rb") as f:
            mbr, header, table = (bytearray(f.read(n)) for n in (512, 512, 16384))
    else:
        if args.aux:
            raise ValueError("blank disks require a fresh AUX")
        size, mbr, header, table, root = blank_gpt(args.blank_gib)
    old = size // 512
    if (size % (1 << 20) or header[:8] != b"EFI PART" or mbr[450] != 0xee
            or struct.unpack_from("<I", header, 12)[0] != 92
            or struct.unpack_from("<QQQ", header, 24) != (1, old-1, 34)
            or struct.unpack_from("<QIII", header, 72) != (2, 128, 128, zlib.crc32(table))
            or not any(table[:16]) or any(table[128:]) or len(table) != 16384
            or not 34 <= struct.unpack_from("<Q", table, 32)[0]
            <= struct.unpack_from("<Q", table, 40)[0] <= old-34):
        raise ValueError("expected single-partition Stambha GPT")
    crc = struct.unpack_from("<I", header, 16)[0]
    struct.pack_into("<I", header, 16, 0)
    if zlib.crc32(header[:92]) != crc:
        raise ValueError("invalid primary GPT checksum")
    aux_id = uuid.uuid4()
    total = old + 65536 + 2048
    struct.pack_into("<I", mbr, 458, min(total-1, 0xffffffff))
    struct.pack_into("<16s16sQQQ72s", table, 128,
                     uuid.UUID("9280bf53-d1a5-47ec-bd32-65d34262ee84").bytes_le,
                     aux_id.bytes_le, old, old+65535, 0, "Stambha AUX".encode("utf-16le"))

    def gpt(primary):
        h = header.copy()
        struct.pack_into("<QQQQ", h, 24, 1 if primary else total-1,
                         total-1 if primary else 1, 34, total-34)
        struct.pack_into("<QIII", h, 72, 2 if primary else total-33, 128, 128, zlib.crc32(table))
        struct.pack_into("<I", h, 16, zlib.crc32(h[:92]))
        return h

    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        work = Path(tmp)
        disk = work / "disk.qcow2"
        backing = ["-F", "raw", "-b", base] if base else []
        subprocess.run([args.img, "create", "-f", "qcow2", *backing,
                        disk, str(total*512)], check=True)
        regions = [("head", 0, mbr+gpt(True)+table),
                                ("tail", (total-33)*512, table+gpt(False)),
                                ("old", (old-33)*512, bytes(33*512))]
        if args.aux or args.init_ean:
            data = args.aux.read_bytes() if args.aux else bytes(32 << 20)
            if args.init_ean:
                data = initialize_ean(data)
            regions.append(("bdif-data", size, data))
        for name, pos, data in regions:
            (work / name).write_bytes(data)
            opts = (f"driver=raw,offset={pos},size={len(data)},file.driver=qcow2,"
                    "file.file.driver=file,file.file.filename=disk.qcow2")
            subprocess.run([args.img, "convert", "-n", "-S", "0", "-f", "raw",
                            "--target-image-opts", name, opts], cwd=work, check=True)
            # A standalone qcow2 can represent zero-filled AUX blocks as
            # holes. Compare their contents without requiring raw allocation.
            strict = ["-s"] if base else []
            subprocess.run([args.img, "compare", *strict, "--image-opts",
                            f"driver=raw,file.driver=file,file.filename={name}", opts],
                           cwd=work, check=True)
        subprocess.run([args.img, "check", "-f", "qcow2", disk], check=True)
        disk.rename(dest)
    if not base:
        print(f"--storage STELAANS:{root}")
    print(f"--vma2-aux STELAANS:{aux_id}  AUX first sector {old}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path, nargs="?")
    parser.add_argument("--blank-gib", type=int)
    parser.add_argument("overlay", type=Path)
    parser.add_argument("--img", default="qemu-img")
    parser.add_argument("--aux", type=Path)
    parser.add_argument("--init-ean", action="store_true",
                        help="initialize blank EAN in the Golden Gate overlay only")
    build(parser.parse_args())
