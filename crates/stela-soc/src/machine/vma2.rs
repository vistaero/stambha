//! Virtual platform: no DART, PMGR or AIC in the PCI path.
use super::*;
use crate::uart::ConsoleSink;
pub(super) use crate::virtio_pci::bridge::vma2::gic::Gic;
use crate::virtio_pci::bridge::vma2::{Host, Platform};
use stela_contracts::dma::{DmaError, Iommu, Port};
mod ctrr;
mod bdif;
mod ean;
mod config_dma;
mod clocks;
mod surface;
mod graphics;
mod buttons;
#[cfg(test)]
mod peripheral_tests;
use ctrr::AvpCtrr;

pub(super) struct Board {
    pub ids: [u64; 2],
    pub keys: stela_engine::machine::pointer_keys::Bank,
    pub gic: DeviceId,
    ctrr: DeviceId,
    bdif: Option<DeviceId>,
    config_dma: DeviceId,
    aes: DeviceId,
    rtc: DeviceId,
    mapper: DeviceId,
    graphics: DeviceId,
    buttons: DeviceId,
    pci: DeviceId,
    online: u32,
    pub contexts: Vec<Option<u64>>,
    ram: core::ops::Range<u64>,
}

impl AppleDevices {
    pub fn install_vma2_usb(&mut self) -> Result<(), MapError> {
        self.install_vma2_usb_for(false)
    }

    pub fn install_vma2_usb_for(&mut self, restore: bool) -> Result<(), MapError> {
        let pci = self.vma2.as_ref().ok_or(MapError::UnknownDevice)?.pci;
        self.bus.device_mut::<Host>(pci).ok_or(MapError::UnknownDevice)?
            .attach_usb(restore).map_err(|_| MapError::InvalidSharedView)
    }

    /// Deliver one complete controller frame supplied by a host transport.
    /// False means the host must retain it until the guest posts a buffer.
    pub fn vma2_usb_receive(
        &mut self,
        memory: &mut dyn Memory,
        access: &mut Access<'_>,
        frame: &[u8],
    ) -> Result<bool, crate::virtio_pci::Error> {
        self.usb_transfer(memory, access, |pci, port| pci.usb_receive(port, frame))
    }

    /// Fetch one outbound frame only when the host transport is ready.
    pub fn vma2_usb_transmit(
        &mut self,
        memory: &mut dyn Memory,
        access: &mut Access<'_>,
    ) -> Result<Option<Vec<u8>>, crate::virtio_pci::Error> {
        self.usb_transfer(memory, access, Host::usb_transmit)
    }

    fn usb_transfer<T>(
        &mut self,
        memory: &mut dyn Memory,
        access: &mut Access<'_>,
        transfer: impl FnOnce(&mut Host, &mut Port<'_, '_>) -> Result<T, crate::virtio_pci::Error>,
    ) -> Result<T, crate::virtio_pci::Error> {
        use crate::virtio_pci::Error;
        let board = self.vma2.as_ref().ok_or(Error::State)?;
        let mut guard = ctrr::DmaGuard(board.lock(&self.bus));
        let mut port = Port { memory, iommu: &mut guard, stream: 0, access };
        let (pci, gic) = self.bus.pair_mut::<Host, Gic>(board.pci, board.gic)
            .ok_or(Error::State)?;
        let delivered = transfer(pci, &mut port)?;
        gic.line(pci.intx().0 as usize + 3, pci.usb_irq());
        Ok(delivered)
    }

    pub fn vma2_enumerate_usb(&mut self) -> bool {
        self.vma2.as_ref().and_then(|b| self.bus.device_mut::<Host>(b.pci))
            .is_some_and(|pci| pci.enumerate_usb())
    }

