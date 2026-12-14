//! Line-delimited JSON-RPC over stdio. No network listener, and no GUI-only
//! commands (file dialogs) on the MCP transport.
use crate::{Result, engine::Client};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn tools() -> Vec<Value> {
    let mut list = vec![];
    let mut add = |name: &str, desc: &str, properties: Value, required: &[&str]| {
        list.push(json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    };
    let layer = json!({"type":"string","description":"Stable layer ID from workspace_state"});
    let number = json!({"type":"integer","minimum":0});
    let hex = json!({"type":"string","description":"Hexadecimal bytes, whitespace optional"});
    let sid = json!({"type":"string","description":"Two hexadecimal SID digits"});
    let protocol = json!({"type":"string","enum":["UDS","KWP2000"],"default":"UDS"});
    let fields = json!({"type":"array","items":hex,"description":"Hex fields in services order. Use an empty string for an omitted optional field."});
    add(
        "devices",
        "Discover devices with independent interfaces. Use the id as device and an interface key as interface. Optional channels require vendor support.",
        json!({}),
        &[],
    );
    for (name, desc) in [
        (
            "device_connect",
            "Connect all configured interfaces on one device. Existing connections are preserved if any open fails.",
        ),
        (
            "device_disconnect",
            "Disconnect all interfaces on a device and cancel their pending work.",
        ),
    ] {
        add(
            name,
            desc,
            json!({"device":{"type":"string","description":"Device ID from devices or a workspace root"},"revision":number}),
            &["device"],
        );
    }
    add(
        "interfaces",
        "List standalone interface addresses. Use devices for multi-interface hardware.",
        json!({}),
        &[],
    );
    add(
        "workspace_state",
        "Read current workspace, revision, open links, timers and requests.",
        json!({}),
        &[],
    );
    add(
        "workspace_apply",
        "Apply a complete v1 workspace with optimistic revision check. New or physically changed devices start disconnected. Use the current workspace as template.",
        json!({"workspace":{"type":"object","description":"version 1, name, nodes and logs arrays. Optional device_names maps device IDs to names. CAN/UART nodes use device, interface (local key, default empty) and rate. Add one root per selected interface. ISO-TP uses parent, tx and rx. COBS uses a UART parent. Add one diagnostic per transport. UDS supports ISO-TP and COBS, KWP2000 requires ISO-TP. Each node has a unique id, name, type and optional passive flag."},"revision":number}),
        &["workspace", "revision"],
    );
    for (name, desc) in [
        ("interface_connect", "Open a configured interface."),
        (
            "interface_disconnect",
            "Close a physical link and cancel dependent work.",
        ),
        (
            "filters",
            "Inspect per-layer CanFilterStores and combined CAN filters.",
        ),
    ] {
        add(name, desc, json!({"layer":layer}), &["layer"])
    }
    add(
        "services",
        "Return UDS (default) or KWP2000 descriptors as [SID,name,field...]. Each field is label:default:width where ? is optional, ?1 is one optional byte in order, d is a DID list and omitted width is variable.",
        json!({"protocol":protocol}),
        &[],
    );
    add(
        "encode",
        "Validate a UDS (default) or KWP2000 request without transmitting.",
        json!({"protocol":protocol,"service":sid,"fields":fields}),
        &["service", "fields"],
    );
    add(
        "send",
        "Transmit on an active connected layer. Supply data and a can_id for CAN, data for UART, transport or manual diagnostics, or service and fields for typed UDS or KWP2000. The layer selects the protocol. One send can wait behind Tester Present. Query request_result for completion.",
        json!({"layer":layer,"data":hex,"can_id":{"type":"string"},"service":sid,"fields":fields,"revision":number}),
        &["layer"],
    );
    add(
        "tester_present",
        "Start or stop the configured periodic message on a UDS or KWP2000 layer.",
        json!({"layer":layer,"enabled":{"type":"boolean"}}),
        &["layer", "enabled"],
    );
    add(
        "request_result",
        "Get the state or outcome of a diagnostic request.",
        json!({"layer":layer,"request":number}),
        &["layer", "request"],
    );
    add(
        "trace_read",
        "Read time-ordered trace entries. Page with the returned cursor as after. Check lost for evicted records.",
        json!({"after":number,"limit":number,"layers":{"type":"array","items":layer}}),
        &[],
    );
    add(
        "trace_inspect",
        "Get a message and all its backing frames. Missing records have expired.",
        json!({"seq":number}),
        &["seq"],
    );
    add(
        "virtual_receive",
        "Inject one raw CAN frame or UART byte chunk into a virtual link only.",
        json!({"layer":layer,"data":hex,"can_id":{"type":"string"}}),
        &["layer", "data"],
    );
    list
}
fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
pub fn handle(client: &Client, msg: Value) -> Option<Value> {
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
            json!({"protocolVersion":version,"serverInfo":{"name":"commtool","version":env!("CARGO_PKG_VERSION")},"capabilities":{"tools":{}}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(tool) = tools().into_iter().find(|t| t["name"] == params["name"]) else {
                return Some(error(id, -32602, "Unknown tool"));
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let schema = &tool["inputSchema"];
            if !args.is_object()
                || schema["required"]
                    .as_array()?
                    .iter()
                    .any(|key| args.get(key.as_str().unwrap()).is_none())
                || args
                    .as_object()?
                    .keys()
                    .any(|name| schema["properties"].get(name).is_none())
            {
                return Some(error(id, -32602, "Invalid tool arguments"));
            }
            match client.call(params["name"].as_str()?, args) {
                Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}],"isError":false}),
                Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
pub fn serve(client: Client) -> Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let response = match serde_json::from_str(&line) {
            Ok(msg) => handle(&client, msg),
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(v) = response {
            writeln!(out, "{v}")
                .and_then(|_| out.flush())
                .map_err(|e| e.to_string())?
        }
    }
    Ok(())
}
