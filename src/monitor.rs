//! Live CAN state. Observe every frame on the bus worker, even between UI refreshes.
use crate::{Result, config::id_text};
use commkit_link_can::CanFrame;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
struct Byte {
    value: u8,
    mask: u8,
    changed: [u64; 8],
}

impl Byte {
    fn observe(&mut self, value: u8, now: u64, learn: Option<bool>) {
        let diff = self.value ^ value;
        if diff == 0 {
            return;
        }
        if let Some(whole_byte) = learn {
            self.mask |= if whole_byte { 0xff } else { diff };
        }
        self.value = value;
        for (bit, changed) in self.changed.iter_mut().enumerate() {
            if diff & (1 << bit) != 0 {
                *changed = now;
            }
        }
    }

    // On the latest transition the highest changed, unmasked bit determines
    // whether the byte increased or decreased. Each bit has its own hold time.
    fn view(&self, now: u64, keep: u64, hide: bool) -> (u8, u8, u8, i8) {
        let mut recent = 0;
        let mut latest = 0;
        let mut direction = 0;
        for (bit, &t) in self.changed.iter().enumerate() {
            let flag = 1 << bit;
            if t != 0 && now - t < keep && (!hide || self.mask & flag == 0) {
                recent |= flag;
                if t >= latest {
                    latest = t;
                    direction = if self.value & flag != 0 { 1 } else { -1 };
                }
            }
        }
        (self.value, self.mask, recent, direction)
    }
}

#[derive(Default)]
struct Row {
    id: String,
    time: u64,
    last: u64,
    interval: Option<u64>,
    count: u64,
    dir: &'static str,
    bytes: Vec<Byte>,
    len: usize,
}

#[derive(Default)]
pub struct Monitor {
    // Numerical arbitration order, standard before extended for equal values.
    rows: BTreeMap<(u32, bool), Row>,
    paused: Option<u64>,
    skipped: u64,
    expire: u64,
    learn_until: u64,
    whole_byte: bool,
}

impl Monitor {
    pub fn observe(&mut self, frame: &CanFrame, dir: &'static str, time: u64) {
        if self.paused.is_some() {
            return;
        }
        let now = time - self.skipped;
        let key = (frame.id.raw(), frame.id.is_extended());
        let row = self.rows.entry(key).or_default();
        if self.expire != 0 && now - row.last >= self.expire {
            *row = Row::default();
        }
        if row.count == 0 {
            row.id = id_text(frame.id);
        } else {
            row.interval = Some(time - row.time);
        }
        row.time = time;
        row.last = now;
        row.count += 1;
        row.dir = dir;
        let data = frame.data();
        if row.bytes.len() < data.len() {
            row.bytes.resize_with(data.len(), Byte::default);
        }
        let learn = (now < self.learn_until).then_some(self.whole_byte);
        for (i, &value) in data.iter().enumerate() {
            let byte = &mut row.bytes[i];
            if i < row.len {
                byte.observe(value, now, learn);
            } else {
                // New bytes have no previous sample to compare against.
                byte.value = value;
                byte.changed = [0; 8];
            }
        }
        row.len = data.len();
    }

    pub fn update(&mut self, args: &Value, time: u64) -> Result<Value> {
        let now = self.paused.unwrap_or(time) - self.skipped;
        let ms =
            |key: &str, default: u64| args[key].as_u64().unwrap_or(default).min(86_400_000) * 1000;
        match args["action"].as_str().unwrap_or("") {
            "pause" => self.paused = Some(self.paused.unwrap_or(time)),
            "play" => {
                if let Some(at) = self.paused.take() {
                    self.skipped += time - at;
                }
            }
            "learn" => {
                if self.paused.is_some() {
                    return Err("Resume the monitor before recording changes".into());
                }
                self.learn_until = now + ms("duration_ms", 5000);
                self.whole_byte = args["granularity"] == "byte";
            }
            "stop" => self.learn_until = 0,
            "clear" => {
                self.learn_until = 0;
                for row in self.rows.values_mut() {
                    for byte in &mut row.bytes {
                        byte.mask = 0;
                    }
                }
            }
            "" => {}
            _ => return Err("Unknown CAN monitor action".into()),
        }
        self.expire = ms("expiration_ms", self.expire / 1000);
        if self.expire > 0 && self.paused.is_none() {
            self.rows.retain(|_, row| now - row.last < self.expire);
        }
        let keep = ms("keep_ms", 1000);
        let hide = args["hide"] != false;
        let limit = args["limit"].as_u64().unwrap_or(64).clamp(1, 256) as usize;
        // The popup anchors its last viewport. Paged clients must never repeat rows.
        let start = (args["start"].as_u64().unwrap_or(0) as usize).min(if args["paged"] == true {
            self.rows.len()
        } else {
            self.rows.len().saturating_sub(limit)
        });
        let rows = self
            .rows
            .values()
            .skip(start)
            .take(limit)
            .map(|row| {
                let bytes = row.bytes[..row.len]
                    .iter()
                    .map(|b| b.view(now, keep, hide))
                    .collect::<Vec<_>>();
                json!({
                    "id":row.id, "time":row.time, "dir":row.dir, "interval":row.interval,
                    "count":row.count, "bytes":bytes
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "total":self.rows.len(), "start":start, "rows":rows,
            "paused":self.paused.is_some(), "remaining":self.learn_until.saturating_sub(now).div_ceil(1000)
        }))
    }
}
