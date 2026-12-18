use crate::{
    Result,
    config::{Kind, Workspace, bytes, can_id, id_text},
    trace::{BufferLimits, Capture, Event, Trace},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
};

// All writers commit a complete sibling file or leave the old file alone.
pub fn save<T>(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<T>) -> Result<T> {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let tmp = Path::new(&name);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)
        .map_err(|e| format!("Cannot create {}: {e}", tmp.display()))?;
    // Only remove the file we created. The writer must close before cleanup on Windows.
    let cleanup = std::mem::DropGuard::new(tmp, |file| {
        let _ = fs::remove_file(file);
    });
    let result = (|| {
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        let result = write(&mut w)?;
        w.flush()
            .and_then(|_| w.get_ref().sync_all())
            .map_err(|e| e.to_string())?;
        drop(w);
        fs::rename(tmp, path).map_err(|e| e.to_string())?;
        std::mem::DropGuard::dismiss(cleanup);
        Ok(result)
    })();
    result.map_err(|e: String| format!("Cannot save {}: {e}", path.display()))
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
        version: if capture.iter().any(|e| e.pgn.is_some()) {
            3
        } else if capture.iter().is_sorted_by_key(|e| e.time) {
            1
        } else {
            2
        },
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
pub fn read_log(r: impl Read, limits: BufferLimits) -> Result<(Workspace, Trace, u64)> {
    let mut r = BufReader::with_capacity(256 * 1024, r);
    let mut line = Vec::new();
    r.by_ref()
        .take(8 * 1024 * 1024)
        .read_until(b'\n', &mut line)
        .map_err(|e| e.to_string())?;
    let h: Header =
        serde_json::from_slice(&line).map_err(|e| format!("Invalid log header: {e}"))?;
    if h.format != "commtool" || !matches!(h.version, 1..=3) || h.lost >= (1 << 53) {
        return Err("Unsupported log format or version".into());
    }
    h.workspace.validate()?;
    if h.rows > limits.rows {
        return Err(limits.too_small());
    }
    let j1939: std::collections::HashSet<_> = h
        .workspace
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, Kind::J1939 | Kind::J1939Tp))
        .map(|n| n.id.as_str())
        .collect();
    let mut trace = Trace::with_limits(limits);
    let mut time = 0;
    let mut request = 0;
    for i in 1..=h.rows {
        line.clear();
        r.by_ref()
            .take(1024 * 1024)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        let mut row: Event =
            serde_json::from_slice(&line).map_err(|e| format!("Invalid log row {i}: {e}"))?;
        if !valid(&row)
            || (h.version == 1 && row.time < time)
            || (i > 1 && row.seq != trace.seq() + 1)
        {
            return Err(format!("Invalid log data or order at row {i}"));
        }
        // Versions 1 and 2 stored a PGN prefix on assembled J1939 rows only.
        let assembled = j1939.contains(row.id.as_str()) && row.can.is_empty();
        if h.version < 3 && assembled && !row.data.is_empty() {
            let prefix = row
                .data
                .get(..8)
                .ok_or_else(|| format!("Missing PGN at row {i}"))?;
            row.pgn = Some(
                commkit_diag_sae_j1939::Pgn::parse(&bytes(prefix)?)
                    .map_err(|_| format!("Invalid PGN at row {i}"))?,
            );
            row.data.drain(..9.min(row.data.len()));
        }
        if row.pgn.is_some() && !row.can.is_empty()
            || assembled && matches!(row.dir.as_str(), "TX" | "RX") && row.pgn.is_none()
        {
            return Err(format!("Invalid PGN metadata at row {i}"));
        }
        time = row.time;
        request = request.max(row.request.unwrap_or_default());
        trace.push(row);
        if trace.capture.lost != 0 {
            return Err(limits.too_small());
        }
    }
    if !r.fill_buf().map_err(|e| e.to_string())?.is_empty() {
        return Err("Unexpected trailing log data".into());
    }
    trace.capture.lost = h.lost;
    Ok((h.workspace, trace, request))
}
