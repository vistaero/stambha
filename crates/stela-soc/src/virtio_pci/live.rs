//! Split virtqueue in translated guest memory. Descriptor, available, used
//! and data buffers may occupy separate mappings. No guest pointers escape.
use super::{Backend, Error, Function, READY, Result, address, dword, word};
use core::ops::Range;
use sha2::{Digest, Sha256};
use stela_contracts::dma::Port;

pub(crate) struct Identity(pub Option<u64>);

impl Backend for Identity {
    fn exchange(&mut self, req: &[u8], reply: &mut [u8]) -> Result<usize> {
        // Local, versioned discovery only. No signing, certificates or
        // provisioning responses. Unknown requests complete with zero bytes.
        let Some(id) = self.0.filter(|id| *id != 0) else {
            return Ok(0);
        };
        if req != b"SVID\x01\0\0\0" || reply.len() < 40 {
            return Ok(0);
        }
        let digest = Sha256::new()
            .chain_update(b"stambha/local-platform/v1\0")
            .chain_update(id.to_le_bytes())
            .finalize();
        reply[..8].copy_from_slice(req);
        reply[8..40].copy_from_slice(&digest);
        Ok(40)
    }
}

fn range(addr: u64, len: usize, align: u64) -> Result<Range<u64>> {
    if len == 0 {
        return Err(Error::EmptyDescriptor);
    }
    if addr % align != 0 {
        return Err(Error::RingAlignment);
    }
    Ok(addr..addr.checked_add(len as u64).ok_or(Error::Dma)?)
}
fn overlap(a: &Range<u64>, b: &Range<u64>) -> bool {
    a.start < b.end && b.start < a.end
}
fn fetch<const N: usize>(p: &mut Port<'_, '_>, addr: u64) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    p.read(addr, &mut bytes).map_err(|_| Error::Dma)?;
    Ok(bytes)
}
struct SplitRing {
    n: u16,
    desc: Range<u64>,
    avail: Range<u64>,
    used: Range<u64>,
}

impl SplitRing {
    fn layout(bank: &[u8]) -> Result<Self> {
        let n = word(bank, 0);
        if !n.is_power_of_two() || n > super::MAX {
            return Err(Error::Queue);
        }
        let ring = |i, len, align| range(address(bank, i), len, align);
        let desc = ring(8, 16 * n as usize, 16)?;
        // No EVENT_IDX. The optional event words may belong to another ring.
        let avail = ring(16, 4 + 2 * n as usize, 2)?;
        let used = ring(24, 4 + 8 * n as usize, 4)?;
        if overlap(&desc, &avail) || overlap(&desc, &used) || overlap(&avail, &used) {
            return Err(Error::RingOverlap {
                entries: n,
                avail_from_desc: i128::from(avail.start) - i128::from(desc.start),
                used_from_desc: i128::from(used.start) - i128::from(desc.start),
            });
        }
        Ok(Self { n, desc, avail, used })
    }

    fn pending(&self, p: &mut Port<'_, '_>, consumed: u16) -> Result<(u16, u16)> {
        let header = fetch::<4>(p, self.avail.start)?;
        let count = word(&header, 2).wrapping_sub(consumed);
        if count > self.n {
            return Err(Error::QueueOverrun(count, self.n));
        }
        if count != 0 {
            core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
        }
        Ok((count, word(&header, 0)))
    }
}

#[cfg(any(test, feature = "vma2-pcie"))]
const USB_FRAME_LIMIT: usize = 128 * 1024;

#[cfg(any(test, feature = "vma2-pcie"))]
impl SplitRing {
    fn completion(&self, p: &mut Port<'_, '_>, consumed: u16) -> Result<(u64, u64)> {
        let entry = self.used.start + 4 + 8 * u64::from(consumed % self.n);
        let idx = self.used.start + 2;
        p.check(entry, 8, true).map_err(|_| Error::Dma)?;
        p.check(idx, 2, true).map_err(|_| Error::Dma)?;
        Ok((entry, idx))
    }

    fn publish(
        p: &mut Port<'_, '_>,
        (entry, idx): (u64, u64),
        consumed: &mut u16,
        head: u16,
        written: usize,
    ) -> Result<()> {
        let item = u64::from(head) | ((written as u64) << 32);
        let next = consumed.wrapping_add(1);
        p.write(entry, &item.to_le_bytes()).map_err(|_| Error::Dma)?;
        core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
        p.write(idx, &next.to_le_bytes()).map_err(|_| Error::Dma)?;
        *consumed = next;
        Ok(())
    }

    fn first(&self, p: &mut Port<'_, '_>, consumed: u16) -> Result<(u16, [u8; 16])> {
        let slot = u64::from(consumed % self.n);
        let head = u16::from_le_bytes(fetch(p, self.avail.start + 4 + 2 * slot)?);
        if head >= self.n {
            return Err(Error::InvalidDescriptor(head));
        }
        Ok((head, fetch(p, self.desc.start + 16 * u64::from(head))?))
    }
}

