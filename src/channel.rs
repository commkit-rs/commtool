//! One dynamically configured message channel. The bus owns all physical writes.
use crate::{
    Result,
    config::{Kind, Layer, bytes, can_id},
    diag::Exchange,
    io::Packet,
    trace::{Event, Trace},
};
use commkit::{Instant, Transport, TxStatus, TxToken};
use commkit_link_can::CanId;
use commkit_tp_iso_15765_2::{IsoTpConfig, IsoTpTransport};
use serde_json::{Value, json};
use std::collections::VecDeque;

type Iso = IsoTpTransport<4095, 4095>;
fn iso(tx: CanId, fd: bool) -> Box<Iso> {
    let mut cfg = if fd {
        IsoTpConfig::config_init_can_fd()
    } else {
        IsoTpConfig::config_init_can()
    };
    cfg.tx_id = tx;
    Box::new(Iso::new(cfg).expect("validated ISO-TP config"))
}
fn cobs(bytes: &[u8]) -> Vec<u8> {
    let mut wire = vec![0; commkit_tp_cobs::encoded_len(bytes) + 1];
    commkit_tp_cobs::encode(bytes, &mut wire).expect("allocated exact length");
    wire
}
struct CanRoute {
    tx: CanId,
    rx: CanId,
    host: Box<Iso>,
    reverse: Option<Box<Iso>>,
    reverse_frames: Vec<u64>,
    fd: bool,
}
#[derive(Default)]
struct Serial {
    body: Vec<u8>,
    discard: bool,
    queued: Option<Vec<u8>>,
}
enum Framing {
    Iso(CanRoute),
    J1939(Box<crate::j1939::Route>),
    Serial(Serial),
}

/// An assembled message. Only a J1939 endpoint needs a parameter group.
#[derive(Clone, PartialEq, Eq)]
pub enum Message {
    Bytes(Vec<u8>),
    J1939(commkit_diag_sae_j1939::Message<Vec<u8>>),
}
impl Message {
    pub fn new(data: Vec<u8>, pgn: Option<commkit_diag_sae_j1939::Pgn>) -> Self {
        match pgn {
            Some(pgn) => Self::J1939(commkit_diag_sae_j1939::Message { pgn, data }),
            None => Self::Bytes(data),
        }
    }
    pub fn broadcast_reply_allowed(&self) -> bool {
        self.pgn() != Some(commkit_diag_sae_j1939::Pgn::ACK)
    }
    pub fn display_text(&self) -> String {
        let data = crate::config::hex(self.data());
        match self.pgn() {
            Some(pg) => format!("{} · {data}", crate::j1939::id(pg)),
            None => data,
        }
    }
    pub const EMPTY: Self = Self::Bytes(Vec::new());
    pub fn data(&self) -> &[u8] {
        match self {
            Self::Bytes(data) => data,
            Self::J1939(msg) => &msg.data,
        }
    }
    pub fn pgn(&self) -> Option<commkit_diag_sae_j1939::Pgn> {
        match self {
            Self::Bytes(_) => None,
            Self::J1939(msg) => Some(msg.pgn),
        }
    }
}

struct PendingSend {
    message: Message,
    exchange: Option<Exchange>,
}

pub struct Diagnostic {
    pub layer: Layer,
    pub timer: Option<u64>,
    pub results: VecDeque<Value>,
}

