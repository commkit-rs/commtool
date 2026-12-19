//! Service descriptors, field validation and exchange timing shared by GUI and MCP.
use crate::{
    Result,
    channel::Message,
    config::{Kind, Layer, bytes, hex},
    j1939, kwp, obd, uds,
};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(crate) enum Rule {
    Fixed(usize),
    OptionalByte,
    Bytes,
    OptionalBytes,
    Dids,
    // Byte offsets include the SID.
    Address(usize),
    Size(usize),
    Path,
}

pub(crate) struct FieldSpec {
    pub name: &'static str,
    pub default: &'static str,
    pub rule: Rule,
}

impl FieldSpec {
    fn optional(&self) -> bool {
        matches!(self.rule, Rule::OptionalByte | Rule::OptionalBytes)
    }
    fn width(&self) -> Option<usize> {
        match self.rule {
            Rule::Fixed(n) => Some(n),
            Rule::OptionalByte => Some(1),
            _ => None,
        }
    }
    // Evaluate against only the validated fields that precede this one.
    fn width_in(&self, prefix: &[u8]) -> Result<Option<usize>> {
        use commkit_diag_iso_14229_1::AddressAndLengthFormatIdentifier as Format;
        match self.rule {
            Rule::Address(at) | Rule::Size(at) => {
                let format = Format::new(*prefix.get(at).ok_or("Missing format")?);
                if !format.is_valid() {
                    return Err("Invalid address and length format".into());
                }
                let width = if matches!(self.rule, Rule::Address(_)) {
                    format.memory_address_len()
                } else {
                    format.memory_size_len()
                };
                Ok(Some(width.into()))
            }
            Rule::Path => {
                let [_, _, hi, lo] = *prefix else {
                    return Err("Missing path length".into());
                };
                Ok(Some(u16::from_be_bytes([hi, lo]).into()))
            }
            _ => Ok(self.width()),
        }
    }

    fn describe(&self) -> Value {
        json!({"name":self.name,"default":self.default,"optional":self.optional(),
        "width_bytes":self.width(),"did_list":matches!(self.rule,Rule::Dids)})
    }
    fn legacy(&self) -> String {
        let suffix = match self.rule {
            Rule::Fixed(n) => format!(":{n}"),
            Rule::OptionalByte => ":?1".into(),
            Rule::OptionalBytes => ":?".into(),
            Rule::Dids => ":d".into(),
            Rule::Bytes | Rule::Address(_) | Rule::Size(_) | Rule::Path => String::new(),
        };
        format!("{}:{}{suffix}", self.name, self.default)
    }
}

#[cfg(feature = "desktop")]
type PositiveTemplate = fn(&[u8]) -> Option<Vec<u8>>;

pub(crate) struct ServiceSpec {
    #[cfg(feature = "desktop")]
    pub positive: Option<PositiveTemplate>,
    pub sid: u8,
    pub name: &'static str,
    pub fields: &'static [FieldSpec],
}

macro_rules! services {
    (@positive $ty:ty) => { None };
    (@positive $ty:ty, $req:ident, $positive:expr) => {
        Some(|bytes| {
            let $req=<$ty>::request_from(bytes).ok()?;
            let mut out=[0;64];
            let n=<$ty>::response_to(&$positive,&mut out).ok()?;
            Some(out[..n].to_vec())
        })
    };
    ($($sid:literal => $ty:ty, $name:literal, [$(($label:literal,$default:literal,$rule:expr)),*] $(=> |$req:ident| $positive:expr)?);+ $(;)?) => {
        pub(crate) const SERVICES: &[$crate::diag::ServiceSpec] = &[
            $($crate::diag::ServiceSpec {sid:$sid, name:$name,
                #[cfg(feature="desktop")]
                positive:$crate::diag::services!(@positive $ty $(,$req,$positive)?),
                fields:&[
                $($crate::diag::FieldSpec{name:$label,default:$default,rule:$rule}),*
            ]}),+
        ];
        pub fn dispatch(request:&[u8],response:Option<&[u8]>) -> Result<bool> {
            match request.first().copied() {
                $(Some($sid)=>validate::<$ty>(request,response),)+
                _=>Err("Unknown service. Use manual entry.".into())
            }
        }
    }
}
pub(crate) use services;

