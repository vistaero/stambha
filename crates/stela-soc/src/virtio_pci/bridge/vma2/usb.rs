//! Device-side USB transport, PCI 106b:1a01. There is no host cable yet.
//! Keep posted buffers owned by the guest until a host event is available.
use super::{Error, Function, Result};
use crate::virtio_pci::{READY, word};

const QUEUES: usize = 4;

pub(super) struct Usb {
    pub function: Function,
    // Queue selector and banked common configuration (offsets 24..56).
    // Mirror the selected bank into Function for common register validation.
    selected: u16,
    banks: [[u8; 32]; QUEUES],
    // Guest control words only. Neither implies an attached host.
    control: [u8; 8],
    control_access: [u64; 2],
    // Lifetime counters remain visible to the host after guest shutdown.
    activations: u64,
    notifications: [u64; QUEUES],
    next_poll: u64,
    tx_consumed: u16,
    pub queues: [[u64; 5]; QUEUES],
    pub first_error: Option<(usize, Error)>,
}

impl Usb {
    pub fn new() -> Result<Self> {
        // Golden Gate can place used just 16 bytes after avail. Four entries
        // fit in 12 bytes and cover all four observed receive buffers.
        let mut function = Function::with_queue_limit(1, 4)?;
        function.config[..4].copy_from_slice(&0x1a01106bu32.to_le_bytes());
        function.config[9..12].copy_from_slice(&[0xfe, 3, 12]);
        function.config[0x65] = 0x74;
        function.config[0x74..0x78].copy_from_slice(&[9, 0, 16, 4]);
        function.config[0x7c..0x80].copy_from_slice(&0x400u32.to_le_bytes());
        function.config[0x80..0x84].copy_from_slice(&8u32.to_le_bytes());
        function.common[18] = QUEUES as u8;
        let mut bank = [0; 32];
        bank.copy_from_slice(&function.common[24..]);
        Ok(Self {
            function,
            selected: 0,
            banks: [bank; QUEUES],
            control: [0; 8],
            control_access: [0; 2],
            activations: 0,
            notifications: [0; QUEUES],
            next_poll: 0,
            tx_consumed: 0,
            queues: [[0; 5]; QUEUES],
            first_error: None,
        })
    }

    // Drivers can post buffers before DRIVER_OK without ringing a doorbell.
    // Sample metadata at most once per guest second between notifications.
    pub fn poll(&mut self, port: &mut stela_contracts::dma::Port<'_, '_>) {
        let f = &self.function;
        if f.common[20] != READY || f.config[4] & 6 != 6 || port.access.now < self.next_poll {
            return;
        }
        self.next_poll = port.access.now.saturating_add(24_000_000);
        for (index, (bank, stats)) in self.banks.iter().zip(&mut self.queues).enumerate() {
            if word(bank, 4) != 1 {
                continue;
            }
            let consumed = match index {
                0 => f.consumed,
                1 => self.tx_consumed,
                _ => 0,
            };
            match crate::virtio_pci::live::peek_posted(port, bank, consumed) {
                Ok(snapshot) => stats[..4].copy_from_slice(&snapshot),
                Err(error) => {
                    self.first_error.get_or_insert((index, error));
                    stats[4] = stats[4].saturating_add(1);
                }
            }
        }
    }

    pub fn receive(
        &mut self,
        port: &mut stela_contracts::dma::Port<'_, '_>,
        frame: &[u8],
    ) -> Result<bool> {
        let delivered = self.function.receive_frame(port, &self.banks[0], frame)?;
        self.next_poll = 0;
        Ok(delivered)
    }

    pub fn transmit(
        &mut self,
        port: &mut stela_contracts::dma::Port<'_, '_>,
    ) -> Result<Option<alloc::vec::Vec<u8>>> {
        let frame = self.function.transmit_frame(port, &self.banks[1], &mut self.tx_consumed)?;
        self.next_poll = 0;
        Ok(frame)
    }

    pub fn stats(&self) -> [u64; 12] {
        let enabled = self.banks.each_ref().map(|b| u64::from(word(b, 4)));
        [
            u64::from(self.function.common[20]),
            enabled[0],
            enabled[1],
            enabled[2],
            enabled[3],
            self.activations,
            self.notifications[0],
            self.notifications[1],
            self.notifications[2],
            self.notifications[3],
            self.control_access[0],
            self.control_access[1],
        ]
    }

    pub fn access(&mut self, off: usize, size: usize, write: Option<u64>) -> Result<u64> {
        let f = &mut self.function;
        match (off, size, write) {
            (22, 2, None) => return Ok(u64::from(self.selected)),
            (22, 2, Some(index)) => {
                if index >= QUEUES as u64 {
                    return Err(Error::Queue);
                }
                if self.selected != index as u16 {
                    f.common[24..].copy_from_slice(&self.banks[index as usize]);
                    self.selected = index as u16;
                }
                return Ok(0);
            }
            (0x100, 2, Some(index)) => {
                if index >= QUEUES as u64 || word(&self.banks[index as usize], 4) != 1
                    || f.common[20] != READY || f.config[4] & 4 == 0 {
                    return Err(Error::State);
                }
                let count = &mut self.notifications[index as usize];
                *count = count.saturating_add(1);
                self.next_poll = 0;
                return Ok(0);
            }
            (0x400..=0x407, 1 | 2 | 4, _) if off + size <= 0x408 && off % size == 0 => {
                let count = &mut self.control_access[usize::from(write.is_some())];
                *count = count.saturating_add(1);
                let start = off - 0x400;
                if let Some(value) = write {
                    self.control[start..start + size].copy_from_slice(&value.to_le_bytes()[..size]);
                    return Ok(0);
                }
                return crate::virtio_pci::read(&self.control, start, size).map(u64::from);
            }
            (20, 1, Some(15)) if self.banks[..2].iter().any(|b| word(b, 4) != 1) => {
                return Err(Error::State);
            }
            _ => {}
        }
        if let Some(value) = write {
            let previous = f.common[20];
            // DRIVER_OK depends on the mandatory pair, even when the last
            // inspected optional queue was left disabled.
            if (off, size, value) == (20, 1, 15) {
                f.common[24..].copy_from_slice(&self.banks[0]);
                let result = f.bar_write(off, size, value as u32);
                f.common[24..].copy_from_slice(&self.banks[self.selected as usize]);
                result?;
            } else {
                f.bar_write(off, size, value as u32)?;
                self.banks[self.selected as usize].copy_from_slice(&f.common[24..]);
            }
            if previous != READY && f.common[20] == READY {
                self.activations = self.activations.saturating_add(1);
                self.queues = [[0; 5]; QUEUES];
                self.first_error = None;
                self.next_poll = 0;
            }
            if (off, size, value) == (20, 1, 0) {
                self.selected = 0;
                self.tx_consumed = 0;
                f.common[18] = QUEUES as u8;
                self.control.fill(0);
                for bank in &mut self.banks {
                    bank.copy_from_slice(&f.common[24..]);
                }
            }
            Ok(0)
        } else {
            f.bar_read(off, size).map(u64::from)
        }
    }
}