pub struct Channel {
    pub layer: Layer,
    pub diagnostics: Vec<Diagnostic>,
    pub passive: bool,
    pub server: Option<crate::responder::Server>,
    framing: Framing,
    tx: Option<Message>,
    pub tx_receipt: Option<crate::engine::TxReceipt>,
    tx_frames: Vec<u64>,
    rx_frames: Vec<u64>,
    outstanding: Option<Exchange>,
    deferred: Option<PendingSend>,
}
impl Channel {
    pub fn new(bus: &Layer, layer: Layer, diagnostics: Vec<Layer>) -> Result<Self> {
        let passive = bus.passive || layer.passive;
        let framing = if layer.kind == Kind::J1939Tp {
            Framing::J1939(crate::j1939::Route::new(&layer, passive)?)
        } else if layer.kind == Kind::Iso {
            let tx = can_id(&layer.tx)?;
            let rx = can_id(&layer.rx)?;
            Framing::Iso(CanRoute {
                tx,
                rx,
                host: iso(tx, layer.fd),
                reverse: passive.then(|| iso(rx, layer.fd)),
                reverse_frames: vec![],
                fd: layer.fd,
            })
        } else {
            Framing::Serial(Serial::default())
        };
        Ok(Self {
            layer,
            diagnostics: diagnostics
                .into_iter()
                .map(|layer| Diagnostic {
                    layer,
                    timer: None,
                    results: VecDeque::new(),
                })
                .collect(),
            passive,
            server: None,
            framing,
            tx: None,
            tx_receipt: None,
            tx_frames: vec![],
            rx_frames: vec![],
            outstanding: None,
            deferred: None,
        })
    }
    pub fn contains(&self, id: &str) -> bool {
        self.layer.id == id || self.diagnostics.iter().any(|d| d.layer.id == id)
    }
    pub fn same_diagnostics(&self, other: &Self) -> bool {
        self.diagnostics
            .iter()
            .map(|d| &d.layer)
            .eq(other.diagnostics.iter().map(|d| &d.layer))
    }
    pub fn diagnostic(&mut self, id: &str) -> Result<&mut Diagnostic> {
        self.diagnostics
            .iter_mut()
            .find(|d| d.layer.id == id)
            .ok_or_else(|| "Select a diagnostic layer".into())
    }
    // Keep the decoder and existing peers when another child is added or removed.
    pub fn reuse(&mut self, previous: &mut Self) {
        for d in &mut self.diagnostics {
            if let Some(old) = previous
                .diagnostics
                .iter_mut()
                .find(|old| old.layer == d.layer)
            {
                std::mem::swap(d, old);
            }
        }
        std::mem::swap(&mut self.diagnostics, &mut previous.diagnostics);
        std::mem::swap(self, previous);
    }
    fn owner(&self) -> Option<&str> {
        self.outstanding.as_ref().map(|ex| ex.layer.as_str())
    }
    fn in_flight(&self) -> bool {
        self.tx.is_some() || self.outstanding.is_some()
    }
    pub fn busy(&self) -> bool {
        self.in_flight() || self.deferred.is_some()
    }
    fn can_send(&self) -> bool {
        self.server.is_none()
            && self.deferred.is_none()
            && (!self.in_flight() || self.outstanding.as_ref().is_some_and(|x| x.periodic))
    }
    pub fn request(&self) -> Option<u64> {
        self.outstanding.as_ref().map(|x| x.id)
    }
    pub fn waiting(&self, layer: &str, id: u64) -> bool {
        self.request() == Some(id) && self.owner() == Some(layer)
            || self
                .deferred
                .as_ref()
                .and_then(|send| send.exchange.as_ref())
                .is_some_and(|ex| ex.id == id && ex.layer == layer)
    }
    pub fn tx_timeout(&self) -> u64 {
        match &self.framing {
            Framing::Iso(c) => c.host.config().n_a_timeout.as_ticks(),
            Framing::Serial(_) => 5_000_000,
            Framing::J1939(_) => 1_250_000,
        }
    }
    pub fn fail_link(&mut self, reason: &str, trace: &mut Trace) {
        if let Some(server) = &mut self.server {
            server.failed(trace.now(), reason);
        }
        self.complete_tx(Err(reason.into()));
        if let Framing::J1939(c) = &mut self.framing {
            c.reset()
        }
        if let Framing::Iso(c) = &mut self.framing {
            c.host.reset();
            c.host.take_error();
            if let Some(reverse) = &mut c.reverse {
                reverse.reset();
            }
            c.reverse_frames.clear();
        }
        self.tx = None;
        self.tx_frames.clear();
        self.rx_frames.clear();
        trace.record(
            &self.layer.id,
            "ERR",
            &Message::EMPTY,
            &[],
            reason,
            self.request(),
        );
        if let Some(ex) = self.outstanding.take() {
            self.record_result(ex, "transport_error", &Message::EMPTY, Some(reason), trace);
        }
        if let Some(send) = self.deferred.take() {
            self.fail_deferred(send.exchange, reason, trace);
        }
    }
    fn fail_deferred(&mut self, exchange: Option<Exchange>, reason: &str, trace: &mut Trace) {
        self.complete_tx(Err(reason.into()));
        let note = format!("Queued send failed: {reason}");
        trace.error(&self.layer.id, &note);
        if let Some(ex) = exchange {
            self.record_result(ex, "transport_error", &Message::EMPTY, Some(&note), trace);
        }
    }
    pub fn status(&self, now: u64, selected: &str) -> Value {
        let diagnostics:Vec<_>=self.diagnostics.iter().map(|d| json!({
            "id":d.layer.id,
            "request":self.outstanding.as_ref().filter(|x|x.layer==d.layer.id).map(|x|x.id),
            "queued":self.deferred.as_ref().and_then(|s|s.exchange.as_ref()).is_some_and(|x|x.layer==d.layer.id),
            "last":d.results.back(),
            "remaining_ms":d.timer.map(|t|t.saturating_sub(now)/1000)
        })).collect();
        let child = diagnostics
            .iter()
            .find(|d| d["id"] == selected)
            .or_else(|| diagnostics.first().filter(|_| diagnostics.len() == 1))
            .unwrap_or(&Value::Null);
        let transport = selected == self.layer.id;
        json!({
            "id":self.layer.id,"diag":child["id"],"diagnostics":diagnostics,
            "busy":self.busy(),"serving":self.server.is_some(),"can_send":self.can_send(),
            "queued":if transport {self.deferred.is_some()} else {child["queued"]==true},
            "request":if transport {self.request()} else {child["request"].as_u64()},
            "last":child["last"],"remaining_ms":child["remaining_ms"]
        })
    }
    pub fn start(&mut self, message: Message, exchange: Option<Exchange>) -> Result<()> {
        if self.passive
            || exchange.as_ref().is_some_and(|ex| {
                !self
                    .diagnostics
                    .iter()
                    .any(|d| d.layer.id == ex.layer && !d.layer.passive)
            })
        {
            return Err("Passive endpoint".into());
        }
        if !self.can_send() {
            return Err("Channel busy".into());
        }
        if message.data().is_empty() || message.data().len() > 4095 {
            return Err("Expected 1–4095 bytes".into());
        }
        // Reserve one turn behind Tester Present without changing its response matching.
        if self.outstanding.is_some() {
            self.deferred = Some(PendingSend { message, exchange });
            return Ok(());
        }
        self.write(message, exchange.is_none() && self.layer.broadcast)?;
        self.outstanding = exchange;
        Ok(())
    }
    fn write(&mut self, message: Message, broadcast: bool) -> Result<()> {
        match (&mut self.framing, &message) {
            (Framing::Iso(c), Message::Bytes(data)) => {
                c.host.write(data).map_err(|e| format!("ISO-TP: {e:?}"))?
            }
            (Framing::J1939(c), Message::J1939(msg)) => c
                .host
                .write_pgn(msg.pgn, &msg.data, 6, broadcast)
                .map_err(|e| format!("J1939: {e:?}"))?,
            (Framing::Serial(s), Message::Bytes(data)) => s.queued = Some(cobs(data)),
            _ => return Err("Message type does not match transport".into()),
        }
        self.tx_frames.clear();
        self.tx = Some(message);
        Ok(())
    }
    fn finish(&mut self, status: &str, reply: &Message, trace: &mut Trace) {
        if let Some(ex) = self.outstanding.take() {
            self.record_result(ex, status, reply, None, trace);
        }
    }
    fn record_result(
        &mut self,
        ex: Exchange,
        status: &str,
        reply: &Message,
        error: Option<&str>,
        trace: &mut Trace,
    ) {
        let child = self.diagnostic(&ex.layer).expect("request owner");
        let mut result = ex.result(status, reply);
        if let Some(reason) = error {
            result["error"] = json!(reason);
            if ex.periodic {
                child.timer = None;
            }
        }
        if !matches!(status, "positive" | "negative" | "suppressed") {
            trace.record(
                &ex.layer,
                "ERR",
                reply,
                &[],
                error.unwrap_or(status),
                Some(ex.id),
            );
        }
        child.results.push_back(result);
        if child.results.len() > 64 {
            child.results.pop_front();
        }
    }
    fn complete_tx(&mut self, result: Result<u64>) {
        if let Some(receipt) = self.tx_receipt.take() {
            let _ = receipt.send(result);
        }
    }
    fn tx_completed(&mut self, trace: &mut Trace) {
        let Some(message) = self.tx.take() else {
            return;
        };
        let note = if let Some(server) = &mut self.server {
            server.sent(trace.now(), &message);
            Event::SERVED_RESPONSE
        } else {
            ""
        };
        let seq = trace.record(
            &self.layer.id,
            "TX",
            &message,
            &self.tx_frames,
            note,
            self.request(),
        );
        // An in-flight tester present can precede a queued transport send.
        if self.outstanding.is_none() {
            self.complete_tx(Ok(seq));
        }
        for child in &self.diagnostics {
            let diag = &child.layer;
            let ex = self.outstanding.as_mut().filter(|ex| ex.layer == diag.id);
            let note = if ex.as_ref().is_some_and(|e| e.periodic) {
                "Periodic"
            } else {
                note
            };
            trace.record(
                &diag.id,
                "TX",
                &message,
                &self.tx_frames,
                note,
                ex.as_ref().map(|e| e.id),
            );
            if let Some(ex) = ex {
                ex.transmitted(trace.now(), diag);
            }
        }
        self.tx_frames.clear();
    }
    fn receive(
        &mut self,
        message: &Message,
        frames: &[u64],
        reverse: bool,
        global: bool,
        dir: &'static str,
        trace: &mut Trace,
    ) {
        if let Some(server) = &mut self.server {
            server.receive(trace.now(), message, global);
        }
        let note = if reverse || self.server.is_some() {
            Event::OBSERVED_REQUEST
        } else {
            ""
        };
        trace.record(&self.layer.id, dir, message, frames, note, self.request());
        // Match once on the shared transport. Other clients only observe the bytes.
        let result = if reverse {
            None
        } else {
            let local = if let Framing::J1939(c) = &self.framing {
                Some(c.host.local_address())
            } else {
                None
            };
            self.outstanding
                .as_mut()
                .and_then(|ex| ex.accept(message, local))
        };
        for child in &self.diagnostics {
            let matched = result.filter(|_| self.owner() == Some(&child.layer.id));
            trace.record(
                &child.layer.id,
                dir,
                message,
                frames,
                matched.unwrap_or(note),
                matched.and(self.request()),
            );
        }
        if let Some(status) = result
            && status != "pending"
        {
            self.finish(status, message, trace);
        }
    }
    pub fn poll(&mut self, at: Instant, trace: &mut Trace, next_request: &mut u64) {
        let now = at.as_ticks();
        if let Framing::Iso(c) = &mut self.framing {
            c.host.poll(at);
            if let Some(r) = &mut c.reverse {
                r.poll(at);
                if r.take_error().is_some() {
                    c.reverse_frames.clear()
                }
            }
            if let Some(e) = c.host.take_error() {
                trace.error(&self.layer.id, &format!("ISO-TP: {e:?}"));
                self.rx_frames.clear();
            }
            if self.tx.is_some() && matches!(c.host.tx_status(), TxStatus::Failed(_)) {
                self.tx = None;
                self.tx_frames.clear();
                if let Some(server) = &mut self.server {
                    server.failed(now, "ISO-TP transmit failed");
                }
                if self.outstanding.is_none() {
                    self.complete_tx(Err("ISO-TP transmit failed".into()));
                }
                self.finish("transport_error", &Message::EMPTY, trace);
            }
        }
        if let Framing::J1939(c) = &mut self.framing {
            let incoming = c.host.incoming();
            let error = c.poll(at);
            let interrupted = incoming.is_some()
                && c.host.incoming().is_none()
                && self
                    .outstanding
                    .as_ref()
                    .is_some_and(|ex| ex.requested == incoming);
            if self.tx.is_some()
                && let TxStatus::Failed(err) = c.host.tx_status()
            {
                self.tx = None;
                self.tx_frames.clear();
                let reason = format!("J1939 transmit failed: {err:?}");
                if let Some(server) = &mut self.server {
                    server.failed(now, &reason);
                }
                self.complete_tx(Err(reason.clone()));
                trace.error(&self.layer.id, &reason);
                self.finish("transport_error", &Message::EMPTY, trace);
            }
            if let Some(reason) = error {
                trace.error(&self.layer.id, &reason);
                if interrupted {
                    self.finish("transport_error", &Message::EMPTY, trace)
                }
            }
        }
        if let Some(s) = self.outstanding.as_ref().and_then(|x| x.expired(now)) {
            self.finish(s, &Message::EMPTY, trace)
        }
        if self.in_flight() {
            return;
        }
        if let Some(server) = &mut self.server {
            if let Some((reply, global)) = server.next(now)
                && let Err(reason) = self.write(reply, global)
            {
                self.server.as_mut().unwrap().failed(now, &reason);
                trace.error(&self.layer.id, &reason);
            }
            return;
        }
        if let Some(send) = self.deferred.take() {
            match self.write(
                send.message,
                send.exchange.is_none() && self.layer.broadcast,
            ) {
                Ok(()) => self.outstanding = send.exchange,
                Err(reason) => self.fail_deferred(send.exchange, &reason, trace),
            }
        } else if let Some(child) = self
            .diagnostics
            .iter_mut()
            .filter(|d| d.timer.is_some_and(|t| t <= now))
            .min_by_key(|d| d.timer)
        {
            let d = &child.layer;
            child.timer = Some(now + u64::from(d.interval) * 1000);
            *next_request += 1;
            let data = bytes(d.tester_present()).expect("validated timer");
            if let Err(e) = Exchange::new(d, *next_request, data.clone(), false, true)
                .and_then(|ex| self.start(Message::Bytes(data), Some(ex)))
            {
                trace.error(&self.layer.id, &e)
            }
        }
    }
    pub fn prepare(&mut self, at: Instant) -> Option<(Packet, Option<TxToken>)> {
        if self.passive {
            return None;
        }
        match &mut self.framing {
            Framing::Iso(CanRoute { host, .. }) => host
                .packet_tx(at)
                .map(|o| (Packet::Frame(o.packet), Some(o.token))),
            Framing::J1939(c) => c
                .host
                .packet_tx(at)
                .map(|o| (Packet::Frame(o.packet), Some(o.token))),
            Framing::Serial(s) => s.queued.take().map(|b| (Packet::Bytes(b), None)),
        }
    }
    pub fn confirm(
        &mut self,
        p: &Packet,
        token: Option<TxToken>,
        frame_id: u64,
        trace: &mut Trace,
    ) -> Result<()> {
        if let Framing::J1939(c) = &mut self.framing {
            if !c.confirm(
                token.ok_or("Missing CAN token")?,
                Instant::from_ticks(trace.now()),
            )? {
                return Ok(());
            }
            self.tx_frames.push(frame_id);
            if !c.complete() {
                return Ok(());
            }
        } else if let Framing::Iso(c) = &mut self.framing {
            let at = Instant::from_ticks(trace.now());
            c.host
                .packet_tx_done(token.ok_or("Missing CAN token")?, at)
                .map_err(|e| format!("CAN TX completion: {e:?}"))?;
            if p.data()[0] >> 4 == 3 {
                self.rx_frames.push(frame_id);
                return Ok(());
            }
            self.tx_frames.push(frame_id);
            if !matches!(c.host.tx_status(), TxStatus::Complete(_)) {
                return Ok(());
            }
        } else {
            self.tx_frames.push(frame_id)
        }
        self.tx_completed(trace);
        Ok(())
    }
    pub fn inbound(&mut self, p: &Packet, frame_id: u64, dir: &'static str, trace: &mut Trace) {
        let at = Instant::from_ticks(trace.now());
        let mut ready = vec![];
        match (&mut self.framing, p) {
            (Framing::J1939(c), Packet::Frame(f)) => {
                let before = c.host.incoming();
                let result = c.inbound(*f, at, frame_id, &mut ready);
                let interrupted = before.is_some()
                    && c.host.incoming().is_none()
                    && ready.is_empty()
                    && self
                        .outstanding
                        .as_ref()
                        .is_some_and(|ex| ex.requested == before);
                if let Err(reason) = result {
                    trace.error(&self.layer.id, &reason)
                }
                if let (Some(pg), Some(ex)) = (c.host.incoming(), &mut self.outstanding) {
                    ex.responding(pg)
                }
                if self.tx.is_some() && c.complete() {
                    self.tx_completed(trace)
                }
                if interrupted {
                    self.finish("transport_error", &Message::EMPTY, trace)
                }
            }
            (Framing::Serial(s), Packet::Bytes(b)) => {
                for &v in b {
                    if s.discard {
                        if v == 0 {
                            s.discard = false
                        }
                        continue;
                    }
                    if v == 0 && s.body.is_empty() {
                        continue;
                    }
                    if self.rx_frames.last() != Some(&frame_id) {
                        self.rx_frames.push(frame_id)
                    }
                    if v != 0 {
                        if s.body.len() >= commkit_tp_cobs::max_encoded_len(4095).unwrap() {
                            s.discard = true;
                            s.body.clear();
                            self.rx_frames.clear();
                            trace.error(&self.layer.id, "COBS overrun")
                        } else {
                            s.body.push(v)
                        }
                    } else {
                        let mut data = vec![0; 4095];
                        match commkit_tp_cobs::decode(&s.body, &mut data) {
                            Ok(n) => {
                                data.truncate(n);
                                ready.push((
                                    Message::Bytes(data),
                                    std::mem::take(&mut self.rx_frames),
                                    false,
                                    false,
                                ))
                            }
                            Err(_) => {
                                self.rx_frames.clear();
                                trace.error(&self.layer.id, "Invalid COBS frame")
                            }
                        }
                        s.body.clear()
                    }
                }
            }
            (Framing::Iso(c), Packet::Frame(f))
                if !f.rtr && f.fd == c.fd && (f.id == c.rx || self.passive && f.id == c.tx) =>
            {
                let reverse = f.id == c.tx;
                let pci = f.data().first().map_or(255, |b| b >> 4);
                if pci == 3 && self.passive {
                    let opposite = if reverse {
                        &mut self.rx_frames
                    } else {
                        &mut c.reverse_frames
                    };
                    if !opposite.is_empty() && opposite.len() < 8192 {
                        opposite.push(frame_id)
                    }
                    return;
                }
                let (decoder, frames) = if reverse {
                    (c.reverse.as_mut().unwrap(), &mut c.reverse_frames)
                } else {
                    (&mut c.host, &mut self.rx_frames)
                };
                if pci <= 1 {
                    frames.clear()
                }
                if pci == 3 {
                    if self.tx.is_some() && self.tx_frames.len() < 8192 {
                        self.tx_frames.push(frame_id)
                    }
                } else {
                    frames.push(frame_id)
                }
                if decoder.packet_rx(*f, at).is_err() {
                    frames.clear();
                    return;
                }
                // A monitor advances its private receive machine past the FC boundary.
                // prepare() can never emit this synthetic confirmation to a device.
                if self.passive
                    && let Some(fc) = decoder.packet_tx(at)
                {
                    let _ = decoder.packet_tx_done(fc.token, at);
                }
                if let Some(msg) = decoder.received() {
                    ready.push((
                        Message::Bytes(msg.to_vec()),
                        std::mem::take(frames),
                        reverse,
                        false,
                    ));
                    decoder.release_received()
                }
            }
            _ => {}
        }
        for (message, frames, reverse, global) in ready {
            self.receive(&message, &frames, reverse, global, dir, trace)
        }
    }
}