pub fn protocol(args: &Value) -> Result<Kind> {
    match args.get("protocol") {
        None => Ok(Kind::Uds),
        Some(p) if p == "UDS" => Ok(Kind::Uds),
        Some(p) if p == "KWP2000" => Ok(Kind::Kwp),
        Some(p) if p == "OBD-II" => Ok(Kind::Obd),
        Some(p) if p == "J1939" => Ok(Kind::J1939),
        _ => Err("Expected UDS, KWP2000, OBD-II or J1939".into()),
    }
}
pub(crate) fn specs(kind: Kind) -> &'static [ServiceSpec] {
    match kind {
        Kind::Uds => uds::SERVICES,
        Kind::Kwp => kwp::SERVICES,
        Kind::Obd => obd::SERVICES,
        _ => unreachable!("expected diagnostic layer"),
    }
}

#[cfg(feature = "desktop")]
pub fn has_default_positive(kind: Kind) -> bool {
    kind != Kind::J1939 && specs(kind).iter().any(|service| service.positive.is_some())
}

pub fn editor_catalog(kind: Kind) -> Value {
    if kind == Kind::J1939 {
        return j1939::catalog(true);
    }
    Value::Array(
        specs(kind)
            .iter()
            .map(|s| {
                let fields = s.fields.iter().map(FieldSpec::describe).collect::<Vec<_>>();
                json!({"sid":format!("{:02X}",s.sid),"name":s.name,"fields":fields})
            })
            .collect(),
    )
}

pub fn catalog(kind: Kind) -> Value {
    if kind == Kind::J1939 {
        return j1939::catalog(false);
    }
    Value::Array(
        specs(kind)
            .iter()
            .map(|s| {
                let mut row = vec![json!(format!("{:02X}", s.sid)), json!(s.name)];
                row.extend(s.fields.iter().map(|f| Value::String(f.legacy())));
                Value::Array(row)
            })
            .collect(),
    )
}

fn descriptor(kind: Kind, sid: &str) -> Result<&'static ServiceSpec> {
    let id = u8::from_str_radix(sid, 16)
        .ok()
        .filter(|_| sid.len() == 2 && sid.bytes().all(|b| b.is_ascii_hexdigit()));
    specs(kind)
        .iter()
        .find(|s| Some(s.sid) == id)
        .ok_or_else(|| "Unknown service".into())
}

pub fn describe_services(args: &Value) -> Result<Value> {
    let kind = protocol(args)?;
    let Some(sid) = args["service"].as_str() else {
        return Ok(catalog(kind));
    };
    if kind == Kind::J1939 {
        let s = j1939::descriptor(sid)?;
        return Ok(json!({"service":j1939::id(s.pgn),"name":s.name,"fields":[]}));
    }
    let service = descriptor(kind, sid)?;
    let fields = service
        .fields
        .iter()
        .map(FieldSpec::describe)
        .collect::<Vec<_>>();
    let mut info =
        json!({"service":format!("{:02X}",service.sid),"name":service.name,"fields":fields});
    if kind == Kind::Obd {
        info["parameters"] = obd::parameters(service.sid);
    }
    Ok(info)
}

fn dispatch(kind: Kind, data: &[u8], reply: Option<&[u8]>) -> Result<bool> {
    match kind {
        Kind::Uds => uds::dispatch(data, reply),
        Kind::Kwp => kwp::dispatch(data, reply),
        Kind::Obd if data.first() == Some(&5) => obd::legacy_oxygen_test(data, reply),
        Kind::Obd => obd::dispatch(data, reply),
        _ => Err("Select a diagnostic layer".into()),
    }
}

pub fn encode(kind: Kind, sid: &str, fields: &Value) -> Result<Vec<u8>> {
    if kind == Kind::J1939 {
        if fields.as_array().is_none_or(|a| !a.is_empty()) {
            return Err("J1939 PGN requests take no fields".into());
        }
        return Ok(j1939::parse(sid)?.request().data.to_vec());
    }
    let service = descriptor(kind, sid)?;
    let values = fields
        .as_array()
        .ok_or("Expected an array of hex fields in catalog order")?;
    if values.len() != service.fields.len() {
        return Err(format!("Expected {} fields", service.fields.len()));
    }
    let mut data = vec![service.sid];
    let mut omitted = false;
    for (field, v) in service.fields.iter().zip(values) {
        let b = bytes(v.as_str().ok_or("Use hex strings")?)?;
        if field.optional() && b.is_empty() {
            omitted = true;
            continue;
        }
        if omitted
            || b.is_empty()
            || field.width_in(&data)?.is_some_and(|n| b.len() != n)
            || (matches!(field.rule, Rule::Dids) && !b.len().is_multiple_of(2))
        {
            return Err(format!("Invalid {} length", field.name));
        }
        if data.len() + b.len() > 4095 {
            return Err("Message too long".into());
        }
        data.extend(b);
    }
    // Service parsing also verifies the declared 3D size against the data record.
    dispatch(kind, &data, None)?;
    Ok(data)
}

