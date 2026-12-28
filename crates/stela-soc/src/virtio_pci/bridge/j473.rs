//! J473DEV enumeration experiment. Addresses from the 26B131 /arm-io/apcie
//! node. Register layout references Linux drivers/pci/controller/pcie-apple.c
//! and arch/arm64/boot/dts/apple/t8112.dtsi. Only port 0 has a link partner.
//! Uncharacterized tuning registers in the declared controller banks retain
//! written bits for this experiment. They do not model analog PHY behavior.
use super::{Backend, Error, Function, Root};
use alloc::{boxed::Box, collections::BTreeMap};
use stela_contracts::{
    bus::{Access, AdvancePolicy, Bus, Direction, MapError, MmioDevice, MmioError, Width},
    interrupt::{AicInput, Wire},
    refuse,
};

const CORE: u64 = 0x6_8000_0000;
const PORT: u64 = 0x6_8100_0000;
const ECAM: u64 = 0x6_9000_0000;
const OUT: u64 = 0x6_c000_0000;
const BANKS: &[(u64, u64)] = &[
    // The AXI fabric at 0x6_8c00_0000 belongs to the board bridge model.
    // Stay out of the DART and power-management banks between port windows.
    (CORE, 0x4000),
    (CORE + 0x80000, 0x90000),
    (PORT, 0x8000),
    (PORT + 0xc000, 0x5000),
    (PORT + 0x1000000, 0x8000),
    (PORT + 0x100c000, 0x5000),
    (PORT + 0x2000000, 0x8000),
    (PORT + 0x200c000, 0x5000),
    (PORT + 0x3000000, 0x8000),
    (PORT + 0x300c000, 0x5000),
    (ECAM, 0x10000000),
    (OUT, 0x40000000),
];

pub fn matches(reg: &[u8], irqs: &[u8]) -> bool {
    let has = |base: u64| reg.chunks_exact(16).any(|p| p[..8] == base.to_le_bytes());
    reg.len() % 16 == 0
        && has(ECAM)
        && has(CORE)
        && has(PORT)
        && irqs
            == [781u32, 784, 787, 790]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<alloc::vec::Vec<_>>()
}

struct Enumeration;
impl Backend for Enumeration {
    fn exchange(&mut self, _: &[u8], _: &mut [u8]) -> super::Result<usize> {
        Err(Error::Backend)
    }
}

struct Controller {
    port: [u8; 256],
    regs: BTreeMap<u64, u32>,
    endpoint: Root<Enumeration>,
    trace: fn(u64, bool),
    remaining: usize,
    previous: Option<(u64, bool)>,
    seen_endpoint: bool,
    link_irq: bool,
}

pub fn install(bus: &mut Bus, trace: fn(u64, bool)) -> Result<(), MapError> {
    // Only the ECAM and outbound aperture require exclusive ownership.
    // Auxiliary register ranges can contain pre-installed board devices.
    for &(base, size) in BANKS {
        if base >= ECAM {
            bus.check_free(base, size)?;
        }
    }
    let mut port = [0; 256];
    {
        // Only bridge 0 has a provider in the projected device tree.
        let p = &mut port;
        p[0..4].copy_from_slice(&0x4730_1234u32.to_le_bytes());
        p[4] = 6;
        p[6] = 0x10;
        p[10] = 4;
        p[11] = 6;
        p[14] = 1;
        p[0x19] = 1;
        p[0x1a] = p[0x19];
        p[0x20..0x24].copy_from_slice(&0xfff0_c000u32.to_le_bytes());
        p[0x34] = 0x40;
        p[0x40] = 0x10;
        p[0x42] = 0x42;
        // PCI Express v2 capability at 0x40. Report the same x1 Gen1
        // link in LNKCAP, LNKCAP2, LNKCTL2 and the negotiated status.
        p[0x4c] = 0x11;
        p[0x4e] = 0x10; // data link layer active reporting capable
        p[0x6c] = 2; // supported speeds vector, bit 1 = 2.5 GT/s
        p[0x70] = 1;
        p[0x52] = 0x11;
        p[0x53] = 0x20;
    }
    // Test function only. No disk, network or identity service is advertised.
    let endpoint = Root::new(
        Function::new(63).expect("valid type"),
        Enumeration,
        AicInput::new(0, 781),
        0,
        0,
    )
    .expect("aligned");
    let mut regs = BTreeMap::new();
    for (offset, value) in [
        (0x24, 1),
        (0x28, 16),
        (0x50, 1),
        (0x58, 1),
        (0x4000, 0x1f001f),
    ] {
        regs.insert(CORE + offset, value);
    }
    for i in 0..4 {
        let b = PORT + i * 0x1000000;
        for offset in [0x800, 0x804, 0x810, 0x814] {
            regs.insert(b + offset, 1);
        }
        regs.insert(b + 0x104, u32::MAX);
        if i == 0 {
            regs.insert(b + 0x80, 1);
            regs.insert(b + 0x208, 1);
        }
    }
    let id = bus.add(Box::new(Controller {
        port,
        regs,
        endpoint,
        trace,
        remaining: 480,
        link_irq: false,
        previous: None,
        seen_endpoint: false,
    }));
    for &(base, size) in BANKS {
        if base >= ECAM {
            bus.map(id, base, size, base)?;
        } else if let Err(e) = bus.map_gaps(id, base, size, base)
            && !matches!(e, MapError::Overlap { .. })
        {
            return Err(e);
        }
    }
    Ok(())
}

