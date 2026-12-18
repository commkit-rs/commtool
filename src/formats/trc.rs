//! PEAK CAN TRC. Legacy files have fixed layouts. Version 2 declares its columns.
use super::*;
pub struct Peak;

fn micros(s: &str) -> Result<u64> {
    let (ms, fraction) = s.split_once('.').unwrap_or((s, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid millisecond offset".into());
    }
    let us = fraction.parse::<u64>().unwrap_or(0) * 10u64.pow(3 - fraction.len() as u32);
    ms.parse::<u64>()
        .map_err(err)?
        .checked_mul(1000)
        .and_then(|v| v.checked_add(us))
        .ok_or("Timestamp overflow".into())
}

fn parse(line: &str, columns: &[&str]) -> Result<Option<Frame>> {
    let mut fields = line.split_ascii_whitespace();
    let (mut time, mut bus, mut dir, mut raw, mut kind, mut len) = (None, 1, "Rx", "", "DT", None);
    for col in columns {
        if *col == "D" {
            break;
        }
        let v = fields.next().ok_or("Missing TRC field")?;
        match *col {
            "N" => {
                v.trim_end_matches(')').parse::<u64>().map_err(err)?;
            }
            "O" => time = Some(micros(v)?),
            "B" => bus = v.parse().map_err(err)?,
            "T" => match v {
                "DT" | "FD" | "FB" | "FE" | "BI" | "RR" => kind = v,
                "ER" | "EC" | "ST" | "EV" | "J9" => return Ok(None),
                _ => return Err(format!("Unknown TRC message type {v}")),
            },
            "d" => match v {
                "Warng" | "Error" | "Status" => return Ok(None),
                _ => dir = v,
            },
            "I" if v == "FFFFFFFF" => return Ok(None),
            "I" => raw = v,
            "l" => len = Some(v.parse::<usize>().map_err(err)?),
            "L" => {
                let dlc = v.parse::<usize>().map_err(err)?;
                // Dlc::new is the exact-length API available in commkit-link-can 0.2.0.
                len = Some(
                    (0..=64)
                        .filter_map(commkit_link_can::Dlc::new)
                        .nth(dlc)
                        .ok_or("Invalid DLC")?
                        .len(),
                );
            }
            "R" => {
                if v != "-" {
                    return Ok(None);
                }
            }
            _ => return Err(format!("Unknown TRC column {col}")),
        }
    }
    let count = len.ok_or("Missing TRC length")?;
    let mut fields = fields.peekable();
    if fields.peek() == Some(&"ERROR") {
        return Ok(None);
    }
    let rtr = kind == "RR" || fields.peek() == Some(&"RTR");
    let fd = matches!(kind, "FD" | "FB" | "FE" | "BI");
    if count > if fd { 64 } else { 8 } {
        return Err("Invalid frame length".into());
    }
    let data = if rtr {
        vec![0; count]
    } else {
        payload(fields, count)?
    };
    let frame = CanFrame::new(
        id(raw, raw.len() > 4)?,
        fd,
        matches!(kind, "FB" | "BI"),
        rtr,
        &data,
    )
    .map_err(|e| format!("Invalid CAN frame: {e:?}"))?;
    Ok(Some(Frame {
        time: time.ok_or("Missing TRC time")?,
        bus,
        dir: direction(dir)?,
        frame,
    }))
}

impl ImportExportProvider for Peak {
    fn name(&self) -> &'static str {
        "PEAK TRC"
    }
    fn supported_extensions(&self) -> &'static [&'static str] {
        &["trc"]
    }
    fn supported_types(&self) -> &'static [DataType] {
        &[DataType::CanFrame]
    }
    fn try_from_file(&self, input: &mut dyn BufRead, limits: BufferLimits) -> Result<Import> {
        let mut result = Import::new(limits);
        let mut columns = vec!["N", "O", "I", "l", "D"];
        lines(input, |_, line| {
            if let Some(version) = line.strip_prefix(";$FILEVERSION=") {
                columns = match version.trim() {
                    "1.0" => vec!["N", "O", "I", "l", "D"],
                    "1.1" => vec!["N", "O", "d", "I", "l", "D"],
                    "1.2" => vec!["N", "O", "B", "d", "I", "l", "D"],
                    "1.3" => vec!["N", "O", "B", "d", "I", "R", "l", "D"],
                    "2.0" => vec!["N", "O", "T", "I", "d", "l", "D"],
                    "2.1" => vec!["N", "O", "T", "B", "I", "d", "R", "L", "D"],
                    _ => return Err(format!("Unsupported TRC version {version}")),
                };
            } else if let Some(value) = line.strip_prefix(";$COLUMNS=") {
                let known = ["N", "O", "T", "B", "I", "d", "R", "L", "l", "D"];
                columns = value
                    .split(',')
                    .map(|v| {
                        known
                            .iter()
                            .copied()
                            .find(|&k| k == v.trim())
                            .ok_or_else(|| format!("Unknown TRC column {v}"))
                    })
                    .collect::<Result<Vec<_>>>()?;
            } else if !line.starts_with(';') {
                if let Some(frame) = parse(line, &columns)? {
                    result.add(frame)?
                } else {
                    result.skipped += 1
                }
            }
            Ok(())
        })?;
        result.finish()?;
        Ok(result)
    }
    fn try_to_file(&self, w: &mut dyn Write, source: &Export<'_>) -> Result<(usize, usize)> {
        if source.rows.is_empty() {
            return Err("No CAN frames".into());
        }
        writeln!(
            w,
            ";$FILEVERSION=2.1\n;$STARTTIME=25569.0000000000\n;$COLUMNS=N,O,T,B,I,d,R,l,D"
        )
        .map_err(err)?;
        let mut buses = HashMap::new();
        for (i, row) in source.rows.iter().enumerate() {
            let next = buses.len() + 1;
            let bus = *buses.entry(&row.id).or_insert(next);
            if bus > 16 {
                return Err("PEAK TRC supports at most 16 buses".into());
            }
            let kind = if row.rtr {
                "RR"
            } else if row.brs {
                "FB"
            } else if row.fd {
                "FD"
            } else {
                "DT"
            };
            let dir = if row.dir == "TX" { "Tx" } else { "Rx" };
            let len = (row.data.len() + 1) / 3;
            write!(
                w,
                "{} {}.{:03} {kind} {bus} {:0>4} {dir} - {len}",
                i + 1,
                row.time / 1000,
                row.time % 1000,
                row.can
            )
            .map_err(err)?;
            if !row.rtr && len != 0 {
                write!(w, " {}", row.data).map_err(err)?;
            }
            writeln!(w).map_err(err)?;
        }
        Ok((source.rows.len(), 0))
    }
}