/// Inspect the first pending descriptor without touching payloads or completing it.
#[cfg(any(test, feature = "vma2-pcie"))]
pub(super) fn peek_posted(p: &mut Port<'_, '_>, bank: &[u8], consumed: u16) -> Result<[u64; 4]> {
    let ring = SplitRing::layout(bank)?;
    let (count, _) = ring.pending(p, consumed)?;
    let mut stats = [u64::from(ring.n), u64::from(count), 0, 0];
    if count != 0 {
        let (_, d) = ring.first(p, consumed)?;
        stats[2] = u64::from(dword(&d, 8));
        stats[3] = u64::from(word(&d, 12));
    }
    Ok(stats)
}

impl Function {
    /// One host frame per standalone writable descriptor. Only the RX bank
    /// uses this cursor. Leave surplus buffers posted for subsequent frames.
    #[cfg(any(test, feature = "vma2-pcie"))]
    pub(super) fn receive_frame(
        &mut self,
        p: &mut Port<'_, '_>,
        bank: &[u8],
        frame: &[u8],
    ) -> Result<bool> {
        if self.common[20] != READY || self.config[4] & 6 != 6 || word(bank, 4) != 1 {
            return Err(Error::State);
        }
        if frame.is_empty() || frame.len() > USB_FRAME_LIMIT {
            return Err(Error::TransferSize(frame.len()));
        }
        let ring = SplitRing::layout(bank)?;
        let (count, flags) = ring.pending(p, self.consumed)?;
        if count == 0 {
            return Ok(false);
        }
        let (head, d) = ring.first(p, self.consumed)?;
        if word(&d, 12) != 2 {
            return Err(Error::DescriptorFlags(word(&d, 12)));
        }
        let buf = range(address(&d, 0), dword(&d, 8) as usize, 1)?;
        if frame.len() > dword(&d, 8) as usize {
            return Err(Error::TransferSize(frame.len()));
        }
        if [&ring.desc, &ring.avail, &ring.used].iter().any(|r| overlap(r, &buf)) {
            return Err(Error::BufferOverlap);
        }
        let completion = ring.completion(p, self.consumed)?;
        p.check(buf.start, frame.len(), true).map_err(|_| Error::Dma)?;
        p.write(buf.start, frame).map_err(|_| Error::Dma)?;
        SplitRing::publish(p, completion, &mut self.consumed, head, frame.len())?;
        if flags & 1 == 0 {
            self.isr |= 1;
        }
        Ok(true)
    }

    /// Pull one readable chain on demand. Discard partial copies on error.
    #[cfg(any(test, feature = "vma2-pcie"))]
    pub(super) fn transmit_frame(
        &mut self,
        p: &mut Port<'_, '_>,
        bank: &[u8],
        consumed: &mut u16,
    ) -> Result<Option<alloc::vec::Vec<u8>>> {
        if self.common[20] != READY || self.config[4] & 6 != 6 || word(bank, 4) != 1 {
            return Err(Error::State);
        }
        let ring = SplitRing::layout(bank)?;
        let (count, flags) = ring.pending(p, *consumed)?;
        if count == 0 {
            return Ok(None);
        }
        let completion = ring.completion(p, *consumed)?;
        let (head, mut d) = ring.first(p, *consumed)?;
        let mut seen = [false; super::MAX as usize];
        seen[head as usize] = true;
        let mut frame = alloc::vec::Vec::new();
        loop {
            let bits = word(&d, 12);
            if bits & !1 != 0 {
                return Err(Error::DescriptorFlags(bits));
            }
            let len = dword(&d, 8) as usize;
            let start = frame.len();
            if len > USB_FRAME_LIMIT - start {
                return Err(Error::TransferSize(start.saturating_add(len)));
            }
            let buf = range(address(&d, 0), len, 1)?;
            if [&ring.desc, &ring.avail, &ring.used].iter().any(|r| overlap(r, &buf)) {
                return Err(Error::BufferOverlap);
            }
            frame.resize(start + len, 0);
            p.read(buf.start, &mut frame[start..]).map_err(|_| Error::Dma)?;
            if bits == 0 {
                break;
            }
            let id = word(&d, 14);
            if id >= ring.n || core::mem::replace(&mut seen[id as usize], true) {
                return Err(Error::InvalidDescriptor(id));
            }
            d = fetch(p, ring.desc.start + 16 * u64::from(id))?;
        }
        // The device wrote no bytes into the guest's data buffers.
        SplitRing::publish(p, completion, consumed, head, 0)?;
        if flags & 1 == 0 {
            self.isr |= 1;
        }
        Ok(Some(frame))
    }