    pub fn vma2_usb_client(&mut self, restore: bool) -> Option<UsbClient<'_>> {
        let host = self.bus.device_mut::<Host>(self.vma2.as_ref()?.pci)?;
        Some(UsbClient(host.usb_session(restore)?))
    }

    pub fn vma2_usb_progress(&self) -> Option<(&'static str, [u64; 3])> {
        self.bus.device::<Host>(self.vma2.as_ref()?.pci)?.usb_progress()
    }

    pub fn vma2_usb_queues(&self) -> Option<[[u64; 5]; 4]> {
        self.bus.device::<Host>(self.vma2.as_ref()?.pci)?.usb_queues()
    }

    pub fn vma2_usb_error(&self) -> Option<(usize, crate::virtio_pci::Error)> {
        self.bus.device::<Host>(self.vma2.as_ref()?.pci)?.usb_error()
    }

    pub fn vma2_usb_stats(&self) -> Option<[u64; 12]> {
        self.bus.device::<Host>(self.vma2.as_ref()?.pci)?.usb_stats()
    }

    pub fn vma2_disk_io(&self) -> Option<[u64; 2]> {
        self.bus.device::<Host>(self.vma2.as_ref()?.pci)?.disk_io()
    }

    pub fn vma2_msi_graphics_stats(&self) -> Option<([u64; 2], [u64; 3])> {
        let b = self.vma2.as_ref()?;
        Some((self.bus.device::<Gic>(b.gic)?.msi_stats,
              self.bus.device::<graphics::Graphics>(b.graphics)?.probes))
    }

    pub fn vma2_peripheral_stats(&self) -> Option<[u64; 3]> {
        let b = self.vma2.as_ref()?;
        let [pl, avp] = self.bus.device::<clocks::Clocks>(b.rtc)?.accesses;
        Some([pl, avp, self.bus.device::<surface::Mapper>(b.mapper)?.accesses])
    }

    pub fn install_vma2(
        &mut self,
        cpus: usize,
        ram: core::ops::Range<u64>,
        disk: Box<dyn BlockDevice>,
        console: impl ConsoleSink + 'static,
        keys: stela_engine::machine::pointer_keys::Bank,
        ids: [u64; 2],
        protected: core::ops::Range<u64>,
        wall: Option<stela_soc_data::pmu::WallClock>,
    ) -> Result<(), MapError> {
        let platform = Platform::GOLDEN_GATE;
        if self.vma2.is_some() || self.aic.is_some() || ram.start < 0x80000000 || ram.is_empty() {
            return Err(MapError::InvalidSharedView);
        }
        let controller = AvpCtrr::new(&ram, protected)?;
        let graphics = self.bus.install(Box::new(graphics::Graphics::default()),
            &[(0x30200000, 0x10000, 0)])?;
        let buttons = self.bus.install(Box::new(buttons::Buttons::default()),
            &[(0x20060000, 0x1000, 0)])?;
        let clocks = wall.map_or_else(clocks::Clocks::default, |w| {
            clocks::Clocks::new(w.unix_seconds, w.counter)
        });
        let rtc = self.bus.install(Box::new(clocks), &[
            (0x20050000, 0x1000, 0), (0x30240000, 0x1000, 0x1000),
        ])?;
        let mapper = self.bus.install(Box::new(surface::Mapper::default()),
            &[(0x30210000, 0x10000, 0)])?;
        // The VMA2 ADT has no DART stream, PMGR or hardware UID provider.
        // Feed the existing S8000 FIFO through the board's protected DMA port.
        let config = stela_soc_data::aes::Config {
            version: 3,
            address_width: stela_soc_data::aes::DEFAULT_ADDRESS_WIDTH,
            key_disable: stela_soc_data::aes::KeyDisable {
                bytes: 0x4000,
                word: 0,
                keys: [None; 3],
            },
        };
        let engine = Aes::new(config, None, None).map_err(|_| MapError::InvalidSharedView)?;
        let aes = self.bus.install(
            Box::new(engine),
            &[
                (Platform::AES_REGS, crate::aes::BLOCK_BYTES, 0),
                (Platform::AES_DISABLE, config.key_disable.bytes, crate::aes::BLOCK_BYTES),
            ],
        )?;
        let config_dma = self.bus.install(
            Box::new(config_dma::Config::default()),
            &[(0x4f_fff8, 8, 0), (0x40_06cc, 32, 8)],
        )?;
        let ctrr = self.bus.install(Box::new(controller), &[(0x30260000, 0x10000, 0)])?;
        let gic = Gic::install(&mut self.bus, cpus)?;
        let pci = platform.install(&mut self.bus, None)?;
        self.bus
            .device_mut::<Host>(pci)
            .ok_or(MapError::UnknownDevice)?
            .attach(disk)
            .map_err(|_| MapError::InvalidSharedView)?;
        self.bus.install(
            Box::new(Pl011(Box::new(console))),
            &[(0x20010000, 0x10000, 0)],
        )?;
        self.vma2 = Some(Board {
            graphics,
            buttons,
            rtc,
            mapper,
            aes,
            config_dma,
            bdif: None,
            ctrr,
            ids,
            keys,
            gic,
            pci,
            online: 1,
            contexts: alloc::vec![None;cpus],
            ram,
        });
        Ok(())
    }
}
impl Board {
    pub(super) fn clock_irq(&self, bus: &mut Bus, now: u64) {
        let (rtc, gic) = bus.pair_mut::<clocks::Clocks, Gic>(self.rtc, self.gic)
            .expect("installed VMA2 RTC and GIC");
        gic.line(34, rtc.update(now));
    }
    pub fn lock(&self, bus: &Bus) -> Option<(u64, u64)> {
        bus.device::<AvpCtrr>(self.ctrr).expect("installed AVP CTRR").lock()
    }
    pub fn pump(
        &self,
        bus: &mut Bus,
        memory: &mut dyn Memory,
        access: &mut Access<'_>,
    ) -> Result<(), DeviceError> {
        let mut guard = ctrr::DmaGuard(self.lock(bus));
        self.clock_irq(bus, access.now);
        let mut port = Port {
            memory,
            iommu: &mut guard,
            stream: 0,
            access,
        };
        bus.device_mut::<config_dma::Config>(self.config_dma)
            .ok_or(DeviceError::NoDevice)?
            .service(&mut port);
        if let Some(id) = self.bdif {
            bus.device_mut::<bdif::Aux>(id).ok_or(DeviceError::NoDevice)?.service(&mut port);
        }
        let aes = bus.device_mut::<Aes>(self.aes).ok_or(DeviceError::NoDevice)?;
        if aes.pending() {
            aes.run(&mut port).map_err(describe_transfer)?;
        }
        // A write-one-to-clear can remove the level without queuing work.
        let aes_irq = aes.irq_level();
        let buttons_irq = bus.device::<buttons::Buttons>(self.buttons)
            .ok_or(DeviceError::NoDevice)?.irq();
        let (pci, gic) = bus
            .pair_mut::<Host, Gic>(self.pci, self.gic)
            .ok_or(DeviceError::NoDevice)?;
        let done = pci.service(&mut port);
        gic.line(Platform::AES_IRQ as usize, aes_irq);
        gic.line(37, buttons_irq);
        let (id, level) = pci.intx();
        gic.line(id as usize, level);
        gic.line(id as usize + 1, pci.disk_irq());
        gic.line(id as usize + 2, pci.aux_irq());
        gic.line(id as usize + 3, pci.usb_irq());
        done.map(|_| ()).map_err(|error| {
            DeviceError::TransferRefused(stela_contracts::refuse!(
                "VMA2 DMA queue rejected: {reason}", reason = alloc::format!("{error:?}")
            ))
        })
    }
    pub fn call(
        &mut self,
        [fid, target, entry, context]: [u64; 4],
        starts: &mut Vec<Start>,
        reset: &mut Option<Reset>,
    ) -> Option<u64> {
        let supported = |id| {
            matches!(
                id,
                0x84000000 | 0x84000003 | 0xc4000003 | 0x84000004 | 0xc4000004 | 0x84000008
                    ..=0x8400000a
            )
        };
        let arg = |v: u64| {
            if fid & 0x40000000 == 0 {
                v as u32 as u64
            } else {
                v
            }
        };
        let cpu = arg(target) as usize;
        Some(match fid {
            // XNU osfmk/arm64/hv_hvc.h. The PAC service probe has no
            // side effects. Do not claim any unimplemented CPU/OEM service.
            0xc10000f0 => 0,
            _ if matches!(fid >> 24, 0x80 | 0x81 | 0x83 | 0x86 | 0xc0 | 0xc1 | 0xc3 | 0xc6) => u64::MAX,
            0x84000000 => 0x10000,
            0x8400000a => {
                if supported(arg(target)) {
                    0
                } else {
                    u64::MAX
                }
            }
            0x84000003 | 0xc4000003 | 0x84000004 | 0xc4000004 if cpu >= self.contexts.len() => {
                -2i64 as u64
            }
            0x84000004 | 0xc4000004 => {
                if arg(entry) != 0 {
                    -2i64 as u64
                } else {
                    u64::from(self.online & (1 << cpu) == 0)
                }
            }
            0x84000003 | 0xc4000003 => {
                if self.online & (1 << cpu) != 0 {
                    return Some(-4i64 as u64);
                }
                let address = arg(entry);
                if address & 3 != 0 || !self.ram.contains(&address) {
                    return Some(-9i64 as u64);
                }
                self.contexts[cpu] = Some(arg(context));
                self.online |= 1 << cpu;
                starts.push(Start { cpu, address });
                0
            }
            0x84000008 | 0x84000009 => {
                *reset = Some(Reset {
                    transition: if fid == 0x84000008 {
                        Transition::PowerOff
                    } else {
                        Transition::Restart
                    },
                    reason: "VMA2 PSCI".into(),
                });
                0
            }
            _ if matches!(fid >> 24, 0x84 | 0xc4) => u64::MAX,
            _ => return None,
        })
    }
}

