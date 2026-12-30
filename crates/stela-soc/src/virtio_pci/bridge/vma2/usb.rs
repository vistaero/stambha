//! Device-side USB transport, PCI 106b:1a01. There is no host cable yet.
//! Keep posted buffers owned by the guest until a host event is available.
use super::{Error, Function, Result};
use crate::virtio_pci::{READY, word};

pub(super) struct Usb {
    pub function: Function,
    // Queue selector and banked common configuration (offsets 24..56).
    // The active bank lives in Function. Both queues use the same doorbell.
    selected: u16,
    other: [u8; 32],
    // Lifetime counters remain visible to the host after guest shutdown.
    activations: u64,
    notifications: [u64; 2],
    next_poll: u64,
    pub queues: [[u64; 5]; 2],
}

impl Usb {
    pub fn new() -> Result<Self> {
        let mut function = Function::new(1)?;
        function.config[..4].copy_from_slice(&0x1a01106bu32.to_le_bytes());
        function.config[10..12].copy_from_slice(&[3, 12]);
        function.common[18] = 2;
        let mut other = [0; 32];
        other.copy_from_slice(&function.common[24..]);
        Ok(Self {
            function,
            selected: 0,
            other,
            activations: 0,
            notifications: [0; 2],
            next_poll: 0,
            queues: [[0; 5]; 2],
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
        for (i, stats) in self.queues.iter_mut().enumerate() {
            let bank = if i == self.selected as usize { &f.common[24..] } else { &self.other };
            match crate::virtio_pci::live::peek_posted(port, bank) {
                Ok(snapshot) => stats[..4].copy_from_slice(&snapshot),
                Err(_) => stats[4] = stats[4].saturating_add(1),
            }
        }
    }

    pub fn stats(&self) -> [u64; 6] {
        let mut enabled = [0; 2];
        enabled[self.selected as usize] = u64::from(word(&self.function.common, 28));
        enabled[1 - self.selected as usize] = u64::from(word(&self.other, 4));
        [
            u64::from(self.function.common[20]),
            enabled[0],
            enabled[1],
            self.activations,
            self.notifications[0],
            self.notifications[1],
        ]
    }

    pub fn access(&mut self, off: usize, size: usize, write: Option<u64>) -> Result<u64> {
        let f = &mut self.function;
        match (off, size, write) {
            (22, 2, None) => return Ok(u64::from(self.selected)),
            (22, 2, Some(index)) => {
                if index > 1 {
                    return Err(Error::Queue);
                }
                if self.selected != index as u16 {
                    self.other.swap_with_slice(&mut f.common[24..]);
                    self.selected = index as u16;
                }
                return Ok(0);
            }
            (0x100, 2, Some(index)) => {
                if index > 1 || f.common[20] != READY || f.config[4] & 4 == 0 {
                    return Err(Error::State);
                }
                let count = &mut self.notifications[index as usize];
                *count = count.saturating_add(1);
                self.next_poll = 0;
                return Ok(0);
            }
            (20, 1, Some(15)) if word(&self.other, 4) != 1 => return Err(Error::State),
            _ => {}
        }
        if let Some(value) = write {
            let previous = f.common[20];
            f.bar_write(off, size, value as u32)?;
            if previous != READY && f.common[20] == READY {
                self.activations = self.activations.saturating_add(1);
                self.queues = [[0; 5]; 2];
                self.next_poll = 0;
            }
            if (off, size, value) == (20, 1, 0) {
                self.selected = 0;
                f.common[18] = 2;
                self.other.copy_from_slice(&f.common[24..]);
            }
            Ok(0)
        } else {
            f.bar_read(off, size).map(u64::from)
        }
    }
}
