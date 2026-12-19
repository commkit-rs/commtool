use crate::{
    channel::Message,
    config::{hex, id_text},
    io::Packet,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, VecDeque},
    sync::Arc,
    time::Instant,
};

const BLOCK: usize = 512;
const MIB: usize = 1024 * 1024;
#[derive(Copy, Clone, Serialize, Deserialize)]
pub struct BufferLimits {
    pub rows: usize,
    pub mib: usize,
}
impl Default for BufferLimits {
    fn default() -> Self {
        Self {
            rows: 1_000_000,
            mib: 256,
        }
    }
}
impl BufferLimits {
    pub fn fits(self, rows: usize, bytes: usize) -> bool {
        rows <= self.rows && bytes <= self.mib * MIB
    }
    pub fn too_small(self) -> String {
        format!(
            "Buffer not large enough. The capture exceeds the limit of {} rows or {} MiB. Increase the master buffer in Settings.",
            self.rows, self.mib
        )
    }
    #[cfg(feature = "desktop")]
    pub fn validate(self) -> crate::Result<Self> {
        let max_mib = if usize::BITS == 32 { 1024 } else { 16384 };
        if !(1024..=10_000_000).contains(&self.rows) || !(1..=max_mib).contains(&self.mib) {
            return Err(format!("Choose 1,024–10,000,000 rows and 1–{max_mib} MiB."));
        }
        Ok(self)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub time: u64,
    pub id: String,
    pub dir: String,
    pub data: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::j1939::optional_pgn"
    )]
    pub pgn: Option<commkit_diag_sae_j1939::Pgn>,
    pub can: String,
    pub frames: Vec<u64>,
    pub note: String,
    pub request: Option<u64>,
    pub fd: bool,
    pub brs: bool,
    pub rtr: bool,
}
impl Event {
    pub const OBSERVED_REQUEST: &'static str = "Observed request";
    pub const SERVED_RESPONSE: &'static str = "Served response";

    #[cfg(feature = "desktop")]
    pub fn is_request(&self) -> bool {
        self.note == Self::OBSERVED_REQUEST
            || (self.dir == "TX" && self.note != Self::SERVED_RESPONSE)
    }
    fn cost(&self) -> usize {
        size_of::<Self>()
            + self.id.len()
            + self.data.len()
            + self.dir.len()
            + self.can.len()
            + self.note.len()
            + self.frames.len() * 8
            + size_of::<u64>()
    }
}

