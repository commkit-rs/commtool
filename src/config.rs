use crate::Result;
use commkit_link_can::CanId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[serde(rename = "CAN")]
    Can,
    #[serde(rename = "UART")]
    Uart,
    #[serde(rename = "ISO-TP")]
    Iso,
    #[serde(rename = "J1939-TP")]
    J1939Tp,
    J1939,
    #[serde(rename = "COBS")]
    Cobs,
    Terminal,
    #[serde(rename = "UDS")]
    Uds,
    #[serde(rename = "KWP2000")]
    Kwp,
    #[serde(rename = "OBD-II")]
    Obd,
}
impl Kind {
    pub fn diagnostics(self) -> &'static [Self] {
        match self {
            Self::Iso | Self::Cobs => &[Self::Uds, Self::Obd, Self::Kwp],
            Self::J1939Tp => &[Self::J1939],
            _ => &[],
        }
    }
    pub fn diagnostic(self) -> bool {
        matches!(self, Self::Uds | Self::Kwp | Self::Obd | Self::J1939)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Layer {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub parent: String,
    pub passive: bool,
    pub device: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub interface: String,
    pub rate: u32,
    pub fd: bool,
    pub data_rate: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub broadcast: bool,
    pub tx: String,
    pub rx: String,
    pub filters: Option<Vec<Filter>>,
    pub no_response_timeout_ms: u32,
    pub timeout_ms: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub interval: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<crate::terminal::Settings>,
}
impl Layer {
    pub fn tester_present(&self) -> &str {
        self.message
            .as_deref()
            .unwrap_or(if self.kind == Kind::Uds {
                "3E 00"
            } else {
                "3E"
            })
    }
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: Kind::Can,
            parent: String::new(),
            passive: false,
            device: String::new(),
            interface: String::new(),
            rate: 500000,
            fd: false,
            data_rate: 2000000,
            filters: None,
            broadcast: false,
            tx: "7E0".into(),
            rx: "7E8".into(),
            no_response_timeout_ms: 150,
            timeout_ms: 5500,
            message: None,
            interval: 2000,
            terminal: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub id: String,
    pub mask: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Logger {
    pub id: String,
    pub name: String,
    pub sources: Vec<String>,
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Time,
    Dir,
    Layer,
    Id,
    Service,
    Pid,
    Value,
    Bytes,
    Hex,
    Ascii,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub version: u32,
    pub name: String,
    pub nodes: Vec<Layer>,
    pub logs: Vec<Logger>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub device_names: BTreeMap<String, String>,
    #[serde(default)]
    pub clock: String,
    // View-only settings stay outside Layer so changing them leaves active links alone.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, Vec<Column>>,
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            version: 1,
            name: "Untitled".into(),
            nodes: vec![],
            logs: vec![],
            device_names: BTreeMap::new(),
            clock: "full".into(),
            columns: BTreeMap::new(),
        }
    }
}
impl Workspace {
    pub fn get(&self, id: &str) -> Result<&Layer> {
        self.nodes
            .iter()
            .find(|l| l.id == id)
            .ok_or_else(|| format!("Unknown layer: {id}"))
    }
    pub fn children<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Layer> {
        self.nodes.iter().filter(move |n| n.parent == id)
    }
    pub fn root<'a>(&'a self, id: &str) -> Result<&'a Layer> {
        let mut layer = self.get(id)?;
        while !layer.parent.is_empty() {
            layer = self.get(&layer.parent)?;
        }
        Ok(layer)
    }
    pub fn active(&self, id: &str) -> Result<()> {
        let mut layer = self.get(id)?;
        loop {
            if layer.passive {
                return Err(format!("{} is passive", layer.name));
            }
            if layer.parent.is_empty() {
                return Ok(());
            }
            layer = self.get(&layer.parent)?;
        }
    }
    fn can_parent(&self, transport: &Layer) -> Result<&Layer> {
        let bus = self.get(&transport.parent)?;
        if bus.kind != Kind::Can {
            return Err(format!("{} requires a CAN interface", transport.name));
        }
        // FD on the interface permits both formats. Each transport selects its own.
        if transport.fd && !bus.fd {
            return Err(format!(
                "{} requires CAN FD. Select Classic CAN or enable FD on {}.",
                transport.name, bus.name
            ));
        }
        Ok(bus)
    }
    pub fn validate(&self) -> Result<()> {
        use Kind::*;
        if self.version != 1
            || self.nodes.len() > 256
            || self.logs.len() > 64
            || self.name.trim().is_empty()
            || self.name.len() > 180
        {
            return Err("Invalid configuration version, name or size".into());
        }
        let mut ids = HashSet::new();
        for (id, name) in self
            .nodes
            .iter()
            .map(|n| (&n.id, &n.name))
            .chain(self.logs.iter().map(|l| (&l.id, &l.name)))
        {
            if id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || !ids.insert(id)
                || name.trim().is_empty()
                || name.len() > 100
            {
                return Err("Each layer and log needs a unique ID and a name".into());
            }
        }
        for (id, columns) in &self.columns {
            let mixed = id == "#all" || self.logs.iter().any(|l| l.id == *id);
            let kind = if mixed {
                None
            } else {
                Some(self.get(id)?.kind)
            };
            let mut seen = HashSet::new();
            if columns.is_empty()
                || columns.iter().any(|c| {
                    !seen.insert(c)
                        || match c {
                            Column::Layer => !mixed,
                            Column::Id => {
                                !mixed
                                    && !matches!(
                                        kind,
                                        Some(Can | Uds | Kwp | Obd | J1939 | J1939Tp)
                                    )
                            }
                            Column::Pid | Column::Value => kind != Some(Obd),
                            Column::Service => {
                                kind != Some(J1939Tp) && !kind.is_some_and(Kind::diagnostic)
                            }
                            _ => false,
                        }
                })
            {
                return Err(format!("Invalid column selection for {id}"));
            }
        }
        let mut interfaces = HashSet::new();
        let mut devices = BTreeMap::new();
        let mut routes = HashSet::new();
        let mut j1939 = HashSet::new();
        for l in &self.nodes {
            if l.broadcast && l.kind != J1939Tp {
                return Err("Broadcast mode requires J1939-TP".into());
            }
            if l.terminal.is_some() && l.kind != Terminal {
                return Err("Only a terminal accepts terminal settings".into());
            }
            if !matches!(l.kind, Can | Uart) && (!l.interface.is_empty() || !l.device.is_empty()) {
                return Err("Only an interface can reference hardware".into());
            }
            match l.kind {
                Can | Uart => {
                    if !l.parent.is_empty()
                        || l.device.is_empty()
                        || l.rate == 0
                        || !interfaces.insert((&l.device, &l.interface))
                    {
                        return Err(
                            "Each device interface needs a unique address and positive bit rate"
                                .into(),
                        );
                    }
                    if devices
                        .insert(l.device.to_ascii_lowercase(), &l.device)
                        .is_some_and(|id| id != &l.device)
                    {
                        return Err("Inconsistent device ID casing".into());
                    }
                    let (provider, addr) =
                        l.device.split_once(':').ok_or("Missing device provider")?;
                    if addr.is_empty()
                        || !matches!(
                            (provider, l.kind),
                            ("uart", Uart)
                                | (
                                    "socketcan" | "peak-macos" | "peak-can" | "j2534" | "log",
                                    Can
                                )
                        )
                    {
                        return Err("Incompatible interface provider".into());
                    }
                    let valid = match provider {
                        "log" => l.passive && l.interface.is_empty(),
                        "j2534" => matches!(l.interface.as_str(), "" | "3/11"),
                        "peak-can" if addr.starts_with("guid:") => l
                            .interface
                            .strip_prefix("can")
                            .and_then(|v| v.parse::<u8>().ok())
                            .is_some_and(|v| l.interface == format!("can{v}")),
                        _ => l.interface.is_empty(),
                    };
                    if !valid {
                        return Err(format!("Invalid interface on {}", l.device));
                    }
                    if provider == "j2534" && (l.fd || l.passive) {
                        return Err("J2534 supports Classic CAN without hardware listen-only. Set individual transports to passive for monitoring.".into());
                    }
                    if l.fd && (l.kind != Can || l.data_rate < l.rate) {
                        return Err("Invalid CAN FD data rate".into());
                    }
                }
                J1939Tp => {
                    let bus = self.can_parent(l)?;
                    let (local, peer) = crate::j1939::addresses(l)?;
                    if !bus.passive && !l.passive && !j1939.insert((&l.parent, local, peer, l.fd)) {
                        return Err("Duplicate active J1939 address pair".into());
                    }
                }
                Iso => {
                    let bus = self.can_parent(l)?;
                    let (tx, rx) = (can_id(&l.tx)?, can_id(&l.rx)?);
                    if tx == rx {
                        return Err("TX and RX IDs must differ".into());
                    }
                    if !bus.passive
                        && !l.passive
                        && !routes.insert((&l.parent, rx.raw(), rx.is_extended(), l.fd))
                    {
                        return Err(
                            "Only one active ISO-TP receiver per RX ID and frame format".into()
                        );
                    }
                }
                Cobs | Terminal => {
                    if self.get(&l.parent)?.kind != Uart
                        || self
                            .children(&l.parent)
                            .filter(|c| c.kind == l.kind)
                            .count()
                            > 1
                    {
                        return Err("A UART can have one terminal and one COBS decoder".into());
                    }
                    if l.kind == Terminal {
                        l.terminal.unwrap_or_default().validate()?;
                    }
                }
                Uds | Kwp | Obd | J1939 => {
                    let parent = self.get(&l.parent)?.kind;
                    if !parent.diagnostics().contains(&l.kind) {
                        return Err("Incompatible diagnostic protocol and transport".into());
                    }
                    if [l.no_response_timeout_ms, l.timeout_ms]
                        .iter()
                        .any(|v| !(1..=3600000).contains(v))
                    {
                        return Err("Check diagnostic timeouts".into());
                    }
                    if matches!(l.kind, Uds | Kwp)
                        && (!(1..=3600000).contains(&l.interval)
                            || bytes(l.tester_present())?.is_empty())
                    {
                        return Err("Check tester present interval and bytes".into());
                    }
                }
            }
        }
        for (id, name) in &self.device_names {
            if devices.get(&id.to_ascii_lowercase()) != Some(&id)
                || name.trim().is_empty()
                || name.len() > 160
            {
                return Err("Invalid device name or unknown device".into());
            }
        }
        for l in &self.logs {
            if l.sources.is_empty() || l.sources.iter().any(|id| self.get(id).is_err()) {
                return Err("Select existing logger sources".into());
            }
        }
        Ok(())
    }
}

