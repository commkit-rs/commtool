use super::*;
pub struct SavvyCan;
impl ImportExportProvider for SavvyCan {
    fn name(&self) -> &'static str {
        "SavvyCAN CSV"
    }
    fn supported_extensions(&self) -> &'static [&'static str] {
        &["csv"]
    }
    fn supported_types(&self) -> &'static [DataType] {
        &[DataType::CanFrame]
    }
    fn try_from_file(&self, input: &mut dyn BufRead, limits: BufferLimits) -> Result<Import> {
        let mut result = Import::new(limits);
        let mut has_dir = None;
        // SavvyCAN can export signed microseconds. The earliest row may occur
        // anywhere in the file, so apply one common offset after parsing.
        let mut timestamps = Vec::new();
        let mut origin = 0i64;
        lines(input, |line| {
            let mut fields = line.split(',').map(|v| v.trim().trim_matches('"'));
            let mut next = || fields.next().ok_or("Missing CSV field");
            let Some(dir_column) = has_dir else {
                if !next()?.eq_ignore_ascii_case("Time Stamp")
                    || !next()?.eq_ignore_ascii_case("ID")
                    || !next()?.eq_ignore_ascii_case("Extended")
                {
                    return Err("Expected a SavvyCAN CSV header".into());
                }
                let mut bus = next()?;
                let dir = bus.eq_ignore_ascii_case("Dir");
                if dir {
                    bus = next()?;
                }
                if !bus.eq_ignore_ascii_case("Bus") || !next()?.eq_ignore_ascii_case("LEN") {
                    return Err("Missing Bus or LEN column".into());
                }
                has_dir = Some(dir);
                return Ok(());
            };
            let time = next()?
                .parse::<i64>()
                .map_err(|_| "Invalid microsecond timestamp")?;
            origin = origin.min(time);
            timestamps.push(time);
            let raw = next()?;
            let extended = match next()?.to_ascii_lowercase().as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err("Invalid Extended flag".into()),
            };
            let dir = if dir_column {
                direction(next()?)?
            } else {
                "RX"
            };
            let bus = next()?.parse().map_err(err)?;
            let len = next()?.parse().map_err(err)?;
            let data = payload(fields, len)?;
            let frame = CanFrame::new(id(raw, extended)?, len > 8, false, false, &data)
                .map_err(|e| format!("Invalid CAN frame: {e:?}"))?;
            result.add(Frame {
                time: 0,
                bus,
                dir,
                frame,
            })
        })?;
        for (row, timestamp) in result.frames.iter_mut().zip(timestamps) {
            row.time = timestamp.abs_diff(origin);
        }
        result.finish()?;
        Ok(result)
    }
    // Native v2 has eight data columns and no FD or RTR flags.
    fn try_to_file(&self, w: &mut dyn Write, source: &Export<'_>) -> Result<(usize, usize)> {
        let (mut written, mut skipped) = (0, 0);
        writeln!(
            w,
            "Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8"
        )
        .map_err(|e| e.to_string())?;
        for row in &source.rows {
            if row.fd || row.rtr || row.data.len() > 23 {
                skipped += 1;
                continue;
            }
            let bus = source.bus(row);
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
}