impl Controller {
    // The port control IRQ is separate from the endpoint's MSI vectors.
    // Pending events survive masking and are acknowledged by writing ones.
    fn update_irq(&mut self, a: &mut Access<'_>) {
        let pending = self.regs.get(&(PORT + 0x100)).copied().unwrap_or(0);
        let level = pending & !self.regs[&(PORT + 0x104)] != 0;
        if self.link_irq != level {
            self.link_irq = level;
            a.interrupts
                .set_level(Wire::Aic(AicInput::new(0, 781)), level);
        }
    }

    fn transact(
        &mut self,
        pa: u64,
        w: Width,
        write: Option<u64>,
        a: &mut Access<'_>,
    ) -> super::Result<u64> {
        let width = w.bytes() as usize;
        let event = (pa, write.is_some());
        if self.remaining > 0 && self.previous != Some(event) {
            self.previous = Some(event);
            self.remaining -= 1;
            (self.trace)(pa, write.is_some());
        }
        if w == Width::Double {
            let lo = self.transact(pa, Width::Word, write.map(|x| x & 0xffffffff), a)?;
            let hi = self.transact(pa + 4, Width::Word, write.map(|x| x >> 32), a)?;
            return Ok(lo | (hi << 32));
        }
        if pa >= OUT {
            let pci = pa - OUT + 0xc0000000;
            let p = &self.port;
            let lower = u64::from(super::super::word(p, 0x20) & 0xfff0) << 16;
            let upper = (u64::from(super::super::word(p, 0x22)) << 16) | 0xfffff;
            if self.regs.get(&(PORT + 0x208)) != Some(&1)
                || p[4] & 2 == 0
                || pci < lower
                || pci > upper
            {
                return Ok(w.mask());
            }
            let f = &mut self.endpoint.function;
            let Some(off) = f.decode(pci, width) else {
                return Ok(w.mask());
            };
            if let Some(v) = write {
                if f.bar_write(off, width, v as u32)? {
                    return Err(Error::Backend);
                }
                return Ok(0);
            }
            return f.bar_read(off, width).map(u64::from);
        }
        if pa >= ECAM {
            let addr = (pa - ECAM) as usize;
            let bus = addr >> 20;
            if bus != 0 {
                let port = &self.port;
                if bus != port[0x19] as usize
                    || bus > port[0x1a] as usize
                    || self.regs.get(&(PORT + 0x208)) != Some(&1)
                {
                    return Ok(w.mask());
                }
                if !self.seen_endpoint && addr & 0xff000 == 0 {
                    self.seen_endpoint = true;
                    (self.trace)(pa, write.is_some());
                }
                return self
                    .endpoint
                    .ecam(addr & 0xfffff, width, write.map(|v| v as u32), a.interrupts)
                    .map(u64::from);
            }
            if addr >= 4096 {
                return Ok(w.mask());
            }
            let off = addr & 4095;
            if off >= 256 {
                // DesignWare port controls are in the root's extended
                // config page. They are distinct from the endpoint BAR.
                if (0x700..0x900).contains(&off) {
                    let data = self.regs.entry(pa & !3).or_default();
                    let shift = (pa & 3) * 8;
                    if let Some(v) = write {
                        *data = (*data & !((w.mask() << shift) as u32)) | ((v << shift) as u32);
                    }
                    return Ok(u64::from(*data >> shift) & w.mask());
                }
                return Ok(0);
            }
            let p = &mut self.port;
            if let Some(v) = write {
                for (i, b) in v.to_le_bytes()[..width].iter().enumerate() {
                    if matches!(off+i,4..=5|0x18..=0x33|0x3c|0x3e..=0x3f|0x48..=0x49|0x50..=0x51|0x70..=0x71)
                    {
                        p[off + i] = *b;
                    }
                }
                p[0x70] = (p[0x70] & !15) | 1;
            }
            return super::super::read(p, off, width).map(u64::from);
        }
        let key = pa & !3;
        let shift = (pa & 3) * 8;
        let old = self.regs.get(&key).copied().unwrap_or(0);
        if let Some(v) = write {
            let mut value = (old & !((w.mask() << shift) as u32)) | ((v << shift) as u32);
            // Both the common PHY and each lane acknowledge the two
            // reference clock requests. See Asahi m1n1 src/pcie.c.
            if (CORE + 0x80000..CORE + 0x94000).contains(&key) && key % 0x4000 == 0 {
                value = (value & !12) | ((value & 3) << 2);
                self.regs.insert(key + 8, u32::from(value & 0x83 == 3));
            }
            if key == CORE + 0x24 {
                self.regs.insert(CORE + 0x28, (value & 1) << 4);
            }
            if key == CORE + 0x50 {
                self.regs.insert(CORE + 0x58, value & 1);
            }
            if key == CORE + 0x28 || key == CORE + 0x58 {
                return Ok(0);
            }
            if (PORT..PORT + 0x4000000).contains(&key) {
                let base = key & !0xffffff;
                match key - base {
                    0x208 | 0x804 => return Ok(0),
                    0x100 | 0x104 => {
                        let bits = (v << shift) as u32;
                        self.regs.insert(
                            key,
                            if key - base == 0x100 {
                                old & !bits
                            } else {
                                value
                            },
                        );
                        self.update_irq(a);
                        return Ok(0);
                    }
                    0x108 | 0x10c => {
                        let mask = self.regs.entry(base + 0x104).or_default();
                        if key - base == 0x108 {
                            *mask |= (v << shift) as u32;
                        } else {
                            *mask &= !((v << shift) as u32);
                        }
                        self.update_irq(a);
                        return Ok(0);
                    }
                    0x80 | 0x814 if base == PORT => {
                        self.regs.insert(key, value);
                        let up = self.regs[&(PORT + 0x80)] & self.regs[&(PORT + 0x814)] & 1;
                        let previous = self.regs.insert(PORT + 0x208, up);
                        if previous != Some(up) {
                            let event = if up != 0 { 1 << 12 } else { 1 << 14 };
                            *self.regs.entry(PORT + 0x100).or_default() |= event;
                            self.update_irq(a);
                        }
                        self.port[0x52] = if up != 0 { 0x11 } else { 0 };
                        self.port[0x53] = if up != 0 { 0x20 } else { 0 };
                        return Ok(0);
                    }
                    _ => (),
                }
            }
            if self.regs.len() >= 4096 && !self.regs.contains_key(&key) {
                return Err(Error::Access);
            }
            self.regs.insert(key, value);
        }
        Ok(u64::from(old >> shift) & w.mask())
    }
}

impl MmioDevice for Controller {
    fn name(&self) -> &'static str {
        "J473-APCIE"
    }
    fn advance_policy(&self) -> AdvancePolicy {
        AdvancePolicy::Passive
    }
    fn read(&mut self, offset: u64, width: Width, a: &mut Access<'_>) -> Result<u64, MmioError> {
        self.transact(offset, width, None, a)
            .map_err(|_| MmioError::Unsupported {
                device: self.name(),
                offset,
                width,
                direction: Direction::Read,
                reason: refuse!("unsupported PCI read"),
            })
    }
    fn write(
        &mut self,
        offset: u64,
        width: Width,
        v: u64,
        a: &mut Access<'_>,
    ) -> Result<(), MmioError> {
        self.transact(offset, width, Some(v), a)
            .map(|_| ())
            .map_err(|_| MmioError::Unsupported {
                device: self.name(),
                offset,
                width,
                direction: Direction::Write,
                reason: refuse!("unsupported PCI write"),
            })
    }
}
