//! Read-only desktop projection. Keep sequence numbers, never a second capture.
use crate::{
    Result,
    config::{Kind, Workspace, can_id},
    engine::{Client, Engine},
    j1939,
    trace::{Capture, Event},
};
use commkit_diag_sae_j1939::Header;
use commkit_link_can::CanId;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Field {
    Id,
    Pgn,
    Sa,
    Da,
    Prio,
    Sid,
    Mode,
    Service,
    Nrc,
    Dir,
    Layer,
    Format,
    Fd,
    Brs,
    Rtr,
    Len,
    Time,
    Seq,
    Byte,
}

// A CAN ID is just an arbitration ID on a CAN layer. Protocol metadata
// comes from the selected message layer, never from guessing the bus type.
struct Log<'a> {
    capture: &'a Capture,
    first: u64,
    kinds: &'a HashMap<String, Kind>,
}
impl<'a> Log<'a> {
    fn get(&self, seq: u64) -> Option<&'a Event> {
        self.capture.get(seq.checked_sub(self.first)? as usize)
    }
    fn order(&self, seq: u64) -> (u64, u64) {
        (self.get(seq).unwrap().time, seq)
    }
    fn value(&self, e: &'a Event, field: Field) -> Option<Cow<'a, str>> {
        use Cow::{Borrowed, Owned};
        let hex = |n: u8| Owned(format!("{n:02X}"));
        let yes = |v| Borrowed(if v { "TRUE" } else { "FALSE" });
        Some(match field {
            Field::Dir => Borrowed(&e.dir),
            Field::Layer => Borrowed(&e.id),
            Field::Id if !e.can.is_empty() => Borrowed(&e.can),
            Field::Format if !e.can.is_empty() => {
                Borrowed(if e.can.len() == 8 { "EXT" } else { "STD" })
            }
            Field::Fd if !e.can.is_empty() => yes(e.fd),
            Field::Brs if !e.can.is_empty() => yes(e.brs),
            Field::Rtr if !e.can.is_empty() => yes(e.rtr),
            Field::Pgn => Owned(j1939::id(e.pgn?)),
            Field::Sa | Field::Da | Field::Prio if e.pgn.is_some() => {
                // The opening frame carries the addresses even for segmented PGs.
                let f = self.get(*e.frames.first()?)?;
                let (src, dst, priority) = match can_id(&f.can).ok()? {
                    CanId::Standard(n) if f.fd && n <= 253 => (n as u8, 255, None),
                    id => {
                        let h = Header::from_id(id).ok()?;
                        (h.source, h.destination, Some(h.priority))
                    }
                };
                match field {
                    Field::Sa => hex(src),
                    Field::Da => hex(dst),
                    _ => Owned(priority?.to_string()),
                }
            }
            Field::Sid | Field::Service | Field::Mode | Field::Nrc => {
                let kind = *self.kinds.get(&e.id)?;
                if field == Field::Mode && kind != Kind::Obd
                    || !matches!(kind, Kind::Uds | Kind::Kwp | Kind::Obd)
                    || !matches!(e.dir.as_str(), "TX" | "RX")
                {
                    return None;
                }
                let first = e.data.get(..2)?;
                match field {
                    Field::Sid => Borrowed(first),
                    Field::Nrc if first == "7F" => {
                        let i = if kind == Kind::Kwp && e.data.get(3..5) == Some("80") {
                            9
                        } else {
                            6
                        };
                        Borrowed(e.data.get(i..i + 2)?)
                    }
                    Field::Service | Field::Mode if first == "7F" => Borrowed(e.data.get(3..5)?),
                    Field::Service | Field::Mode => {
                        let sid = u8::from_str_radix(first, 16).ok()?;
                        if sid & 0x40 != 0 {
                            hex(sid - 0x40)
                        } else {
                            Borrowed(first)
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Text {
        field: Field,
        values: HashSet<String>,
        patterns: Vec<String>,
    },
    Range {
        field: Field,
        index: Option<usize>,
        lo: u64,
        hi: u64,
    },
    Data(String),
}
impl Expr {
    fn uses_frames(&self) -> bool {
        match self {
            Self::And(v) | Self::Or(v) => v.iter().any(Self::uses_frames),
            Self::Not(x) => x.uses_frames(),
            Self::Text {
                field: Field::Sa | Field::Da | Field::Prio,
                ..
            } => true,
            _ => false,
        }
    }
    fn matches(&self, log: &Log<'_>, e: &Event) -> bool {
        match self {
            Self::And(v) => v.iter().all(|x| x.matches(log, e)),
            Self::Or(v) => v.iter().any(|x| x.matches(log, e)),
            Self::Not(x) => !x.matches(log, e),
            Self::Text {
                field,
                values,
                patterns,
            } => {
                let Some(s) = log.value(e, *field) else {
                    return false;
                };
                if values.contains(s.as_ref())
                    || patterns.iter().any(|p| glob(p.as_bytes(), s.as_bytes()))
                {
                    return true;
                }
                if *field == Field::Pgn
                    && let Some(g) = e.pgn.and_then(|pg| pg.group())
                {
                    return values.contains(g.acronym)
                        || (!g.acronym.is_empty()
                            && values.contains(&g.acronym.to_ascii_uppercase()))
                        || patterns
                            .iter()
                            .any(|p| glob(p.as_bytes(), g.acronym.as_bytes()));
                }
                false
            }
            Self::Range {
                field,
                index,
                lo,
                hi,
            } => {
                let n = match field {
                    Field::Time => e.time,
                    Field::Seq => e.seq,
                    Field::Len => ((e.data.len() + 1) / 3) as u64,
                    Field::Byte => {
                        let Some(i) = index.and_then(|v| v.checked_mul(3)) else {
                            return false;
                        };
                        let Some(v) = e
                            .data
                            .get(i..)
                            .and_then(|s| s.get(..2))
                            .and_then(|s| u64::from_str_radix(s, 16).ok())
                        else {
                            return false;
                        };
                        v
                    }
                    _ => return false,
                };
                (*lo..=*hi).contains(&n)
            }
            Self::Data(pattern) => {
                let p = pattern.as_bytes();
                !p.is_empty()
                    && e.data.as_bytes().windows(p.len()).step_by(3).any(|w| {
                        w.iter()
                            .zip(p)
                            .all(|(a, b)| *b == b'?' || a.eq_ignore_ascii_case(b))
                    })
            }
        }
    }
}

// Wildcards match one character (?) or a run (*). Never interpret a regex.
fn glob(pattern: &[u8], s: &[u8]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        match pattern.get(i) {
            Some(b'*') => {
                i += 1;
                star = Some((i, j));
            }
            Some(b) if *b == b'?' || b.eq_ignore_ascii_case(&s[j]) => {
                i += 1;
                j += 1;
            }
            _ => {
                if let Some((after, start)) = star {
                    i = after;
                    j = start + 1;
                    star = Some((after, j))
                } else {
                    return false;
                }
            }
        }
    }
    pattern[i..].iter().all(|b| *b == b'*')
}

#[derive(Default)]
struct Index {
    layers: Vec<String>,
    first: u64,
    through: u64,
    backfilled: bool,
    scope: VecDeque<u64>,
    filtered: VecDeque<u64>,
    query: Value,
    expr: Option<Expr>,
    near: u64,
    neighbors: Vec<u64>,
    counting: Option<Field>,
    counted: usize,
    counts: HashMap<String, usize>,
}
impl Index {
    fn refresh(&mut self, log: &Log<'_>, latest: u64, query: &Value, near: u64) -> Result<()> {
        let changed = self.query != *query || self.near != near;
        if changed {
            self.expr = serde_json::from_value(query.clone()).map_err(|e| e.to_string())?;
            self.query = query.clone();
            self.near = near;
        }
        if !changed && latest == self.through && self.first == log.first {
            return Ok(());
        }
        let expired = self.first != log.first;
        if expired {
            for list in [&mut self.scope, &mut self.filtered] {
                if self.backfilled {
                    list.retain(|&s| s >= log.first)
                } else {
                    while list.front().is_some_and(|s| *s < log.first) {
                        list.pop_front();
                    }
                }
            }
        }
        let start = self.scope.len();
        let mut sort = false;
        for seq in (self.through + 1).max(log.first)..=latest {
            let row = log.get(seq).unwrap();
            if !self.layers.is_empty() && self.layers.binary_search(&row.id).is_err() {
                continue;
            }
            if self
                .scope
                .back()
                .is_some_and(|&s| log.order(s).0 > row.time)
            {
                sort = true
            }
            self.scope.push_back(seq);
        }
        if expired || sort {
            self.counted = 0;
        }
        if sort {
            self.backfilled = true;
            self.scope
                .make_contiguous()
                .sort_by_cached_key(|&s| log.order(s));
        }
        // The ordinary live path only evaluates new arrivals. A new query or
        // historical insertion needs a fresh pass over the selected layers.
        if let Some(expr) = &self.expr {
            let rebuild = changed || sort || expired && (near != 0 || expr.uses_frames());
            if rebuild {
                self.filtered.clear();
                self.neighbors.clear()
            }
            let around = if near != 0 && log.get(near).is_some() {
                let i = self.rank(log, &self.scope, near);
                i.saturating_sub(3)..i + 4
            } else {
                0..0
            };
            for i in (if rebuild { 0 } else { start })..self.scope.len() {
                let seq = self.scope[i];
                if expr.matches(log, log.get(seq).unwrap()) {
                    self.filtered.push_back(seq)
                } else if around.contains(&i) {
                    self.filtered.push_back(seq);
                    self.neighbors.push(seq)
                }
            }
        } else {
            self.filtered.clear();
            self.neighbors.clear();
        }
        self.first = log.first;
        self.through = latest;
        Ok(())
    }
    // The picker is independent of the expression. Reuse counts across edits
    // and add only arrivals since the last refresh of this field.
    fn counts(&mut self, log: &Log<'_>, field: Field) -> &HashMap<String, usize> {
        if self.counting != Some(field) || self.counted == 0 {
            self.counting = Some(field);
            self.counted = 0;
            self.counts.clear();
        }
        for &seq in self.scope.range(self.counted..) {
            if let Some(key) = log.value(log.get(seq).unwrap(), field) {
                if let Some(n) = self.counts.get_mut(key.as_ref()) {
                    *n += 1;
                } else {
                    self.counts.insert(key.into_owned(), 1);
                }
            }
        }
        self.counted = self.scope.len();
        &self.counts
    }
    fn rank(&self, log: &Log<'_>, rows: &VecDeque<u64>, seq: u64) -> usize {
        if log.get(seq).is_none() {
            return 0;
        }
        let key = log.order(seq);
        rows.partition_point(|&s| log.order(s) < key)
    }
}

#[derive(Default)]
pub(super) struct LogView {
    revision: Option<u64>,
    ws: Workspace,
    kinds: HashMap<String, Kind>,
    index: Index,
}

impl LogView {
    pub(super) fn call(&mut self, client: &Client, method: &str, args: &Value) -> Result<Value> {
        let revision = args["revision"].as_u64();
        let sync = method == "view_sync";
        let (mut state, capture, ws) = client.view_snapshot(revision, self.revision, sync)?;
        let latest = state["latest"].as_u64().unwrap();
        let first = latest + 1 - capture.len() as u64;
        let mut layers: Vec<String> =
            serde_json::from_value(args["layers"].clone()).map_err(|e| e.to_string())?;
        layers.sort_unstable();
        if ws.is_some() || layers != self.index.layers || latest < self.index.through {
            self.index = Index {
                layers,
                ..Index::default()
            };
        }
        if let Some(ws) = ws {
            self.revision = state["revision"].as_u64();
            self.kinds = ws.nodes.iter().map(|n| (n.id.clone(), n.kind)).collect();
            self.ws = ws;
        }
        if self.revision != revision {
            if sync {
                return Ok(state);
            }
            return Err("Workspace changed, refresh the view".into());
        }
        let log = Log {
            capture: &capture,
            first,
            kinds: &self.kinds,
        };
        let index = &mut self.index;
        index.refresh(
            &log,
            latest,
            &args["filter"],
            args["near"].as_u64().unwrap_or(0),
        )?;
        if method == "view_values" {
            // Counts always use the whole selected log, including hidden rows.
            let field: Field =
                serde_json::from_value(args["field"].clone()).map_err(|e| e.to_string())?;
            return Ok(
                json!({"counts":index.counts(&log,field),"latest":latest,"lost":capture.lost}),
            );
        }
        let rows = if index.expr.is_some() {
            &index.filtered
        } else {
            &index.scope
        };
        let total = rows.len();
        let before = index.rank(&log, rows, args["anchor"].as_u64().unwrap_or(0));
        let mut summary = json!({"total":total,"before":before,"unfiltered":index.scope.len(),
            "last":rows.back().copied().unwrap_or(0),"nearby":index.neighbors.len()});
        if sync {
            state["view"] = summary;
            return Ok(state);
        }
        let limit = (args["limit"].as_u64().unwrap_or(128) as usize)
            .clamp(1, 256)
            .min(total);
        let start = if args["anchor"].as_u64().is_some() {
            before.saturating_sub(40)
        } else {
            args["start"].as_u64().map_or(total, |n| n as usize)
        }
        .min(total - limit);
        let events: Vec<_> = rows
            .range(start..start + limit)
            .map(|&s| log.get(s).unwrap())
            .collect();
        summary["revision"] = state["revision"].take();
        summary["events"] = json!(events);
        summary["start"] = json!(start);
        summary["latest"] = json!(latest);
        summary["lost"] = json!(capture.lost);
        summary["neighbors"] = json!(index.neighbors);
        Ok(Engine::analyze_rows(&self.ws, summary))
    }
}
