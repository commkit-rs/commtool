//! Shared tool catalog and execution for MCP and IPC clients.
use crate::{Result, engine::Client};
use serde_json::{Value, json};
use std::{
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc::RecvTimeoutError,
    },
    thread,
    time::{Duration, Instant},
};

pub static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let mut list = vec![];
    let mut add = |name: &str, desc: &str, properties: Value, required: &[&str]| {
        list.push(json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    };
    let layer = json!({"type":"string","description":"Stable layer ID. For new layers choose 1-64 letters, digits, underscores or hyphens."});
    let text = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let pgn = json!({"type":"string","description":"J1939 parameter group number in hex, e.g. FECA. Data contains payload bytes only."});
    let can_id = json!({"type":"string","description":"Hex CAN ID. Use 3 digits for standard, 8 for extended."});
    let filters = json!({"type":["array","null"],"description":"CAN only. Null accepts all. Empty array subscribes only to transport traffic. Up to 16 hex ID and mask pairs. A mask of 7FF matches one standard ID, 1FFFFFFF one extended ID.",
                  "items":{"type":"object","required":["id","mask"],"additionalProperties":false,"properties":{"id":can_id,"mask":text}}});
    let rate = json!({"type":"integer","minimum":1,"maximum":u32::MAX});
    let timer = json!({"type":"integer","minimum":1,"maximum":3600000});
    let wait = json!({"type":"integer","minimum":0,"maximum":3600000,"description":"Caller wait budget in ms. Zero returns immediately. A wait timeout never resends or cancels a request."});
    let number = json!({"type":"integer","minimum":0});
    let hex = json!({"type":"string","description":"Hexadecimal bytes, whitespace optional"});
    let sid =
        json!({"type":"string","description":"Two hexadecimal SID digits or a J1939 PGN in hex"});
    let protocol =
        json!({"type":"string","enum":["UDS","KWP2000","OBD-II","J1939"],"default":"UDS"});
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
        "workspace_validate",
        "Validate a complete .ctcfg object and its CAN filters without changing the workspace or opening hardware.",
        json!({"workspace":{"type":"object"}}),
        &["workspace"],
    );
    add(
        "interface_configure",
        "Create or patch a CAN or UART layer. New layers require type and device from devices. Use interface for a multi-port key. Defaults are 500000 bit/s CAN, 115200 baud UART. Physical changes disconnect the interface. Use interface_connect separately.",
        json!({"layer":layer,"type":{"type":"string","enum":["CAN","UART"]},"name":text,
               "device":text,"interface":text,"rate":rate,"passive":flag,"fd":flag,"data_rate":rate,
               "filters":filters,
               "revision":number}),
        &["layer"],
    );
    add(
        "filters_configure",
        "Replace the raw CAN interface subscription live. Preserve transport subscriptions and active requests. Returns the configured filters, all layer stores, effective combined filters, monitor override and revision. To change ISO-TP filters use transport_configure with rx, tx and passive.",
        json!({"layer":layer,"filters":filters,"revision":number}),
        &["layer", "filters"],
    );
    add(
        "terminal_configure",
        "Create or edit a Terminal on a UART parent. Defaults to 80×24, 1000 history lines, CRLF, DEL backspace, direct input, local echo and automatic query replies off.",
        json!({"layer":layer,"parent":layer,"name":text,"passive":flag,"revision":number,
        "terminal":{"type":"object","additionalProperties":false,"properties":{
            "cols":{"type":"integer","minimum":2,"maximum":240},"rows":{"type":"integer","minimum":2,"maximum":100},
            "scrollback":{"type":"integer","minimum":0,"maximum":10000},"local_echo":flag,"replies":flag,"line_mode":flag,"backspace_del":flag,
            "enter":{"type":"string","enum":["CR","LF","CRLF"]}}}}),
        &["layer"],
    );
    add(
        "terminal_read",
        "Read rendered screen text and one-based cursor. Offset scrolls back by lines. Styled runs contain text, foreground, background, flags and width.",
        json!({"layer":layer,"offset":number,"styled":flag,"revision":number}),
        &["layer"],
    );
    add(
        "terminal_wait",
        "Wait for literal text in the visible screen. Returns matched and the screen. Default 1000 ms.",
        json!({"layer":layer,"text":text,"wait_ms":wait,"revision":number}),
        &["layer", "text"],
    );
    add(
        "terminal_write",
        "Send UTF-8 text, optionally as a paste or followed by the configured Enter. wait_ms waits for TX confirmation.",
        json!({"layer":layer,"text":text,"enter":flag,"paste":flag,"wait_ms":wait,"revision":number}),
        &["layer", "text"],
    );
    add(
        "terminal_key",
        "Send Enter, Escape, Tab, Backspace, ArrowUp/Down/Left/Right, Insert, Delete, Home, End, PageUp, PageDown, Ctrl+C etc. or F1–F12.",
        json!({"layer":layer,"key":text,"wait_ms":wait,"revision":number}),
        &["layer", "key"],
    );
    add(
        "terminal_clear",
        "Reset the local terminal screen and scrollback. Keeps the UART trace.",
        json!({"layer":layer,"revision":number}),
        &["layer"],
    );
    add(
        "transport_configure",
        "Create or patch an ISO-TP, J1939-TP or COBS channel. Supply type and parent interface ID on creation. ISO-TP requires CAN, defaults to TX 7E0 and RX 7E8, with independent fd (default false). J1939-TP uses CAN with assigned local tx and peer rx hex source addresses (defaults F9 and 00). J1939-TP defaults to classic J1939-21 even on an FD interface. Set fd=true on the transport for J1939-22. Set broadcast for global raw transport sends (BAM for long data). Diagnostic requests remain peer-specific. Supply pgn separately from data on J1939-TP. COBS requires UART. Passive channels only observe.",
        json!({"layer":layer,"type":{"type":"string","enum":["ISO-TP","COBS","J1939-TP"]},"name":text,
               "parent":layer,"tx":can_id,"rx":can_id,"broadcast":flag,"fd":flag,"passive":flag,"revision":number}),
        &["layer"],
    );
    add(
        "diagnostic_configure",
        "Create or patch a UDS, KWP2000, OBD-II or J1939 layer. Supply type and parent transport ID on creation. J1939 requires J1939-TP. Both ISO-TP and COBS support multiple diagnostic layers sharing one request slot. Configure first response and total deadlines in ms. UDS/KWP2000 tester present uses message (UDS default 3E 00, KWP2000 default 3E) and interval (default 2000 ms). Start it separately.",
        json!({"layer":layer,"type":{"type":"string","enum":["UDS","KWP2000","OBD-II","J1939"]},"name":text,
               "parent":layer,"passive":flag,"no_response_timeout_ms":timer,"timeout_ms":timer,
               "message":hex,"interval":timer,"revision":number}),
        &["layer"],
    );
    add(
        "layer_status",
        "Inspect layer settings, inherited passive mode, connection, children, requests and current trace cursor (latest).",
        json!({"layer":layer,"revision":number}),
        &["layer"],
    );
    add(
        "layer_remove",
        "Remove a layer. Set cascade=true to also remove descendants. Empty loggers are removed.",
        json!({"layer":layer,"cascade":flag,"revision":number}),
        &["layer"],
    );
    add(
        "workspace_apply",
        "Apply a complete v1 workspace with optimistic revision check. New or physically changed devices start disconnected. Use the current workspace as template.",
        json!({"workspace":{"type":"object","description":"version 1, name, nodes and logs arrays. Optional device_names maps device IDs to names. CAN/UART nodes use device, interface (local key, default empty) and rate. Add one root per selected interface. ISO-TP uses a CAN parent, tx and rx. J1939-TP uses a CAN parent, local tx and peer rx hex addresses and accepts J1939 diagnostic children. A UART accepts one COBS and one Terminal. ISO-TP and COBS both accept multiple UDS, KWP2000 and OBD-II layers. Each node has a unique id, name, type and optional passive flag."},"revision":number}),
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
            "Inspect configured and effective CAN filters for any layer on a CAN stack. Use filters_configure on root to edit. A monitor temporarily opens both ID formats.",
        ),
    ] {
        add(
            name,
            desc,
            json!({"layer":layer,"revision":number}),
            &["layer"],
        )
    }
    add(
        "services",
        "Provide service (two hex digits, or requested hex PGN for J1939) for named fields, defaults and widths in wire order. Omit it for the whole UDS, KWP2000, OBD-II or J1939 catalog as [SID,name,field...]. Each field is label:default:width where ? indicates optional, d means DID list and omitted width is variable.",
        json!({"protocol":protocol,"service":sid}),
        &[],
    );
    add(
        "j1939_decode",
        "Decode a J1939 message. Example pgn FECA with data 00 FF 00 00 00 00 FF FF.",
        json!({"pgn":pgn,"data":hex}),
        &["pgn", "data"],
    );
    add(
        "obd_decode",
        "Analyze a complete OBD-II request or response offline. Supply hex application bytes, e.g. 41 0C 1A F8, without CAN ID, ISO-TP header or padding.",
        json!({"data":hex}),
        &["data"],
    );
    add(
        "encode",
        "Validate a UDS (default), KWP2000, OBD-II or J1939 request without transmitting.",
        json!({"protocol":protocol,"service":sid,"fields":fields}),
        &["service", "fields"],
    );
    add(
        "send",
        "Send hex data on any active layer. CAN also requires can_id. J1939-TP requires pgn. J1939 diagnostics send Request (EA00) with the requested PGN as three little-endian payload bytes. Diagnostics can instead use service and fields. Returns acceptance plus an after cursor for receive. Set wait_ms to wait for confirmed frame/message TX (seq), or the matched diagnostic outcome. Defaults to asynchronous.",
        json!({"layer":layer,"data":hex,"can_id":can_id,"pgn":pgn,"service":sid,"fields":fields,"revision":number,"wait_ms":wait}),
        &["layer"],
    );
    add(
        "diagnostic_request",
        "Send one UDS, KWP2000, OBD-II or J1939 request and await its matched result including response data and any NRC. Use raw data OR service and ordered fields. For J1939, service is the requested hex PGN or data is its three little-endian bytes. Default wait_ms 10000. If waiting, continue with request_result using request. Never repeat a send just to poll.",
        json!({"layer":layer,"data":hex,"service":sid,"fields":fields,"revision":number,"wait_ms":wait}),
        &["layer"],
    );
    add(
        "tester_present",
        "Start or stop the configured periodic message on a UDS or KWP2000 layer.",
        json!({"layer":layer,"enabled":flag,"revision":number}),
        &["layer", "enabled"],
    );
    add(
        "request_result",
        "Get the state or outcome of a diagnostic request.",
        json!({"layer":layer,"request":number,"wait_ms":wait,"revision":number}),
        &["layer", "request"],
    );
    add(
        "trace_read",
        "Read trace entries in sequence order. Backfilled entries can have earlier timestamps. Page with the returned cursor as after. Check lost for evicted records.",
        json!({"after":number,"limit":number,"layers":{"type":"array","items":layer},"dir":{"type":"string","enum":["RX","TX","ERR","INFO"]},
               "can_id":can_id,"pgn":pgn,"prefix":hex,"request":number,"wait_ms":wait,"revision":number}),
        &[],
    );
    add(
        "receive",
        "Wait for a frame, transport message or diagnostic event on one layer. Defaults to RX, from now, one event, 1000 ms. Pass after from send or a previous cursor to include already-arrived events. Optional payload prefix, PGN and CAN ID filters. Empty events on timeout.",
        json!({"layer":layer,"after":number,"limit":number,"dir":{"type":"string","enum":["RX","TX","ERR","INFO"]},
               "can_id":can_id,"pgn":pgn,"prefix":hex,"request":number,"wait_ms":wait,"revision":number}),
        &["layer"],
    );
    add(
        "can_monitor",
        "Open a separate all-ID CAN monitor, then read, pause, play, learn masks, stop learning, clear masks or close. Rows sorted numerically. Each byte is [value,mask,recent_changed_bits,direction] where direction is -1, 0 or 1. Time and interval in microseconds. Expiration 0 keeps all IDs. Close to release filters.",
        json!({"layer":layer,"revision":number,"action":{"type":"string","enum":["open","read","pause","play","learn","stop","clear","close"]},
               "granularity":{"type":"string","enum":["bit","byte"]},"duration_ms":timer,"keep_ms":timer,
               "expiration_ms":number,"hide":flag,"start":number,"limit":number}),
        &["layer"],
    );
    add(
        "trace_inspect",
        "Get a message and all its backing frames. Missing records have expired.",
        json!({"seq":number}),
        &["seq"],
    );
    list
});

