//! Decode retained frames on disposable receive-only channels. No decoder state,
//! flow-control packets, timers or partial messages reach the live channels.
use super::{Bus, Channel, Engine, Kind, Result, Trace, bytes};
use crate::{
    config::{can_id, id_text},
    io::Packet,
};
use commkit::Instant;
use commkit_link_can::CanFrame;

impl Engine {
    pub(super) fn backfill(&self, next: &[Bus]) -> Result<Trace> {
        let mut output = Trace::with_limits(self.trace.limits);
        if self.trace.capture.len() == 0 {
            return Ok(output);
        }
        for bus in next {
            for channel in &bus.channels {
                let parent = &bus.cfg.id;
                let layer = &channel.layer;
                let existed = |id: &str, parent: &str| {
                    self.ws
                        .nodes
                        .iter()
                        .any(|n| n.id == id && n.parent == parent)
                };
                if existed(&layer.id, parent) {
                    for diag in &channel.diagnostics {
                        if existed(&diag.layer.id, &layer.id) {
                            continue;
                        }
                        for msg in
                            self.trace.capture.iter().filter(|e| {
                                e.id == layer.id && matches!(e.dir.as_str(), "TX" | "RX")
                            })
                        {
                            let mut copy = msg.clone();
                            copy.id = diag.layer.id.clone();
                            copy.seq = output.seq() + 1;
                            copy.request = None;
                            output.push(copy);
                            self.trace.check_append(&output)?;
                        }
                    }
                    continue;
                }
                let mut observer = layer.clone();
                observer.passive = true;
                let decoder = || {
                    Channel::new(
                        &bus.cfg,
                        observer.clone(),
                        channel
                            .diagnostics
                            .iter()
                            .map(|d| d.layer.clone())
                            .collect(),
                    )
                };
                let mut rx = decoder()?;
                // Serial streams can interleave fragments in opposite directions.
                let mut serial_tx = (layer.kind == Kind::Cobs).then(decoder).transpose()?;
                let route = if layer.kind == Kind::Iso {
                    Some((id_text(can_id(&layer.tx)?), id_text(can_id(&layer.rx)?)))
                } else {
                    None
                };
                let mut ignored = 0;
                for row in self
                    .trace
                    .capture
                    .iter()
                    .filter(|e| e.id == *parent && matches!(e.dir.as_str(), "TX" | "RX"))
                {
                    let dir = if row.dir == "TX" { "TX" } else { "RX" };
                    let (observer, packet) = if bus.cfg.kind == Kind::Can {
                        if row.rtr
                            || row.fd != layer.fd
                            || route
                                .as_ref()
                                .is_some_and(|(tx, reply)| &row.can != tx && &row.can != reply)
                        {
                            continue;
                        }
                        let frame = CanFrame::new(
                            can_id(&row.can)?,
                            row.fd,
                            row.brs,
                            false,
                            &bytes(&row.data)?,
                        )
                        .map_err(|e| format!("Invalid CAN frame at row {}: {e:?}", row.seq))?;
                        (&mut rx, Packet::Frame(frame))
                    } else {
                        let stream = if dir == "TX" {
                            serial_tx.as_mut().unwrap()
                        } else {
                            &mut rx
                        };
                        (
                            stream,
                            Packet::Bytes(crate::config::bytes_with_limit(
                                &row.data,
                                crate::io::UART_CAPACITY,
                            )?),
                        )
                    };
                    output.playback_at(row.time, row.time);
                    observer.poll(Instant::from_ticks(row.time), &mut output, &mut ignored);
                    observer.inbound(&packet, row.seq, dir, &mut output);
                    self.trace.check_append(&output)?;
                }
            }
        }
        Ok(output)
    }
}

#[cfg(feature = "desktop")]
impl super::Client {
    pub fn buffer_limits(&self) -> Result<crate::trace::BufferLimits> {
        self.execute(|e| Ok(e.trace.limits))
    }
    pub fn import(
        &self,
        revision: u64,
        file: &str,
        import: crate::formats::Import,
        offer_clear: impl FnOnce() -> bool,
    ) -> Result<serde_json::Value> {
        use crate::config::{Layer, Workspace};
        use serde_json::json;
        use std::collections::BTreeMap;

        // A header-only capture has no bus to add. Leave the workspace intact.
        if import.frames.is_empty() {
            return Ok(json!({"rows":0,"skipped":0}));
        }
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
        let mut staged = Trace::with_limits(import.limits);
        for row in import.frames {
            staged.wire_at(
                &ids[&row.bus],
                row.dir,
                &Packet::Frame(row.frame),
                None,
                row.time,
            );
            if staged.capture.lost != 0 {
                return Err(staged.limits.too_small());
            }
        }
        // Validate and commit on the worker. If only the existing capture is
        // in the way, keep the parsed file while the user decides off-thread.
        let commit = |ws: Workspace, staged: Trace, clear: bool| {
            let selected = selected.clone();
            let first_issue = import.first_issue.clone();
            self.execute(move |e| {
                if e.revision != revision {
                    return Err("Workspace changed, retry import".into());
                }
                if !staged.fits(e.trace.limits) {
                    return Err(e.trace.limits.too_small());
                }
                if !clear && e.trace.check_append(&staged).is_err() {
                    return Ok(Err((ws, staged)));
                }
                e.configure(ws, false)?;
                if clear {
                    e.trace.clear();
                }
                e.trace.append(staged);
                let mut state = e.state(None);
                state["imported"] = json!(selected);
                state["rows"] = json!(rows);
                state["skipped"] = json!(import.skipped);
                state["first_issue"] = json!(first_issue);
                Ok(Ok(state))
            })
        };
        match commit(ws, staged, false)? {
            Ok(state) => Ok(state),
            Err((ws, staged)) if offer_clear() => {
                commit(ws, staged, true)?.map_err(|_| "Buffer full".into())
            }
            Err(_) => Ok(serde_json::Value::Null),
        }
    }
}
