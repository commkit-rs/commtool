use crate::{
    Result,
    channel::Channel,
    config::{Kind, Layer, Workspace, can_id},
    engine::TxReceipt,
    filters::Bank,
    io::{Fault, Packet, Port, Submission},
    monitor::Monitor,
    trace::Trace,
};
use commkit::{Instant, TxToken};
use commkit_link_can::{CanBusState, CanError, CanFrame};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

struct Flight {
    packet: Packet,
    receipt: Option<TxReceipt>,
    owner: Option<usize>,
    token: Option<TxToken>,
    deadline: u64,
    submitted: bool,
    early: Vec<(Packet, u64)>,
}
struct Standby {
    index: usize,
    layer: Layer,
    filters: Option<Bank>,
}

pub struct Bus {
    standby: Option<Standby>,
    pub cfg: Layer,
    pub channels: Vec<Channel>,
    pub terminal: Option<crate::terminal::Terminal>,
    pub filters: Option<Bank>,
    pub monitor: Option<Monitor>,
    pub agent_monitors: HashMap<u64, Monitor>,
    port: Option<Port>,
    lease: Option<crate::io::Lease>,
    flight: Option<Flight>,
    raw: VecDeque<(Packet, Option<TxReceipt>)>,
    next: usize,
    pub error: Option<String>,
    fault_at: u64,
    retry_at: Option<u64>,
    check_at: u64,
    error_passive: bool,
}
impl Bus {
    pub fn new(cfg: &Layer, ws: &Workspace) -> Result<Self> {
        let channels = ws
            .children(&cfg.id)
            .filter(|n| n.kind != Kind::Terminal)
            .map(|n| Channel::new(cfg, n.clone(), ws.children(&n.id).cloned().collect()))
            .collect::<Result<_>>()?;
        let filters = (cfg.kind == Kind::Can)
            .then(|| Bank::new(cfg, ws))
            .transpose()?;
        Ok(Self {
            standby: None,
            cfg: cfg.clone(),
            filters,
            monitor: None,
            agent_monitors: HashMap::new(),
            channels,
            terminal: None,
            port: None,
            lease: None,
            flight: None,
            raw: VecDeque::new(),
            next: 0,
            error: None,
            fault_at: 0,
            retry_at: None,
            check_at: 0,
            error_passive: false,
        })
    }
    pub fn serving(&self) -> bool {
        self.standby.is_some()
    }

    #[cfg(feature = "desktop")]
    pub fn serve(
        &mut self,
        ws: &Workspace,
        id: &str,
        handler: Box<dyn crate::responder::Responder>,
    ) -> Result<()> {
        if !self.online() || self.recovering() {
            return Err("Connect the interface first".into());
        }
        ws.active(id)?;
        let index = self
            .channels
            .iter()
            .position(|c| c.layer.id == id)
            .ok_or("Select a transport")?;
        let client = &self.channels[index];
        if self.serving()
            || client.busy()
            || self.flight.as_ref().is_some_and(|t| t.owner == Some(index))
            || client.diagnostics.iter().any(|d| d.timer.is_some())
        {
            return Err(
                "Finish any requests and stop periodic sends on this transport first".into(),
            );
        }
        // Use the normal workspace checks for collisions with other active receivers.
        let mut reversed = ws.clone();
        let target = reversed.nodes.iter_mut().find(|n| n.id == id).unwrap();
        *target = target.inverse()?;
        reversed.validate()?;
        let mut channel = Channel::new(&self.cfg, reversed.get(id)?.clone(), vec![])?;
        channel.server = Some(crate::responder::Server::new(handler));
        let filters = if self.filters.is_some() {
            let bank = Bank::new(&self.cfg, &reversed)?;
            if !self.monitoring() {
                bank.install(self.port.as_mut().unwrap(), false)?;
            }
            self.filters.replace(bank)
        } else {
            None
        };
        channel.diagnostics = std::mem::take(&mut self.channels[index].diagnostics);
        let original = std::mem::replace(&mut self.channels[index], channel);
        self.standby = Some(Standby {
            index,
            layer: original.layer,
            filters,
        });
        Ok(())
    }

