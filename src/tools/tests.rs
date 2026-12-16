use super::*;

fn run(c: &Client, name: &str, args: Value) -> Result<Value> {
    call(c, name, args, &AtomicBool::new(false))
}

#[test]
fn patch_stack_and_remove_branch_without_changing_siblings() {
    let c = Client::spawn();
    let invoke = |name, args| run(&c, name, args).unwrap();
    invoke(
        "interface_configure",
        json!({"layer":"can","type":"CAN","device":"virtual-board:1","interface":"can1","fd":true,"filters":[]}),
    );
    invoke(
        "interface_configure",
        json!({"layer":"serial","type":"UART","device":"virtual-board:1","interface":"uart"}),
    );
    invoke(
        "transport_configure",
        json!({"layer":"tp","type":"ISO-TP","parent":"can","tx":"701","rx":"709"}),
    );
    invoke(
        "diagnostic_configure",
        json!({"layer":"diag","type":"KWP2000","parent":"tp","name":"Motor"}),
    );
    invoke("device_connect", json!({"device":"virtual-board:1"}));
    let r = invoke(
        "diagnostic_configure",
        json!({"layer":"diag","interval":3000,"revision":4}),
    );
    assert_eq!(r["connected"], true);
    assert_eq!(r["layer"]["name"], "Motor");
    assert_eq!(r["revision"], 5);
    let desc = invoke("services", json!({"protocol":"KWP2000","service":"21"}));
    assert_eq!(desc["fields"][1]["optional"], true);
    let response = invoke(
        "diagnostic_request",
        json!({"layer":"diag","service":"21","fields":["7A","",""]}),
    );
    assert_eq!(response["status"], "positive");
    assert_eq!(response["data"], "61 7A 42");
    let trace = invoke(
        "trace_read",
        json!({"request":response["request"],"layers":["diag"],"dir":"RX"}),
    );
    assert_eq!(trace["events"].as_array().unwrap().len(), 1);
    assert!(run(&c, "layer_remove", json!({"layer":"can"})).is_err());
    assert!(
        run(
            &c,
            "diagnostic_configure",
            json!({"layer":"diag","revision":3,"passive":true})
        )
        .is_err()
    );
    assert!(
        run(
            &c,
            "interface_configure",
            json!({"layer":"can","filters":[{"id":"200","mask":"FFFF"}]})
        )
        .is_err()
    );
    assert!(
        run(
            &c,
            "transport_configure",
            json!({"layer":"tp","parent":"serial"})
        )
        .is_err()
    );
    assert!(
        run(
            &c,
            "diagnostic_configure",
            json!({"layer":"diag","passive":"false"})
        )
        .is_err()
    );
    assert!(
        run(
            &c,
            "send",
            json!({"layer":"diag","service":"21","data":"3E","fields":[]})
        )
        .is_err()
    );
    assert!(run(&c, "diagnostic_request", json!({"layer":"tp","data":"3E"})).is_err());
    assert_eq!(invoke("workspace_state", json!({}))["revision"], 5);
    invoke("transport_configure", json!({"layer":"tp","passive":true}));
    assert_eq!(
        invoke("layer_status", json!({"layer":"diag"}))["effective_passive"],
        true
    );
    assert!(run(&c, "send", json!({"layer":"diag","data":"3E"})).is_err());
    let removed = invoke("layer_remove", json!({"layer":"can","cascade":true}));
    assert_eq!(removed["removed"], json!(["can", "tp", "diag"]));
    assert_eq!(
        invoke("layer_status", json!({"layer":"serial"}))["connected"],
        true
    );
}

#[test]
fn uart_cobs_and_uds_have_separate_results() {
    let c = Client::spawn();
    let invoke = |name, args| run(&c, name, args).unwrap();
    invoke(
        "interface_configure",
        json!({"layer":"u","type":"UART","device":"virtual-uart:1"}),
    );
    invoke(
        "transport_configure",
        json!({"layer":"c","type":"COBS","parent":"u"}),
    );
    invoke(
        "diagnostic_configure",
        json!({"layer":"d","type":"UDS","parent":"c","no_response_timeout_ms":50}),
    );
    invoke("interface_connect", json!({"layer":"u"}));
    let raw = invoke("send", json!({"layer":"u","data":"01 00","wait_ms":500}));
    let tx = invoke("send", json!({"layer":"c","data":"3E 00","wait_ms":500}));
    let event = invoke("trace_inspect", json!({"seq":tx["seq"]}));
    assert_eq!(event["event"]["id"], "c");
    assert_eq!(event["frames"][0]["data"], "02 3E 01 00");
    assert_ne!(raw["seq"], event["frames"][0]["seq"]);
    let rx = invoke(
        "receive",
        json!({"layer":"c","after":tx["after"],"prefix":"7e"}),
    );
    assert_eq!(rx["events"][0]["data"], "7E 00");
    let idle = invoke(
        "receive",
        json!({"layer":"c","after":rx["cursor"],"wait_ms":5}),
    );
    assert_eq!(idle["events"], json!([]));
    let pending = invoke(
        "diagnostic_request",
        json!({"layer":"d","data":"3E 80","wait_ms":1}),
    );
    assert_eq!(pending["status"], "waiting");
    let reply = invoke(
        "request_result",
        json!({"layer":"d","request":pending["request"],"wait_ms":500}),
    );
    assert_eq!(reply["status"], "suppressed");
}

