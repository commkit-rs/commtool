//! File formats translate CAN captures, independently of hardware and the GUI.
use crate::{
    Result,
    config::{Kind, Workspace, bytes, can_id},
    trace::{BufferLimits, Capture, Event},
};
use commkit_link_can::{CanFrame, CanId};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, Read, Write},
};

mod savvy;
mod trc;
mod wireshark;

#[derive(serde::Serialize)]
pub enum DataType {
    CanFrame,
}

pub trait ImportExportProvider: Sync {
    fn name(&self) -> &'static str;
    fn supported_extensions(&self) -> &'static [&'static str];
    fn supported_types(&self) -> &'static [DataType];
    fn try_from_file(&self, input: &mut dyn BufRead, limits: BufferLimits) -> Result<Import>;
    fn try_to_file(&self, output: &mut dyn Write, source: &Export<'_>) -> Result<(usize, usize)>;
}

pub static PROVIDERS: &[&dyn ImportExportProvider] = &[
    &savvy::SavvyCan,
    &trc::Peak,
    &wireshark::Wireshark::PcapNg,
    &wireshark::Wireshark::Pcap,
];

pub fn catalog() -> Value {
    Value::Array(PROVIDERS.iter().map(|p| json!({
        "name":p.name(),"extensions":p.supported_extensions(),"types":p.supported_types()
    })).collect())
}
pub fn provider(extension: &str) -> Result<&'static dyn ImportExportProvider> {
    PROVIDERS
        .iter()
        .copied()
        .find(|p| {
            p.supported_extensions()
                .iter()
                .any(|v| v.eq_ignore_ascii_case(extension))
        })
        .ok_or_else(|| format!("Unsupported capture extension .{extension}"))
}

pub struct Frame {
    pub time: u64,
    pub bus: u32,
    pub dir: &'static str,
    pub frame: CanFrame,
}

pub struct Import {
    pub limits: BufferLimits,
    pub frames: Vec<Frame>,
    pub skipped: usize,
    pub first_issue: Option<String>,
}
impl Import {
    fn new(limits: BufferLimits) -> Self {
        Self {
            limits,
            frames: Vec::new(),
            skipped: 0,
            first_issue: None,
        }
    }
    fn add(&mut self, row: Frame) -> Result<()> {
        let count = self.frames.len() + 1;
        if !self.limits.fits(count, count * size_of::<Event>()) {
            return Err(self.limits.too_small());
        }
        self.frames.push(row);
        Ok(())
    }
    pub fn finish(&mut self) -> Result<()> {
        if self.frames.is_empty() {
            return Err("No supported CAN frames in file".into());
        }
        if self.frames.iter().any(|row| row.time >= (1 << 53)) {
            return Err("Timestamp exceeds the supported range".into());
        }
        self.frames.sort_by_key(|r| r.time);
        Ok(())
    }
}

pub struct Export<'a> {
    buses: HashMap<&'a str, usize>,
    pub rows: Vec<&'a Event>,
}
impl<'a> Export<'a> {
    pub fn new(ws: &'a Workspace, capture: &'a Capture) -> Self {
        let mut buses: HashMap<_, _> = ws
            .nodes
            .iter()
            .filter(|n| n.kind == Kind::Can)
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let mut rows: Vec<_> = capture.iter().filter(|e| !e.can.is_empty()).collect();
        for row in &rows {
            let next = buses.len();
            buses.entry(row.id.as_str()).or_insert(next);
        }
        rows.sort_by_key(|e| e.time);
        Self { buses, rows }
    }
    fn bus(&self, e: &Event) -> usize {
        self.buses[e.id.as_str()]
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn direction(s: &str) -> Result<&'static str> {
    if s.eq_ignore_ascii_case("tx") {
        Ok("TX")
    } else if s.eq_ignore_ascii_case("rx") {
        Ok("RX")
    } else {
        Err("Expected Tx or Rx".into())
    }
}
fn id(s: &str, extended: bool) -> Result<CanId> {
    let n = u32::from_str_radix(crate::config::hex_digits(s), 16).map_err(|_| "Invalid CAN ID")?;
    match (extended, n) {
        (false, 0..=0x7ff) => Ok(CanId::Standard(n as u16)),
        (true, 0..=0x1fff_ffff) => Ok(CanId::Extended(n)),
        _ => Err("CAN ID out of range".into()),
    }
}
fn payload<'a>(mut fields: impl Iterator<Item = &'a str>, len: usize) -> Result<Vec<u8>> {
    if len > 64 {
        return Err("CAN payload exceeds 64 bytes".into());
    }
    (0..len)
        .map(|index| {
            let byte = fields
                .next()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("Missing data byte {} of {len}", index + 1))?;
            u8::from_str_radix(byte, 16).map_err(|_| format!("Invalid data byte {byte}"))
        })
        .collect()
}
fn lines(input: &mut dyn BufRead, mut parse: impl FnMut(usize, &str) -> Result<()>) -> Result<()> {
    let mut line = Vec::new();
    for number in 1usize.. {
        line.clear();
        if (&mut *input)
            .take(65536)
            .read_until(b'\n', &mut line)
            .map_err(err)?
            == 0
        {
            break;
        }
        if line.len() >= 65536 {
            return Err(format!("Line {number} exceeds 64 KiB"));
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_start_matches('\u{feff}').trim();
        if !text.is_empty() {
            parse(number, text).map_err(|e| format!("Line {number}: {e}"))?;
        }
    }
    Ok(())
}

pub fn to_frame(row: &Event) -> Result<CanFrame> {
    CanFrame::new(
        can_id(&row.can)?,
        row.fd,
        row.brs,
        row.rtr,
        &bytes(&row.data)?,
    )
    .map_err(|e| format!("Invalid CAN frame: {e:?}"))
}
