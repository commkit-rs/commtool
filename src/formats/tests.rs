use super::*;
use crate::{engine::Client, io::Packet, logfile, trace::Trace};

fn load(ext: &str, data: &[u8]) -> Result<Import> {
    provider(ext)?.try_from_file(&mut &data[..])
}

#[test]
fn signed_csv_uses_earliest_timestamp() {
    let csv=b"Time Stamp,ID,Extended,Dir,Bus,LEN,D1\n-100,123,false,Rx,0,1,AA\n-350,124,false,Rx,0,1,BB\n12,125,false,Rx,0,1,CC\n";
    let import = load("csv", csv).unwrap();
    assert_eq!(
        import.frames.iter().map(|f| f.time).collect::<Vec<_>>(),
        [0, 250, 362]
    );
}

#[test]
fn roundtrip_supported_can_types() {
    let mut trace = Trace::new();
    for (i, (id, fd, brs, rtr, n)) in [
        ("101", false, false, false, 8),
        ("0000001A", false, false, false, 0),
        ("18DAF910", true, true, false, 12),
        ("200", true, false, false, 4),
        ("333", false, false, true, 5),
    ]
    .into_iter()
    .enumerate()
    {
        let data = vec![if rtr { 0 } else { 0xAA }; n];
        let frame = CanFrame::new(can_id(id).unwrap(), fd, brs, rtr, &data).unwrap();
        trace.wire_at(
            "a",
            if i % 2 == 0 { "TX" } else { "RX" },
            &Packet::Frame(frame),
            None,
            123456789 + i as u64,
        );
    }
    let ws = Workspace::demo();
    let source = Export::new(&ws, &trace.capture);
    for ext in ["csv", "trc", "pcap", "pcapng"] {
        let mut buf = vec![];
        let n = if ext == "csv" { 2 } else { 5 };
        assert_eq!(
            provider(ext)
                .unwrap()
                .try_to_file(&mut buf, &source)
                .unwrap(),
            (n, 5 - n)
        );
        let imported = load(ext, &buf).unwrap();
        assert_eq!(imported.frames.len(), n);
        for (r, e) in imported.frames.iter().zip(&source.rows) {
            assert_eq!(r.time, e.time, "{ext}");
            assert_eq!(r.dir, if ext == "pcap" { "RX" } else { &e.dir }, "{ext}");
            assert_eq!(r.frame, to_frame(e).unwrap(), "{ext}");
        }
    }
}

#[test]
fn trc_layouts_and_invalid_files() {
    for (version, row) in [
        ("1.0", "1) 12 07E0 2 AA BB"),
        ("1.1", "1) 12.0 Rx 07E0 2 AA BB"),
        ("1.2", "1) 12.000 1 Rx 07E0 2 AA BB"),
        ("1.3", "1) 12.000 1 Rx 07E0 - 2 AA BB"),
        ("2.0", "1 12.000 DT 07E0 Rx 2 AA BB"),
        ("2.1", "1 12.000 DT 1 07E0 Rx - 2 AA BB"),
    ] {
        let input = format!(";$FILEVERSION={version}\n{row}\n");
        let f = &load("TRC", input.as_bytes()).unwrap().frames[0];
        assert_eq!(f.time, 12000);
        assert_eq!(f.frame.id, CanId::Standard(0x7e0));
        assert_eq!(f.frame.data(), [0xAA, 0xBB]);
    }
    let trc=b";$FILEVERSION=2.1\n;$COLUMNS=O,T,I,d,L,D\n0.001 FB 00000345 Tx 9 01 02 03 04 05 06 07 08 09 0A 0B 0C\n0.002 ST - Rx 4 00 00 00 04\n";
    let imported = load("trc", trc).unwrap();
    assert_eq!(imported.skipped, 1);
    assert_eq!(imported.frames[0].frame.data().len(), 12);
    assert!(imported.frames[0].frame.brs);
    assert_eq!(imported.frames[0].frame.id, CanId::Extended(0x345));
    for ext in ["trc", "csv", "pcap", "pcapng"] {
        assert!(load(ext, b"bad data\n").is_err());
    }
    assert!(
        load(
            "csv",
            b"Time Stamp,ID,Extended,Dir,Bus,LEN\n1,123,false,Rx,0,2,FF\n"
        )
        .err()
        .unwrap()
        .contains("Line 2")
    );
    assert!(load("trc", b";$FILEVERSION=2.1\n1 1.000 DT 1 0345 Rx - 9 00\n").is_err());
}

