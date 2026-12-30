//! VirtualMac2,1 staging, independent of the physical SoC and SPTM layout.
//! A prepared image is not an authenticated boot or permission to execute it.
use crate::{
    Result, apple_device_tree::DeviceTree, boot_args, kernel_collection::KernelCollection,
    trust_cache,
};
use alloc::{format, vec::Vec};
use stela_contracts::{refuse, require};

/// Immediately above the end of the VMA2 arm-io aperture.
pub const BASE: u64 = 0x8000_0000;
/// XNU's initial L2 blocks cover 32 MiB at a time (16 KiB granule).
pub const BLOCK: u64 = 32 << 20;
const PAGE: u64 = 16384;
const MAX_IMAGE: u64 = 128 << 20;

/// Local VM label, never a hardware credential. The outer disk partition
/// persists across disposable AUX partitions and independent restore boots.
pub fn disk_serial(partition: [u8; 16]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new().chain_update(b"stambha/vma2/serial/v1\0")
        .chain_update(partition).finalize();
    let mut serial = [0; 32];
    serial[..6].copy_from_slice(b"STELA-");
    for (dst, byte) in serial[6..30].chunks_exact_mut(2).zip(digest) {
        let hex = b"0123456789ABCDEF";
        dst[0] = hex[(byte >> 4) as usize];
        dst[1] = hex[(byte & 15) as usize];
    }
    serial
}

/// Public VM identifier. The high byte marks the local Stela namespace.
/// A clone retaining the partition GUID also retains this identifier.
pub fn disk_chip_id(partition: [u8; 16]) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new()
        .chain_update(b"stambha/vma2/virtual-chip/v1\0")
        .chain_update(partition)
        .finalize();
    let mut bytes = [0x53; 8];
    bytes[..7].copy_from_slice(&digest[..7]);
    u64::from_le_bytes(bytes)
}

/// Golden Gate VMA2 util region 2 starts at 10 MiB. Only read the
/// two CHRP banks advertised by the staged tree, not the whole region.
pub const AUX_NVRAM_OFFSET: u64 = 10 << 20;
pub const AUX_NVRAM_BYTES: usize = stela_soc_data::nor::nvram::BANK_SIZE
    * stela_soc_data::nor::nvram::BANK_COUNT as usize;

/// Return the newest valid bank. A blank image uses the initial proxy,
/// but an unrecognized nonblank store must not be silently reinitialized.
pub fn aux_nvram_bank(bytes: &[u8]) -> Result<Option<(u32, &[u8])>> {
    use stela_soc_data::nor::nvram;
    require!(bytes.len() == AUX_NVRAM_BYTES, "invalid VMA2 NVRAM extent");
    if bytes.iter().all(|&b| b == 0) {
        return Ok(None);
    }
    let newest = bytes.chunks_exact(nvram::BANK_SIZE).enumerate()
        .filter(|(_, bank)| nvram::validate(bank).is_ok())
        .max_by_key(|(index, bank)| (nvram::generation(bank), *index))
        .ok_or(refuse!("no valid CHRP bank in VMA2 AUX"))?;
    Ok(Some((newest.0 as u32, newest.1)))
}

pub struct Prepared {
    /// Contiguous initial contents starting at load. Remaining RAM is untouched.
    pub image: Vec<u8>,
    pub load: u64,
    pub kernel_pa: u64,
    pub pc: u64,
    pub x0: u64,
}

fn end(start: u64, size: u64, limit: u64) -> Result<u64> {
    let next = start
        .checked_add(size)
        .and_then(|v| v.checked_next_multiple_of(PAGE))
        .ok_or(refuse!("VMA2 region overflow"))?;
    require!(
        size > 0 && start.is_multiple_of(PAGE) && next <= limit,
        "invalid VMA2 boot region"
    );
    Ok(next)
}

fn region(start: u64, size: u64) -> Vec<u8> {
    [start.to_le_bytes(), size.to_le_bytes()].concat()
}

pub fn prepare(tree: &[u8], kernel: &[u8], trust: &[u8], ram: u64, cpus: u32) -> Result<Prepared> {
    stage(
        DeviceTree::parse(tree)?,
        kernel,
        trust,
        ram,
        cpus,
        Boot::Normal,
    )
}