    pub(crate) fn service_dma(
        &mut self,
        p: &mut Port<'_, '_>,
        backend: &mut impl Backend,
    ) -> Result<u16> {
        if self.common[20] != READY || self.config[4] & 6 != 6 {
            return Err(Error::State);
        }
        // A VMA2 storage chain can span up to 64 guest pages. Count the
        // block header separately from the data and keep other functions
        // at their original 4 KiB bound.
        let limit = if self.config[..4] == 0x1a00106bu32.to_le_bytes() {
            (1 << 20) + 16
        } else {
            4096
        };
        let ring = SplitRing::layout(&self.common[24..])?;
        let (count, avail_flags) = ring.pending(p, self.consumed)?;
        let SplitRing { n, desc, avail, used } = ring;
        for _ in 0..count {
            let slot = u64::from(self.consumed % n);
            let head = u16::from_le_bytes(fetch(p, avail.start + 4 + 2 * slot)?);
            let mut id = head;
            let mut request = alloc::vec::Vec::new();
            let mut output = alloc::vec::Vec::new();
            let mut capacity = 0;
            let mut buffers = alloc::vec::Vec::new();
            loop {
                if id >= n || buffers.len() >= n as usize {
                    return Err(Error::InvalidDescriptor(id));
                }
                let d = fetch::<16>(p, desc.start + 16 * u64::from(id))?;
                let flags = word(&d, 12);
                let len = dword(&d, 8) as usize;
                if len > limit {
                    return Err(Error::TransferSize(len));
                }
                if flags & !3 != 0 {
                    return Err(Error::DescriptorFlags(flags));
                }
                let buf = range(address(&d, 0), len, 1)?;
                if [&desc, &avail, &used]
                    .into_iter()
                    .chain(buffers.iter())
                    .any(|r| overlap(r, &buf))
                {
                    return Err(Error::BufferOverlap);
                }
                if flags & 2 != 0 {
                    capacity += len;
                    if capacity > limit {
                        return Err(Error::TransferSize(capacity));
                    }
                    p.check(buf.start, len, true).map_err(|_| Error::Dma)?;
                    output.push((buf.start, len));
                } else {
                    let start = request.len();
                    if start + len > limit {
                        return Err(Error::TransferSize(start + len));
                    }
                    if capacity != 0 {
                        return Err(Error::DescriptorOrder);
                    }
                    request.resize(start + len, 0);
                    p.read(buf.start, &mut request[start..])
                        .map_err(|_| Error::Dma)?;
                }
                buffers.push(buf);
                if flags & 1 == 0 {
                    break;
                }
                id = word(&d, 14);
            }
            let entry = used.start + 4 + slot * 8;
            p.check(entry, 8, true).map_err(|_| Error::Dma)?;
            p.check(used.start + 2, 2, true).map_err(|_| Error::Dma)?;
            let mut reply = vec![0; capacity];
            let size = backend.exchange(&request, &mut reply)?;
            if size > capacity {
                return Err(Error::Backend);
            }
            let mut written = 0;
            for (addr, len) in output {
                if written == size {
                    break;
                }
                let end = (written + len).min(size);
                p.write(addr, &reply[written..end])
                    .map_err(|_| Error::Dma)?;
                written = end;
            }
            let item = u64::from(head) | ((size as u64) << 32);
            p.write(entry, &item.to_le_bytes())
                .map_err(|_| Error::Dma)?;
            let next = self.consumed.wrapping_add(1);
            core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
            p.write(used.start + 2, &next.to_le_bytes())
                .map_err(|_| Error::Dma)?;
            self.consumed = next;
            if avail_flags & 1 == 0 {
                self.isr |= 1;
            }
        }
        Ok(count)
    }
}

#[test]
fn overlap_reports_relative_layout_before_dma() {
    use stela_contracts::{
        bus::Access,
        dma::{Physical, test_support::Ram},
        interrupt::InterruptLatch,
    };
    let mut device = Function::new(2).unwrap();
    device.config[4] = 6;
    device.common[20] = READY;
    device.common[24..26].copy_from_slice(&64u16.to_le_bytes());
    for (offset, addr) in [(32, 4096u64), (40, 4096 + 1024), (48, 4096 + 1024 + 128)] {
        device.common[offset..offset + 8].copy_from_slice(&addr.to_le_bytes());
    }
    let mut latch = InterruptLatch::new();
    let mut access = Access::new(0, 0, &mut latch);
    let mut ram = Ram::new(0, 64);
    let mut port = Port {
        memory: &mut ram,
        iommu: &mut Physical,
        stream: 0,
        access: &mut access,
    };
    assert_eq!(
        device.service_dma(&mut port, &mut Identity(None)),
        Err(Error::RingOverlap {
            entries: 64,
            avail_from_desc: 1024,
            used_from_desc: 1152,
        })
    );
    assert_eq!(device.consumed, 0);
}
