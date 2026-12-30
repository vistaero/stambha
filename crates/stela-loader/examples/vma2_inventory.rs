//! Read-only comparison of J473 and VirtualMac boot inputs in one local IPSW.
//! Checks member consistency with the enclosed manifest, not Apple signatures.
//! Optional output: <IPSW> [new-image [offline-hosted-system.raw | --restore-probe]].
//! The installed disk is opened read-only. No guest code runs.
//! Use `--policy-probe system.raw` without an IPSW to inspect both Preboots.
use plist::Value;
use sha2::{Digest, Sha384};
use std::{
    fs::File,
    io::{self, Cursor, Read, Seek, SeekFrom},
};
use stela_formats::payload::{MemberRead, ReadAt, zip::Archive};
use stela_loader::{
    apple_device_tree::DeviceTree, im4p, kernel_collection::KernelCollection, trust_cache,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Disk(File, u64);
impl ReadAt for Disk {
    type Error = io::Error;
    fn len(&self) -> u64 {
        self.1
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(offset))?;
        self.0.read_exact(buf)
    }
}
// The hosted image wraps the guest's 4K GPT in a 512-byte GPT partition.
struct Region(Disk, u64, u64);
impl ReadAt for Region {
    type Error = io::Error;
    fn len(&self) -> u64 {
        self.2
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.2)
        {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.0.read_at(self.1 + offset, buf)
    }
}

fn installed_region(path: &std::ffi::OsStr) -> Result<Region> {
    use stela_formats::payload::gpt;
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut disk = Disk(file, len);
    let mut header = [0; 512];
    disk.read_at(512, &mut header)?;
    let info = gpt::parse_header(
        gpt::Disk::new(512, len / 512).map_err(|e| format!("outer disk: {e:?}"))?,
        1,
        &header,
    )
    .map_err(|e| format!("outer GPT: {e:?}"))?
    .ok_or("missing outer GPT")?;
    let mut entries = vec![0; info.entry_array_bytes() as usize];
    disk.read_at(info.entries_lba * 512, &mut entries)?;
    let table = gpt::parse_entries(&info, &entries).map_err(|e| format!("outer entries: {e:?}"))?;
    let kind = gpt::Guid::parse("0FC63DAF-8483-4772-8E79-3D69D8477DE4").unwrap();
    let regions: Vec<_> = table
        .partitions
        .iter()
        .filter(|p| p.type_guid == kind)
        .collect();
    let [p] = regions.as_slice() else {
        return Err("expected one hosted disk region".into());
    };
    Ok(Region(disk, p.first_lba * 512, p.blocks() * 512))
}

