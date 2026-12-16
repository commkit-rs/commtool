//! Backfill newly attached passive layers using the same decoders as live RX.
//! Staging keeps failed edits from changing the trace, subscriptions or ports.
use super::{Bus, Engine, Kind, Result, Trace, bytes};
use crate::{
    config::{can_id, id_text},
    io::Packet,
};
use commkit::Instant;
use commkit_link_can::CanFrame;

impl Engine {
    pub(super) fn backfill(&self, next: &mut [Bus]) -> Result<Trace> {
        let mut output = Trace::new();
        if self.trace.capture.len() == 0 {
            return Ok(output);
        }
        for bus in next {
            for channel in &mut bus.channels {
                if channel.layer.kind != Kind::Iso || !channel.passive {
                    continue;
                }
                let parent = &bus.cfg.id;
                let layer = &channel.layer;
                let previous = self.ws.nodes.iter().find(|n| n.id == layer.id);
                if previous.is_some_and(|n| n.parent == *parent) {
                    // A diagnostic view of an existing channel needs no second ISO-TP pass.
                    if let Some(diag) = &channel.diag
                        && !self
                            .ws
                            .nodes
                            .iter()
                            .any(|n| n.id == diag.id && n.parent == layer.id)
                    {
                        for msg in self
                            .trace
                            .capture
                            .iter()
                            .filter(|e| e.id == layer.id && !e.frames.is_empty())
                        {
                            let mut copy = msg.clone();
                            copy.id = diag.id.clone();
                            copy.seq = output.seq() + 1;
                            output.push(copy);
                        }
                    }
                    continue;
                }
                let tx = id_text(can_id(&layer.tx)?);
                let rx = id_text(can_id(&layer.rx)?);
                let fd = layer.fd;
                let now = self.trace.now();
                let epoch = self.trace.timestamp_us() - now;
                let live = self.buses.iter().any(|b| b.cfg.id == *parent && b.online());
                let mut ignored = 0;
                for row in self.trace.capture.iter().filter(|e| {
                    e.id == *parent && !e.rtr && e.fd == fd && (e.can == tx || e.can == rx)
                }) {
                    let ticks = if live {
                        row.time.saturating_sub(epoch)
                    } else {
                        row.time
                    };
                    output.playback_at(ticks, row.time);
                    channel.poll(Instant::from_ticks(ticks), &mut output, &mut ignored);
                    let frame = CanFrame::new(
                        can_id(&row.can)?,
                        row.fd,
                        row.brs,
                        false,
                        &bytes(&row.data)?,
                    )
                    .map_err(|e| format!("Invalid CAN frame at row {}: {e:?}", row.seq))?;
                    let dir = if row.dir == "TX" { "TX" } else { "RX" };
                    channel.inbound(&Packet::Frame(frame), row.seq, dir, &mut output);
                }
            }
        }
        self.trace.check_append(&output)?;
        Ok(output)
    }
}

#[cfg(feature = "desktop")]
impl super::Client {
    pub fn import(
        &self,
        revision: u64,
        file: &str,
        import: crate::formats::Import,
    ) -> Result<serde_json::Value> {
        use crate::config::{Layer, Workspace};
        use serde_json::json;
        use std::collections::BTreeMap;

        let (mut ws, mut counter): (Workspace, u64) = self.execute(move |e| {
            if e.revision != revision {
                return Err("Workspace changed, retry import".into());
            }
            Ok((e.ws.clone(), e.trace.seq()))
        })?;
        let mut buses = BTreeMap::new();
        for row in &import.frames {
            *buses.entry(row.bus).or_insert(false) |= row.frame.fd;
            if buses.len() + ws.nodes.len() > 256 {
                return Err("Too many interfaces in this capture".into());
            }
        }
        let mut ids = BTreeMap::new();
        for (&bus, &fd) in &buses {
            let id = loop {
                counter += 1;
                let id = format!("capture_{counter}");
                if !ws
                    .nodes
                    .iter()
                    .any(|n| n.id == id || n.device == format!("log:{id}"))
                    && !ws.logs.iter().any(|l| l.id == id)
                {
                    break id;
                }
            };
            let mut name = file.to_owned();
            while name.len() > 78 {
                name.pop();
            }
            if buses.len() > 1 {
                name.push_str(&format!(" · Bus {bus}"));
            }
            ws.nodes.push(Layer {
                id: id.clone(),
                device: format!("log:{id}"),
                name,
                kind: Kind::Can,
                passive: true,
                fd,
                ..Layer::default()
            });
            ids.insert(bus, id);
        }
        let selected = ids.values().next().ok_or("No CAN frames")?.clone();
        let rows = import.frames.len();
        let mut staged = Trace::new();
        for row in import.frames {
            staged.wire_at(
                &ids[&row.bus],
                row.dir,
                &Packet::Frame(row.frame),
                None,
                row.time,
            );
        }
        self.execute(move |e| {
            if e.revision != revision {
                return Err("Workspace changed, retry import".into());
            }
            e.trace.check_append(&staged)?;
            e.configure(ws, false)?;
            e.trace.append(staged);
            let mut state = e.state(None);
            state["imported"] = json!(selected);
            state["rows"] = json!(rows);
            state["skipped"] = json!(import.skipped);
            Ok(state)
        })
    }
}
