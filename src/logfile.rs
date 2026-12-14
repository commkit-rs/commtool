use crate::{
    Result,
    config::{Kind, Workspace, can_id, id_text},
    trace::{Capture, Event, MAX_ROWS, Trace},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
};

// All three writers commit a complete sibling file or leave the old file alone.
pub fn save<T>(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<T>) -> Result<T> {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let tmp = Path::new(&name);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)
        .map_err(|e| format!("Cannot create {}: {e}", tmp.display()))?;
    let result = (|| {
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        let result = write(&mut w)?;
        w.flush()
            .and_then(|_| w.get_ref().sync_all())
            .map_err(|e| e.to_string())?;
        drop(w);
        fs::rename(tmp, path).map_err(|e| e.to_string())?;
        Ok(result)
    })();
    result.map_err(|e: String| {
        let _ = fs::remove_file(tmp);
        format!("Cannot save {}: {e}", path.display())
    })
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: String,
    version: u32,
    workspace: Workspace,
    rows: usize,
    lost: u64,
}
pub fn write_log(w: &mut impl Write, workspace: Workspace, capture: &Capture) -> Result<()> {
    let header = Header {
        format: "commtool".into(),
        version: 1,
        workspace,
        rows: capture.len(),
        lost: capture.lost,
    };
    serde_json::to_writer(&mut *w, &header).map_err(|e| e.to_string())?;
    writeln!(w).map_err(|e| e.to_string())?;
    for row in capture.iter() {
        serde_json::to_writer(&mut *w, row).map_err(|e| e.to_string())?;
        writeln!(w).map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn valid(row: &Event) -> bool {
    const SAFE: u64 = (1 << 53) - 1;
    let data = row.data.as_bytes();
    let hex = data.is_empty()
        || ((data.len() + 1).is_multiple_of(3)
            && data.iter().enumerate().all(|(i, b)| {
                if i % 3 == 2 {
                    *b == b' '
                } else {
                    b.is_ascii_hexdigit()
                }
            }));
    let can = if row.can.is_empty() {
        !row.fd && !row.brs && !row.rtr
    } else {
        matches!(row.dir.as_str(), "TX" | "RX")
            && (!row.brs || row.fd)
            && data.len() <= if row.fd { 191 } else { 23 }
            && can_id(&row.can).is_ok_and(|v| id_text(v) == row.can)
    };
    hex && can
        && matches!(row.dir.as_str(), "TX" | "RX" | "ERR" | "INFO")
        && (1..=64).contains(&row.id.len())
        && row
            .id
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_'))
        && (1..SAFE).contains(&row.seq)
        && row.time < SAFE
        && row.request.is_none_or(|n| n < SAFE)
        && row.frames.iter().all(|&n| n > 0 && n < row.seq)
}
pub fn read_log(r: impl Read) -> Result<(Workspace, Trace, u64)> {
    let mut r = BufReader::with_capacity(256 * 1024, r);
    let mut line = Vec::new();
    r.by_ref()
        .take(8 * 1024 * 1024)
        .read_until(b'\n', &mut line)
        .map_err(|e| e.to_string())?;
    let h: Header =
        serde_json::from_slice(&line).map_err(|e| format!("Invalid log header: {e}"))?;
    if h.format != "commtool" || h.version != 1 || h.rows > MAX_ROWS || h.lost >= (1 << 53) {
        return Err("Unsupported log format, version or row count".into());
    }
    h.workspace.validate()?;
    let mut trace = Trace::new();
    let mut time = 0;
    let mut request = 0;
    for i in 1..=h.rows {
        line.clear();
        r.by_ref()
            .take(1024 * 1024)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        let row: Event =
            serde_json::from_slice(&line).map_err(|e| format!("Invalid log row {i}: {e}"))?;
        if !valid(&row) || row.time < time || (i > 1 && row.seq != trace.seq() + 1) {
            return Err(format!("Invalid log data or order at row {i}"));
        }
        time = row.time;
        request = request.max(row.request.unwrap_or_default());
        trace.push(row);
        if trace.capture.lost != 0 {
            return Err("Log exceeds the capture memory budget".into());
        }
    }
    if !r.fill_buf().map_err(|e| e.to_string())?.is_empty() {
        return Err("Unexpected trailing log data".into());
    }
    trace.capture.lost = h.lost;
    Ok((h.workspace, trace, request))
}

// SavvyCAN native CSV v2 (framefileio.cpp). The reader has eight byte columns
// and no way to encode FD or remote requests.
pub fn write_csv(w: &mut impl Write, ws: &Workspace, capture: &Capture) -> Result<(usize, usize)> {
    let mut buses: HashMap<_, _> = ws
        .nodes
        .iter()
        .filter(|l| l.kind == Kind::Can)
        .enumerate()
        .map(|(n, l)| (l.id.as_str(), n))
        .collect();
    let (mut written, mut skipped) = (0, 0);
    writeln!(
        w,
        "Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8"
    )
    .map_err(|e| e.to_string())?;
    for row in capture.iter().filter(|e| !e.can.is_empty()) {
        if row.fd || row.rtr || row.data.len() > 23 {
            skipped += 1;
            continue;
        }
        let next = buses.len();
        let bus = buses.entry(&row.id).or_insert(next);
        let dir = if row.dir == "TX" { "Tx" } else { "Rx" };
        let mut bytes = row.data.split_ascii_whitespace();
        write!(
            w,
            "{},{:0>8},{},{},{},{},",
            row.time,
            row.can,
            row.can.len() == 8,
            dir,
            bus,
            (row.data.len() + 1) / 3
        )
        .map_err(|e| e.to_string())?;
        for _ in 0..8 {
            write!(w, "{},", bytes.next().unwrap_or("00")).map_err(|e| e.to_string())?;
        }
        writeln!(w).map_err(|e| e.to_string())?;
        written += 1;
    }
    if written == 0 {
        return Err(format!(
            "No classic CAN data frames ({skipped} FD/RTR skipped)"
        ));
    }
    Ok((written, skipped))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{engine::Client, io::Packet};
    use commkit_link_can::CanFrame;
    use serde_json::json;
    use std::time::Instant;

    fn packet(id: &str, data: &[u8], fd: bool) -> Packet {
        Packet::Frame(CanFrame::new(can_id(id).unwrap(), fd, fd, false, data).unwrap())
    }
    #[test]
    fn log_roundtrip_and_restore() {
        let mut trace = Trace::new();
        let frame = trace.wire("a", "TX", &packet("123", &[2, 0x10, 1], false), Some(11));
        let msg = trace.record("t", "TX", &[0x10, 1], &[frame], "", Some(11));
        trace.error("a", "lost link");
        trace.record("a", "INFO", &[], &[], "CAN recovered", None);
        let snapshot = trace.capture.clone();
        trace.record("d", "RX", &[0x50, 1], &[], "positive", Some(11));
        let mut data = vec![];
        let mut workspace = Workspace::demo();
        workspace.nodes[2].kind = Kind::Kwp;
        workspace
            .device_names
            .insert("virtual-board:1".into(), "Bench module".into());
        for (index, key) in [(0, "can0"), (4, "can1"), (5, "uart")] {
            workspace.nodes[index].device = "virtual-board:1".into();
            workspace.nodes[index].interface = key.into();
        }
        workspace
            .columns
            .insert("l1".into(), vec![crate::config::Column::Ascii]);
        write_log(&mut data, workspace.clone(), &snapshot).unwrap();
        assert!(read_log(&data[..data.len() - 8]).is_err());
        let bad = String::from_utf8(data.clone())
            .unwrap()
            .replace("\"TX\"", "\"bad\"");
        assert!(read_log(bad.as_bytes()).is_err());
        let (ws, reloaded, last) = read_log(&data[..]).unwrap();
        assert_eq!(ws, workspace);
        assert_eq!(last, 11);
        assert_eq!(reloaded.capture.len(), 4);
        assert_eq!(reloaded.inspect(msg), trace.inspect(msg));
        let c = Client::spawn();
        c.call("demo", json!({})).unwrap();
        c.call("tester_present", json!({"enabled":true,"layer":"d"}))
            .unwrap();
        let state = c.restore(1, ws, reloaded, last).unwrap();
        assert!(
            state["buses"]
                .as_array()
                .unwrap()
                .iter()
                .all(|b| b["connected"] == false)
        );
        assert_eq!(state["retained"], 4);
        assert_eq!(
            c.call("trace_inspect", json!({"seq":msg})).unwrap(),
            trace.inspect(msg)
        );
        assert!(c.restore(1, Workspace::default(), Trace::new(), 0).is_err());
        assert_eq!(c.snapshot(2).unwrap().1.len(), 4);
    }
    #[test]
    fn classic_csv_only() {
        let mut trace = Trace::new();
        trace.wire("a", "RX", &packet("123", &[0xfe, 1], false), None);
        trace.record("t", "RX", &[1], &[1], "", None);
        trace.wire("b", "TX", &packet("0000001A", &[], false), None);
        trace.wire("a", "RX", &packet("456", &[1; 12], true), None);
        trace.wire(
            "a",
            "RX",
            &Packet::Frame(CanFrame::new(can_id("123").unwrap(), false, false, true, &[]).unwrap()),
            None,
        );
        let mut buf = vec![];
        assert_eq!(
            write_csv(&mut buf, &Workspace::demo(), &trace.capture).unwrap(),
            (2, 2)
        );
        let times: Vec<_> = trace.capture.iter().map(|e| e.time).collect();
        assert_eq!(
            String::from_utf8(buf).unwrap(),
            format!(
                "Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8\n{},00000123,false,Rx,0,2,FE,01,00,00,00,00,00,00,\n{},0000001A,true,Tx,1,0,00,00,00,00,00,00,00,00,\n",
                times[0], times[2]
            )
        );
    }
    pub fn large_capture() -> Trace {
        let mut trace = Trace::new();
        let p = packet("123", &[1, 2, 3, 4, 5, 6, 7, 8], false);
        for i in 0..500_000 {
            trace.wire(if i % 2 == 0 { "a" } else { "b" }, "RX", &p, None);
        }
        trace
    }
    #[test]
    #[ignore = "release-mode capture benchmark"]
    fn capture_scale() {
        let now = Instant::now();
        let trace = large_capture();
        assert_eq!(trace.capture.len(), 500_000);
        eprintln!("500,000 indexed events in {:?}", now.elapsed());
        let now = Instant::now();
        for i in 0..1000 {
            let start = i * 499;
            let page = trace.page(vec!["b".into(), "a".into()], Some(start), 128);
            assert_eq!(page["events"][0]["seq"], start + 1);
            assert_eq!(page["events"][127]["seq"], start + 128);
            std::hint::black_box(serde_json::to_vec(&page).unwrap());
        }
        eprintln!(
            "Mean merged 128-row page incl. JSON {:?}",
            now.elapsed() / 1000
        );
        let path = std::env::temp_dir().join(format!(
            "ct-scale-{}-{}.ctlog",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let now = Instant::now();
        save(&path, |w| write_log(w, Workspace::demo(), &trace.capture)).unwrap();
        eprintln!(
            "Save {} bytes in {:?}",
            path.metadata().unwrap().len(),
            now.elapsed()
        );
        let now = Instant::now();
        let (_, loaded, _) = read_log(File::open(&path).unwrap()).unwrap();
        eprintln!("Load and index in {:?}", now.elapsed());
        fs::remove_file(&path).unwrap();
        assert_eq!(
            loaded.page(vec!["b".into()], None, 128)["events"][127]["seq"],
            500000
        );
        assert_eq!(loaded.capture.lost, 0);
        let now = Instant::now();
        let csv = path.with_extension("csv");
        assert_eq!(
            save(&csv, |w| write_csv(w, &Workspace::demo(), &trace.capture)).unwrap(),
            (500000, 0)
        );
        eprintln!("CSV in {:?}", now.elapsed());
        fs::remove_file(csv).unwrap();
    }
}