// A save shares completed blocks. Only the live tail can require copy-on-write.
#[derive(Clone, Default)]
pub struct Capture {
    blocks: VecDeque<Arc<Vec<Event>>>,
    pub lost: u64,
}
impl Capture {
    pub fn len(&self) -> usize {
        self.blocks
            .back()
            .map_or(0, |tail| (self.blocks.len() - 1) * BLOCK + tail.len())
    }
    pub(crate) fn get(&self, i: usize) -> Option<&Event> {
        self.blocks.get(i / BLOCK)?.get(i % BLOCK)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Event> {
        self.blocks.iter().flat_map(|b| b.iter())
    }
}

// Historical inserts keep their append-only sequence numbers for cursors and frame
// references. Only the currently displayed view needs an extra time-sorted index.
#[derive(Default)]
struct Timeline {
    layers: Vec<String>,
    through: u64,
    first: u64,
    rows: Vec<u64>,
}

pub struct Trace {
    pub limits: BufferLimits,
    timeline: Option<RefCell<Timeline>>,
    playback: Option<(u64, u64)>,
    origin: Instant,
    epoch: u64,
    seq: u64,
    cost: usize,
    pub capture: Capture,
    index: HashMap<String, VecDeque<u64>>,
}
impl Trace {
    pub fn new() -> Self {
        Self::with_limits(BufferLimits::default())
    }
    pub fn with_limits(limits: BufferLimits) -> Self {
        let now =
            time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        let epoch =
            (u64::from(now.hour()) * 3600 + u64::from(now.minute()) * 60 + u64::from(now.second()))
                * 1000000
                + u64::from(now.microsecond());
        Self {
            limits,
            timeline: None,
            playback: None,
            origin: Instant::now(),
            epoch,
            seq: 0,
            cost: 0,
            capture: Capture::default(),
            index: HashMap::new(),
        }
    }
    pub fn now(&self) -> u64 {
        self.playback
            .map_or_else(|| self.origin.elapsed().as_micros() as u64, |v| v.0)
    }
    pub fn timestamp_us(&self) -> u64 {
        self.playback
            .map_or_else(|| self.epoch + self.now(), |v| v.1)
    }
    pub fn seq(&self) -> u64 {
        self.seq
    }
    pub fn clear(&mut self) {
        self.capture = Capture::default();
        self.timeline = None;
        self.index.clear();
        self.cost = 0
    }
    #[cfg(feature = "desktop")]
    pub fn resume(&mut self) {
        if let Some(last) = self.capture.blocks.back().and_then(|b| b.last()) {
            self.epoch = self.epoch.max(last.time);
        }
        self.origin = Instant::now();
    }
    fn first(&self) -> u64 {
        self.seq + 1 - self.capture.len() as u64
    }
    fn find(&self, seq: u64) -> Option<&Event> {
        self.capture.get(seq.checked_sub(self.first())? as usize)
    }
    pub fn playback_at(&mut self, ticks: u64, time: u64) {
        self.playback = Some((ticks, time));
    }
    pub fn used_bytes(&self) -> usize {
        self.cost
    }
    pub fn fits(&self, limits: BufferLimits) -> bool {
        limits.fits(self.capture.len(), self.cost)
    }
    pub fn check_append(&self, extra: &Trace) -> crate::Result<()> {
        if extra.capture.lost != 0 || !extra.fits(self.limits) {
            return Err(self.limits.too_small());
        }
        if !self.limits.fits(
            self.capture.len() + extra.capture.len(),
            self.cost + extra.cost,
        ) {
            return Err(
                "Buffer full. Increase the master buffer in Settings or clear older traffic."
                    .into(),
            );
        }
        Ok(())
    }
    pub fn append(&mut self, extra: Trace) {
        for block in extra.capture.blocks {
            for mut row in Arc::unwrap_or_clone(block) {
                row.seq = self.seq + 1;
                self.push(row);
            }
        }
    }
    pub fn push(&mut self, item: Event) -> u64 {
        if self.timeline.is_none()
            && self
                .capture
                .blocks
                .back()
                .and_then(|b| b.last())
                .is_some_and(|last| last.time > item.time)
        {
            self.timeline = Some(RefCell::default());
        }
        self.seq = item.seq;
        self.cost += item.cost();
        if let Some(list) = self.index.get_mut(&item.id) {
            list.push_back(item.seq)
        } else {
            self.index
                .insert(item.id.clone(), VecDeque::from([item.seq]));
        }
        let blocks = &mut self.capture.blocks;
        if blocks.back().is_none_or(|b| b.len() == BLOCK) {
            blocks.push_back(Arc::new(Vec::with_capacity(BLOCK)));
        }
        Arc::make_mut(blocks.back_mut().unwrap()).push(item);
        while !self.fits(self.limits) {
            let old = self.capture.blocks.pop_front().unwrap();
            self.capture.lost += old.len() as u64;
            for e in old.iter() {
                self.cost -= e.cost();
                let list = self.index.get_mut(&e.id).unwrap();
                list.pop_front();
                if list.is_empty() {
                    self.index.remove(&e.id);
                }
            }
        }
        self.seq
    }
    pub fn record(
        &mut self,
        id: &str,
        dir: &'static str,
        message: &Message,
        frames: &[u64],
        note: &str,
        request: Option<u64>,
    ) -> u64 {
        self.push(Event {
            seq: self.seq + 1,
            time: self.timestamp_us(),
            id: id.into(),
            dir: dir.into(),
            data: hex(message.data()),
            pgn: message.pgn(),
            frames: frames.into(),
            note: note.into(),
            request,
            can: String::new(),
            fd: false,
            brs: false,
            rtr: false,
        })
    }
    pub fn wire_at(
        &mut self,
        id: &str,
        dir: &'static str,
        p: &Packet,
        req: Option<u64>,
        time: u64,
    ) -> u64 {
        let frame = if let Packet::Frame(f) = p {
            Some(f)
        } else {
            None
        };
        self.push(Event {
            seq: self.seq + 1,
            time,
            id: id.into(),
            dir: dir.into(),
            data: hex(p.data()),
            pgn: None,
            can: frame.map_or_default(|f| id_text(f.id)),
            frames: vec![],
            note: String::new(),
            request: req,
            fd: frame.is_some_and(|f| f.fd),
            brs: frame.is_some_and(|f| f.brs),
            rtr: frame.is_some_and(|f| f.rtr),
        })
    }
    pub fn info(&mut self, id: &str, note: &str) {
        self.record(id, "INFO", &Message::EMPTY, &[], note, None);
    }
    pub fn error(&mut self, id: &str, note: &str) {
        self.record(id, "ERR", &Message::EMPTY, &[], note, None);
    }
    fn layers(&self, mut ids: Vec<String>) -> Vec<&VecDeque<u64>> {
        ids.sort_unstable();
        ids.dedup();
        ids.iter().filter_map(|id| self.index.get(id)).collect()
    }
    fn merged(lists: &[&VecDeque<u64>], from: u64) -> impl Iterator<Item = u64> {
        let mut heap = BinaryHeap::new();
        for (i, list) in lists.iter().enumerate() {
            let j = list.partition_point(|&s| s < from);
            if let Some(&s) = list.get(j) {
                heap.push(Reverse((s, i, j)))
            }
        }
        std::iter::from_fn(move || {
            let Reverse((s, i, j)) = heap.pop()?;
            if let Some(&next) = lists[i].get(j + 1) {
                heap.push(Reverse((next, i, j + 1)))
            }
            Some(s)
        })
    }
    fn ordered(&self, ids: &[String]) -> Option<std::cell::Ref<'_, [u64]>> {
        let cache = self.timeline.as_ref()?;
        let mut view = cache.borrow_mut();
        if view.layers != ids || view.first != self.first() {
            *view = Timeline {
                layers: ids.to_vec(),
                first: self.first(),
                ..Default::default()
            };
        }
        if view.through != self.seq {
            let from = self.first().max(view.through + 1);
            let start = view.rows.len();
            if ids.is_empty() {
                view.rows.extend(from..=self.seq)
            } else {
                view.rows
                    .extend(Self::merged(&self.layers(ids.to_vec()), from))
            }
            let key = |seq: &u64| (self.find(*seq).unwrap().time, *seq);
            if !view.rows[start.saturating_sub(1)..].is_sorted_by_key(key) {
                view.rows.sort_by_cached_key(key);
            }
            view.through = self.seq;
        }
        drop(view);
        Some(std::cell::Ref::map(cache.borrow(), |v| v.rows.as_slice()))
    }
    pub fn summary(&self, ids: Vec<String>, anchor: u64) -> Value {
        if let Some(rows) = self.ordered(&ids) {
            let before = self.find(anchor).map_or(0, |e| {
                rows.partition_point(|seq| (self.find(*seq).unwrap().time, *seq) < (e.time, anchor))
            });
            return json!({"total":rows.len(),"last":self.seq,"before":before});
        }
        if ids.is_empty() {
            return json!({"total":self.capture.len(),"last":self.seq,"before":anchor.saturating_sub(self.first()).min(self.capture.len() as u64)});
        }
        let mut total = 0;
        let mut last = 0;
        let mut before = 0;
        for list in self.layers(ids) {
            total += list.len();
            last = last.max(*list.back().unwrap());
            before += list.partition_point(|&s| s < anchor);
        }
        json!({"total":total,"last":last,"before":before})
    }
    // Locate a filtered row by rank, then merge only the requested slice.
    // Each layer's sequence numbers are already sorted in capture order.
    pub fn page(&self, ids: Vec<String>, start: Option<usize>, limit: usize) -> Value {
        let all = ids.is_empty();
        let lists = self.layers(ids.clone());
        let total: usize = if all {
            self.capture.len()
        } else {
            lists.iter().map(|l| l.len()).sum()
        };
        let limit = limit.clamp(1, 256).min(total);
        let start = start.unwrap_or(total).min(total - limit);
        let mut events = Vec::with_capacity(limit);
        if let Some(rows) = self.ordered(&ids) {
            events.extend(
                rows[start..start + limit]
                    .iter()
                    .map(|seq| self.find(*seq).unwrap()),
            );
        } else if all {
            events.extend((start..start + limit).map(|i| self.capture.get(i).unwrap()));
        } else if lists.len() == 1 {
            events.extend(
                lists[0]
                    .range(start..start + limit)
                    .map(|&s| self.find(s).unwrap()),
            );
        } else if total > 0 {
            let mut lo = self.first();
            let mut hi = self.seq;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let rank: usize = lists.iter().map(|l| l.partition_point(|&s| s <= mid)).sum();
                if rank <= start {
                    lo = mid + 1
                } else {
                    hi = mid
                }
            }
            events.extend(
                Self::merged(&lists, lo)
                    .take(limit)
                    .map(|s| self.find(s).unwrap()),
            );
        }
        json!({"events":events,"start":start,"total":total,"latest":self.seq,"lost":self.capture.lost})
    }
    pub fn read(
        &self,
        after: u64,
        limit: usize,
        ids: Vec<String>,
        matches: impl Fn(&Event) -> bool,
    ) -> Value {
        let first = self.first();
        let mut entries = vec![];
        let mut cursor = self.seq;
        let mut size = 0;
        let from = after.saturating_add(1).max(first);
        let all = ids.is_empty();
        let lists = self.layers(ids);
        let unfiltered = all.then_some(from..=self.seq).into_iter().flatten();
        for (index, seq) in unfiltered.chain(Self::merged(&lists, from)).enumerate() {
            let row = self.find(seq).unwrap();
            if matches(row) {
                entries.push(row);
                size += row.data.len() + 8 * row.frames.len();
            }
            // Bound each worker turn even for a sparse query on a large capture.
            if entries.len() >= limit.clamp(1, 1024) || size >= 256 * 1024 || index >= 4095 {
                cursor = row.seq;
                break;
            }
        }
        json!({"events":entries,"cursor":cursor,"lost":first.saturating_sub(after.saturating_add(1)),"latest":self.seq})
    }
    pub fn inspect(&self, seq: u64) -> Value {
        let Some(event) = self.find(seq) else {
            return Value::Null;
        };
        json!({"event":event,"frames":event.frames.iter().map(|s|self.find(*s)).collect::<Vec<_>>()})
    }
}