/// Inventory only: matching the installed group and next-stage hash does
/// not authenticate a policy, nor authorize its use on a different board.
fn policy_probe(source: &mut Region) -> Result<()> {
    use stela_formats::{apfs, payload::gpt, preboot};
    use stela_loader::{installed, local_policy::LocalPolicy};
    let partitions = apfs::container_partitions(source)?;
    let mut selected = None;
    for &(offset, _) in &partitions {
        let mut c = apfs::Container::open(&mut *source, offset)?;
        if c.volumes()?
            .iter()
            .any(|v| v.role == apfs::volume::APFS_VOL_ROLE_SYSTEM)
        {
            if selected.is_some() {
                return Err("ambiguous System containers".into());
            }
            let (_, set, evidence) = installed::select(&mut c, &Default::default())?;
            println!(
                "System selected_by_policy={}",
                evidence
                    .named_by
                    .as_deref()
                    .is_some_and(|s| s.starts_with("LocalPolicy "))
            );
            selected = Some((set.volume_group, set.boot_hash));
        }
    }
    let (group, hash) = selected.ok_or("no installed system")?;
    let isc = apfs::typed_partitions(source, gpt::Guid::parse(apfs::ISC_PARTITION_TYPE).unwrap())?
        .ok_or("missing guest GPT")?;
    println!(
        "APFS partitions={} ISC partitions={}",
        partitions.len(),
        isc.len()
    );
    for (kind, offset) in partitions
        .iter()
        .map(|p| ("APFS", p.0))
        .chain(isc.iter().map(|p| ("ISC", p.0)))
    {
        let mut c = apfs::Container::open(&mut *source, offset)?;
        for volume in c.volumes()? {
            println!(
                "{kind} role={:#x} preboot={}",
                volume.role,
                volume.role == apfs::volume::APFS_VOL_ROLE_PREBOOT
            );
            if volume.role != apfs::volume::APFS_VOL_ROLE_PREBOOT {
                continue;
            }
            // Enumerate instead of treating a failed path lookup as absence.
            let root = volume.entries(&mut c.device, apfs::volume::ROOT_DIR_INO_NUM)?;
            let mut matching = None;
            let mut others = 0;
            let mut groups = 0;
            for dir in root.iter().filter(|d| {
                d.kind == apfs::FileKind::Directory
                    && stela_loader::boot_selection::parse_uuid(d.name.as_bytes()).is_some()
            }) {
                groups += 1;
                let children = volume.entries(&mut c.device, dir.oid)?;
                let policy = children
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case("LocalPolicy"));
                if dir.name.eq_ignore_ascii_case(&group) {
                    if matching.is_some() {
                        return Err("ambiguous Preboot volume group".into());
                    }
                    matching = Some((&dir.name, policy.map(|e| e.oid)));
                } else if let Some(policy) = policy {
                    others += 1;
                    let entries = volume.entries(&mut c.device, policy.oid)?;
                    let recovery = entries
                        .iter()
                        .filter(|e| e.name.ends_with(".recovery.img4"))
                        .count();
                    println!(
                        "{kind} other_policy entries={} recovery={recovery}",
                        entries.len()
                    );
                }
            }
            println!(
                "{kind} groups={groups} selected={} other_policy_dirs={others}",
                matching.is_some()
            );
            let Some((name, Some(oid))) = matching else {
                println!("{kind} no LocalPolicy directory for selected group");
                continue;
            };
            let entries = volume.entries(&mut c.device, oid)?;
            let files = preboot::local_policies(&mut c, &volume, name)?;
            println!(
                "{kind} LocalPolicy entries={} candidates={}",
                entries.len(),
                files.len()
            );
            for (name, data) in files {
                match LocalPolicy::parse(&name, &data) {
                    Ok(policy) => {
                        let same_group = policy
                            .volume_group
                            .map(|id| apfs::uuid_text(&id).eq_ignore_ascii_case(&group));
                        let same_boot = policy.nsih.map(|h| h.eq_ignore_ascii_case(&hash));
                        println!(
                            "LocalPolicy group_match={same_group:?} boot_match={same_boot:?} signature=unchecked"
                        );
                    }
                    Err(_) => println!("LocalPolicy unparsed, signature=unchecked"),
                }
            }
        }
    }
    Ok(())
}