#[test]
fn historical_frames_are_passive_and_isolated_by_bus() {
    let c = Client::spawn();
    c.call("demo", json!({})).unwrap();
    c.call(
        "virtual_receive",
        json!({"layer":"a","can_id":"123","data":"11"}),
    )
    .unwrap();
    let raw = b"Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8\n\
1000,000007E0,false,Tx,0,4,03,22,69,6A\n\
2000,000007E8,false,Rx,0,8,10,09,62,69,6A,01,02,03\n\
3000,000007E0,false,Tx,0,3,30,00,00\n\
3500,000007E8,false,Rx,1,4,21,EE,EE,EE\n\
4000,000007E8,false,Rx,0,4,21,04,05,06\n";
    let state = c.import(1, "bench.csv", load("csv", raw).unwrap()).unwrap();
    assert_eq!(state["retained"], 6);
    assert_eq!(state["buses"][0]["connected"], true);
    assert_eq!(state["workspace"]["nodes"].as_array().unwrap().len(), 10);
    let bus = state["imported"].as_str().unwrap();
    assert!(c.call("interface_connect", json!({"layer":bus})).is_err());
    assert!(
        c.call("interface_configure", json!({"layer":bus,"passive":false}))
            .is_err()
    );
    assert!(
        c.call("send", json!({"layer":bus,"can_id":"123","data":"11"}))
            .is_err()
    );
    c.call(
        "transport_configure",
        json!({"layer":"iso","parent":bus,"type":"ISO-TP"}),
    )
    .unwrap();
    c.call(
        "diagnostic_configure",
        json!({"layer":"diag","parent":"iso","type":"UDS"}),
    )
    .unwrap();
    c.call(
        "transport_configure",
        json!({"layer":"iso","name":"Renamed"}),
    )
    .unwrap();
    let (ws, capture) = c.snapshot(5).unwrap();
    assert_eq!(capture.len(), 10);
    let mut file = vec![];
    logfile::write_log(&mut file, ws.clone(), &capture).unwrap();
    let (_, trace, _) = logfile::read_log(file.as_slice()).unwrap();
    let all = trace.page(vec![], Some(0), 100);
    assert_eq!(all["events"][0]["time"], 1000);
    assert_eq!(all["events"][1]["id"], "iso");
    let view = trace.page(vec!["iso".into()], None, 10);
    assert_eq!(view["total"], 2);
    assert_eq!(view["events"][0]["dir"], "TX");
    let response = &view["events"][1];
    assert_eq!(response["time"], 4000);
    assert_eq!(response["data"], "62 69 6A 01 02 03 04 05 06");
    let detail = trace.inspect(response["seq"].as_u64().unwrap());
    assert_eq!(detail["frames"][1]["data"], "30 00 00");
    assert_eq!(detail["frames"][2]["data"], "21 04 05 06");
    assert_eq!(trace.page(vec!["diag".into()], None, 10)["total"], 2);
    let source = Export::new(&ws, &capture);
    for ext in ["csv", "pcapng", "trc"] {
        let mut buf = vec![];
        provider(ext)
            .unwrap()
            .try_to_file(&mut buf, &source)
            .unwrap();
        let imported = load(ext, &buf).unwrap();
        assert_eq!(imported.frames.len(), 6);
        assert_ne!(imported.frames[2].bus, imported.frames[3].bus);
    }
    assert!(
        provider("pcap")
            .unwrap()
            .try_to_file(&mut vec![], &source)
            .is_err()
    );
}