    fn restore_client(&mut self) {
        let Some(saved) = self.standby.take() else {
            return;
        };
        let channel = &mut self.channels[saved.index];
        let mut client = Channel::new(&self.cfg, saved.layer, vec![]).expect("validated channel");
        client.diagnostics = std::mem::take(&mut channel.diagnostics);
        *channel = client;
        self.filters = saved.filters;
        // A submitted frame still needs a link confirmation, never deliver it to the new client.
        if let Some(t) = &mut self.flight
            && t.owner == Some(saved.index)
        {
            if t.submitted {
                t.owner = None;
                t.early.clear();
            } else {
                self.flight = None;
            }
        }
    }

    #[cfg(feature = "desktop")]
    pub fn stop_serving(&mut self) -> Result<()> {
        if !self.serving() {
            return Ok(());
        }
        self.restore_client();
        if !self.monitoring()
            && let (Some(bank), Some(port)) = (&self.filters, &mut self.port)
            && let Err(e) = bank.install(port, false)
        {
            self.disconnect(Some(e.clone()));
            return Err(e);
        }
        Ok(())
    }
    pub fn online(&self) -> bool {
        self.port.is_some()
    }
    pub fn recovering(&self) -> bool {
        self.retry_at.is_some()
    }
    pub fn busy(&self) -> bool {
        self.serving()
            || self.flight.is_some()
            || !self.raw.is_empty()
            || self.channels.iter().any(Channel::busy)
    }
    pub fn same_device(&self, other: &Self) -> bool {
        let (a, b) = (&self.cfg, &other.cfg);
        a.device == b.device
            && a.interface == b.interface
            && a.rate == b.rate
            && a.passive == b.passive
            && a.fd == b.fd
            && a.data_rate == b.data_rate
    }
    pub fn unchanged(&self, other: &Self) -> bool {
        self.cfg == other.cfg
            && self.channels.len() == other.channels.len()
            && self
                .channels
                .iter()
                .zip(&other.channels)
                .enumerate()
                .all(|(i, (a, b))| {
                    let configured = self
                        .standby
                        .as_ref()
                        .filter(|s| s.index == i)
                        .map_or(&a.layer, |s| &s.layer);
                    *configured == b.layer && a.same_diagnostics(b)
                })
    }
    pub fn reuse(&mut self, old: &mut Self) -> Result<()> {
        if self.cfg.kind == Kind::Can
            && self.cfg.device == old.cfg.device
            && self.cfg.interface == old.cfg.interface
        {
            self.monitor = old.monitor.take();
            self.agent_monitors = std::mem::take(&mut old.agent_monitors);
        }
        if !self.same_device(old) || !old.online() {
            return Ok(());
        }
        if let Some(bank) = &self.filters
            && !old.recovering()
        {
            bank.install(old.port.as_mut().unwrap(), self.monitoring())?
        }
        self.retry_at = old.retry_at;
        self.error = old.error.take();
        self.fault_at = old.fault_at;
        self.error_passive = old.error_passive;
        self.port = old.port.take();
        self.lease = old.lease.take();
        for new in &mut self.channels {
            if let Some(previous) = old.channels.iter_mut().find(|p| p.layer == new.layer) {
                new.reuse(previous)
            }
        }
        Ok(())
    }
    pub fn open(&mut self, devices: &mut crate::io::Devices, extended: bool) -> Result<()> {
        if self.online() {
            return Ok(());
        }
        if self.cfg.device.starts_with("log:") {
            return Err("Imported logs are passive and cannot open hardware".into());
        }
        let (mut port, lease) = Port::open(&self.cfg, devices, extended)?;
        if let Some(bank) = &self.filters {
            bank.install(&mut port, self.monitoring())?
        }
        self.port = Some(port);
        self.lease = Some(lease);
        self.error = None;
        Ok(())
    }
    pub fn monitoring(&self) -> bool {
        self.monitor.is_some() || !self.agent_monitors.is_empty()
    }
    pub fn set_monitor(&mut self, open: bool, owner: Option<u64>) -> Result<()> {
        let bank = self.filters.as_ref().ok_or("Select a CAN interface")?;
        let exists = match owner {
            Some(id) => self.agent_monitors.contains_key(&id),
            None => self.monitor.is_some(),
        };
        if open == exists {
            return Ok(());
        }
        let count = self.agent_monitors.len() + usize::from(self.monitor.is_some());
        let first_open = open && count == 0;
        let last_close = !open && count == 1;
        if (first_open || last_close)
            && self.retry_at.is_none()
            && let Some(port) = &mut self.port
        {
            bank.install(port, open)?;
        }
        match owner {
            Some(id) if open => {
                self.agent_monitors.insert(id, Monitor::default());
            }
            Some(id) => {
                self.agent_monitors.remove(&id);
            }
            None => self.monitor = open.then(Monitor::default),
        }
        Ok(())
    }
    pub fn release_monitor(&mut self, owner: u64, trace: &mut Trace) {
        if self.agent_monitors.contains_key(&owner)
            && let Err(reason) = self.set_monitor(false, Some(owner))
        {
            // A departed client cannot retry a failed filter commit. Reapply the
            // remaining subscriptions through the normal CAN recovery path.
            self.agent_monitors.remove(&owner);
            self.start_recovery(reason, trace);
        }
    }
    // Replace only the raw subscription. Commit before publishing any state.
    pub fn configure_filters(&mut self, root: &Layer, ws: &Workspace) -> Result<()> {
        if self.serving() {
            return Err("Stop the responder before changing filters".into());
        }
        let bank = Bank::new(root, ws)?;
        if !self.monitoring()
            && !self.recovering()
            && let Some(port) = &mut self.port
        {
            bank.install(port, false)?;
        }
        self.filters = Some(bank);
        self.cfg.filters.clone_from(&root.filters);
        Ok(())
    }
    pub fn disconnect(&mut self, reason: Option<String>) {
        self.restore_client();
        if let Some(term) = &mut self.terminal {
            term.reset_stream();
        }
        self.retry_at = None;
        self.error_passive = false;
        self.check_at = 0;
        self.port = None;
        self.lease = None;
        self.flight = None;
        self.error = reason;
        self.raw.clear();
        for c in &mut self.channels {
            *c = Channel::new(
                &self.cfg,
                c.layer.clone(),
                c.diagnostics.iter().map(|d| d.layer.clone()).collect(),
            )
            .expect("validated channel")
        }
    }
    pub fn status(&self, now: u64) -> Value {
        json!({"id":self.cfg.id,"connected":self.online(),"recovering":self.recovering(),"error":self.error,"channels":self.channels.iter().map(|c|c.status(now,&c.layer.id)).collect::<Vec<_>>()})
    }
    pub fn raw_packet(&self, id: &str, data: Vec<u8>) -> Result<Packet> {
        if self.cfg.kind == Kind::Uart {
            if data.is_empty() {
                return Err("Enter UART data".into());
            }
            return Ok(Packet::Bytes(data));
        }
        let fd = self.cfg.fd;
        CanFrame::new(can_id(id)?, fd, fd, false, &data)
            .map(Packet::Frame)
            .map_err(|e| format!("CAN frame: {e:?}. Check ID and DLC length."))
    }
    pub fn queue(&mut self, p: Packet, receipt: Option<TxReceipt>) -> Result<()> {
        if self.cfg.passive {
            return Err("Passive bus".into());
        }
        if self.raw.len() >= 64 {
            return Err("Transmit queue full".into());
        }
        self.raw.push_back((p, receipt));
        Ok(())
    }
    fn receive(&mut self, p: &Packet, trace: &mut Trace) {
        // The monitor receives everything. Existing log and channel subscriptions stay scoped.
        let time = trace.timestamp_us();
        if let Packet::Frame(f) = p {
            for monitor in self
                .monitor
                .iter_mut()
                .chain(self.agent_monitors.values_mut())
            {
                monitor.observe(f, "RX", time);
            }
        }
        if let (Packet::Frame(f), Some(bank)) = (p, &self.filters)
            && !bank.accepts(f)
        {
            return;
        }
        let seq = trace.wire_at(&self.cfg.id, "RX", p, None, time);
        if let (Packet::Bytes(data), Some(term)) = (p, &mut self.terminal) {
            let replies = term.feed(data, false, !self.cfg.passive && self.port.is_some());
            if !replies.is_empty()
                && let Err(e) = self.queue(Packet::Bytes(replies), None)
            {
                trace.error(&self.cfg.id, &e);
            }
        }
        let mut recipients = match (p, &self.filters) {
            (Packet::Frame(f), Some(bank)) => Some(bank.recipients(f)),
            _ => None,
        };
        for (i, ch) in self.channels.iter_mut().enumerate() {
            if recipients
                .as_mut()
                .is_some_and(|iter| iter.next() != Some(true))
            {
                continue;
            }
            // A driver can expose replies before reporting TX completion. Only
            // defer the owner. Raw traces and other listeners see each packet now.
            if let Some(t) = &mut self.flight
                && t.owner == Some(i)
                && !matches!(p, Packet::Frame(f) if f.fd != ch.layer.fd)
            {
                if !t.submitted {
                    // Pre-submission serial bytes may continue an earlier COBS frame.
                    if matches!(p, Packet::Bytes(_)) {
                        ch.inbound(p, seq, "RX", trace);
                    }
                } else if t.early.len() < 256 {
                    t.early.push((p.clone(), seq));
                } else if t.deadline != 0 {
                    trace.error(&ch.layer.id, "RX backlog while waiting for TX confirmation");
                    t.deadline = 0;
                }
                continue;
            }
            ch.inbound(p, seq, "RX", trace)
        }
    }
    fn fault(&mut self, reason: String, trace: &mut Trace) {
        self.fault_at = trace.now();
        if self.error.as_ref() != Some(&reason) {
            trace.error(&self.cfg.id, &reason);
        }
        self.error = Some(reason);
    }
    fn start_recovery(&mut self, reason: String, trace: &mut Trace) {
        self.fault(reason.clone(), trace);
        if let Some(Port::Can(port)) = &mut self.port
            && let Some(link) = port.tracked()
        {
            link.abort_tracked();
        }
        self.flight = None;
        self.restore_client();
        self.raw.clear();
        for c in &mut self.channels {
            for d in &mut c.diagnostics {
                d.timer = None;
            }
            c.fail_link(&reason, trace);
        }
        self.retry_at = Some(trace.now() + 500_000);
    }
    fn recover(&mut self, trace: &mut Trace) {
        let monitoring = self.monitoring();
        let port = self.port.as_mut().unwrap();
        let result = port
            .recover_can(&self.cfg)
            .and_then(|()| self.filters.as_ref().unwrap().install(port, monitoring));
        match result {
            Ok(()) => {
                self.retry_at = None;
                self.error = None;
                self.error_passive = false;
                self.check_at = 0;
                trace.info(&self.cfg.id, "CAN recovered");
            }
            Err(reason) => {
                self.fault(reason, trace);
                self.retry_at = Some(trace.now() + 2_000_000);
            }
        }
    }
    fn handle_fault(&mut self, fault: Fault, trace: &mut Trace) -> Result<bool> {
        let reason = fault.message();
        match fault {
            Fault::Can(_, CanError::BusOff | CanError::NotOpen) => {
                self.start_recovery(reason, trace)
            }
            Fault::Can(..) => self.fault(reason, trace),
            Fault::Other(_) => return Err(reason),
        }
        Ok(false)
    }
    fn advance_tx(&mut self, trace: &mut Trace) -> Result<bool> {
        let Some(mut t) = self.flight.take() else {
            return Ok(false);
        };
        let port = self.port.as_mut().unwrap();
        let result = if trace.now() >= t.deadline {
            if !matches!(port, Port::Can(_)) {
                return Err("Transmit confirmation timed out".into());
            }
            Err(Fault::Can(
                if t.submitted {
                    "confirmation timed out"
                } else {
                    "send timed out"
                },
                CanError::TransmitFailed,
            ))
        } else if t.submitted {
            port.done()
        } else {
            match port.send(&t.packet) {
                Ok(Submission::Complete) => Ok(true),
                Ok(Submission::Pending) => {
                    t.submitted = true;
                    self.flight = Some(t);
                    return Ok(true);
                }
                Err(Fault::Can(_, CanError::TxBusy)) => Ok(false),
                Err(e) => Err(e),
            }
        };
        match result {
            Ok(false) => {
                self.flight = Some(t);
                return Ok(false);
            }
            Err(fault) => {
                if let Some(receipt) = t.receipt {
                    let _ = receipt.send(Err(fault.message()));
                }
                if t.submitted
                    && let Port::Can(port) = port
                    && let Some(link) = port.tracked()
                {
                    link.abort_tracked();
                }
                if let Some(i) = t.owner
                    && !matches!(fault, Fault::Can(_, CanError::BusOff | CanError::NotOpen))
                {
                    self.channels[i].fail_link(&fault.message(), trace);
                }
                return self.handle_fault(fault, trace);
            }
            Ok(true) => {}
        }
        if !self.error_passive {
            self.error = None;
        }
        let id = t.owner.and_then(|i| self.channels[i].request());
        let time = trace.timestamp_us();
        let frame = trace.wire_at(&self.cfg.id, "TX", &t.packet, id, time);
        if let (Packet::Bytes(data), Some(term)) = (&t.packet, &mut self.terminal) {
            term.feed(data, true, false);
        }
        if let Some(receipt) = t.receipt {
            let _ = receipt.send(Ok(frame));
        }
        if let Packet::Frame(f) = &t.packet {
            for monitor in self
                .monitor
                .iter_mut()
                .chain(self.agent_monitors.values_mut())
            {
                monitor.observe(f, "TX", time);
            }
        }
        // TrackedCan consumes hardware echoes. Deliver the local half of the
        // conversation to passive taps exactly once after driver completion.
        if let (Packet::Frame(f), Some(bank)) = (&t.packet, &self.filters) {
            for (ch, wanted) in self.channels.iter_mut().zip(bank.recipients(f)) {
                if wanted && ch.passive {
                    ch.inbound(&t.packet, frame, "TX", trace)
                }
            }
        }
        if let Some(i) = t.owner {
            if let Err(reason) = self.channels[i].confirm(&t.packet, t.token, frame, trace) {
                self.channels[i].fail_link(&reason, trace);
                self.fault(reason, trace);
            } else {
                for (p, seq) in t.early {
                    self.channels[i].inbound(&p, seq, "RX", trace);
                }
            }
        }
        Ok(true)
    }
    pub fn poll(&mut self, trace: &mut Trace, sequence: &mut u64) -> Result<bool> {
        if !self.online() {
            return Ok(false);
        }
        let now = trace.now();
        if let Some(due) = self.retry_at {
            if now >= due {
                self.recover(trace);
            }
            return Ok(false);
        }
        if now >= self.check_at
            && let Some(Port::Can(link)) = &self.port
        {
            self.check_at = now + 250_000;
            let state = link.state();
            if matches!(state, CanBusState::Closed | CanBusState::BusOff) {
                self.start_recovery(format!("CAN state: {state:?}"), trace);
                return Ok(false);
            }
            if self.error_passive != (state == CanBusState::ErrorPassive) {
                self.error_passive = state == CanBusState::ErrorPassive;
                if self.error_passive {
                    self.fault("CAN state: ErrorPassive".into(), trace);
                } else {
                    trace.info(&self.cfg.id, "CAN state: ErrorActive");
                    self.error = None;
                }
            }
        }
        if !self.error_passive && now.saturating_sub(self.fault_at) > 3_000_000 {
            self.error = None;
        }
        let mut work = self.advance_tx(trace)?;
        if self.recovering() {
            return Ok(false);
        }
        for (i, c) in self.channels.iter_mut().enumerate() {
            if self.flight.as_ref().is_some_and(|t| t.owner == Some(i)) {
                continue;
            }
            c.poll(Instant::from_ticks(trace.now()), trace, sequence)
        }
        for _ in 0..32 {
            let packet = match self.port.as_mut().unwrap().recv() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(e) => return self.handle_fault(e, trace),
            };
            self.receive(&packet, trace);
            work = true
        }
        if self.cfg.passive || self.flight.is_some() {
            return Ok(work);
        }
        // Rotate through logical channels and raw sends, with one tracked TX on the link.
        let count = self.channels.len() + 1;
        for _ in 0..count {
            let i = self.next;
            self.next = (i + 1) % count;
            let at = trace.now();
            let scheduled = if i == self.channels.len() {
                self.raw
                    .pop_front()
                    .map(|(p, receipt)| (p, None, None, receipt))
            } else {
                self.channels[i]
                    .prepare(Instant::from_ticks(at))
                    .map(|(p, token)| (p, Some(i), token, None))
            };
            if let Some((packet, owner, token, receipt)) = scheduled {
                let timeout = owner.map_or(5_000_000, |i| self.channels[i].tx_timeout());
                self.flight = Some(Flight {
                    packet,
                    receipt,
                    owner,
                    token,
                    deadline: at + timeout,
                    submitted: false,
                    early: vec![],
                });
                return self.advance_tx(trace);
            }
        }
        Ok(work)
    }
}