struct Ipsw(Archive, Disk);
impl Ipsw {
    fn read(&mut self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let entry = self.0.find(name).ok_or_else(|| format!("missing {name}"))?;
        if entry.bytes == 0 || entry.bytes > limit {
            return Err(format!("invalid size for {name}").into());
        }
        let mut reader = self
            .0
            .open_member(&mut self.1, entry)
            .map_err(|e| e.to_string())?;
        let mut out = vec![0; usize::try_from(entry.bytes)?];
        let mut n = 0;
        while n < out.len() {
            let count = reader.read(&mut out[n..]).map_err(|e| e.to_string())?;
            if count == 0 {
                return Err(format!("short read of {name}").into());
            }
            n += count;
        }
        if reader.read(&mut [0]).map_err(|e| e.to_string())? != 0 {
            return Err("excess member bytes".into());
        }
        Ok(out)
    }
    fn component(&mut self, manifest: &Value, key: &str, kind: &str) -> Result<Vec<u8>> {
        let item = field(manifest, key)?;
        let path = string(field(item, "Info")?, "Path")?;
        let digest = field(item, "Digest")?.as_data().ok_or("missing digest")?;
        let limit = if key == "RestoreRamDisk" { 512 } else { 128 } << 20;
        let bytes = self.read(path, limit)?;
        // The IPSW reuses the normal files for these roles. The restore
        // manifest hashes their restore tags. Verify both digests without
        // mutating the member handed to the decoder.
        let restore = match key {
            "RestoreDeviceTree" => Some(("DeviceTree", b"rdtr")),
            "RestoreKernelCache" => Some(("KernelCache", b"rkrn")),
            _ => None,
        };
        let hash = if let Some((normal, tag)) = restore {
            let original = field(manifest, normal)?;
            if string(field(original, "Info")?, "Path")? != path
                || field(original, "Digest")?.as_data() != Some(&Sha384::digest(&bytes)[..])
            {
                return Err(format!("invalid shared member for {key}").into());
            }
            let prefix = b"\x16\x04IM4P\x16\x04";
            let start = bytes
                .get(..20)
                .ok_or("short IM4P")?
                .windows(prefix.len())
                .position(|w| w == prefix)
                .ok_or("invalid IM4P tag")?
                + prefix.len();
            if bytes.get(start..start + 4) != Some(kind.as_bytes()) {
                return Err("invalid source type".into());
            }
            Sha384::new()
                .chain_update(&bytes[..start])
                .chain_update(tag)
                .chain_update(&bytes[start + 4..])
                .finalize()
        } else {
            Sha384::digest(&bytes)
        };
        if hash[..] != *digest {
            return Err(format!("manifest digest mismatch for {key}").into());
        }
        let (payload, receipt) = im4p::decode_owned(bytes, limit.max(256 << 20))?;
        if receipt.payload_type != kind {
            return Err(format!("unexpected payload type for {key}").into());
        }
        Ok(payload)
    }
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a Value> {
    v.as_dictionary()
        .and_then(|d| d.get(key))
        .ok_or_else(|| format!("missing {key}").into())
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    field(v, key)?
        .as_string()
        .ok_or_else(|| format!("invalid {key}").into())
}

// This only checks consistency of the virtual board metadata. A global
// manifest cannot supply a personalized boot ticket or a trusted boot hash.
fn restore_domain(identity: &Value, ticket: &stela_loader::im4m::Manifest) -> Result<u32> {
    let mut domain = None;
    for (field, tag, expected) in [
        ("ApChipID", "CHIP", Some(0xfe00)),
        ("ApBoardID", "BORD", Some(0x20)),
        ("ApSecurityDomain", "SDOM", None),
    ] {
        let text = string(identity, field)?;
        let hex = text.strip_prefix("0x").ok_or("expected hexadecimal ID")?;
        let n = u32::from_str_radix(hex, 16)?;
        if expected.is_some_and(|id| id != n)
            || ticket.property(tag) != Some(&stela_loader::im4m::Value::Integer(u64::from(n)))
        {
            return Err(format!("inconsistent VMA2 {field} and {tag}").into());
        }
        if tag == "SDOM" {
            domain = Some(n);
        }
    }
    domain.ok_or_else(|| "missing VMA2 security domain".into())
}

#[test]
fn vma2_domain_requires_consistent_board_and_domain_metadata() {
    use stela_loader::im4m::{Manifest, Property, Value::Integer};
    let mut fields = plist::Dictionary::new();
    for (name, value) in [
        ("ApChipID", "0xFE00"),
        ("ApBoardID", "0x20"),
        ("ApSecurityDomain", "0x01"),
    ] {
        fields.insert(name.into(), Value::String(value.into()));
    }
    let identity = Value::Dictionary(fields);
    let mut manifest = Manifest {
        version: 0,
        properties: [("CHIP", 0xfe00), ("BORD", 0x20), ("SDOM", 1)]
            .into_iter()
            .map(|(name, n)| Property { name: name.into(), value: Integer(n) })
            .collect(),
        objects: vec![],
        sha384: String::new(),
        digest: [0; 48],
        signature_validated: false,
    };
    assert_eq!(restore_domain(&identity, &manifest).unwrap(), 1);
    for i in 0..3 {
        let saved = manifest.properties[i].value.clone();
        manifest.properties[i].value = Integer(2);
        assert!(restore_domain(&identity, &manifest).is_err());
        manifest.properties[i].value = saved;
    }
    manifest.properties.pop();
    assert!(restore_domain(&identity, &manifest).is_err());
}

fn pci_window(tree: &[u8]) -> Option<std::ops::Range<u64>> {
    let io = stela_contracts::adt::Node::root_exact(tree)?.child("arm-io")?;
    let pci = io.child("pcie")?;
    if !pci.compatible("pcie,vmapple1") || pci.property("ranges")?.len() != 28 {
        return None;
    }
    let cells = pci.cells32("ranges")?;
    let [0x02000000, _, _, lo, hi, size, size_hi] = cells[..] else {
        return None;
    };
    let bytes = u64::from(size) | (u64::from(size_hi) << 32);
    let start = io.translate_range(u64::from(lo) | (u64::from(hi) << 32), bytes)?;
    Some(start..start.checked_add(bytes)?)
}

fn inspect(ipsw: &mut Ipsw, id: &Value) -> Result<()> {
    let manifest = field(id, "Manifest")?;
    let chip = string(id, "ApChipID")?;
    let class = string(field(id, "Info")?, "DeviceClass")?;
    println!("{class} chip={chip} board={}", string(id, "ApBoardID")?);
    for role in [
        "Ap,SecurePageTableMonitor",
        "Ap,TrustedExecutionMonitor",
        "Ap,RestoreSecurePageTableMonitor",
        "Ap,RestoreTrustedExecutionMonitor",
        "SEP",
    ] {
        println!("  {role} present={}", field(manifest, role).is_ok());
    }
    let tree = ipsw.component(manifest, "DeviceTree", "dtre")?;
    let dt = DeviceTree::parse(&tree)?;
    let model = dt
        .property("/", "model")
        .and_then(|p| p.as_str())
        .ok_or("missing model")?;
    let chip = u32::from_str_radix(chip.trim_start_matches("0x"), 16)?;
    let dram = stela_soc_data::board::board_dram_base(&tree, chip);
    println!("  model={model} dram={dram:?}");
    if class == "vma2macosap" {
        // Comparison only. Never assign QEMU's RAM base to the guest.
        // https://github.com/qemu/qemu/blob/master/hw/vmapple/vmapple.c
        let window = pci_window(&tree).ok_or("unexpected VMA2 PCI ranges")?;
        let ram = 0x7000_0000;
        println!(
            "  memory.reg={:?} pci={window:#x?} overlap_with_qemu_ram_bytes={}",
            dt.property("/memory", "reg").and_then(|p| p.as_u64()),
            window.end.saturating_sub(window.start.max(ram))
        );
    }
    let trust = ipsw.component(manifest, "StaticTrustCache", "trst")?;
    println!(
        "  static trust entries={}",
        trust_cache::inspect_module(&trust)?.entries
    );
    let bytes = ipsw.component(manifest, "KernelCache", "krnl")?;
    if class == "vma2macosap" {
        use stela_loader::{boot_args, vma2};
        assert!(vma2::prepare(&tree, &bytes, &trust, 64 << 20, 8).is_err());
        assert!(vma2::prepare(&tree, &bytes, &trust, 8 << 30, 33).is_err());
        let boot = vma2::prepare(&tree, &bytes, &trust, 8 << 30, 8)?;
        let off = (boot.x0 - boot.load) as usize;
        let args = boot_args::decode(&boot.image[off..off + boot_args::BYTES])?;
        let adt = (args.device_tree - args.virt_base + args.phys_base - boot.load) as usize;
        let kc_start = KernelCollection::parse(&bytes)?.vm_base;
        assert_eq!(boot.kernel_pa % vma2::BLOCK, kc_start % vma2::BLOCK);
        assert_eq!(args.virt_base + (boot.kernel_pa - args.phys_base), kc_start);
        let staged = DeviceTree::parse(&boot.image[adt..adt + args.device_tree_length as usize])?;
        assert_eq!(staged.node("/cpus").unwrap().children.len(), 8);
        let bank = staged.property("/chosen", "nvram-proxy-data").unwrap();
        assert_eq!(bank.value, stela_soc_data::nor::nvram::empty_bank());
        assert_eq!(
            staged
                .property("/chosen", "nvram-bank-size")
                .unwrap()
                .as_u32(),
            Some(bank.value.len() as u32)
        );
        assert_eq!(args.phys_base, vma2::BASE);
        for (name, expected) in [("dram-base", args.phys_base), ("dram-size", args.mem_size)] {
            assert_eq!(
                staged.property("/chosen", name).and_then(|p| p.as_u64()),
                Some(expected)
            );
        }
        for (name, len) in [("random-seed", 256), ("cl4-entropy", 192)] {
            let slot = staged.locate("/chosen", name)?;
            assert_eq!(slot.value_bytes, len);
            assert!(slot.value_offset + len <= args.device_tree_length as usize);
            let offset = adt + slot.value_offset;
            assert!(boot.image[offset..offset + len].iter().all(|&b| b == 0));
        }
        assert_eq!(args.mem_size_actual, args.mem_size);
        let map = staged.node("/chosen/memory-map").unwrap();
        for (key, address) in [
            ("BootKC", boot.kernel_pa),
            ("BootArgs", boot.x0),
            ("DeviceTree", boot.load + adt as u64),
        ] {
            assert_eq!(map.property(key).unwrap().value[..8], address.to_le_bytes());
        }
        let tc = &map.property("TrustCache").unwrap().value;
        let pa = u64::from_le_bytes(tc[..8].try_into()?);
        let start = (pa - boot.load) as usize;
        let header = &boot.image[start..start + 8];
        assert_eq!(u32::from_le_bytes(header[..4].try_into()?), 1);
        let module = start + u32::from_le_bytes(header[4..].try_into()?) as usize;
        assert_eq!(start, 0);
        assert!(
            boot.load + adt as u64
                >= boot.kernel_pa + KernelCollection::parse(&bytes)?.image_bytes()
        );
        assert!(adt + args.device_tree_length as usize <= off);
        assert!(
            module >= start + 8 && module + trust.len() <= (boot.kernel_pa - boot.load) as usize
        );
        assert!(boot.image[module..module + trust.len()] == trust);
        // Optional single-PE execution image for the hosted firmware's raw
        // boot path. Only write a new file, after the manifest checks above.
        if let Some(path) = std::env::args_os().nth(2) {
            use std::io::Write;
            let raw = if let Some(disk) = std::env::args_os().nth(3) {
                let mut region = installed_region(&disk)?;
                vma2::prepare_installed(&tree, &bytes, &trust, 8 << 30, 1, &mut region)?
            } else {
                vma2::prepare(&tree, &bytes, &trust, 8 << 30, 1)?
            };
            let mut file = File::options().create_new(true).write(true).open(path)?;
            file.write_all(&raw.image)?;
            file.sync_all()?;
            println!(
                "VMA2 raw --dram-base {:#x} --load {:#x} --entry {:#x} --x0 {:#x}",
                vma2::BASE,
                raw.load,
                raw.pc,
                raw.x0
            );
        }
        assert_eq!(args.mem_size, 8 << 30);
        assert!(args.video.base >= boot.x0 + boot_args::BYTES as u64);
        assert_eq!(args.video.width * 4, args.video.row_bytes);
        assert_eq!(
            args.video.base + args.video.height * args.video.row_bytes,
            args.top_of_kernel_data
        );
        assert!(
            boot.image[(args.video.base - boot.load) as usize..]
                .iter()
                .all(|&b| b == 0)
        );
        assert_eq!(args.top_of_kernel_data, boot.load + boot.image.len() as u64);
        println!(
            "  staged pc={:#x} x0={:#x} ram={}",
            boot.pc, boot.x0, args.mem_size
        );
    }
    let kc = KernelCollection::parse(&bytes)?;
    let entry = kc.entry_offset()?;
    if kc.image_bytes() > 512 << 20 {
        return Err("kernel image exceeds inspection limit".into());
    }
    let image = kc.memory_image(&bytes)?;
    let entry_segment = kc
        .segment_containing(kc.entry()?.pc)
        .ok_or("unmapped kernel entry")?;
    if entry_segment.initial_protection & 4 == 0 || entry >= image.len() as u64 {
        return Err("kernel entry not executable".into());
    }
    println!(
        "  BootKC mapped={} entry_segment={} fileset={}",
        image.len(),
        entry_segment.name,
        kc.fileset_entries.len()
    );
    for name in [
        "com.apple.kernel",
        "com.apple.driver.AppleT8112PCIe",
        "com.apple.driver.AppleVirtIO",
        "com.apple.driver.AppleVirtualPlatform",
        "com.apple.iokit.AppleVirtIOStorage",
    ] {
        println!("  {name} present={}", kc.fileset_entry(name).is_some());
    }
    Ok(())
}
fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--policy-probe")) {
        let disk = std::env::args_os()
            .nth(2)
            .ok_or("expected hosted system.raw")?;
        return policy_probe(&mut installed_region(&disk)?);
    }
    let file = File::open(std::env::args_os().nth(1).ok_or("expected an IPSW path")?)?;
    let size = file.metadata()?.len();
    let mut disk = Disk(file, size);
    let mut ipsw = Ipsw(Archive::open(&mut disk).map_err(|e| e.to_string())?, disk);
    let build = Value::from_reader(Cursor::new(ipsw.read("BuildManifest.plist", 64 << 20)?))?;
    println!("build={}", string(&build, "ProductBuildVersion")?);
    let ids = field(&build, "BuildIdentities")?
        .as_array()
        .ok_or("invalid identities")?;
    let select = |class: &str| -> Result<&Value> {
        let mut candidates = ids.iter().filter(|id| {
            field(id, "Info").is_ok_and(|info| {
                string(info, "DeviceClass").ok() == Some(class)
                    && string(info, "RestoreBehavior").ok() == Some("Erase")
                    && string(info, "Variant").ok() == Some("Customer Erase Install (IPSW)")
            })
        });
        let id = candidates
            .next()
            .ok_or_else(|| format!("missing erase identity for {class}"))?;
        if candidates.next().is_some() {
            return Err(format!("ambiguous erase identity for {class}").into());
        }
        Ok(id)
    };
    let j473 = select("j473ap")?;
    let vma2 = select("vma2macosap")?;
    if std::env::args_os()
        .nth(3)
        .is_some_and(|arg| arg == "--restore-probe")
    {
        use std::io::Write;
        use stela_loader::vma2;
        let manifest = field(vma2, "Manifest")?;
        let tree = ipsw.component(manifest, "RestoreDeviceTree", "dtre")?;
        let mut template = DeviceTree::parse(&tree)?;
        let ticket = ipsw.read(
            "Firmware/Manifests/restore/macOS Customer/apticket.vma2macosap.im4m",
            1 << 20,
        )?;
        let global = stela_loader::im4m::parse(&ticket)?;
        let domain = restore_domain(vma2, &global)?;
        // Compare manifest metadata without treating a digest match as
        // proof of signature validity or authorization to boot.
        for name in ["KernelCache", "RestoreKernelCache", "RestoreRamDisk", "RestoreTrustCache"] {
            let digest = field(field(manifest, name)?, "Digest")?
                .as_data().ok_or("missing component digest")?;
            let present = global.objects.iter().any(|object| object.properties.iter().any(|p| {
                p.name == "DGST" && matches!(&p.value, stela_loader::im4m::Value::Data(d) if d == digest)
            }));
            println!("VMA2 global manifest {name} digest present={present}");
        }
        if let Some(prop) = template.property("/chosen", "security-domain")
            && !prop.placeholder && prop.value != domain.to_le_bytes()
        {
            return Err("VMA2 security domain conflicts with the device tree".into());
        }
        template.set_property("/chosen", "security-domain", domain.to_le_bytes().to_vec())?;
        let tree = template.serialize();
        for path in ["/", "/chosen", "/chosen/manifest-properties", "/arm-io"] {
            if let Some(node) = template.node(path) {
                for prop in &node.properties {
                    if prop.name().contains("serial") {
                        println!("VMA2 {path} {} recipe={} bytes={}", prop.name(), prop.placeholder, prop.value.len());
                    }
                }
            }
        }
        let kernel = ipsw.component(manifest, "RestoreKernelCache", "krnl")?;
        let trust = ipsw.component(manifest, "RestoreTrustCache", "rtsc")?;
        let disk = ipsw.component(manifest, "RestoreRamDisk", "rdsk")?;
        let raw = vma2::prepare_restore(&tree, &kernel, &trust, &disk, 8 << 30, 1)?;
        let off = usize::try_from(raw.x0 - raw.load)?;
        let args =
            stela_loader::boot_args::decode(&raw.image[off..off + stela_loader::boot_args::BYTES])?;
        let adt = usize::try_from(args.device_tree - args.virt_base + args.phys_base - raw.load)?;
        let staged = DeviceTree::parse(&raw.image[adt..adt + args.device_tree_length as usize])?;
        if staged.property("/chosen", "security-domain").is_none_or(|p| {
            p.placeholder || p.value != domain.to_le_bytes()
        }) {
            return Err("missing staged VMA2 security domain".into());
        }
        println!("VMA2 security-domain={domain}");
        let map = &staged
            .property("/chosen/memory-map", "RAMDisk")
            .ok_or("missing restore disk")?
            .value;
        let pa = u64::from_le_bytes(map[..8].try_into()?);
        let len = u64::from_le_bytes(map[8..].try_into()?);
        if pa < args.video.base + args.video.height * args.video.row_bytes
            || len != disk.len() as u64
            || pa + len > args.top_of_kernel_data
            || raw
                .image
                .get((pa - raw.load) as usize..(pa + len - raw.load) as usize)
                != Some(disk.as_slice())
        {
            return Err("invalid staged restore disk".into());
        }
        let path = std::env::args_os().nth(2).ok_or("missing output")?;
        let mut file = File::options().create_new(true).write(true).open(path)?;
        file.write_all(&raw.image)?;
        file.sync_all()?;
        println!(
            "VMA2 raw --dram-base {:#x} --load {:#x} --entry {:#x} --x0 {:#x}",
            vma2::BASE,
            raw.load,
            raw.pc,
            raw.x0
        );
        return Ok(());
    }
    for role in [
        "OS",
        "SystemVolume",
        "StaticTrustCache",
        "RestoreRamDisk",
        "BaseSystem",
        "DeviceTree",
        "KernelCache",
    ] {
        let a = field(field(j473, "Manifest")?, role)?;
        let b = field(field(vma2, "Manifest")?, role)?;
        let same_path = string(field(a, "Info")?, "Path")? == string(field(b, "Info")?, "Path")?;
        let da = field(a, "Digest")?.as_data().ok_or("missing J473 digest")?;
        let db = field(b, "Digest")?.as_data().ok_or("missing VMA2 digest")?;
        println!(
            "{role} same_manifest_path_and_digest={}",
            same_path && !da.is_empty() && da == db
        );
    }
    for id in [j473, vma2] {
        inspect(&mut ipsw, id)?;
    }
    Ok(())
}
