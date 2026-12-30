"""Stage a local VirtualMac2,1 IPSW as a separate read-only restore source."""
import hashlib
import json
from pathlib import Path
import plistlib
import struct
import sys
import uuid
import zipfile
import zlib


def stage(image, folder):
    folder.mkdir(exist_ok=False)
    size = image.stat().st_size
    with zipfile.ZipFile(image) as archive:
        manifest = archive.read("BuildManifest.plist")
        build = plistlib.loads(manifest)
        ids = []
        paths = {"BuildManifest.plist", "Restore.plist"}
        tickets = sorted(p for p in archive.namelist()
                         if p.endswith("/apticket.vma2macosap.im4m"))
        if not tickets:
            raise ValueError("no VMA2 global manifests")
        paths.update(tickets)
        for i, d in enumerate(build["BuildIdentities"]):
            info = d["Info"]
            if info.get("DeviceClass") != "vma2macosap":
                continue
            if (d["Ap,ProductType"], int(d["ApChipID"], 16), int(d["ApBoardID"], 16)) != ("VirtualMac2,1", 0xfe00, 32):
                raise ValueError("unexpected VMA2 board")
            purpose = {"Customer Erase Install (IPSW)": "erase",
                       "Customer Upgrade Install (IPSW)": "update",
                       "macOS Customer": "installed"}[info["Variant"]]
            names = sorted({v["Info"]["Path"] for v in d["Manifest"].values()
                            if "Path" in v.get("Info", {})})
            paths.update(names)
            ids.append(dict(index=i, variant=info["Variant"], purpose=purpose, members=names))
        erase, = [v for v in ids if v["purpose"] == "erase"]
        members, blocks = [], bytearray()
        for name in sorted(paths):
            a, b = hashlib.sha256(), hashlib.sha384()
            with archive.open(name) as f:
                while data := f.read(65536):
                    a.update(data)
                    b.update(data)
                    blocks.extend(hashlib.sha256(data).digest())
            members.append(dict(name=name, bytes=archive.getinfo(name).file_size,
                                sha256=a.hexdigest(), sha384=b.hexdigest()))

    # Only the source partition is exposed to the firmware. No user disk
    # or existing volume is opened for writing.
    ident, disk = uuid.uuid4(), uuid.uuid4()
    sectors = (size + 511) // 512
    total = ((2048 + sectors + 33 + 2047) // 2048) * 2048
    table = bytearray(16384)
    struct.pack_into("<16s16sQQQ72s", table, 0,
                     uuid.UUID("9280bf53-d1a5-47ec-bd32-65d34262ee84").bytes_le,
                     ident.bytes_le, 2048, 2048 + sectors - 1, 0, "IPSW".encode("utf-16le"))

    def header(here, other, entries):
        h = bytearray(512)
        struct.pack_into("<8sIIIIQQQQ16sQIII", h, 0, b"EFI PART", 65536,
                         92, 0, 0, here, other, 34, total-34, disk.bytes_le,
                         entries, 128, 128, zlib.crc32(table))
        struct.pack_into("<I", h, 16, zlib.crc32(h[:92]))
        return h

    mbr = bytearray(512)
    mbr[450] = 0xee
    struct.pack_into("<II", mbr, 454, 1, total-1)
    mbr[510:] = b"\x55\xaa"
    digest = hashlib.sha256()
    with (folder / "ipsw.raw").open("xb") as out, image.open("rb") as source:
        out.write(mbr + header(1, total-1, 2) + table)
        out.seek(2048 * 512)
        while chunk := source.read(4 << 20):
            digest.update(chunk)
            out.write(chunk)
        if out.tell() != (1 << 20) + size:
            raise ValueError("IPSW changed size")
        out.seek((total - 33) * 512)
        out.write(table + header(total-1, 1, total-33))
    payload = dict(schema_version=1, kind="stela_restore_payload",
                   product_version=build["ProductVersion"], product_build=build["ProductBuildVersion"],
                   model="VirtualMac2,1", device_class="vma2macosap", identities=ids,
                   source=dict(file_name=image.name, bytes=size, sha256=digest.hexdigest(),
                               build_manifest_sha256=hashlib.sha256(manifest).hexdigest()),
                   layout=dict(kind="archive", path=image.name), members=members,
                   global_manifests=tickets, aea_keys=[],
                   block_hashes=dict(file="blocks.bin", block_bytes=65536,
                                     sha256=hashlib.sha256(blocks).hexdigest()))
    (folder / "blocks.bin").write_bytes(blocks)
    (folder / "payload.json").write_text(json.dumps(payload), encoding="utf-8")
    print(f"--restore-source STELAIPSW:{ident} --restore-identity {erase['index']}")


if __name__ == "__main__":
    stage(Path(sys.argv[1]), Path(sys.argv[2]))