struct Pl011(Box<dyn ConsoleSink>);
impl MmioDevice for Pl011 {
    fn name(&self) -> &'static str {
        "VMA2-PL011"
    }
    fn read(&mut self, off: u64, _: Width, _: &mut Access<'_>) -> Result<u64, MmioError> {
        Ok(match off {
            0x18 => 0x90,
            0x30 => 0x301,
            0xfe0..=0xffc => {
                [0x11, 0x10, 0x14, 0, 0x0d, 0xf0, 5, 0xb1][((off - 0xfe0) / 4) as usize]
            }
            _ => 0,
        })
    }
    fn write(&mut self, off: u64, _: Width, v: u64, _: &mut Access<'_>) -> Result<(), MmioError> {
        if off == 0 {
            let _ = self.0.transmit(v as u8);
        }
        Ok(())
    }
}

#[cfg(test)]
struct Ram([u8; 8192]);
#[cfg(test)]
impl Memory for Ram {
    fn check_range(&mut self, pa: u64, n: usize, _: bool) -> Result<(), DmaError> {
        if pa.checked_add(n as u64).is_some_and(|end| end <= 8192) {
            Ok(())
        } else {
            Err(DmaError::Memory)
        }
    }
    fn read(&mut self, pa: u64, dst: &mut [u8]) -> bool {
        if self.check_range(pa, dst.len(), false).is_err() {
            return false;
        }
        dst.copy_from_slice(&self.0[pa as usize..][..dst.len()]);
        true
    }
    fn write(&mut self, pa: u64, src: &[u8]) -> bool {
        if self.check_range(pa, src.len(), true).is_err() {
            return false;
        }
        self.0[pa as usize..][..src.len()].copy_from_slice(src);
        true
    }
}

