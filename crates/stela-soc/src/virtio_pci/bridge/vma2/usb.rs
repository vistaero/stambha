//! Device-side USB transport, PCI 106b:1a01. Local enumeration only.
//! Keep posted buffers owned by the guest until a host event is available.
use super::{Error, Function, Result};
use crate::virtio_pci::{READY, word};

const QUEUES: usize = 4;

// Golden Gate 26B131 request header: LE data length, endpoint, operation.
// EP0 carries the eight-byte setup packet immediately after the header.
const RESET: &[u8] = &[0, 0, 0, 0, 0, 2];
const DEVICE_DESCRIPTOR: &[u8] = &[8, 0, 0, 0, 0, 1, 0x80, 6, 0, 1, 0, 0, 18, 0];
use crate::usb::host::{MuxEndpoints, mux_endpoints};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Enumeration {
    #[default]
    Disconnected,
    Reset,
    WaitReset,
    Descriptor,
    WaitDescriptor,
    Config(u8),
    WaitConfig(u8),
    Select,
    WaitSelect,
    NoMux,
    Complete,
    Reply,
    ProtocolError,
    Unexpected,
    Failed,
}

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
    enumeration: Enumeration,
    response: [u64; 3],
    configurations: u8,
    mux: Option<MuxEndpoints>,
    probe: Option<alloc::boxed::Box<Probe>>,
}

struct Probe {
    session: crate::usb::session::Session,
    pending: Option<alloc::vec::Vec<u8>>,
    reading: bool,
    writing: bool,
    replied: bool,
}

