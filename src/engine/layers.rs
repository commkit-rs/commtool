//! Single-layer edits run on the engine thread, including validation and commit.
use super::{Engine, Kind, Result, Value, Workspace, json, string};
use crate::config::{Filter, Layer};
use std::collections::HashSet;

fn settings(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Can => &["device", "interface", "rate", "fd", "data_rate", "filters"],
        Kind::Uart => &["device", "interface", "rate"],
        Kind::Iso => &["parent", "tx", "rx", "fd"],
        Kind::J1939Tp => &["parent", "tx", "rx", "fd", "broadcast"],
        Kind::Cobs => &["parent"],
        Kind::Terminal => &["parent", "terminal"],
        Kind::Obd | Kind::J1939 => &["parent", "no_response_timeout_ms", "timeout_ms"],
        Kind::Uds | Kind::Kwp => &[
            "parent",
            "no_response_timeout_ms",
            "timeout_ms",
            "interval",
            "message",
        ],
    }
}

fn prune(ws: &mut Workspace) {
    ws.device_names
        .retain(|device, _| ws.nodes.iter().any(|n| n.device == *device));
    ws.columns.retain(|id, _| {
        id == "#all" || ws.nodes.iter().any(|n| n.id == *id) || ws.logs.iter().any(|l| l.id == *id)
    });
}

impl Engine {
    pub(super) fn layer_status(&self, id: &str) -> Result<Value> {
        let layer = self.ws.get(id)?;
        let bus = &self.buses[self.index(id)?];
        let channel = bus.channels.iter().find(|ch| ch.contains(id));
        let mut config = json!(layer);
        config.as_object_mut().unwrap().retain(|k, _| {
            matches!(k.as_str(), "id" | "name" | "type" | "passive")
                || settings(layer.kind).contains(&k.as_str())
        });
        Ok(json!({
            "revision":self.revision,"layer":config,"root":bus.cfg.id,
            "children":self.ws.children(id).map(|n|&n.id).collect::<Vec<_>>(),
            "connected":bus.online(),"recovering":bus.recovering(),"error":bus.error,
            "effective_passive":self.ws.active(id).is_err(),
            "channel":channel.map(|c|c.status(self.trace.now(),id)), "latest":self.trace.seq()
        }))
    }

    pub(super) fn configure_filters(
        &mut self,
        id: &str,
        filters: Option<Vec<Filter>>,
    ) -> Result<()> {
        let mut root = self.ws.get(id)?.clone();
        if root.kind != Kind::Can {
            return Err(
                "Set filters on a CAN interface. ISO-TP subscriptions follow transport_configure."
                    .into(),
            );
        }
        if root.filters != filters {
            root.filters = filters;
            let idx = self.index(id)?;
            self.buses[idx].configure_filters(&root, &self.ws)?;
            self.ws
                .nodes
                .iter_mut()
                .find(|n| n.id == id)
                .unwrap()
                .filters = root.filters;
            self.revision += 1;
        }
        Ok(())
    }

    pub(super) fn configure_layer(&mut self, method: &str, args: &Value) -> Result<Value> {
        let id = string(args, "layer")?;
        let old = self.ws.nodes.iter().position(|l| l.id == id);
        let mut layer = if let Some(i) = old {
            self.ws.nodes[i].clone()
        } else {
            let kind: Kind = serde_json::from_value(args["type"].clone())
                .map_err(|_| "Provide type when creating a layer")?;
            let required = if matches!(kind, Kind::Can | Kind::Uart) {
                "device"
            } else {
                "parent"
            };
            if args[required].as_str().is_none_or(str::is_empty) {
                return Err(format!("Provide {required} when creating {id}"));
            }
            Layer {
                id: id.into(),
                name: id.into(),
                kind,
                rate: if kind == Kind::Uart { 115200 } else { 500000 },
                ..match kind {
                    Kind::J1939Tp => Layer {
                        tx: "F9".into(),
                        rx: "00".into(),
                        ..Layer::default()
                    },
                    Kind::J1939 => Layer {
                        no_response_timeout_ms: 1250,
                        ..Layer::default()
                    },
                    _ => Layer::default(),
                }
            }
        };
        let expected = match layer.kind {
            Kind::Can | Kind::Uart => "interface_configure",
            Kind::Iso | Kind::J1939Tp | Kind::Cobs => "transport_configure",
            Kind::Terminal => "terminal_configure",
            Kind::Uds | Kind::Kwp | Kind::Obd | Kind::J1939 => "diagnostic_configure",
        };
        if method != expected || args.get("type").is_some_and(|t| *t != json!(layer.kind)) {
            return Err(format!(
                "Layer {id} has type {}. Use {expected} or a different ID.",
                json!(layer.kind)
            ));
        }
        let mut config = json!(layer);
        for (key, value) in args.as_object().ok_or("Expected layer settings")? {
            match key.as_str() {
                "type" | "revision" | "layer" => continue,
                "name" | "passive" => (),
                key if settings(layer.kind).contains(&key) => (),
                _ => return Err(format!("{key} is not valid for {}", json!(layer.kind))),
            }
            if key == "terminal"
                && let Some(options) = value.as_object()
            {
                for (k, v) in options {
                    config[key][k] = v.clone();
                }
            } else {
                config[key] = value.clone();
            }
        }
        layer = serde_json::from_value(config).map_err(|e| e.to_string())?;
        let mut ws = self.ws.clone();
        if let Some(i) = old {
            if layer.kind == Kind::Can && layer.filters != ws.nodes[i].filters {
                ws.nodes[i].filters.clone_from(&layer.filters);
                if ws.nodes[i] == layer {
                    self.configure_filters(id, layer.filters)?;
                    return self.layer_status(id);
                }
            }
            ws.nodes[i] = layer;
        } else {
            ws.nodes.push(layer);
        }
        prune(&mut ws);
        if ws != self.ws {
            self.configure(ws, false)?;
        }
        self.layer_status(id)
    }

    pub(super) fn remove_layer(&mut self, id: &str, cascade: bool) -> Result<Value> {
        self.ws.get(id)?;
        let mut removed = HashSet::from([id.to_owned()]);
        let mut ws = self.ws.clone();
        // The workspace permits at most two generations beneath an interface.
        for _ in 0..2 {
            for n in &ws.nodes {
                if removed.contains(&n.parent) {
                    removed.insert(n.id.clone());
                }
            }
        }
        if !cascade && removed.len() > 1 {
            return Err("Layer has children. Use cascade=true to remove the entire branch.".into());
        }
        let ids = ws
            .nodes
            .iter()
            .filter(|n| removed.contains(&n.id))
            .map(|n| n.id.clone())
            .collect::<Vec<_>>();
        ws.nodes.retain(|n| !removed.contains(&n.id));
        for log in &mut ws.logs {
            log.sources.retain(|s| !removed.contains(s));
        }
        ws.logs.retain(|log| !log.sources.is_empty());
        prune(&mut ws);
        self.configure(ws, false)?;
        Ok(json!({"removed":ids,"revision":self.revision}))
    }
}
