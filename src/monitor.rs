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
        for bit in 0..8 {
            if diff & (1 << bit) != 0 {
                self.changed[bit] = now;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::can_id;

    fn frame(data: &[u8]) -> CanFrame {
        CanFrame::new(can_id("123").unwrap(), true, true, false, data).unwrap()
    }

    #[test]
    fn detects_transitions_between_pages_and_holds_each_bit_independently() {
        let mut m = Monitor::default();
        m.observe(&frame(&[0x01]), "RX", 1);
        m.observe(&frame(&[0x82]), "RX", 100);
        m.observe(&frame(&[0x80]), "TX", 600);
        let page = m.update(&json!({"keep_ms":1}), 700).unwrap();
        let row = &page["rows"][0];
        assert_eq!(row["count"], 3);
        assert_eq!(row["dir"], "TX");
        assert_eq!(row["interval"], 500);
        assert_eq!(row["bytes"][0], json!([128, 0, 131, -1]));
        let page = m.update(&json!({"keep_ms":1}), 1100).unwrap();
        assert_eq!(page["rows"][0]["bytes"][0], json!([128, 0, 2, -1]));
        let page = m.update(&json!({"keep_ms":1}), 1600).unwrap();
        assert_eq!(page["rows"][0]["bytes"][0], json!([128, 0, 0, 0]));
        m.observe(&frame(&[0; 64]), "RX", 1700);
        let page = m.update(&json!({}), 1700).unwrap();
        let bytes = page["rows"][0]["bytes"].as_array().unwrap();
        assert_eq!(bytes.len(), 64);
        assert_eq!(bytes[63], json!([0, 0, 0, 0]));
    }

    #[test]
    fn learn_only_changing_bits_or_entire_bytes_and_clear() {
        let mut m = Monitor::default();
        m.observe(&frame(&[0]), "RX", 1);
        m.update(
            &json!({"action":"learn","duration_ms":2,"granularity":"bit"}),
            10,
        )
        .unwrap();
        m.observe(&frame(&[128]), "RX", 20);
        m.observe(&frame(&[1]), "RX", 2010);
        let page = m.update(&json!({}), 2020).unwrap();
        assert_eq!(page["remaining"], 0);
        assert_eq!(page["rows"][0]["bytes"][0], json!([1, 128, 1, 1]));
        let page = m.update(&json!({"hide":false}), 2020).unwrap();
        assert_eq!(page["rows"][0]["bytes"][0], json!([1, 128, 129, -1]));
        m.update(&json!({"action":"learn","granularity":"byte"}), 2100)
            .unwrap();
        m.observe(&frame(&[3]), "RX", 2200);
        let page = m.update(&json!({"action":"stop"}), 2300).unwrap();
        assert_eq!(page["rows"][0]["bytes"][0], json!([3, 255, 0, 0]));
        let page = m.update(&json!({"action":"clear"}), 2400).unwrap();
        assert_eq!(page["rows"][0]["bytes"][0], json!([3, 0, 131, 1]));
    }

    #[test]
    fn pause_freezes_frames_learning_highlights_and_expiration() {
        let mut m = Monitor::default();
        m.observe(&frame(&[0]), "RX", 10);
        m.observe(&frame(&[1]), "RX", 30);
        m.update(
            &json!({"action":"learn","duration_ms":3,"expiration_ms":2}),
            100,
        )
        .unwrap();
        let frozen = m.update(&json!({"action":"pause"}), 1100).unwrap();
        m.observe(&frame(&[2]), "TX", 3100);
        m.observe(&frame(&[3]), "RX", 5100);
        assert_eq!(m.update(&json!({}), 5_000_000).unwrap(), frozen);
        assert_eq!(frozen["remaining"], 2);
        m.update(&json!({"action":"play"}), 5_000_000).unwrap();
        assert_eq!(m.update(&json!({}), 5_000_929).unwrap()["total"], 1);
        assert_eq!(m.update(&json!({}), 5_000_930).unwrap()["total"], 0);
        m.observe(&frame(&[1]), "TX", 5_010_000);
        m.observe(&frame(&[2]), "RX", 5_020_000);
        let page = m.update(&json!({"expiration_ms":0}), 6_000_000).unwrap();
        assert_eq!(page["rows"][0]["count"], 1);
        assert_eq!(page["rows"][0]["interval"], Value::Null);
    }
}