impl Probe {
    fn new() -> Self {
        Self {
            session: crate::usb::session::Session::new(),
            pending: None,
            reading: false,
            writing: false,
            replied: false,
        }
    }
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
            enumeration: Enumeration::Disconnected,
            response: [0; 3],
            configurations: 0,
            mux: None,
            probe: None,
        })
    }

    pub fn enumerate(&mut self) -> bool {
        if self.enumeration != Enumeration::Disconnected || self.function.common[20] != READY {
            return false;
        }
        self.enumeration = Enumeration::Reset;
        self.next_poll = 0;
        true
    }

    pub fn take_query_reply(&mut self) -> Option<alloc::vec::Vec<u8>> {
        let probe = self.probe.as_mut()?;
        if probe.replied {
            while let Some(log) = probe.session.take_log() {
                if let crate::usb::session::Log::QueryTypeReply(bytes) = log {
                    return Some(bytes);
                }
            }
        }
        None
    }

    pub fn progress(&self) -> (&'static str, [u64; 3]) {
        use Enumeration::*;
        let state = match self.enumeration {
            Disconnected => "disconnected",
            Reset => "sending-reset",
            WaitReset => "waiting-reset",
            Descriptor => "sending-descriptor",
            WaitDescriptor => "waiting-descriptor",
            Config(_) => "reading-configuration",
            WaitConfig(_) => "waiting-configuration",
            Select => "selecting-mux",
            WaitSelect => "waiting-select",
            NoMux => "no-mux",
            Complete if self.probe.as_ref().is_some_and(|p|
                p.session.mux_state() == crate::usb::mux::State::Active) => "mux-active",
            Complete => "mux-configured",
            Reply => "query-type-reply",
            ProtocolError => "mux-protocol-error",
            Unexpected => "unexpected-response",
            Failed => "dma-error",
        };
        (state, self.response)
    }

    fn advance(&mut self, port: &mut stela_contracts::dma::Port<'_, '_>) -> Result<()> {
        use Enumeration::*;
        match self.enumeration {
            Reset | Descriptor => {
                let reset = self.enumeration == Reset;
                let frame = if reset { RESET } else { DEVICE_DESCRIPTOR };
                if self.receive(port, frame)? {
                    self.enumeration = if reset { WaitReset } else { WaitDescriptor };
                }
            }
            Config(index) => {
                // Ask for up to 8 KiB. USB permits a short descriptor reply.
                let request = [8, 0, 0, 0, 0, 1, 0x80, 6, index, 2, 0, 0, 0, 32];
                if self.receive(port, &request)? {
                    self.enumeration = WaitConfig(index);
                }
            }
            Select => {
                let value = self.mux.ok_or(Error::State)?.configuration;
                let request = [8, 0, 0, 0, 0, 1, 0, 9, value, 0, 0, 0, 0, 0];
                if self.receive(port, &request)? {
                    self.enumeration = WaitSelect;
                }
            }
            WaitReset | WaitDescriptor | WaitConfig(_) | WaitSelect => {
                if let Some(frame) = self.transmit(port)? {
                    self.response = [frame.len() as u64, u64::from(frame[0]),
                        frame.get(1).copied().map_or(256, u64::from)];
                    self.enumeration = match (self.enumeration, frame.as_slice()) {
                        (WaitReset, [4, 16]) => Descriptor,
                        (WaitDescriptor, [1, 0, 18, 1, rest @ ..]) if rest.len() == 16
                            && (1..=8).contains(&rest[15]) => {
                            self.configurations = rest[15];
                            Config(0)
                        }
                        (WaitConfig(index), [1, 0, bytes @ ..]) if bytes.len() <= 8192 => {
                            match mux_endpoints(bytes) {
                                Ok(Some(endpoints)) => {
                                    self.mux = Some(endpoints);
                                    Select
                                }
                                Ok(None) if index + 1 < self.configurations => Config(index + 1),
                                Ok(None) => NoMux,
                                Err(_) => Unexpected,
                            }
                        }
                        (WaitSelect, [1, 0]) => {
                            let mut probe = alloc::boxed::Box::new(Probe::new());
                            probe.session.query_type().map_err(|_| Error::State)?;
                            self.probe = Some(probe);
                            Complete
                        }
                        _ => Unexpected,
                    };
                }
            }
            Complete => {
                let mut probe = self.probe.take().ok_or(Error::State)?;
                let result = self.bulk(port, &mut probe);
                self.probe = Some(probe);
                result?;
            }
            _ => {}
        }
        Ok(())
    }

    fn bulk(&mut self, port: &mut stela_contracts::dma::Port<'_, '_>, probe: &mut Probe) -> Result<()> {
        let ep = self.mux.ok_or(Error::State)?;
        let reply = self.transmit(port)?;
        let mut input = None;
        if let Some(frame) = reply.as_deref() {
            self.response = [frame.len() as u64, u64::from(frame[0]),
                frame.get(1).copied().map_or(256, u64::from)];
            match frame {
                [1, endpoint, data @ ..] if *endpoint == ep.input && probe.reading => {
                    probe.reading = false;
                    input = Some(data);
                }
                [1, endpoint] if *endpoint == ep.output && probe.writing => probe.writing = false,
                _ => {
                    self.enumeration = Enumeration::Unexpected;
                    return Ok(());
                }
            }
        }
        if !probe.replied {
            let Ok(done) = probe.session.advance_virtual_probe(input) else {
                self.enumeration = Enumeration::ProtocolError;
                return Ok(());
            };
            probe.replied = done;
        }
        if !probe.writing {
            if probe.pending.is_none() {
                probe.pending = probe.session.virtual_packet().map(|packet| {
                    let mut frame = alloc::vec::Vec::with_capacity(6 + packet.len());
                    frame.extend_from_slice(&(packet.len() as u32).to_le_bytes());
                    frame.extend_from_slice(&[ep.output, 1]);
                    frame.extend_from_slice(&packet);
                    frame
                });
            }
            if let Some(frame) = &probe.pending {
                if self.receive(port, frame)? {
                    probe.pending = None;
                    probe.writing = true;
                }
            } else if probe.replied {
                self.enumeration = Enumeration::Reply;
                return Ok(());
            }
        }
        if !probe.reading && !probe.replied {
            let mut request = [0, 0, 0, 0, ep.input, 1];
            request[..4].copy_from_slice(&(crate::usb::mux::MAX_FRAME as u32).to_le_bytes());
            probe.reading = self.receive(port, &request)?;
        }
        Ok(())
    }

    // Drivers can post buffers before DRIVER_OK without ringing a doorbell.
    // Sample metadata at most once per guest second between notifications.
    pub fn poll(&mut self, port: &mut stela_contracts::dma::Port<'_, '_>) {
        let f = &self.function;
        if f.common[20] != READY || f.config[4] & 6 != 6 || port.access.now < self.next_poll {
            return;
        }
        self.next_poll = port.access.now.saturating_add(24_000_000);
        if let Err(error) = self.advance(port) {
            let tx = matches!(self.enumeration, Enumeration::WaitReset | Enumeration::WaitDescriptor
                | Enumeration::WaitConfig(_) | Enumeration::WaitSelect);
            self.first_error.get_or_insert((usize::from(tx), error));
            self.enumeration = Enumeration::Failed;
        }
        let f = &self.function;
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
        if delivered {
            self.next_poll = 0;
        }
        Ok(delivered)
    }

    pub fn transmit(
        &mut self,
        port: &mut stela_contracts::dma::Port<'_, '_>,
    ) -> Result<Option<alloc::vec::Vec<u8>>> {
        let frame = self.function.transmit_frame(port, &self.banks[1], &mut self.tx_consumed)?;
        if frame.is_some() {
            self.next_poll = 0;
        }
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
                self.enumeration = Enumeration::Disconnected;
                self.response = [0; 3];
                self.configurations = 0;
                self.mux = None;
                self.probe = None;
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