pub fn lookup(name: &str) -> Option<&'static Value> {
    TOOLS.iter().find(|t| t["name"] == name)
}

// Enforce the types, required fields, enums and ranges used by the catalog.
// Layer relationships and protocol-specific checks stay in the engine.
fn validate(schema: &Value, value: &Value, path: &str) -> Result<()> {
    let kind = match value {
        Value::Bool(_) => "boolean",
        Value::String(_) => "string",
        Value::Number(n) if n.is_u64() => "integer",
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::Null => "null",
        _ => return Err(format!("{path} must be a non-negative integer")),
    };
    let ty = &schema["type"];
    if ty != kind
        && !ty
            .as_array()
            .is_some_and(|types| types.iter().any(|s| s == kind))
    {
        return Err(format!("{path} must have type {ty}"));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        return Err(format!("{path} must be one of {}", schema["enum"]));
    }
    if let Some(n) = value.as_u64() {
        let min = schema["minimum"].as_u64().unwrap_or(0);
        let max = schema["maximum"].as_u64().unwrap_or(u64::MAX);
        if !(min..=max).contains(&n) {
            return Err(format!("{path} must be in {min}..={max}"));
        }
    }
    if let Some(list) = value.as_array() {
        for (i, item) in list.iter().enumerate() {
            validate(&schema["items"], item, &format!("{path}[{i}]"))?;
        }
    }
    if let Some(obj) = value.as_object()
        && let Some(properties) = schema["properties"].as_object()
    {
        for key in schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !obj.contains_key(key) {
                return Err(format!("Missing {path}.{key}"));
            }
        }
        for (key, v) in obj {
            let spec = properties
                .get(key)
                .ok_or_else(|| format!("Unknown argument {path}.{key}"))?;
            validate(spec, v, &format!("{path}.{key}"))?;
        }
    }
    Ok(())
}

