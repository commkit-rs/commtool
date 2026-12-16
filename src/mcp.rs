//! Line-delimited JSON-RPC over stdio and local IPC. No network listener, and no GUI-only
//! commands (file dialogs) on the MCP transport.
use crate::{Result, engine::Client, tools};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
#[cfg(test)]
pub fn handle(client: &Client, msg: Value) -> Option<Value> {
    respond(client, msg, &AtomicBool::new(false))
}
fn respond(client: &Client, msg: Value, cancelled: &AtomicBool) -> Option<Value> {
    let id = &msg["id"];
    if msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
        return Some(error(id, -32600, "Invalid request"));
    }
    msg.get("id")?;
    let params = &msg["params"];
    let result = match msg["method"].as_str()? {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| {
                    matches!(
                        *v,
                        "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                    )
                })
                .unwrap_or("2025-06-18");
            json!({"protocolVersion":version,"serverInfo":{"name":"commtool","version":env!("CARGO_PKG_VERSION")},"capabilities":{"tools":{}},
                "instructions":"Inspect workspace_state and devices. Use interface_configure, transport_configure, diagnostic_configure in parent order, then interface_connect on the root. Use filters_configure on CAN and filters to inspect effective subscriptions. Use send and receive on any layer, or diagnostic_request for one matched reply. For a software-only bench use virtual-can:1 or virtual-uart:1. Hardware writes require an active connected stack."})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":&*tools::TOOLS}),
        "tools/call" => {
            let Some(name) = params["name"]
                .as_str()
                .filter(|s| tools::lookup(s).is_some())
            else {
                return Some(error(id, -32602, "Unknown tool"));
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match tools::call(client, name, args, cancelled) {
                Ok(v) => {
                    let mut result =
                        json!({"content":[{"type":"text","text":v.to_string()}],"isError":false});
                    result["structuredContent"] =
                        if v.is_object() { v } else { json!({"value":v}) };
                    result
                }
                Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
            }
        }
        name if tools::lookup(name).is_some() => {
            let args = msg.get("params").cloned().unwrap_or(json!({}));
            match tools::call(client, name, args, cancelled) {
                Ok(result) => result,
                Err(e) => return Some(error(id, -32000, &e)),
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn write(response: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{response}")
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())
}
pub fn serve(client: &Client) -> Result<()> {
    serve_io(client, io::stdin().lock().lines(), true, write)
}

pub fn serve_io(
    client: &Client,
    lines: impl Iterator<Item = io::Result<String>>,
    drain: bool,
    write: impl Fn(Value) -> Result<()> + Clone + Send + 'static,
) -> Result<()> {
    // Blocking receives must allow a second client request to supply a frame,
    // inspect state, or cancel the wait. Keep ordinary edits in wire order.
    #[derive(Default)]
    struct Waits(Mutex<HashMap<String, Arc<AtomicBool>>>);
    impl Drop for Waits {
        fn drop(&mut self) {
            for flag in self.0.get_mut().unwrap().values() {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
    let waits = Arc::new(Waits::default());
    for line in lines {
        let line = line.map_err(|e| e.to_string())?;
        let Ok(mut msg) = serde_json::from_str::<Value>(&line) else {
            write(error(&Value::Null, -32700, "Parse error"))?;
            continue;
        };
        let params = &msg["params"];
        if msg["method"] == "notifications/cancelled" && msg["jsonrpc"] == "2.0" {
            if let Some(flag) = waits
                .0
                .lock()
                .unwrap()
                .get(&params["requestId"].to_string())
            {
                flag.store(true, Ordering::Relaxed);
            }
            continue;
        }
        let wrapped = msg["method"] == "tools/call";
        let (name, args) = if wrapped {
            (&params["name"], &params["arguments"])
        } else {
            (&msg["method"], params)
        };
        if let Some(name) = name.as_str()
            && tools::lookup(name).is_some()
            && msg.get("id").is_some()
            && tools::wait_ms(name, args) != 0
        {
            let key = msg["id"].to_string();
            let cancel = Arc::new(AtomicBool::new(false));
            {
                let mut active = waits.0.lock().unwrap();
                if active.len() >= 16 || active.contains_key(&key) {
                    write(error(
                        &msg["id"],
                        -32600,
                        "Too many waits or duplicate request ID",
                    ))?;
                    continue;
                }
                active.insert(key.clone(), cancel.clone());
            }
            // Establish the cursor before accepting another call on this connection.
            if name == "receive"
                && args.get("after").is_none()
                && let Some(id) = args["layer"].as_str()
                && let Ok(state) = client.call("layer_status", json!({"layer":id}))
            {
                let target = if wrapped {
                    &mut msg["params"]["arguments"]
                } else {
                    &mut msg["params"]
                };
                target["after"] = state["latest"].clone();
            }
            let (client, waits) = (client.clone(), Arc::downgrade(&waits));
            let write = write.clone();
            std::thread::spawn(move || {
                let response = respond(&client, msg, &cancel);
                if let Some(response) = response
                    && !cancel.load(Ordering::Relaxed)
                {
                    let _ = write(response);
                }
                if let Some(waits) = waits.upgrade() {
                    waits.0.lock().unwrap().remove(&key);
                }
            });
        } else if let Some(response) = respond(client, msg, &AtomicBool::new(false)) {
            write(response)?;
        }
    }
    // Allow short outstanding calls to flush on a finite stdin pipeline, but
    // don't keep a disconnected client alive for a long receive timeout.
    let grace = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while drain && !waits.0.lock().unwrap().is_empty() && std::time::Instant::now() < grace {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}