pub fn request_fields(kind: Kind, data: &[u8]) -> Result<Value> {
    if kind == Kind::J1939 {
        let pg = j1939::requested(data)?;
        j1939::descriptor(&j1939::id(pg))?;
        return Ok(json!([]));
    }
    let service = specs(kind)
        .iter()
        .find(|s| Some(&s.sid) == data.first())
        .ok_or("Unknown service")?;
    let mut offset = 1;
    let mut fields = Vec::new();
    for field in service.fields {
        let n = if field.optional() && offset == data.len() {
            0
        } else {
            field
                .width_in(&data[..offset])?
                .unwrap_or(data.len() - offset)
        };
        fields.push(hex(data.get(offset..offset + n).ok_or("Short field")?));
        offset += n;
    }
    let fields = json!(fields);
    if offset != data.len() || encode(kind, &format!("{:02X}", service.sid), &fields)? != data {
        return Err("Cannot represent request as fields".into());
    }
    Ok(fields)
}

#[derive(Debug)]
pub struct Exchange {
    pub layer: String,
    kind: Kind,
    pub id: u64,
    pub data: Vec<u8>,
    pub typed: bool,
    pub periodic: bool,
    pub requested: Option<commkit_diag_sae_j1939::Pgn>,
    suppressed: bool,
    pending: bool,
    deadline: u64,
    limit: u64,
}
impl Exchange {
    pub fn new(layer: &Layer, id: u64, data: Vec<u8>, typed: bool, periodic: bool) -> Result<Self> {
        let mut exchange = Self::parse(layer.kind, data, typed)?;
        exchange.layer.clone_from(&layer.id);
        exchange.id = id;
        exchange.periodic = periodic;
        Ok(exchange)
    }
    fn parse(kind: Kind, data: Vec<u8>, typed: bool) -> Result<Self> {
        if data.is_empty() {
            return Err("Empty diagnostic request".into());
        }
        let requested = (kind == Kind::J1939)
            .then(|| j1939::requested(&data))
            .transpose()?;
        let validation = if requested.is_some() {
            Ok(false)
        } else {
            dispatch(kind, &data, None)
        };
        let suppressed = if typed {
            validation?
        } else {
            validation.unwrap_or(false)
        };
        Ok(Self {
            layer: String::new(),
            kind,
            id: 0,
            data,
            typed,
            periodic: false,
            suppressed,
            requested,
            pending: false,
            deadline: 0,
            limit: 0,
        })
    }
    #[cfg(feature = "desktop")]
    pub fn observed(kind: Kind, message: &Message, typed: bool) -> Result<Self> {
        if kind == Kind::J1939 && message.pgn() != Some(commkit_diag_sae_j1939::Pgn::REQUEST) {
            return Err("Expected a Request PG".into());
        }
        Self::parse(kind, message.data().to_vec(), typed)
    }
    #[cfg(feature = "desktop")]
    pub fn recognize(kind: Kind, message: &Message) -> Result<(Self, String)> {
        let exchange = Self::observed(kind, message, true)?;
        let name = if let Some(pg) = exchange.requested {
            j1939::descriptor(&j1939::id(pg))?.name.to_owned()
        } else {
            specs(kind)
                .iter()
                .find(|s| s.sid == exchange.data[0])
                .map_or("Legacy oxygen test", |s| s.name)
                .to_owned()
        };
        Ok((exchange, name))
    }
    #[cfg(feature = "desktop")]
    pub fn default_positive(&self) -> Option<Message> {
        if self.suppressed || self.requested.is_some() {
            return None;
        }
        let generate = specs(self.kind)
            .iter()
            .find(|s| s.sid == self.data[0])?
            .positive?;
        let reply = Message::Bytes(generate(&self.data)?);
        (self.classify(&reply, None) == Some("positive")).then_some(reply)
    }
    pub fn transmitted(&mut self, at: u64, cfg: &Layer) {
        self.limit = at + u64::from(cfg.timeout_ms) * 1000;
        self.deadline = self
            .limit
            .min(at + u64::from(cfg.no_response_timeout_ms) * 1000);
    }
    pub fn responding(&mut self, pg: commkit_diag_sae_j1939::Pgn) {
        if self.deadline != 0 && self.requested == Some(pg) {
            self.deadline = self.limit;
            self.pending = true;
        }
    }
    pub fn expired(&self, at: u64) -> Option<&'static str> {
        if self.deadline == 0 || at < self.deadline {
            return None;
        }
        Some(if self.pending {
            "timeout"
        } else if self.suppressed {
            "suppressed"
        } else {
            "no_response"
        })
    }
    // Ignore unrelated traffic. NRC 78 never moves the absolute deadline.
    pub fn accept(&mut self, message: &Message, local: Option<u8>) -> Option<&'static str> {
        if self.deadline == 0 {
            return None;
        }
        let status = self.classify(message, local);
        if status == Some("pending") {
            self.deadline = self.limit;
            self.pending = true;
        }
        status
    }
    // Identical matching for a live client and a captured request/reply pair.
    pub fn classify(&self, message: &Message, local: Option<u8>) -> Option<&'static str> {
        if let Some(pg) = self.requested {
            use commkit_diag_sae_j1939::diagnostic::{Ack, response};
            let Message::J1939(msg) = message else {
                return None;
            };
            let reply = msg.borrowed();
            return match response(pg, local?, reply) {
                Ok(Some(Ack::Positive)) => Some("positive"),
                Ok(Some(_)) => Some("negative"),
                Err(_) if reply.pgn == pg => Some("invalid"),
                _ => None,
            };
        }
        let reply = message.data();
        let sid = self.data[0];
        let escape = self.kind == Kind::Kwp && sid == 0x80;
        if reply.starts_with(&[0x7f, sid]) {
            let code = if self.kind == Kind::Kwp {
                use commkit_diag_iso_14230_3::services::x7F_NegativeResponse;
                let Ok(negative) = x7F_NegativeResponse::try_from(&reply[1..]) else {
                    return Some("invalid");
                };
                if escape && negative.manufacturer_service_id.as_ref() != self.data.get(1) {
                    return None;
                }
                negative.nrc.raw()
            } else if self.kind == Kind::Obd {
                use commkit_diag_sae_j1979::services::x7F_NegativeResponse;
                let Ok(negative) = x7F_NegativeResponse::try_from(&reply[1..]) else {
                    return Some("invalid");
                };
                negative.nrc.raw()
            } else {
                use commkit_diag_iso_14229_1::services::x7F_NegativeResponse;
                let Ok(negative) = x7F_NegativeResponse::try_from(&reply[1..]) else {
                    return Some("invalid");
                };
                negative.nrc.raw()
            };
            if code == 0x78 {
                return Some("pending");
            }
            return Some("negative");
        }
        if reply.first() != Some(&sid.wrapping_add(0x40))
            || (escape && reply.get(1) != self.data.get(1))
        {
            return None;
        }
        if self.typed || (self.kind == Kind::Obd && (1..=10).contains(&sid)) {
            match dispatch(self.kind, &self.data, Some(reply)) {
                Ok(false) => return None,
                Err(_) => return Some("invalid"),
                _ => {}
            }
        }
        Some("positive")
    }
    pub fn result(&self, status: &str, message: &Message) -> Value {
        let reply = message.data();
        if let Some(pg) = self.requested {
            let mut result = json!({"request":self.id,"status":status,"data":hex(reply),"periodic":false,"requested":j1939::id(pg)});
            if let Some(actual) = message.pgn() {
                result["pgn"] = json!(j1939::id(actual));
                result["decoded"] = j1939::analyze(actual, reply)
            }
            return result;
        }
        let mut result = json!({"request":self.id,"status":status,"data":hex(reply),"periodic":self.periodic,
            "sid":format!("{:02X}", self.data[0])});
        if self.kind == Kind::Obd && !reply.is_empty() {
            result["decoded"] = obd::analyze(reply);
        }
        if status == "negative"
            && let Some(code) = reply.last()
        {
            result["nrc"] = json!(format!("{code:02X}"));
        }
        result
    }
}