#[cfg(test)]
fn test_board() -> AppleDevices {
    use stela_drivers::block::RamDisk;
    struct Sink;
    impl ConsoleSink for Sink {
        fn transmit(&mut self, _: u8) -> Result<(), crate::uart::ConsoleBusy> {
            Ok(())
        }
    }
    let mut m = AppleDevices::new();
    assert!(m.initial_pointer_keys(0).is_none());
    assert!(stela_engine::machine::pointer_keys::Bank::fresh(|_| Err(())).is_err());
    m.install_vma2(
        2,
        0x80000000..0x90000000,
        Box::new(RamDisk::new("", 4, 512)),
        Sink,
        stela_engine::machine::pointer_keys::Bank::fresh(|b| {
            b.fill(7);
            Ok::<_, ()>(())
        }).unwrap(),
        [11, 12],
        0x81000000..0x82000000,
        None,
    )
    .unwrap();
    assert!(m.initial_pointer_keys(0).is_some());
    m
}

#[test]
fn vma2_usb_banks_queues_and_completes_frames_only_on_host_demand() {
    use stela_contracts::bus::Width::*;
    let mut m = test_board();
    let map = Platform::GOLDEN_GATE;
    let slot = map.ecam + 0x18000;
    let bar = map.mmio + 0xc000;
    let mut latch = stela_contracts::interrupt::InterruptLatch::new();
    let a = &mut Access::new(0, 0, &mut latch);
    assert_eq!(m.bus.read(slot, Word, a), Ok(0xffff_ffff));
    m.install_vma2_usb().unwrap();
    assert!(m.install_vma2_usb().is_err());
    assert_eq!(m.bus.read(slot, Word, a), Ok(0x1a01106b));
    assert_eq!(m.bus.read(slot + 8, Word, a), Ok(0x0c03fe01));
    assert_eq!(m.bus.read(slot + 0x7c, Word, a), Ok(0x400));
    assert_eq!(m.bus.read(slot + 0x80, Word, a), Ok(8));
    m.bus.write(slot + 16, Word, map.pci_base + 0xc000, a).unwrap();
    m.bus.write(slot + 4, Half, 6, a).unwrap();
    assert_eq!(m.bus.read(bar + 18, Half, a), Ok(4));
    m.bus.write(bar + 0x404, Word, 1, a).unwrap();
    assert_eq!(m.bus.read(bar + 0x404, Word, a), Ok(1));
    assert_eq!(m.bus.read(bar + 0x400, Word, a), Ok(0));
    for (off, w, val) in [(20, Byte, 1), (20, Byte, 3), (8, Word, 1),
                         (12, Word, 1), (20, Byte, 11)] {
        m.bus.write(bar + off, w, val, a).unwrap();
    }
    for queue in [0, 1] {
        m.bus.write(bar + 22, Half, queue, a).unwrap();
        assert_eq!(m.bus.read(bar + 28, Half, a), Ok(0));
        assert_eq!(m.bus.read(bar + 24, Half, a), Ok(4));
        assert!(m.bus.write(bar + 24, Half, 8, a).is_err());
        m.bus.write(bar + 24, Half, 4, a).unwrap();
        for (off, addr) in [(32, 256), (40, 512), (48, 528)] {
            m.bus.write(bar + off, Double, addr + 4096 * queue, a).unwrap();
        }
        m.bus.write(bar + 28, Half, 1, a).unwrap();
    }
    for queue in [2, 3] {
        m.bus.write(bar + 22, Half, queue, a).unwrap();
        assert_eq!(m.bus.read(bar + 32, Double, a), Ok(0));
        m.bus.write(bar + 32, Double, 4096 * queue, a).unwrap();
    }
    m.bus.write(bar + 20, Byte, 15, a).unwrap();
    assert_eq!(m.bus.read(bar + 32, Double, a), Ok(12288));
    assert!(m.bus.write(bar + 256, Half, 3, a).is_err());
    m.bus.write(bar + 22, Half, 0, a).unwrap();
    assert_eq!(m.bus.read(bar + 32, Double, a), Ok(256));
    let mut ram = Ram([0; 8192]);
    let board = m.vma2.as_ref().unwrap();
    ram.0[514] = 1;
    ram.0[516] = 3;
    ram.0[304..312].copy_from_slice(&1024u64.to_le_bytes());
    ram.0[312] = 64;
    ram.0[316] = 2;
    let before = ram.0;
    board.pump(&mut m.bus, &mut ram, a).unwrap();
    assert_eq!(m.vma2_usb_queues(), Some([[4, 1, 64, 2, 0], [4, 0, 0, 0, 0], [0; 5], [0; 5]]));
    assert_eq!(ram.0, before);
    ram.0[4096 + 514] = 9; // producer overrun
    m.bus.write(slot + 4, Half, 2, a).unwrap();
    a.now += 24_000_000;
    board.pump(&mut m.bus, &mut ram, a).unwrap();
    assert_eq!(m.vma2_usb_queues().unwrap()[1][4], 0);
    m.bus.write(slot + 4, Half, 6, a).unwrap();
    board.pump(&mut m.bus, &mut ram, a).unwrap();
    assert_eq!(m.vma2_usb_queues().unwrap()[1][4], 1);
    assert_eq!(m.vma2_usb_error(), Some((1, crate::virtio_pci::Error::QueueOverrun(9, 4))));
    ram.0[4096 + 514] = 1;
    ram.0[4096 + 264] = 32;
    m.bus.write(bar + 256, Half, 1, a).unwrap();
    board.pump(&mut m.bus, &mut ram, a).unwrap();
    assert_eq!(m.vma2_usb_queues().unwrap()[1], [4, 1, 32, 0, 1]);
    assert_eq!(m.vma2_usb_stats(), Some([15, 1, 1, 0, 0, 1, 0, 1, 0, 0, 2, 1]));
    assert_eq!(m.bus.read(bar + 512, Byte, a), Ok(0));
    // Keep an unrelated queue selected while a host frame arrives on RX.
    use crate::virtio_pci::Error;
    m.bus.write(bar + 22, Half, 3, a).unwrap();
    let unchanged = ram.0;
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[0; 65]), Err(Error::TransferSize(65)));
    m.bus.write(slot + 4, Half, 2, a).unwrap();
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[7]), Err(Error::State));
    m.bus.write(slot + 4, Half, 6, a).unwrap();
    assert_eq!(ram.0, unchanged);
    ram.0[316] = 1;
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[7]), Err(Error::DescriptorFlags(1)));
    ram.0[316] = 2;
    ram.0[304..312].copy_from_slice(&528u64.to_le_bytes());
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[7]), Err(Error::BufferOverlap));
    ram.0[304..312].copy_from_slice(&8191u64.to_le_bytes());
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[7, 8]), Err(Error::Dma));
    ram.0[304..312].copy_from_slice(&1024u64.to_le_bytes());
    assert_eq!(ram.0, unchanged);
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[7, 8]), Ok(true));
    assert_eq!(&ram.0[1024..1027], &[7, 8, 0]);
    assert_eq!(&ram.0[530..540], &[1, 0, 3, 0, 0, 0, 2, 0, 0, 0]);
    assert_eq!(m.bus.read(bar + 512, Byte, a), Ok(1));
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[9]), Ok(false));
    assert_eq!(m.bus.read(bar + 22, Half, a), Ok(3));
    ram.0[512] = 1; // NO_INTERRUPT
    ram.0[514] = 2;
    ram.0[518] = 3;
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[9]), Ok(true));
    assert_eq!(ram.0[530], 2);
    assert_eq!(ram.0[1024], 9);
    assert_eq!(m.bus.read(bar + 512, Byte, a), Ok(0));
    m.vma2.as_ref().unwrap().pump(&mut m.bus, &mut ram, a).unwrap();
    assert_eq!(m.vma2_usb_queues().unwrap()[0], [4, 0, 0, 0, 0]);
    // TX is independent of the two RX completions above. No second kick
    // should be necessary to pull the already pending chain.
    let tx = 4096;
    ram.0[tx + 256..tx + 264].copy_from_slice(&6000u64.to_le_bytes());
    ram.0[tx + 264] = 2;
    ram.0[tx + 268] = 1;
    ram.0[tx + 270] = 1;
    ram.0[tx + 272..tx + 280].copy_from_slice(&6100u64.to_le_bytes());
    ram.0[tx + 280] = 3;
    ram.0[tx + 284] = 1;
    ram.0[6000..6002].copy_from_slice(&[1, 2]);
    ram.0[6100..6103].copy_from_slice(&[3, 4, 5]);
    let unchanged = ram.0;
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Err(Error::InvalidDescriptor(0)));
    assert_eq!(ram.0, unchanged);
    ram.0[tx + 284] = 2;
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Err(Error::DescriptorFlags(2)));
    ram.0[tx + 284] = 0;
    ram.0[tx + 282] = 2;
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Err(Error::TransferSize(131077)));
    ram.0[tx + 282] = 0;
    ram.0[tx + 272..tx + 280].copy_from_slice(&8191u64.to_le_bytes());
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Err(Error::Dma));
    ram.0[tx + 272..tx + 280].copy_from_slice(&6100u64.to_le_bytes());
    assert_eq!(ram.0[tx + 530], 0);
    assert_eq!(m.bus.read(bar + 512, Byte, a), Ok(0));
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Ok(Some(vec![1, 2, 3, 4, 5])));
    assert_eq!(&ram.0[tx + 530..tx + 540], &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(m.bus.read(bar + 512, Byte, a), Ok(1));
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Ok(None));
    m.vma2.as_ref().unwrap().pump(&mut m.bus, &mut ram, a).unwrap();
    assert_eq!(m.vma2_usb_queues().unwrap()[1], [4, 0, 0, 0, 1]);
    // Enumerate on the two existing queues without resetting their cursors.
    assert!(m.vma2_enumerate_usb());
    assert!(!m.vma2_enumerate_usb());
    let pump = |m: &mut AppleDevices, ram: &mut Ram, a: &mut Access<'_>| {
        a.now += 24_000_000;
        m.vma2.as_ref().unwrap().pump(&mut m.bus, ram, a).unwrap();
    };
    pump(&mut m, &mut ram, a);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "sending-reset");
    ram.0[514] = 3;
    ram.0[520] = 3;
    pump(&mut m, &mut ram, a);
    assert_eq!(&ram.0[1024..1030], &[0, 0, 0, 0, 0, 2]);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "waiting-reset");
    ram.0[tx + 514] = 2;
    ram.0[tx + 268] = 0;
    ram.0[6000..6002].copy_from_slice(&[4, 16]);
    pump(&mut m, &mut ram, a);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "sending-descriptor");
    ram.0[514] = 4;
    ram.0[522] = 3;
    pump(&mut m, &mut ram, a);
    assert_eq!(&ram.0[1030..1038], &[128, 6, 0, 1, 0, 0, 18, 0]);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "waiting-descriptor");
    ram.0[tx + 514] = 3;
    ram.0[tx + 264] = 20;
    ram.0[6000..6004].copy_from_slice(&[1, 0, 18, 1]);
    ram.0[6019] = 1;
    pump(&mut m, &mut ram, a);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "reading-configuration");
    ram.0[514] = 5;
    pump(&mut m, &mut ram, a);
    assert_eq!(&ram.0[1030..1038], &[128, 6, 0, 2, 0, 0, 0, 32]);
    let configuration = [
        1, 0, 9, 2, 32, 0, 1, 7, 0, 0x80, 50, 9, 4, 3, 0, 2, 0xff, 0xfe, 2, 0,
        7, 5, 0x85, 2, 0, 2, 0, 7, 5, 9, 2, 0, 2, 0,
    ];
    ram.0[tx + 514] = 4;
    ram.0[tx + 264] = configuration.len() as u8;
    ram.0[6000..6000 + configuration.len()].copy_from_slice(&configuration);
    pump(&mut m, &mut ram, a);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "selecting-mux");
    ram.0[514] = 6;
    pump(&mut m, &mut ram, a);
    assert_eq!(&ram.0[1030..1038], &[0, 9, 7, 0, 0, 0, 0, 0]);
    ram.0[tx + 514] = 5;
    ram.0[tx + 264] = 2;
    pump(&mut m, &mut ram, a);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "mux-configured");
    // Make only one RX descriptor available at a time. The OUT version
    // packet and IN poll must use the guest's advertised endpoint numbers.
    ram.0[514] = 7;
    pump(&mut m, &mut ram, a);
    assert_eq!(&ram.0[1024..1030], &[20, 0, 0, 0, 9, 1]);
    let version = ram.0[1030..1050].to_vec();
    ram.0[514] = 8;
    ram.0[tx + 514] = 6;
    ram.0[6000..6002].copy_from_slice(&[1, 9]);
    pump(&mut m, &mut ram, a);
    assert_eq!(&ram.0[1024..1030], &[0, 0, 1, 0, 0x85, 1]);
    ram.0[tx + 514] = 7;
    ram.0[tx + 264] = 22;
    ram.0[6000..6002].copy_from_slice(&[1, 0x85]);
    ram.0[6002..6022].copy_from_slice(&version);
    pump(&mut m, &mut ram, a);
    assert_eq!(m.vma2_usb_progress().unwrap().0, "mux-active");
    assert!(m.bus.write(bar + 22, Half, 4, a).is_err());
    m.bus.write(bar + 20, Byte, 0, a).unwrap();
    assert_eq!(m.vma2_usb_stats(), Some([0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 1]));
    assert_eq!(m.vma2_usb_receive(&mut ram, a, &[9]), Err(Error::State));
    assert_eq!(m.vma2_usb_transmit(&mut ram, a), Err(Error::State));
    assert_eq!(m.vma2_usb_progress().unwrap().0, "disconnected");
    assert_eq!(m.bus.read(bar + 18, Half, a), Ok(4));
    assert_eq!(m.bus.read(bar + 0x404, Word, a), Ok(0));
    for queue in 0..4 {
        m.bus.write(bar + 22, Half, queue, a).unwrap();
        assert_eq!(m.bus.read(bar + 32, Double, a), Ok(0));
    }
}