pub fn wait_ms(name: &str, args: &Value) -> u64 {
    args["wait_ms"].as_u64().unwrap_or(match name {
        "diagnostic_request" => 10_000,
        "receive" | "terminal_wait" => 1_000,
        _ => 0,
    })
}

pub fn call(client: &Client, name: &str, mut args: Value, cancelled: &AtomicBool) -> Result<Value> {
    let tool = lookup(name).ok_or_else(|| format!("Unknown tool {name}"))?;
    validate(&tool["inputSchema"], &args, name)?;
    let wait = wait_ms(name, &args);
    let deadline = Instant::now() + Duration::from_millis(wait);
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let check = || {
        if cancelled.load(Ordering::Relaxed) {
            Err("Wait cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    check()?;
    let mut sent = None;
    let mut method = name;
    if matches!(
        name,
        "send" | "diagnostic_request" | "terminal_write" | "terminal_key"
    ) {
        let (mut ack, receipt) = client.submit(args.clone(), name == "diagnostic_request")?;
        if wait == 0 {
            return Ok(ack);
        }
        if ack["request"].is_null() {
            loop {
                check()?;
                match receipt.recv_timeout(remaining().min(Duration::from_millis(50))) {
                    Ok(result) => {
                        ack["seq"] = json!(result?);
                        ack["status"] = json!("transmitted");
                        return Ok(ack);
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("Link closed before TX confirmation".into());
                    }
                    Err(RecvTimeoutError::Timeout) if remaining().is_zero() => {
                        ack["status"] = json!("unconfirmed");
                        return Ok(ack);
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                }
            }
        }
        method = "request_result";
        args = json!({"layer":args["layer"], "request":ack["request"]});
        sent = Some(ack);
    }
    if !matches!(
        method,
        "request_result" | "trace_read" | "receive" | "terminal_wait"
    ) {
        return client.call(method, args);
    }
    let mut lost = 0u64;
    loop {
        check()?;
        let mut result = client.call(method, args.clone())?;
        if method == "terminal_wait" {
            let matched = result["text"]
                .as_str()
                .unwrap_or_default()
                .contains(args["text"].as_str().unwrap_or_default());
            if matched || remaining().is_zero() {
                result["matched"] = json!(matched);
                return Ok(result);
            }
        } else if method == "request_result" {
            if result["status"] != "waiting" || remaining().is_zero() {
                if let Some(ack) = sent {
                    result["sent"] = ack["data"].clone();
                    if let Some(pgn) = ack.get("pgn") {
                        result["sent_pgn"] = pgn.clone();
                    }
                    result["after"] = ack["after"].clone();
                }
                return Ok(result);
            }
        } else {
            lost = lost.saturating_add(result["lost"].as_u64().unwrap_or(0));
            if result["events"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
                || remaining().is_zero()
            {
                result["lost"] = json!(lost);
                return Ok(result);
            }
            args["after"] = result["cursor"].clone();
            if result["cursor"] != result["latest"] {
                continue;
            }
        }
        thread::sleep(remaining().min(Duration::from_millis(5)));
    }
}
