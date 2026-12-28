//! Firmware smoke test. All RAM, translations and interrupt lines are private.
use super::*;
use crate::dart::Dart;
use alloc::vec::Vec;
use stela_contracts::{
    bus::{Access, MmioDevice, Width},
    dma::{DmaError, Memory},
    interrupt::InterruptLatch,
};

const RAM: u64 = 0x8_0000_0000;
const PAGE: usize = 0x4000;
const IO: u64 = 0x200_4000;
const BAR: u64 = 0x8000_0000;
struct Scratch(Vec<u8>);
impl Scratch {
    fn range(&self, pa: u64, len: usize) -> Option<core::ops::Range<usize>> {
        let off = usize::try_from(pa.checked_sub(RAM)?).ok()?;
        Some(off..off.checked_add(len).filter(|end| *end <= self.0.len())?)
    }
}
impl Memory for Scratch {
    fn read(&mut self, pa: u64, b: &mut [u8]) -> bool {
        let Some(r) = self.range(pa, b.len()) else {
            return false;
        };
        b.copy_from_slice(&self.0[r]);
        true
    }
    fn write(&mut self, pa: u64, b: &[u8]) -> bool {
        let Some(r) = self.range(pa, b.len()) else {
            return false;
        };
        self.0[r].copy_from_slice(b);
        true
    }
    fn check_range(&mut self, pa: u64, len: usize, _: bool) -> core::result::Result<(), DmaError> {
        self.range(pa, len).map(|_| ()).ok_or(DmaError::Memory)
    }
}

struct Loopback;
impl Backend for Loopback {
    fn exchange(&mut self, req: &[u8], out: &mut [u8]) -> Result<usize> {
        if req != b"ping" || out.len() != 4 {
            return Err(Error::Backend);
        }
        out.copy_from_slice(b"pong");
        Ok(4)
    }
}

pub fn run() -> Result<()> {
    let mut ram = Scratch(vec![0; 3 * PAGE]);
    // Two-level T8110 walk on stream 1, same layout as dart/tests.rs.
    for (offset, entry) in [
        (8, ((RAM + 0x4000) >> 4) | 1),
        (PAGE + 8, ((RAM + 0x8000) >> 4) | 1 | (0xfff << 40)),
    ] {
        ram.0[offset..offset + 8].copy_from_slice(&entry.to_le_bytes());
    }
    let bytes = &mut ram.0[2 * PAGE..];
    for (offset, addr, flags) in [(0, IO + 192, 1), (16, IO + 208, 2)] {
        bytes[offset..offset + 8].copy_from_slice(&addr.to_le_bytes());
        bytes[offset + 8] = 4;
        bytes[offset + 12] = flags;
        bytes[offset + 14] = 1;
    }
    bytes[66] = 1;
    bytes[192..196].copy_from_slice(b"ping");
    let line = AicInput::new(0, 3);
    let mut root = Root::new(Function::new(2)?, Loopback, line, 1, IO)?;
    let mut latch = InterruptLatch::new();
    if root.ecam(0, 4, None, &mut latch)? != 0x10421af4
        || root.ecam(4096, 4, None, &mut latch)? != u32::MAX
    {
        return Err(Error::Access);
    }
    root.ecam(16, 4, Some(BAR as u32), &mut latch)?;
    root.ecam(4, 2, Some(6), &mut latch)?;
    let mut dart = Dart::new(16, None);
    let mut access = Access::new(0, 0, &mut latch);
    for (offset, value) in [(0xc00, 2), (0x1004, 1), (0x1404, (RAM >> 14) << 2 | 1)] {
        dart.write(offset, Width::Word, value, &mut access)
            .map_err(|_| Error::Dma)?;
    }
    let mut port = Port {
        memory: &mut ram,
        iommu: &mut dart,
        stream: 1,
        access: &mut access,
    };
    let i = IO as u32;
    for (p, w, x) in [
        (20, 1, 1),
        (20, 1, 3),
        (8, 4, 1),
        (12, 4, 1),
        (20, 1, 11),
        (24, 2, 2),
        (32, 4, i),
        (40, 4, i + 64),
        (48, 4, i + 128),
        (28, 2, 1),
        (20, 1, 15),
        (256, 2, 0),
    ] {
        root.mmio(BAR + p, w, Some(x), &mut port)?;
    }
    if root.mmio(BAR + 512, 1, None, &mut port)? != 1
        || latch.take_aic_inputs() != [(line, true), (line, false)]
    {
        return Err(Error::State);
    }
    let bytes = &ram.0[2 * PAGE..];
    if &bytes[208..212] != b"pong" || bytes[130] != 1 || bytes[136] != 4 {
        return Err(Error::Queue);
    }
    Ok(())
}
#[test]
fn firmware_round_trip() {
    assert_eq!(run(), Ok(()));
}