#[test]
fn vma2_aes_software_key_dma_ctrr_and_gic() {
    let mut m = test_board();
    let mut latch = stela_contracts::interrupt::InterruptLatch::new();
    let mut access = Access::new(0, 0, &mut latch);
    let mut ram = stela_contracts::dma::test_support::Ram::new(0x80ff_c000, 0x8000);
    let base = Platform::AES_REGS;
    assert_eq!(m.bus.read(Platform::AES_DISABLE, Width::Word, &mut access), Ok(15));
    // Enable SPI 50 in group zero on CPU 0.
    let dist = Platform::GOLDEN_GATE.distributor;
    m.bus.write(dist, Width::Word, 1, &mut access).unwrap();
    m.bus.write(dist + 0x104, Width::Word, 1 << 18, &mut access).unwrap();
    m.physical_icc(0, Encoding::new(3, 0, 4, 6, 0), Some(255));
    m.physical_icc(0, Encoding::new(3, 0, 12, 12, 6), Some(1));
    let mut send = |m: &mut AppleDevices, ram: &mut dyn Memory, off, value| {
        m.bus.write(base + off, Width::Word, value, &mut access).unwrap();
        m.vma2.as_ref().unwrap().pump(&mut m.bus, ram, &mut access).unwrap();
    };
    send(&mut m, &mut ram, 0x1c, 0x20);
    send(&mut m, &mut ram, 8, 1);
    // AES-128 ECB, all-zero software key and plaintext, then interrupting FLAG.
    for word in [0x1010_0000, 0, 0, 0, 0, 0x5000_0010, 0, 0x80ff_c000, 0x80ff_d000, 0x8800_002a] {
        send(&mut m, &mut ram, 0x200, word);
    }
    assert_eq!(&ram.bytes[0x1000..0x1010], &[0x66,0xe9,0x4b,0xd4,0xef,0x8a,0x2c,0x3b,
        0x88,0x4c,0xfa,0x59,0xca,0x34,0x2b,0x2e]);
    assert!(m.pins(0).unwrap().fiq);
    send(&mut m, &mut ram, 0x18, 0x20);
    assert!(!m.pins(0).unwrap().fiq);
    m.bus.write(0x302600b0, Width::Double, 7, &mut access).unwrap();
    for word in [0x5000_0010, 0, 0x80ff_c000, 0x8100_0000] {
        m.bus.write(base + 0x200, Width::Word, word, &mut access).unwrap();
    }
    m.vma2.as_ref().unwrap().pump(&mut m.bus, &mut ram, &mut access).unwrap();
    assert_eq!(&ram.bytes[0x4000..0x4010], &[0;16]);
    assert_ne!(m.bus.read(base + 0x18, Width::Word, &mut access).unwrap() & 16, 0);
}