#[test]
fn monitor_and_workspace_preview_are_isolated() {
    let c = Client::spawn();
    let invoke = |name, args| run(&c, name, args).unwrap();
    let state = c.call("demo", json!({})).unwrap();
    invoke(
        "workspace_validate",
        json!({"workspace":state["workspace"]}),
    );
    assert_eq!(invoke("workspace_state", json!({})), state);
    c.call("monitor_open", json!({"layer":"a"})).unwrap();
    invoke("can_monitor", json!({"layer":"a","action":"open"}));
    invoke("can_monitor", json!({"layer":"a","action":"pause"}));
    invoke(
        "virtual_receive",
        json!({"layer":"a","can_id":"200","data":"12"}),
    );
    assert_eq!(invoke("can_monitor", json!({"layer":"a"}))["total"], 0);
    assert_eq!(
        c.call("monitor_update", json!({"layer":"a"})).unwrap()["total"],
        1
    );
    c.close_agent_monitors().unwrap();
    assert!(run(&c, "can_monitor", json!({"layer":"a"})).is_err());
    assert_eq!(invoke("filters", json!({"layer":"a"}))["monitoring"], true);
    c.call("monitor_close", json!({"layer":"a"})).unwrap();
    assert_eq!(invoke("filters", json!({"layer":"a"}))["monitoring"], false);
}

#[test]
fn live_filters_survive_multiple_monitor_owners() {
    let c = Client::spawn();
    c.call("demo", json!({})).unwrap();
    let other = c.peer();
    let view = || run(&c, "filters", json!({"layer":"d"})).unwrap();
    let edit = |args| run(&c, "filters_configure", args);
    for peer in [&c, &other] {
        run(peer, "can_monitor", json!({"layer":"a","action":"open"})).unwrap();
    }
    let revision = view()["revision"].clone();
    let filters = json!([{"id":"340","mask":"7F0"},{"id":"00000345","mask":"1FFFFFFF"}]);
    let updated = edit(json!({"layer":"a","revision":revision,"filters":filters})).unwrap();
    assert_eq!(updated["monitoring"], true);
    assert_eq!(updated["combined"][0]["mask"], "000");
    assert_ne!(updated["reduced"], updated["combined"]);
    assert!(edit(json!({"layer":"a","revision":revision,"filters":null})).is_err());
    assert!(edit(json!({"layer":"a","filters":[{"id":"345","mask":"FFF"}]})).is_err());
    assert!(edit(json!({"layer":"t","filters":[]})).is_err());
    assert_eq!(view(), updated);
    c.close_agent_monitors().unwrap();
    assert_eq!(view()["monitoring"], true);
    run(&other, "can_monitor", json!({"layer":"a"})).unwrap();
    other.close_agent_monitors().unwrap();
    let restored = view();
    assert_eq!(restored["filters"], filters);
    assert_eq!(restored["monitoring"], false);
    assert_eq!(restored["combined"], updated["reduced"]);
    assert_eq!(restored["applied"], true);
    let accepted = |id: &str| {
        let v = run(
            &c,
            "virtual_receive",
            json!({"layer":"a","can_id":id,"data":"12"}),
        )
        .unwrap();
        v["latest"] != v["after"]
    };
    assert!(accepted("34A"));
    assert!(!accepted("35A"));
    assert!(accepted("00000345"));
    assert!(!accepted("00000346"));
    edit(json!({"layer":"a","filters":[]})).unwrap();
    assert!(!accepted("34A"));
    assert!(accepted("18DAF910"));
    edit(json!({"layer":"a","filters":null})).unwrap();
    assert!(accepted("35A"));
}