enum Boot<'a> {
    Normal,
    Installed,
    Restore(&'a [u8]),
}

/// Stage the matching restore cache and APFS memory disk for a local
/// recovery boot. The caller must isolate all writable storage.
pub fn prepare_restore(
    tree: &[u8],
    kernel: &[u8],
    trust: &[u8],
    disk: &[u8],
    ram: u64,
    cpus: u32,
) -> Result<Prepared> {
    require!(
        disk.len() <= 512 << 20
            && disk.len().is_multiple_of(4096)
            && disk.get(32..36) == Some(b"NXSB"),
        "invalid VMA2 APFS restore disk"
    );
    stage(
        DeviceTree::parse(tree)?,
        kernel,
        trust,
        ram,
        cpus,
        Boot::Restore(disk),
    )
}

/// Stage an installed System from the inner guest disk. The IPSW supplies
/// the virtual board components, never a substitute for the installed seal.
pub fn prepare_installed<R: stela_formats::payload::ReadAt>(
    tree: &[u8],
    kernel: &[u8],
    trust: &[u8],
    ram: u64,
    cpus: u32,
    source: &mut R,
) -> Result<Prepared> {
    stage(
        installed_tree(tree, source)?,
        kernel,
        trust,
        ram,
        cpus,
        Boot::Installed,
    )
}

fn installed_tree<R: stela_formats::payload::ReadAt>(
    tree: &[u8],
    source: &mut R,
) -> Result<DeviceTree> {
    use crate::{boot_policy, im4m, installed};
    use stela_formats::{apfs, img4, preboot};
    let mut selected = None;
    for (offset, _) in apfs::container_partitions(source)? {
        let mut container = apfs::Container::open(&mut *source, offset)?;
        if !container
            .volumes()?
            .iter()
            .any(|v| v.role == apfs::volume::APFS_VOL_ROLE_SYSTEM)
        {
            continue;
        }
        if selected.is_some() {
            return Err(refuse!("ambiguous System containers").into());
        }
        let (volume, set, evidence) = installed::select(&mut container, &Default::default())?;
        let hash = evidence
            .root_hash
            .ok_or(refuse!("no installed root hash"))?;
        let name = preboot::root_snapshot_name(&hash);
        let system = container
            .volumes()?
            .into_iter()
            .find(|v| {
                v.role == apfs::volume::APFS_VOL_ROLE_SYSTEM
                    && apfs::uuid_text(&v.volume_group).eq_ignore_ascii_case(&set.volume_group)
            })
            .ok_or(refuse!("missing System volume"))?;
        let seal = system
            .snapshot_seal(&mut container.device, &name)?
            .ok_or(refuse!("installed root snapshot absent"))?;
        require!(
            hex::encode(&seal.root) == hash,
            "root snapshot seal mismatch"
        );
        let object = set.object(b"isys")?.ok_or(refuse!("missing isys"))?;
        let file = preboot::read(&mut container, &volume, object)?;
        let parts = img4::parse(&file)?;
        let manifest = parts.manifest.ok_or(refuse!("isys lacks a manifest"))?;
        let parsed = im4m::parse(manifest)?;
        let mut dt = DeviceTree::parse(tree)?;
        boot_policy::apply_root_hash(
            &mut dt,
            boot_policy::SealedVolume::System,
            Some(parts.payload),
            Some((manifest, &parsed)),
        )?;
        let base = set
            .object(b"csys")?
            .ok_or(refuse!("missing BaseSystem root hash"))?;
        let base_file = preboot::read(&mut container, &volume, base)?;
        let base_parts = img4::parse(&base_file)?;
        boot_policy::apply_root_hash(
            &mut dt,
            boot_policy::SealedVolume::BaseSystem,
            Some(base_parts.payload),
            Some((manifest, &parsed)),
        )?;
        boot_policy::apply_root_snapshot(&mut dt, &name)?;
        use crate::root_selection::{self, Root};
        root_selection::apply(
            &mut dt,
            &Root::System {
                volume_group: set.volume_group,
                boot_hash: set.boot_hash,
            },
        )?;
        selected = Some(dt);
    }
    selected.ok_or(refuse!("missing installed System container").into())
}

