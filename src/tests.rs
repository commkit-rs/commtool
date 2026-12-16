use crate::{
    config::{Kind, Layer, Workspace, bytes, can_id},
    diag::{self, Exchange},
    engine::{Client, Engine},
    mcp,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn bench() -> Engine {
    let mut e = Engine::new();
    e.call("demo", json!({})).unwrap();
    e
}
fn pump(e: &mut Engine, ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        if !e.poll() {
            std::thread::sleep(Duration::from_micros(250))
        }
    }
}
fn events(e: &mut Engine) -> Vec<Value> {
    e.call("trace_read", json!({})).unwrap()["events"]
        .as_array()
        .unwrap()
        .clone()
}
fn inject(e: &mut Engine, id: &str, data: &str) {
    e.call(
        "virtual_receive",
        json!({"layer":"a","can_id":id,"data":data}),
    )
    .unwrap();
}
#[test]
fn multiple_interfaces_share_a_device_and_preserve_sibling_connections() {
    let mut w = Workspace::demo();
    let id = "virtual-board:1";
    w.device_names.insert(id.into(), "Bench module".into());
    for (index, key) in [(0, "can0"), (4, "can1"), (5, "uart")] {
        w.nodes[index].device = id.into();
        w.nodes[index].interface = key.into();
    }
    let mut e = Engine::new();
    let loaded = e.call("workspace_load", json!({"workspace":w})).unwrap();
    assert_eq!(loaded["workspace"], json!(w));
    let mut invalid = w.clone();
    invalid.nodes[4].interface = "can0".into();
    assert!(invalid.validate().is_err());
    invalid.nodes[4].interface = "uart".into();
    assert!(invalid.validate().is_err());
    invalid.nodes[5].interface = "can2".into();
    assert!(invalid.validate().is_err());
    let group = json!({"device":id});
    let state = e.call("device_connect", group.clone()).unwrap();
    assert!(
        state["buses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["connected"] == true)
    );
    let state = e
        .call("interface_disconnect", json!({"layer":"a"}))
        .unwrap();
    assert_eq!(state["buses"][0]["connected"], false);
    assert_eq!(state["buses"][1]["connected"], true);
    assert_eq!(state["buses"][2]["connected"], true);
    e.call(
        "virtual_receive",
        json!({"layer":"b","can_id":"123","data":"01"}),
    )
    .unwrap();
    assert_eq!(events(&mut e)[0]["id"], "b");
    w.nodes[4].rate = 250000;
    let state = e.call("workspace_apply", json!({"workspace":w})).unwrap();
    assert_eq!(state["buses"][1]["connected"], false);
    assert_eq!(state["buses"][2]["connected"], true);
    e.call("device_connect", group.clone()).unwrap();
    let state = e.call("device_disconnect", group).unwrap();
    assert!(
        state["buses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["connected"] == false)
    );
}
#[test]
fn j2534_supports_classic_can_with_passive_children() {
    for device in ["j2534:04.04:Example", "j2534:05.00:Example:Adapter 1"] {
        let mut w = Workspace::demo();
        w.nodes[0].device = device.into();
        w.validate().unwrap();
        let saved = serde_json::to_vec(&w).unwrap();
        assert_eq!(serde_json::from_slice::<Workspace>(&saved).unwrap(), w);
        w.nodes[0].fd = true;
        assert!(w.validate().is_err());
        w.nodes[0].fd = false;
        w.nodes[0].passive = true;
        assert!(w.validate().is_err());
    }
}
#[test]
fn config_roundtrip_and_rejection() {
    let w = Workspace::demo();
    w.validate().unwrap();
    let decoded: Workspace = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    assert_eq!(decoded, w);
    let mut e = bench();
    for (key, value) in [
        ("parent", "m"),
        ("id", "d"),
        ("rx", "ZZ"),
        ("tx", "18DAF911"),
    ] {
        let mut next = json!(w);
        next["nodes"][3][key] = value.into();
        assert!(
            e.call("workspace_apply", json!({"workspace":next}))
                .is_err()
        );
        assert_eq!(e.ws, w)
    }
    assert!(
        e.call("workspace_apply", json!({"revision":0,"workspace":w}))
            .is_err()
    );
    e.call("workspace_load", json!({"workspace":w})).unwrap();
    assert!(
        e.call("send", json!({"layer":"a","can_id":"123","data":"00"}))
            .is_err()
    );
}
#[test]
fn column_preferences_are_per_view_and_do_not_reset_busy_channels() {
    let mut e = bench();
    let req = e.call("send", json!({"layer":"d","data":"3E 00"})).unwrap();
    let mut w = json!(e.ws);
    w["columns"] = json!({"a":["ascii","hex"],"d":["service","ascii"],"l1":["layer","bytes"],"#all":["dir","ascii"]});
    let state = e.call("workspace_apply", json!({"workspace":w})).unwrap();
    assert_eq!(state["workspace"]["columns"], w["columns"]);
    for invalid in [
        json!({"a":[]}),
        json!({"a":["ascii","ascii"]}),
        json!({"t":["service"]}),
        json!({"missing":["ascii"]}),
    ] {
        let mut bad = w.clone();
        bad["columns"] = invalid;
        assert!(e.call("workspace_apply", json!({"workspace":bad})).is_err());
    }
    pump(&mut e, 30);
    assert_eq!(
        e.call(
            "request_result",
            json!({"layer":"d","request":req["request"]})
        )
        .unwrap()["status"],
        "positive"
    );
}
#[test]
fn classic_and_fd_transports_share_the_same_interface_and_ids() {
    let mut e = bench();
    let mut ws = e.ws.clone();
    ws.nodes[3].fd = true;
    ws.nodes[3].passive = false;
    ws.nodes[3].tx = ws.nodes[1].tx.clone();
    ws.nodes[3].rx = ws.nodes[1].rx.clone();
    assert!(ws.validate().is_err());
    ws.nodes[0].fd = true;
    e.configure(ws, false).unwrap();
    e.call("interface_connect", json!({"layer":"a"})).unwrap();
    let req = e.call("send", json!({"layer":"d","data":"3E 00"})).unwrap();
    e.call("send", json!({"layer":"m","data":"10 01"})).unwrap();
    pump(&mut e, 30);
    let log = events(&mut e);
    for (layer, fd, size) in [("t", false, 8), ("m", true, 64)] {
        let messages: Vec<_> = log.iter().filter(|e| e["id"] == layer).collect();
        assert_eq!(messages.len(), 2);
        for msg in messages {
            let frame = &log[msg["frames"][0].as_u64().unwrap() as usize - 1];
            assert_eq!(frame["fd"], fd);
            assert_eq!(frame["brs"], fd);
            assert_eq!(
                frame["data"].as_str().unwrap().split_whitespace().count(),
                size
            );
        }
    }
    assert_eq!(
        e.call(
            "request_result",
            json!({"layer":"d","request":req["request"]})
        )
        .unwrap()["status"],
        "positive"
    );
    let mut ws = e.ws.clone();
    ws.nodes[3].rx = "18DAF911".into();
    ws.nodes[1].fd = true;
    ws.nodes[2].interval = 10;
    e.configure(ws, false).unwrap();
    e.call("tester_present", json!({"layer":"d","enabled":true}))
        .unwrap();
    pump(&mut e, 35);
    let rows = events(&mut e);
    let periodic = rows.iter().find(|r| r["note"] == "Periodic").unwrap();
    assert_eq!(
        rows[periodic["frames"][0].as_u64().unwrap() as usize - 1]["fd"],
        true
    );
}
#[test]
fn can_monitor_tracks_only_its_bus_and_restores_filters() {
    let mut e = bench();
    let mut ws = json!(e.ws);
    ws["nodes"][0]["filters"] = json!([]);
    e.call("workspace_apply", json!({"workspace":ws})).unwrap();
    let args = json!({"layer":"a"});
    let before = e.call("filters", args.clone()).unwrap();
    for layer in ["u", "t", "d"] {
        assert!(e.call("monitor_open", json!({"layer":layer})).is_err());
    }
    e.call("monitor_open", args.clone()).unwrap();
    let open = e.call("filters", args.clone()).unwrap();
    assert_eq!(open["combined"].as_array().unwrap().len(), 2);
    assert_eq!(open["stores"], before["stores"]);
    inject(&mut e, "456", "AA");
    inject(&mut e, "00000123", "00");
    inject(&mut e, "123", "08");
    inject(&mut e, "000000FF", "FF");
    assert!(events(&mut e).is_empty());
    e.call(
        "virtual_receive",
        json!({"layer":"b","can_id":"321","data":"00"}),
    )
    .unwrap();
    e.call("send", json!({"layer":"a","can_id":"123","data":"07"}))
        .unwrap();
    for _ in 0..5 {
        e.poll();
    }
    let page = e.call("monitor_update", args.clone()).unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["000000FF", "123", "00000123", "456"]
    );
    assert_eq!(rows[1]["count"], 2);
    assert_eq!(rows[1]["dir"], "TX");
    assert_eq!(rows[1]["time"], events(&mut e).last().unwrap()["time"]);
    e.call("monitor_close", args.clone()).unwrap();
    assert_eq!(e.call("filters", args).unwrap(), before);
}
#[test]
fn filter_reduction_and_membership() {
    let mut e = bench();
    let view = e.call("filters", json!({"layer":"d"})).unwrap();
    assert_eq!(view["combined"].as_array().unwrap().len(), 2);
    assert_eq!(view["stores"][1]["inherited_by"], json!(["d"]));
    assert_eq!(view["stores"][2]["filters"].as_array().unwrap().len(), 2);
    let mut ws = json!(e.ws);
    ws["nodes"][0]["filters"] = json!([]);
    e.call("workspace_apply", json!({"workspace":ws})).unwrap();
    let view = e.call("filters", json!({"layer":"a"})).unwrap();
    assert_eq!(view["applied"], true);
    assert_eq!(view["combined"].as_array().unwrap().len(), 3);
    inject(&mut e, "345", "01 34");
    assert!(events(&mut e).is_empty());
    ws["nodes"][0]["filters"] = json!([{"id":"340","mask":"7F0"}]);
    e.call("workspace_apply", json!({"workspace":ws})).unwrap();
    inject(&mut e, "345", "01 34");
    inject(&mut e, "350", "01 35");
    assert_eq!(events(&mut e).len(), 1);
    ws["nodes"][0]["filters"] = json!([{"id":"345","mask":"FFFF"}]);
    assert!(e.call("workspace_apply", json!({"workspace":ws})).is_err());
}
#[test]
fn monitor_reassembles_both_halves_without_writes() {
    let mut e = bench();
    inject(&mut e, "18DA11F9", "03 22 69 6A CC CC CC CC");
    inject(&mut e, "18DAF911", "10 09 62 69 6A 01 02 03");
    for _ in 0..8 {
        e.poll();
    }
    inject(&mut e, "18DA11F9", "30 00 00 CC CC CC CC CC");
    inject(&mut e, "18DAF911", "21 04 05 06 CC CC CC CC");
    for _ in 0..8 {
        e.poll();
    }
    let log = events(&mut e);
    assert!(log.iter().all(|v| v["dir"] == "RX"));
    assert_eq!(log[1]["id"], "m");
    assert_eq!(log[1]["data"], "22 69 6A");
    let last = log.last().unwrap();
    assert_eq!(last["data"], "62 69 6A 01 02 03 04 05 06");
    assert_eq!(last["frames"].as_array().unwrap().len(), 3);
    assert!(e.call("send", json!({"layer":"m","data":"3E 00"})).is_err());
    e.call("send", json!({"layer":"t","data":"3E 00"})).unwrap();
    e.poll();
    e.poll();
    assert!(
        events(&mut e)
            .iter()
            .any(|r| r["dir"] == "TX" && r["id"] == "t")
    );
}
#[test]
fn passive_copy_observes_local_tx_without_sending_extra_flow_control() {
    let mut e = bench();
    let mut cfg = json!(e.ws);
    cfg["nodes"][3]["tx"] = json!("18DA10F9");
    cfg["nodes"][3]["rx"] = json!("18DAF910");
    e.call("workspace_apply", json!({"workspace":cfg})).unwrap();
    e.call(
        "send",
        json!({"layer":"d","service":"22","fields":["696A 696A 696A 696A"]}),
    )
    .unwrap();
    pump(&mut e, 40);
    let rows = events(&mut e);
    let tap: Vec<_> = rows.iter().filter(|r| r["id"] == "m").collect();
    assert_eq!(tap.len(), 2);
    assert_eq!(tap[0]["dir"], "TX");
    assert_eq!(tap[1]["dir"], "RX");
    assert_eq!(tap[1]["frames"].as_array().unwrap().len(), 5);
    assert_eq!(
        rows.iter()
            .filter(|r| r["id"] == "a"
                && r["dir"] == "TX"
                && r["data"].as_str().unwrap().starts_with("30 "))
            .count(),
        1
    );
}
#[test]
fn passive_parent_blocks_every_send_path() {
    let mut e = bench();
    let mut w = json!(e.ws);
    w["nodes"][0]["passive"] = json!(true);
    e.call("workspace_apply", json!({"workspace":w})).unwrap();
    e.call("interface_connect", json!({"layer":"a"})).unwrap();
    for id in ["a", "d", "t", "m"] {
        assert!(
            e.call("send", json!({"layer":id,"can_id":"123","data":"3E 00"}))
                .is_err()
        )
    }
    assert!(
        e.call("tester_present", json!({"layer":"d","enabled":true}))
            .is_err()
    );
    inject(&mut e, "18DAF910", "10 09 62 69 6A 01 02 03");
    for _ in 0..5 {
        e.poll();
    }
    assert!(events(&mut e).iter().all(|r| r["dir"] != "TX"))
}
#[test]
fn segmented_requests_and_trace_inspection() {
    let mut e = bench();
    let sent = e
        .call(
            "send",
            json!({"layer":"d","service":"22","fields":["696A 696A 696A 696A"]}),
        )
        .unwrap();
    assert!(e.call("send", json!({"layer":"d","data":"3E 00"})).is_err());
    pump(&mut e, 35);
    let result = e
        .call(
            "request_result",
            json!({"layer":"d","request":sent["request"]}),
        )
        .unwrap();
    assert_eq!(result["status"], "positive");
    let rows = events(&mut e);
    assert!(
        rows.windows(2)
            .all(|w| w[0]["time"].as_u64() <= w[1]["time"].as_u64()
                && w[0]["seq"].as_u64() < w[1]["seq"].as_u64())
    );
    let last = rows.last().unwrap();
    let info = e.call("trace_inspect", json!({"seq":last["seq"]})).unwrap();
    assert_eq!(info["frames"].as_array().unwrap().len(), 5);
    assert_eq!(info["frames"][1]["dir"], "TX");
    let page = e
        .call("trace_read", json!({"layers":["t","d"],"limit":2}))
        .unwrap();
    let next = e
        .call(
            "trace_read",
            json!({"layers":["t","d"],"after":page["cursor"]}),
        )
        .unwrap();
    assert_eq!(page["events"][0]["dir"], "TX");
    assert_eq!(next["events"][0]["dir"], "RX")
}
#[test]
fn cobs_split_and_multiple_frames() {
    let mut e = bench();
    for h in ["02 7E", "01 00 02 7E 01 00"] {
        e.call("virtual_receive", json!({"layer":"u","data":h}))
            .unwrap();
    }
    let rows = events(&mut e);
    let rx: Vec<_> = rows.iter().filter(|r| r["id"] == "c").collect();
    assert_eq!(rx.len(), 2);
    assert_eq!(rx[0]["data"], "7E 00");
    assert_eq!(rx[0]["frames"], json!([1, 2]));
    e.call("send", json!({"layer":"s","data":"3E 00"})).unwrap();
    pump(&mut e, 25);
    let log = events(&mut e);
    assert_eq!(log.last().unwrap()["data"], "7E 00")
}
#[test]
fn diagnostic_deadlines_ignore_unrelated_messages() {
    let mut ex = Exchange::new(Kind::Uds, 42, vec![0x22, 0x69, 0x6a], true, false).unwrap();
    ex.transmitted(10, &Layer::default());
    assert_eq!(ex.expired(150010), Some("no_response"));
    assert_eq!(ex.accept(&[0x62, 0x69, 0x69, 0]), None);
    assert_eq!(ex.accept(&[0x7f, 0x31, 0x78]), None);
    assert_eq!(ex.accept(&[0x7f, 0x22, 0x78]), Some("pending"));
    assert_eq!(ex.expired(150010), None);
    assert_eq!(ex.expired(5500010), Some("timeout"));
}
#[test]
fn manual_request_gets_next_turn_when_tester_present_is_in_flight() {
    let mut e = bench();
    let mut ws = e.ws.clone();
    ws.nodes[2].interval = 1;
    ws.nodes[2].message = "3E 00".into();
    e.configure(ws, false).unwrap();
    e.call("tester_present", json!({"layer":"d","enabled":true}))
        .unwrap();
    std::thread::sleep(Duration::from_millis(3));
    e.poll(); // Tester Present submitted, still awaiting TX confirmation.
    let args = json!({"layer":"d","service":"22","fields":["69 6A"]});
    let sent = e.call("send", args.clone()).unwrap();
    let query = json!({"layer":"d","request":sent["request"]});
    assert_eq!(
        e.call("request_result", query.clone()).unwrap()["status"],
        "waiting"
    );
    assert_eq!(e.call("send", args).unwrap_err(), "Channel busy");
    pump(&mut e, 50);
    assert_eq!(
        e.call("request_result", query).unwrap()["status"],
        "positive"
    );
    let rows = events(&mut e);
    let diag: Vec<_> = rows.iter().filter(|r| r["id"] == "d").collect();
    assert_eq!(diag[0]["note"], "Periodic");
    assert_eq!(diag[1]["data"], "7E 00");
    assert_eq!(diag[2]["data"], "22 69 6A");
    assert_eq!(diag[2]["request"], sent["request"]);
    assert_eq!(diag[3]["request"], sent["request"]);
    assert_eq!(diag[4]["note"], "Periodic");
}
#[test]
fn timer_waits_for_outstanding_request() {
    let mut e = bench();
    let mut w = json!(e.ws);
    w["nodes"][2]["interval"] = json!(25);
    w["nodes"][2]["timeout_ms"] = json!(100);
    w["nodes"][2]["message"] = json!("3E 00");
    e.call("workspace_apply", json!({"workspace":w})).unwrap();
    e.call("tester_present", json!({"layer":"d","enabled":true}))
        .unwrap();
    e.call("send", json!({"layer":"d","data":"31 01 00 01"}))
        .unwrap();
    pump(&mut e, 65);
    assert!(events(&mut e).iter().any(|v| v["data"] == "7F 31 78"));
    assert!(!events(&mut e).iter().any(|v| v["note"] == "Periodic"));
    pump(&mut e, 70);
    e.call("tester_present", json!({"layer":"d","enabled":false}))
        .unwrap();
    let rows = events(&mut e);
    assert!(
        rows.iter().position(|v| v["note"] == "timeout").unwrap()
            < rows.iter().position(|v| v["note"] == "Periodic").unwrap()
    )
}
#[test]
fn all_service_defaults_validate_and_bad_fields_fail() {
    for (protocol, count) in [(Kind::Uds, 25), (Kind::Kwp, 32)] {
        let list = diag::catalog(protocol);
        assert_eq!(list.as_array().unwrap().len(), count);
        for s in list.as_array().unwrap() {
            let fields = s.as_array().unwrap()[2..]
                .iter()
                .map(|s| s.as_str().unwrap().split(':').nth(1).unwrap())
                .collect::<Vec<_>>();
            diag::encode(protocol, s[0].as_str().unwrap(), &json!(fields)).unwrap();
        }
    }
    assert!(diag::encode(Kind::Kwp, "21", &json!(["01", "", "03"])).is_err());
    assert!(diag::encode(Kind::Kwp, "21", &json!(["01", "0101", ""])).is_err());
    assert!(diag::encode(Kind::Uds, "22", &json!(["11"])).is_err());
    assert!(diag::encode(Kind::Uds, "34", &json!(["00", "14", "00", "01"])).is_err());
    assert!(bytes("AB Z").is_err());
    assert!(can_id("20000000").is_err());
    assert!(can_id("000007FF").unwrap().is_extended());
    assert!(!can_id("7ff").unwrap().is_extended())
}
#[test]
fn kwp_is_an_iso_tp_alternative_with_its_own_replies() {
    let mut e = bench();
    let mut ws = e.ws.clone();
    ws.nodes[7].kind = Kind::Kwp;
    assert!(ws.validate().is_err());
    ws.nodes[7].parent = "t".into();
    assert!(ws.validate().is_err());
    let mut ws = e.ws.clone();
    ws.nodes[2].kind = Kind::Kwp;
    let saved = json!(ws);
    assert_eq!(saved["nodes"][2]["type"], "KWP2000");
    e.call("workspace_apply", json!({"workspace":saved}))
        .unwrap();
    assert_eq!(json!(e.ws), saved);
    assert!(
        e.call(
            "send",
            json!({"layer":"d","service":"19","fields":["02","FF"]})
        )
        .is_err()
    );
    for (args, expected, status) in [
        (
            json!({"layer":"d","service":"21","fields":["01","",""]}),
            "61 01 42",
            "positive",
        ),
        (
            json!({"layer":"d","service":"10","fields":["81"]}),
            "50 81",
            "positive",
        ),
        (json!({"layer":"d","data":"3E"}), "7E", "positive"),
        (
            json!({"layer":"d","service":"80","fields":["A1",""]}),
            "7F 80 A1 11",
            "negative",
        ),
    ] {
        let sent = e.call("send", args).unwrap();
        pump(&mut e, 30);
        let result = e
            .call(
                "request_result",
                json!({"layer":"d","request":sent["request"]}),
            )
            .unwrap();
        assert_eq!(result["data"], expected);
        assert_eq!(result["status"], status);
    }
    let mut ex = Exchange::new(Kind::Kwp, 1, vec![0x3e, 2], false, true).unwrap();
    ex.transmitted(1, &Layer::default());
    assert_eq!(ex.expired(150001), Some("suppressed"));
    let mut ex = Exchange::new(Kind::Kwp, 2, vec![0x80, 0x44], true, false).unwrap();
    ex.transmitted(1, &Layer::default());
    assert_eq!(ex.accept(&[0x7f, 0x80, 0x41, 0x31]), None);
    assert_eq!(ex.accept(&[0x7f, 0x80, 0x44, 0x78]), Some("pending"));
    assert_eq!(ex.accept(&[0xc0, 0x44]), Some("positive"));
}
#[test]
fn mcp_shares_session_and_isolates_gui_actions() {
    let c = Client::spawn();
    c.call("demo", json!({})).unwrap();
    let req = |method: &str, params: Value| {
        mcp::handle(
            &c,
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )
        .unwrap()
    };
    assert_eq!(
        req("initialize", json!({"protocolVersion":"2025-03-26"}))["result"]["protocolVersion"],
        "2025-03-26"
    );
    assert!(
        mcp::handle(
            &c,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none()
    );
    assert_eq!(
        req("tools/call", json!({"name":"load"}))["error"]["code"],
        -32602
    );
    let encoded = req(
        "tools/call",
        json!({"name":"encode","arguments":{"protocol":"KWP2000","service":"21","fields":["7A","",""]}}),
    );
    assert_eq!(encoded["result"]["isError"], false);
    assert!(
        encoded["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("21 7A")
    );
    assert!(c.call("services", json!({"protocol":"unknown"})).is_err());
    for method in ["device_disconnect", "device_connect"] {
        let reply = req(
            "tools/call",
            json!({"name":method,"arguments":{"device":"virtual-can:2"}}),
        );
        assert_eq!(reply["result"]["isError"], false);
        let state = c.call("workspace_state", json!({})).unwrap();
        assert_eq!(state["buses"][0]["connected"], true);
        assert_eq!(state["buses"][1]["connected"], method == "device_connect");
    }
    let reply = req(
        "tools/call",
        json!({"name":"send","arguments":{"layer":"d","data":"3E 00"}}),
    );
    assert_eq!(reply["result"]["isError"], false);
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        c.call("trace_read", json!({})).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["data"] == "7E 00")
    )
}
