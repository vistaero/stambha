//! Golden Gate 26B131, utility region 6. Only the guest creates entries.
use super::{AppleDevices, BlockDevice};
use stela_contracts::crc::crc32_ieee;

const START: u64 = (26 << 20) / 512;
const SIZE: usize = 6 << 20;
const PAGE: usize = 4096;
const MAGIC: u32 = 0xeaeaeaea;

impl AppleDevices {
    /// Explicit first-use initialization on a dedicated, offline AUX partition.
    /// Return false for a recognized existing header. Never repair in place.
    pub fn initialize_vma2_ean(disk: &mut dyn BlockDevice) -> Result<bool, &'static str> {
        let id = disk.identity();
        if id.read_only || id.blocks != 65536 || id.block_size != 512 {
            return Err("expected writable 32 MiB VMA2 AUX");
        }
        let mut buf = alloc::vec![0u8; 64 * 1024];
        for offset in (0..SIZE).step_by(buf.len()) {
            disk.read(START + (offset / 512) as u64, &mut buf)
                .map_err(|_| "cannot inspect VMA2 EAN")?;
            if offset == 0 && buf[..PAGE].iter().any(|&b| b != 0) {
                let field = |i: usize| u32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
                if field(0) == 1 && field(4) == MAGIC && field(12) == SIZE as u32
                    && (PAGE..=SIZE).contains(&(field(16) as usize))
                    && field(PAGE - 4) == crc32_ieee(&buf[..PAGE - 4])
                {
                    return Ok(false);
                }
                return Err("unrecognized VMA2 EAN header, leaving AUX untouched");
            }
            if buf.iter().any(|&b| b != 0) {
                return Err("nonempty VMA2 EAN without header, leaving AUX untouched");
            }
        }
        let header = &mut buf[..PAGE];
        for (dst, value) in header.chunks_exact_mut(4).zip([1, MAGIC, 0, SIZE as u32, PAGE as u32]) {
            dst.copy_from_slice(&value.to_le_bytes());
        }
        let crc = crc32_ieee(&header[..PAGE - 4]);
        header[PAGE - 4..].copy_from_slice(&crc.to_le_bytes());
        disk.write(START, header).map_err(|_| "cannot write VMA2 EAN header")?;
        disk.flush().map_err(|_| "cannot flush VMA2 EAN header")?;
        let (expected, rest) = buf.split_at_mut(PAGE);
        disk.read(START, &mut rest[..PAGE]).map_err(|_| "cannot reread VMA2 EAN header")?;
        if expected != &rest[..PAGE] {
            return Err("VMA2 EAN header readback mismatch");
        }
        Ok(true)
    }
}

#[test]
fn vma2_ean_requires_blank_region_and_preserves_existing_state() {
    use stela_drivers::block::RamDisk;
    let mut disk = RamDisk::new("aux", 65536, 512);
    let init = AppleDevices::initialize_vma2_ean;
    let mut page = [0; PAGE];
    disk.write(START - 1, &[7; 512]).unwrap();
    disk.write(65535, &[1; 512]).unwrap();
    assert!(init(&mut disk).is_err());
    disk.read(START, &mut page).unwrap();
    assert_eq!(page, [0; PAGE]);
    disk.write(65535, &[0; 512]).unwrap();
    assert_eq!(init(&mut disk), Ok(true));
    disk.read(START, &mut page).unwrap();
    // Independent zlib.crc32 of the header emitted by vma2_aux.py.
    assert_eq!(&page[PAGE - 4..], &0x80c7b8d5u32.to_le_bytes());
    disk.write(START + 8, &[9; 512]).unwrap();
    assert_eq!(init(&mut disk), Ok(false));
    let mut sector = [0; 512];
    disk.read(START - 1, &mut sector).unwrap();
    assert_eq!(sector, [7; 512]);
    disk.read(START + 8, &mut sector).unwrap();
    assert_eq!(sector, [9; 512]);
    page[PAGE - 1] ^= 1;
    disk.write(START, &page).unwrap();
    assert!(init(&mut disk).is_err());
    let mut after = [0; PAGE];
    disk.read(START, &mut after).unwrap();
    assert_eq!(after, page);
}