fn boot_command(dt: &DeviceTree, installed: bool) -> Result<alloc::string::String> {
    let mut command_line = alloc::string::String::from("-v serial=3");
    if installed {
        let group = dt
            .property("/chosen", "apfs-preboot-uuid")
            .and_then(|p| p.as_str())
            .ok_or(refuse!("missing VMA2 Preboot group"))?;
        require!(
            crate::boot_selection::parse_uuid(group.as_bytes()).is_some()
                && dt.property("/chosen", "boot-uuid").and_then(|p| p.as_str()) == Some(group),
            "invalid VMA2 boot group"
        );
        command_line.push_str(&format!(" rd=uuid boot-uuid={group}"));
    }
    Ok(command_line)
}

fn stage(
    mut dt: DeviceTree,
    kernel: &[u8],
    trust: &[u8],
    ram: u64,
    cpus: u32,
    boot: Boot<'_>,
) -> Result<Prepared> {
    require!(
        ram.is_multiple_of(PAGE) && (1..=32).contains(&cpus),
        "invalid VMA2 RAM or CPU count"
    );
    let limit = BASE.checked_add(ram).ok_or(refuse!("VMA2 RAM overflow"))?;
    require!(
        dt.property("/", "model").and_then(|p| p.as_str()) == Some("VirtualMac2,1")
            && dt.property("/arm-io", "ranges").is_some_and(|p| p.value
                == [
                    0u64.to_le_bytes(),
                    0x10000000u64.to_le_bytes(),
                    0x70000000u64.to_le_bytes()
                ]
                .concat())
            && dt.property("/memory", "reg").and_then(|p| p.as_u64()) == Some(0),
        "unsupported VMA2 layout"
    );
    let nodes = &mut dt
        .node_mut("/cpus")
        .ok_or(refuse!("missing VMA2 CPUs"))?
        .children;
    nodes.retain(|n| {
        n.property("reg")
            .and_then(|p| p.as_u32())
            .is_some_and(|i| i < cpus)
    });
    require!(
        nodes.len() == cpus as usize
            && (0..cpus).all(|i| nodes
                .iter()
                .any(|n| n.property("reg").and_then(|p| p.as_u32()) == Some(i))),
        "incomplete VMA2 CPU topology"
    );
    dt.set_property("/memory", "reg", region(BASE, ram))?;
    dt.set_property("/chosen", "dram-base", BASE.to_le_bytes().to_vec())?;
    dt.set_property("/chosen", "dram-size", ram.to_le_bytes().to_vec())?;
    for (key, value) in [("chip-id", 0xfe00u32), ("board-id", 0x20)] {
        require!(
            dt.property("/chosen", key).and_then(|p| p.as_u32()) == Some(0),
            "unexpected VMA2 identity"
        );
        dt.set_property("/chosen", key, value.to_le_bytes().to_vec())?;
    }
    let kc = KernelCollection::parse(kernel)?;
    require!(
        kc.fileset_entry("com.apple.driver.AppleVirtualPlatform")
            .is_some()
            && kc.fileset_entry("com.apple.driver.AppleVirtIO").is_some()
            && kc.image_bytes() <= MAX_IMAGE,
        "expected VMA2 boot collection"
    );
    let entry = kc.entry()?.pc;
    require!(
        kc.segment_containing(entry)
            .is_some_and(|s| s.initial_protection & 4 != 0 && entry - s.vm_address < s.file_size),
        "invalid VMA2 entry"
    );
    // The high length bit denotes a firmware substitution recipe. XNU
    // consumes plain lengths. Omit unprovided values as physical boot does.
    fn remove_recipes(node: &mut crate::apple_device_tree::Node) {
        node.properties.retain(|p| !p.placeholder);
        for child in &mut node.children {
            remove_recipes(child);
        }
    }
    remove_recipes(&mut dt.root);
    // Reserve a local serial slot without replacing an existing property.
    if dt.property("/", "serial-number").is_none() {
        dt.set_property("/", "serial-number", alloc::vec![0; 32])?;
        if dt.property("/chosen", "unique-chip-id").is_none()
            && dt.property("/chosen", "boot-manifest-hash").is_none_or(|p| p.value.iter().all(|&b| b == 0))
        {
            dt.set_property("/chosen", "unique-chip-id", alloc::vec![0; 8])?;
        }
    }
    let mut command_line = boot_command(&dt, matches!(boot, Boot::Installed))?;
    // Reserve fixed-size CHRP slots. The firmware refreshes the proxy
    // from this VM's AUX before entry if a valid bank is present.
    use stela_soc_data::nor::nvram;
    dt.set_property("/chosen", "nvram-proxy-data", nvram::empty_bank())?;
    for (name, value) in [
        ("nvram-bank-size", nvram::BANK_SIZE as u32),
        ("nvram-bank-count", nvram::BANK_COUNT),
        ("nvram-current-bank", nvram::CURRENT_BANK),
    ] {
        dt.set_property("/chosen", name, value.to_le_bytes().to_vec())?;
    }
    let cache = trust_cache::compose(&[trust])?;
    let virt = kc.vm_base & !(BLOCK - 1);
    let kernel_pa = BASE + (kc.vm_base - virt);
    // On VMA2 only the trust cache is mapped below segLOWEST. Keep
    // the device tree with the boot arguments above the collection.
    // Preserve the kernel's offset in its initial translation block.
    let len = dt.encoded_bytes();
    let tc = kernel_pa
        .checked_sub(end(0, cache.len() as u64, limit)?)
        .ok_or(refuse!("VMA2 trust cache underflow"))?;
    let load = tc;
    require!(load >= BASE, "VMA2 metadata does not fit before kernel");
    let adt = end(kernel_pa, kc.image_bytes(), limit)?;
    let x0 = end(adt, len as u64, limit)?;
    // The progress renderer also runs with serial output. Back its boot
    // surface with real, zeroed pages outside the protected collection.
    let surface = end(x0, boot_args::BYTES as u64, limit)?;
    let video = boot_args::Video {
        base: surface,
        display: 1,
        row_bytes: 4096,
        width: 1024,
        height: 768,
        depth: 32,
    };
    let surface_end = end(surface, video.row_bytes * video.height, limit)?;
    let mut top = surface_end;
    require!(
        surface_end - BASE <= MAX_IMAGE && kc.vm_base.checked_add(ram).is_some(),
        "VMA2 image too large"
    );
    let map = dt
        .node_mut("/chosen/memory-map")
        .ok_or(refuse!("missing VMA2 memory map"))?;
    for (i, (key, start, size)) in [
        ("BootKC", kernel_pa, kc.image_bytes()),
        ("TrustCache", tc, cache.len() as u64),
        ("DeviceTree", adt, len as u64),
        ("BootArgs", x0, boot_args::BYTES as u64),
    ]
    .into_iter()
    .enumerate()
    {
        map.replace_property(&format!("MemoryMapReserved-{i}"), key, region(start, size))?;
    }
    if let Boot::Restore(disk) = boot {
        let size = disk.len() as u64;
        top = end(surface_end, size, limit)?;
        map.replace_property("MemoryMapReserved-4", "RAMDisk", region(surface_end, size))?;
        command_line.push_str(" rd=md0 -restore");
    }
    let tree = dt.serialize();
    require!(tree.len() == len, "VMA2 memory map changed size");
    let args = boot_args::encode(&boot_args::BootArgs {
        revision: boot_args::REVISION,
        version: boot_args::VERSION,
        command_line,
        phys_base: BASE,
        virt_base: virt,
        mem_size: ram,
        mem_size_actual: ram,
        top_of_kernel_data: top,
        video,
        device_tree: virt + (adt - BASE),
        device_tree_length: len as u32,
        ..Default::default()
    })?;
    let mut image = kc.memory_image(kernel)?;
    let mapped = image.len();
    let prefix = (kernel_pa - load) as usize;
    image.resize((top - load) as usize, 0);
    image.copy_within(..mapped, prefix);
    image[..prefix].fill(0);
    if let Boot::Restore(disk) = boot {
        let start = (surface_end - load) as usize;
        image[start..start + disk.len()].copy_from_slice(disk);
    }
    for (pa, data) in [
        (tc, cache.as_slice()),
        (adt, tree.as_slice()),
        (x0, args.as_slice()),
    ] {
        let off = (pa - load) as usize;
        image[off..off + data.len()].copy_from_slice(data);
    }
    Ok(Prepared {
        image,
        load,
        kernel_pa,
        pc: kernel_pa + kc.entry_offset()?,
        x0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_chip_id_is_stable_and_separate_from_the_serial() {
        let id = disk_chip_id([1; 16]);
        assert_eq!(id, disk_chip_id([1; 16]));
        assert_ne!(id, disk_chip_id([2; 16]));
        assert_eq!(id >> 56, 0x53);
        assert_ne!(&id.to_le_bytes(), &disk_serial([1; 16])[..8]);
    }

    #[test]
    fn virtual_serial_is_local_stable_and_terminated() {
        let serial = disk_serial([1; 16]);
        assert_eq!(serial, disk_serial([1; 16]));
        assert_ne!(serial, disk_serial([2; 16]));
        assert!(serial.starts_with(b"STELA-"));
        assert!(serial[6..30].iter().all(u8::is_ascii_hexdigit));
        assert_eq!(&serial[30..], &[0, 0]);
    }

    #[test]
    fn aux_nvram_rejects_corruption_and_falls_back_to_intact_bank() {
        use stela_soc_data::nor::nvram::{BANK_SIZE, empty_bank};
        let mut bytes = alloc::vec![0; AUX_NVRAM_BYTES];
        assert!(aux_nvram_bank(&bytes).unwrap().is_none());
        assert!(aux_nvram_bank(&bytes[1..]).is_err());
        bytes[..BANK_SIZE].copy_from_slice(&empty_bank());
        assert_eq!(aux_nvram_bank(&bytes).unwrap().unwrap().0, 0);
        bytes[BANK_SIZE..].copy_from_slice(&empty_bank());
        assert_eq!(aux_nvram_bank(&bytes).unwrap().unwrap().0, 1);
        bytes[BANK_SIZE + 20] ^= 1;
        assert_eq!(aux_nvram_bank(&bytes).unwrap().unwrap().0, 0);
        bytes[16] ^= 1;
        assert!(aux_nvram_bank(&bytes).is_err());
    }

    #[test]
    fn installed_boot_needs_matching_group_and_never_changes_probe_args() {
        let mut dt = DeviceTree {
            root: crate::apple_device_tree::Node::named("device-tree").unwrap(),
        };
        dt.ensure_child("/", "chosen").unwrap();
        assert!(boot_command(&dt, true).is_err());
        let group = "01234567-89AB-CDEF-8123-456789ABCDEF";
        let uuid = format!("{group}\0").into_bytes();
        dt.set_property("/chosen", "apfs-preboot-uuid", uuid.clone())
            .unwrap();
        dt.set_property(
            "/chosen",
            "boot-uuid",
            b"01234567-89AB-CDEF-8123-456789ABCDE0\0".to_vec(),
        )
        .unwrap();
        assert!(boot_command(&dt, true).is_err());
        dt.set_property("/chosen", "boot-uuid", uuid).unwrap();
        assert_eq!(
            boot_command(&dt, true).unwrap(),
            format!("-v serial=3 rd=uuid boot-uuid={group}")
        );
        assert_eq!(boot_command(&dt, false).unwrap(), "-v serial=3");
        for key in ["apfs-preboot-uuid", "boot-uuid"] {
            dt.set_property("/chosen", key, b"bad\0".to_vec()).unwrap();
        }
        assert!(boot_command(&dt, true).is_err());
    }
    #[test]
    fn regions_check_padding_and_overflow() {
        assert_eq!(end(BASE, 1, BASE + PAGE).unwrap(), BASE + PAGE);
        assert!(end(BASE, 1, BASE + PAGE - 1).is_err());
        assert!(end(BASE, 0, BASE).is_err());
        assert!(end(BASE, u64::MAX, u64::MAX).is_err());
        assert!(end(BASE + 1, PAGE, BASE + 2 * PAGE).is_err());
    }
}
