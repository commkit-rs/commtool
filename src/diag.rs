//! Service descriptors, field validation and exchange timing shared by GUI and MCP.
use crate::{
    Result,
    config::{Kind, Layer, bytes, hex},
    kwp, obd, uds,
};
use serde_json::{Value, json};

macro_rules! services {
    ($($sid:literal => $ty:ty, $name:literal, [$($field:literal),*]);+ $(;)?) => {
        pub fn catalog() -> serde_json::Value {
            serde_json::json!([$([format!("{:02X}",$sid),$name,$($field),*]),+])
        }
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
        _ => Err("Expected UDS, KWP2000 or OBD-II".into()),
    }
}
pub fn catalog(kind: Kind) -> Value {
    match kind {
        Kind::Uds => uds::catalog(),
        Kind::Kwp => kwp::catalog(),
        Kind::Obd => obd::catalog(),
        _ => unreachable!("expected diagnostic layer"),
    }
}
fn descriptor<'a>(catalog: &'a Value, sid: &str) -> Result<&'a [Value]> {
    let sid = sid.to_ascii_uppercase();
    catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s[0] == sid)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| "Unknown service".into())
}
pub fn describe_services(args: &Value) -> Result<Value> {
    let kind = protocol(args)?;
    let catalog = catalog(kind);
    let Some(sid) = args["service"].as_str() else {
        return Ok(catalog);
    };
    let service = descriptor(&catalog, sid)?;
    let fields = service[2..]
        .iter()
        .map(|v| {
            let mut parts = v.as_str().unwrap().split(':');
            let label = parts.next().unwrap();
            let default = parts.next().unwrap_or_default();
            let rule = parts.next().unwrap_or_default();
            json!({"name":label,"default":default,"optional":rule.starts_with('?'),
            "width_bytes":rule.trim_start_matches('?').parse::<usize>().ok(),"did_list":rule=="d"})
        })
        .collect::<Vec<_>>();
    let mut info = json!({"service":service[0],"name":service[1],"fields":fields});
    if kind == Kind::Obd {
        info["parameters"] =
            obd::parameters(u8::from_str_radix(sid, 16).map_err(|_| "Invalid mode")?);
    }
    Ok(info)
}
fn dispatch(kind: Kind, data: &[u8], reply: Option<&[u8]>) -> Result<bool> {
    match kind {
        Kind::Uds => uds::dispatch(data, reply),
        Kind::Kwp => kwp::dispatch(data, reply),
        Kind::Obd => obd::dispatch(data, reply),
        _ => Err("Select a diagnostic layer".into()),
    }
}

pub fn encode(kind: Kind, sid: &str, fields: &Value) -> Result<Vec<u8>> {
    let catalog = catalog(kind);
    let defs = &descriptor(&catalog, sid)?[2..];
    let values = fields
        .as_array()
        .ok_or("Expected an array of hex fields in catalog order")?;
    if values.len() != defs.len() {
        return Err(format!("Expected {} fields", defs.len()));
    }
    let mut data = bytes(sid)?;
    let mut omitted = false;
    for (def, v) in defs.iter().zip(values) {
        let mut parts = def.as_str().unwrap().split(':');
        let name = parts.next().unwrap();
        let rule = parts.nth(1).unwrap_or("");
        let b = bytes(v.as_str().ok_or("Use hex strings")?)?;
        if rule == "?1" && b.is_empty() {
            omitted = true;
            continue;
        }
        if omitted
            || (rule != "?" && b.is_empty())
            || rule
                .trim_start_matches('?')
                .parse::<usize>()
                .is_ok_and(|len| b.len() != len)
            || (rule == "d" && !b.len().is_multiple_of(2))
        {
            return Err(format!("Invalid {name} length"));
        }
        data.extend(b)
    }
    if data.len() > 4095 {
        return Err("Message too long".into());
    }
    dispatch(kind, &data, None)?;
    Ok(data)
}

#[derive(Debug)]
pub struct Exchange {
    pub layer: String,
    kind: Kind,
    pub id: u64,
    pub data: Vec<u8>,
    pub typed: bool,
    pub periodic: bool,
    suppressed: bool,
    pending: bool,
    deadline: u64,
    limit: u64,
}
impl Exchange {
    pub fn new(layer: &Layer, id: u64, data: Vec<u8>, typed: bool, periodic: bool) -> Result<Self> {
        let kind = layer.kind;
        if data.is_empty() {
            return Err("Empty diagnostic request".into());
        }
        let validation = dispatch(kind, &data, None);
        let suppressed = if typed {
            validation?
        } else {
            validation.unwrap_or(false)
        };
        Ok(Self {
            layer: layer.id.clone(),
            kind,
            id,
            data,
            typed,
            periodic,
            suppressed,
            pending: false,
            deadline: 0,
            limit: 0,
        })
    }
    pub fn transmitted(&mut self, at: u64, cfg: &Layer) {
        self.limit = at + u64::from(cfg.timeout_ms) * 1000;
        self.deadline = self
            .limit
            .min(at + u64::from(cfg.no_response_timeout_ms) * 1000);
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
    pub fn accept(&mut self, reply: &[u8]) -> Option<&'static str> {
        if self.deadline == 0 {
            return None;
        }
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
                let [_, _, code] = reply else { return None };
                *code
            };
            if code == 0x78 {
                self.deadline = self.limit;
                self.pending = true;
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
    pub fn result(&self, status: &str, reply: &[u8]) -> Value {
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
