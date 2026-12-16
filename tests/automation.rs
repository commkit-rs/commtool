use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

const EXE: &str = env!("CARGO_BIN_EXE_commtool");

struct Host {
    process: std::process::Child,
    name: String,
}

impl Host {
    fn start(suffix: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("test-{suffix}-{nonce}");
        let process = Command::new(EXE)
            .args(["--ipc", &name, "--demo"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut host = Self { process, name };
        let mut line = String::new();
        BufReader::new(host.process.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.starts_with("Listening"), "{line}");
        host
    }

    fn call(&self, method: &str, params: Value) -> Value {
        let mut child = Command::new(EXE)
            .args(["--attach", &self.name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(reply.get("result").is_some(), "{reply}");
        reply["result"].clone()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        #[cfg(unix)]
        if let Some(home) = std::env::home_dir() {
            let _ =
                std::fs::remove_file(home.join(".commtool").join(format!("{}.sock", self.name)));
        }
    }
}

#[test]
fn ipc_reconnect_keeps_filters_and_stack_alive() {
    let host = Host::start("persist");
    let filters = json!([{"id":"340","mask":"7F0"}]);
    let view = host.call("filters_configure", json!({"layer":"a","filters":filters}));
    assert_eq!(view["applied"], true);
    assert_eq!(
        host.call("filters", json!({"layer":"d"}))["filters"],
        filters
    );
    let frame = host.call(
        "send",
        json!({"layer":"a","can_id":"345","data":"12","wait_ms":1000}),
    );
    assert_eq!(frame["status"], "transmitted");
    let tx = host.call("send", json!({"layer":"t","data":"3E 00","wait_ms":1000}));
    let rx = host.call("receive", json!({"layer":"t","after":tx["after"]}));
    assert_eq!(rx["events"][0]["data"], "7E 00");
    let reply = host.call("diagnostic_request", json!({"layer":"d","data":"22 69 6A"}));
    assert_eq!(reply["status"], "positive");
}

#[test]
fn mcp_stdio_can_wait_inject_cancel_and_continue() {
    exercise_mcp(&["--mcp", "--demo"]);
}

#[test]
fn mcp_attached_can_wait_inject_cancel_and_continue() {
    let host = Host::start("mcp");
    exercise_mcp(&["--mcp", "--attach", &host.name]);
    assert_eq!(
        host.call("layer_status", json!({"layer":"a"}))["connected"],
        true
    );
}

fn exercise_mcp(args: &[&str]) {
    let mut child = Command::new(EXE)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut read = || serde_json::from_str::<Value>(&output.next().unwrap().unwrap()).unwrap();
    let call = |id: u64, name: &str, args: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
    writeln!(input,"{}",json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}})).unwrap();
    assert_eq!(read()["result"]["serverInfo"]["name"], "commtool");
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
    )
    .unwrap();
    let tools = read();
    let list = tools["result"]["tools"].as_array().unwrap();
    for name in [
        "interface_configure",
        "transport_configure",
        "diagnostic_configure",
        "can_monitor",
        "filters_configure",
        "receive",
        "diagnostic_request",
    ] {
        assert!(list.iter().any(|t| t["name"] == name));
    }
    writeln!(
        input,
        "{}",
        call(
            2,
            "receive",
            json!({"layer":"a","can_id":"321","wait_ms":2000})
        )
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        call(
            3,
            "virtual_receive",
            json!({"layer":"a","can_id":"321","data":"CA FE"})
        )
    )
    .unwrap();
    let mut replies = [read(), read()];
    replies.sort_by_key(|r| r["id"].as_u64().unwrap());
    assert_eq!(
        replies[0]["result"]["structuredContent"]["events"][0]["data"],
        "CA FE"
    );
    assert_eq!(replies[1]["result"]["structuredContent"]["received"], true);
    writeln!(
        input,
        "{}",
        call(4, "receive", json!({"layer":"a","wait_ms":30000}))
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":4}})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        call(
            5,
            "diagnostic_request",
            json!({"layer":"d","data":"22 FF FF"})
        )
    )
    .unwrap();
    let response = read();
    assert_eq!(response["id"], 5);
    assert_eq!(response["result"]["structuredContent"]["nrc"], "31");
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(output.next().is_none());
}
