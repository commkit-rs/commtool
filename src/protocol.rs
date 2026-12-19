//! Protocol capabilities shared by tools. Keep the endpoint address, message
//! metadata and payload distinct. A diagnostic view uses the same message key.
use crate::{
    Result,
    channel::Message,
    config::{Kind, Layer, bytes, hex},
    diag::Exchange,
    j1939,
};
use commkit_diag_sae_j1939::{
    Pgn,
    diagnostic::{Ack, Acknowledgement},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};

impl Hash for Message {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pgn().map(Pgn::raw).hash(state);
        self.data().hash(state);
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wire {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub meta: String,
    pub data: String,
}

impl From<&Message> for Wire {
    fn from(message: &Message) -> Self {
        Self {
            meta: message.pgn().map(j1939::id).unwrap_or_default(),
            data: hex(message.data()),
        }
    }
}

impl Kind {
    pub fn transport(self) -> bool {
        matches!(self, Self::Iso | Self::Cobs | Self::J1939Tp)
    }
    pub fn describe_transport(self) -> Value {
        let meta = (self == Self::J1939Tp).then_some("PGN");
        let diagnostics = self
            .diagnostics()
            .iter()
            .map(|&kind| json!({"kind":kind,"positive":crate::diag::has_default_positive(kind)}))
            .collect::<Vec<_>>();
        json!({"kind":self,"metadata":meta,"diagnostics":diagnostics})
    }
    pub fn decode(self, wire: &Wire) -> Result<Message> {
        let data = bytes(&wire.data)?;
        if data.is_empty() {
            return Err("Enter at least one byte".into());
        }
        let pg = if self == Self::J1939Tp {
            Some(j1939::parse(&wire.meta)?)
        } else if wire.meta.is_empty() {
            None
        } else {
            return Err("Unexpected transport metadata".into());
        };
        Ok(Message::new(data, pg))
    }
}

impl Layer {
    pub fn inverse(&self) -> Result<Self> {
        if !self.kind.transport() {
            return Err("Select a transport".into());
        }
        let mut layer = self.clone();
        std::mem::swap(&mut layer.tx, &mut layer.rx);
        layer.broadcast = false;
        Ok(layer)
    }
    pub fn route(&self) -> String {
        if self.kind == Kind::Cobs {
            "Bidirectional".into()
        } else {
            format!(
                "Listen {}  →  Reply {} · {}",
                self.tx,
                self.rx,
                if self.fd { "CAN FD" } else { "Classic CAN" }
            )
        }
    }
    pub fn requester(&self) -> Option<u8> {
        if self.kind == Kind::J1939Tp {
            j1939::addresses(self).ok().map(|p| p.0)
        } else {
            None
        }
    }
    pub fn validate_pair(
        &self,
        diagnostic: Option<Kind>,
        request: &Message,
        reply: &Message,
    ) -> Result<String> {
        let Some(kind) = diagnostic else {
            return Ok(String::new());
        };
        if !self.kind.diagnostics().contains(&kind) {
            return Err("Incompatible diagnostic protocol".into());
        }
        let (ex, name) = Exchange::recognize(kind, request)?;
        match ex.classify(reply, self.requester()) {
            Some("positive" | "negative") => Ok(name),
            Some("pending") => Err("A pending response needs a final reply".into()),
            _ => Err(format!("Response does not match {name}")),
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fallback {
    #[default]
    Silent,
    Error(Kind),
    Positive(Kind),
}
pub struct ReplyPolicy {
    mode: Fallback,
    requester: Option<u8>,
}
impl Fallback {
    pub fn bind(self, target: &Layer) -> Result<ReplyPolicy> {
        let allowed = target.kind.diagnostics();
        match self {
            Self::Silent => {}
            Self::Error(kind) if allowed.contains(&kind) => {}
            Self::Positive(kind)
                if allowed.contains(&kind) && crate::diag::has_default_positive(kind) => {}
            _ => return Err("Choose a supported diagnostic fallback".into()),
        }
        Ok(ReplyPolicy {
            mode: self,
            requester: target.requester(),
        })
    }
}
impl ReplyPolicy {
    pub fn silent(&self) -> bool {
        matches!(self.mode, Fallback::Silent)
    }
    pub fn generate(&self, request: &Message) -> Option<Message> {
        match self.mode {
            Fallback::Silent => None,
            Fallback::Positive(kind) => Exchange::recognize(kind, request)
                .ok()?
                .0
                .default_positive(),
            Fallback::Error(kind) => negative(kind, request, self.requester),
        }
    }
}

fn negative(kind: Kind, request: &Message, local: Option<u8>) -> Option<Message> {
    let data = request.data();
    let sid = *data.first()?;
    macro_rules! encode {
        ($lib:ident,$negative:expr) => {{
            use $lib::services::x7F_NegativeResponse as Negative;
            let mut out = [Negative::SID, 0, 0, 0];
            let body = $lib::Encoded::try_from((&$negative, &mut out[1..])).ok()?;
            let len = body.len() + 1;
            Some(Message::Bytes(out[..len].to_vec()))
        }};
    }
    match kind {
        Kind::Uds => encode!(
            commkit_diag_iso_14229_1,
            Negative::new(sid, commkit_diag_iso_14229_1::UdsNrc::SERVICE_NOT_SUPPORTED)
        ),
        Kind::Obd => encode!(
            commkit_diag_sae_j1979,
            Negative::new(sid, commkit_diag_sae_j1979::ObdNrc::SERVICE_NOT_SUPPORTED)
        ),
        Kind::Kwp => {
            use commkit_diag_iso_14230_3::{KwpNrc, services::x7F_NegativeResponse as Response};
            let code = KwpNrc::SERVICE_NOT_SUPPORTED;
            let response = if sid == 0x80 {
                Response::escape(*data.get(1)?, code)
            } else {
                Response::new(sid, code)
            };
            encode!(commkit_diag_iso_14230_3, response)
        }
        Kind::J1939 if request.pgn() == Some(Pgn::REQUEST) => {
            let ack = Acknowledgement {
                ack: Ack::Negative,
                address: local?,
                pgn: j1939::requested(data).ok()?,
            };
            Some(Message::new(ack.bytes().to_vec(), Some(Pgn::ACK)))
        }
        _ => None,
    }
}

// A capture can mix local TX/RX, two-sided passive RX and server RX/TX.
// A raw stream has no universal correlation field. Keep a single candidate
// until the next request and skip ambiguous traffic instead of guessing.
struct PendingPair<'a> {
    sent: &'a crate::trace::Event,
    request: Message,
    matchers: Vec<Exchange>,
    candidate: Option<Message>,
    ambiguous: bool,
}
impl PendingPair<'_> {
    fn finish(self, pair: &mut impl FnMut(&Message, &Message)) -> usize {
        if !self.ambiguous
            && let Some(reply) = self.candidate
        {
            pair(&self.request, &reply);
            return 0;
        }
        1
    }
}
impl crate::trace::Capture {
    pub fn pairs(
        &self,
        transport: &Layer,
        source: &Layer,
        mut pair: impl FnMut(&Message, &Message),
    ) -> usize {
        let diagnostic = source.kind.diagnostic();
        let local = transport.requester();
        let mut pending: Option<PendingPair<'_>> = None;
        let mut skipped = 0;
        for row in self.iter().filter(|row| row.id == source.id) {
            let request = row.is_request();
            if row.dir == "ERR" {
                skipped += usize::from(pending.take().is_some());
                continue;
            }
            if request && let Some(last) = pending.take() {
                skipped += last.finish(&mut pair);
            }
            if !matches!(row.dir.as_str(), "RX" | "TX") || (!request && pending.is_none()) {
                continue;
            }
            let Some(data) = bytes(&row.data).ok().filter(|d| !d.is_empty()) else {
                skipped += 1;
                pending = None;
                continue;
            };
            let msg = Message::new(data, row.pgn);
            if request {
                let matchers = if diagnostic {
                    let Ok((ex, _)) = Exchange::recognize(source.kind, &msg) else {
                        skipped += 1;
                        continue;
                    };
                    vec![ex]
                } else {
                    transport
                        .kind
                        .diagnostics()
                        .iter()
                        .filter_map(|&k| Exchange::observed(k, &msg, false).ok())
                        .collect()
                };
                pending = Some(PendingPair {
                    sent: row,
                    request: msg,
                    matchers,
                    candidate: None,
                    ambiguous: false,
                });
                continue;
            }
            let Some(active) = &mut pending else { continue };
            let sent = active.sent;
            if row.request != sent.request
                || row.time < sent.time
                || row.time - sent.time > u64::from(source.timeout_ms) * 1000
            {
                continue;
            }
            let mut matched = false;
            let mut interim = false;
            for ex in &active.matchers {
                match ex.classify(&msg, local) {
                    Some("positive" | "negative") => matched = true,
                    Some("pending") => interim = true,
                    Some("invalid") if !diagnostic && ex.requested.is_some() => matched = true,
                    _ => {}
                }
            }
            if interim {
                continue;
            }
            if matched {
                pair(&active.request, &msg);
                pending = None;
            } else if !diagnostic && !active.matchers.iter().any(|ex| ex.requested.is_some()) {
                active.ambiguous |= active.candidate.replace(msg).is_some();
            }
        }
        skipped + pending.map_or(0, |last| last.finish(&mut pair))
    }
}