#[test]
fn vma2_psci_start() {
    let mut m = test_board();
    let mut latch = stela_contracts::interrupt::InterruptLatch::new();
    let mut access = Access::new(0, 0, &mut latch);
    let mut name = Vec::new();
    for i in 0..8 {
        let word = m.bus.read(0x4006cc + 4*i, Width::Word, &mut access).unwrap();
        name.extend_from_slice(&(word as u32).to_le_bytes());
    }
    assert_eq!(&name[..14], b"Stambha-x86_64");
    assert!(name[14..].iter().all(|&b| b == 0));
    assert!(m.bus.write(0x4006cc, Width::Word, 1, &mut access).is_err());
    assert!(m.bus.read(0x4ffff8, Width::Double, &mut access).is_err());
    assert!(m.set_vma2_config_one(Vec::new()).is_err());
    m.set_vma2_config_one(b"test".to_vec()).unwrap();
    assert!(m.set_vma2_config_one(b"second".to_vec()).is_err());
    assert_eq!(m.memory_lock(), [None; 4]);
    assert_eq!(m.bus.read(0x302600a0, Width::Double, &mut access), Ok(0x81000000));
    m.bus.write(0x302600b0, Width::Double, 7, &mut access).unwrap();
    assert_eq!(m.memory_lock()[0], Some((0x81000000, 0x81ffffff)));
    m.bus.write(0x302600b0, Width::Double, 0, &mut access).unwrap();
    assert_eq!(m.memory_lock()[0], Some((0x81000000, 0x81ffffff)));
    assert!(m.initial_pointer_keys(2).is_none());
    assert_eq!(m.default_pointer_ids(0), Some([11, 12]));
    assert_eq!(m.default_pointer_ids(1), m.default_pointer_ids(0));
    assert_eq!(m.default_pointer_ids(2), None);
    assert_eq!(m.psci(0, [0xc10000f0, 0, 0, 0]), Some(0));
    assert_eq!(m.psci(0, [0x8300ff01, 0, 0, 0]), Some(u64::MAX));
    assert_eq!(m.psci(0, [0xc1000006, 0, 0, 0]), Some(u64::MAX));
    let args = [0xc4000003, 1, 0x80000000, 0x1234];
    assert_eq!(
        m.psci(0, [0xc4000003, 1, 0x40000000, 0]),
        Some(-9i64 as u64)
    );
    assert_eq!(m.psci(0, args), Some(0));
    assert_eq!(m.psci(0, args), Some(-4i64 as u64));
    assert_eq!(m.take_start().unwrap().cpu, 1);
    assert_eq!(m.start_context(1), Some(0x1234));
    assert_eq!(m.start_context(1), None);
}