pub fn hex_digits(s: &str) -> &str {
    s.strip_prefix("0X").unwrap_or_else(|| s.trim_prefix("0x"))
}

pub fn can_id(s: &str) -> Result<CanId> {
    let s = hex_digits(s.trim());
    let raw = u32::from_str_radix(s, 16).map_err(|_| "Use a hexadecimal CAN ID")?;
    if s.len() > 8 || !s.bytes().all(|c| c.is_ascii_hexdigit()) || raw > 0x1fff_ffff {
        return Err("Invalid CAN ID".into());
    }
    Ok(if s.len() > 3 || raw > 0x7ff {
        CanId::Extended(raw)
    } else {
        CanId::Standard(raw as u16)
    })
}
pub fn id_text(id: CanId) -> String {
    if id.is_extended() {
        format!("{:08X}", id.raw())
    } else {
        format!("{:03X}", id.raw())
    }
}
pub fn bytes(s: &str) -> Result<Vec<u8>> {
    bytes_with_limit(s, 4095)
}

pub fn bytes_with_limit(s: &str, limit: usize) -> Result<Vec<u8>> {
    let h: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if !h.bytes().all(|c| c.is_ascii_hexdigit())
        || !h.len().is_multiple_of(2)
        || h.len() / 2 > limit
    {
        return Err(format!("Enter up to {limit} complete hexadecimal bytes"));
    }
    (0..h.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&h[i..i + 2], 16).map_err(|_| "Invalid hexadecimal data".to_owned())
        })
        .collect()
}
pub fn hex(b: &[u8]) -> String {
    const H: &[u8] = b"0123456789ABCDEF";
    let mut s = String::with_capacity(b.len() * 3);
    for &v in b {
        if !s.is_empty() {
            s.push(' ')
        }
        s.push(H[(v >> 4) as usize] as char);
        s.push(H[(v & 15) as usize] as char)
    }
    s
}
