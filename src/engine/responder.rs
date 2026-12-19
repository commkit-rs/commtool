//! Desktop tools install handlers on the same worker that owns the transport.
use super::{Client, Result, Value, Workspace};
use crate::responder::Responder;

// A profile is bound to the selected route only when it starts. Names, other
// layers and view settings can change without invalidating that route.
impl Workspace {
    pub fn endpoint_key(&self, id: &str) -> Result<Value> {
        let layer = self.get(id)?;
        let bus = self.get(&layer.parent)?;
        Ok(serde_json::json!([
            bus.id,
            bus.device,
            bus.interface,
            layer.kind,
            layer.tx,
            layer.rx,
            layer.fd
        ]))
    }
}

impl Client {
    pub fn endpoints(&self, known: Option<u64>) -> Result<(u64, Option<Workspace>, Value)> {
        self.execute(move |e| {
            // Connecting a device doesn't change the workspace revision.
            let links = e
                .buses
                .iter()
                .map(|bus| {
                    let status = if bus.recovering() {
                        "Recovering"
                    } else if bus.online() {
                        "Connected"
                    } else {
                        "Disconnected"
                    };
                    (bus.cfg.id.clone(), Value::from(status))
                })
                .collect::<serde_json::Map<_, _>>();
            Ok((
                e.revision,
                (known != Some(e.revision)).then(|| e.ws.clone()),
                Value::Object(links),
            ))
        })
    }

    pub fn serve(&self, id: String, binding: Value, handler: Box<dyn Responder>) -> Result<()> {
        self.execute(move |e| {
            if e.ws.endpoint_key(&id)? != binding {
                return Err("Transport changed".into());
            }
            let i = e.index(&id)?;
            e.buses[i].serve(&e.ws, &id, handler)
        })
    }

    pub fn update_responder(&self, id: String, handler: Box<dyn Responder>) -> Result<()> {
        // Release the old rule table on the caller's thread, outside the bus poll loop.
        let previous = self.execute(move |e| {
            let server = e.channel(&id)?.server.as_mut().ok_or("Responder stopped")?;
            Ok(server.replace_handler(handler))
        })?;
        drop(previous);
        Ok(())
    }

    pub fn responder_status(&self, id: String, after: u64) -> Result<Value> {
        self.execute(move |e| {
            Ok(e.channel(&id)
                .ok()
                .and_then(|ch| ch.server.as_ref())
                .map_or(Value::Null, |server| server.status(after)))
        })
    }

    pub fn stop_responder(&self, id: String) -> Result<()> {
        self.execute(move |e| {
            if let Some(bus) = e.buses.iter_mut().find(|b| {
                b.channels
                    .iter()
                    .any(|c| c.layer.id == id && c.server.is_some())
            }) {
                bus.stop_serving()?;
            }
            Ok(())
        })
    }
}
