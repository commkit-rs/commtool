//! Commtool field descriptors and JSON presentation for SAE J1979.
use crate::{
    Result,
    config::{bytes, hex},
};
use commkit_diag_sae_j1979::{
    ObdKind, ObdPayload, ObdPdu, ObdService, ObdSid, ObdValue, Parameter, ParameterName,
    VehicleInfo, parameter_ids, services::*,
};
use serde_json::{Value, json};

// Mode 05 is legacy. The ISO-TP editor offers mode 06 for monitor results.
use crate::diag::Rule::*;
crate::diag::services! {
    0x01 => x01_CurrentData, "Current data", [("PIDs", "0C", Bytes)];
    0x02 => x02_FreezeFrame, "Freeze frame", [("PID", "05", Fixed(1)),("Frame", "00", Fixed(1))];
    0x03 => x03_StoredDtcs, "Stored DTCs", [];
    0x04 => x04_ClearDtcs, "Clear DTCs and readiness", [];
    0x06 => x06_OnBoardMonitors, "On-board monitors", [("Monitor ID", "00", Fixed(1))];
    0x07 => x07_PendingDtcs, "Pending DTCs", [];
    0x08 => x08_ControlOperation, "Control operation", [("Test ID", "00", Fixed(1)),("Data", "", OptionalBytes)];
    0x09 => x09_VehicleInformation, "Vehicle information", [("Info type", "02", Fixed(1))];
    0x0A => x0A_PermanentDtcs, "Permanent DTCs", [];
}

pub fn legacy_oxygen_test(request: &[u8], reply: Option<&[u8]>) -> Result<bool> {
    validate::<x05_OxygenSensorTests>(request, reply)
}

fn validate<S: ObdService>(request: &[u8], reply: Option<&[u8]>) -> Result<bool> {
    let request = S::request_from(request)
        .map_err(|e| format!("Invalid {:02X} request (NRC {:02X})", S::SID, e.raw()))?;
    let Some(reply) = reply else { return Ok(false) };
    let response = S::response_from(reply).map_err(|_| "Malformed OBD-II response")?;
    Ok(S::matches_response(&request, &response))
}

pub fn parameters(mode: u8) -> Value {
    let mode = ObdSid::new(mode);
    Value::Array(
        parameter_ids(mode)
            .map(|id| {
                json!({
                    "id":format!("{id:02X}"),"name":ParameterName(mode,id).to_string()
                })
            })
            .collect(),
    )
}

fn parameter(mode: ObdSid, p: Parameter<'_>) -> Value {
    let mut field =
        json!({"pid":format!("{:02X}",p.id),"name":ParameterName(mode,p.id).to_string()});
    if let Some(frame) = p.frame {
        field["frame"] = json!(frame);
    }
    if !p.raw.is_empty() || !matches!(p.value, ObdValue::Requested) {
        field["raw"] = json!(hex(p.raw));
    }
    let display = match p.value {
        ObdValue::Requested => return field,
        ObdValue::Measurement { value, unit } => {
            let value = (value * 1000.).round() / 1000.;
            field["value"] = json!(value);
            field["unit"] = json!(unit);
            format!("{value} {unit}").trim_end().to_owned()
        }
        ObdValue::Readiness(status) => {
            let mut ready = vec![];
            let mut incomplete = vec![];
            for (name, complete) in status.monitors() {
                if complete {
                    ready.push(name)
                } else {
                    incomplete.push(name)
                }
            }
            field["mil"] = json!(status.mil());
            field["dtc_count"] = json!(status.dtc_count());
            field["ignition"] = json!(if status.compression_ignition() {
                "compression"
            } else {
                "spark"
            });
            field["ready"] = json!(ready);
            field["incomplete"] = json!(incomplete);
            let mut text = format!(
                "MIL {} · {} DTCs",
                if status.mil() { "on" } else { "off" },
                status.dtc_count()
            );
            let total = ready.len() + incomplete.len();
            if total > 0 {
                text.push_str(&format!(" · {}/{total} ready", ready.len()));
            }
            text
        }
        ObdValue::FreezeDtc(dtc) => dtc.map_or_else(|| "No freeze frame".into(), |c| c.to_string()),
        ObdValue::Oxygen { volts, trim } => match trim {
            None => format!("{volts} V"),
            Some(t) => format!("{volts} V · trim {t:.2}%"),
        },
        ObdValue::Wideband {
            lambda,
            reading,
            unit,
        } => format!("λ {lambda:.3} · {reading:.3} {unit}"),
        ObdValue::Text(s) => s.into(),
        ObdValue::Raw(b) => hex(b),
        ObdValue::Supported(mask) => {
            let ids = mask.ids().map(|id| format!("{id:02X}")).collect::<Vec<_>>();
            field["supported"] = json!(ids);
            if ids.is_empty() {
                "None".into()
            } else {
                ids.join(" ")
            }
        }
        ObdValue::Monitor(m) => {
            field["test_id"] = json!(format!("{:02X}", m.test_id));
            field["scaling_id"] = json!(format!("{:02X}", m.scaling_id));
            format!(
                "Test {:02X} · raw {} ({}–{})",
                m.test_id, m.raw, m.minimum, m.maximum
            )
        }
        ObdValue::Vehicle { count, info } => {
            field["count"] = json!(count);
            let records: Vec<_> = match info {
                VehicleInfo::Text(data) => data
                    .records()
                    .map(|b| {
                        String::from_utf8_lossy(b)
                            .trim_matches(['\0', ' '])
                            .to_owned()
                    })
                    .collect(),
                VehicleInfo::Verification(data) => {
                    data.iter().map(|b| hex(b).replace(' ', "")).collect()
                }
                VehicleInfo::Other(data) => {
                    field["display"] = json!(hex(data));
                    return field;
                }
            };
            field["records"] = json!(records);
            records.join(", ")
        }
    };
    field["display"] = json!(display);
    field
}

pub fn analyze(data: &[u8]) -> Value {
    let pdu = match ObdPdu::try_from(data) {
        Ok(pdu) => pdu,
        Err(e) => {
            let warning = if e == commkit_diag_sae_j1979::ObdNrc::SERVICE_NOT_SUPPORTED {
                "Unknown OBD-II mode"
            } else {
                "Malformed OBD-II payload"
            };
            return json!({"kind":"unknown","warning":warning});
        }
    };
    let kind = match pdu.kind {
        ObdKind::Request => "request",
        ObdKind::Response => "response",
        ObdKind::Negative => "negative",
    };
    let mut out = json!({"mode":format!("{:02X}",pdu.mode.raw()),"name":pdu.mode.name().unwrap_or("Unknown"),"kind":kind});
    match pdu.payload {
        ObdPayload::Parameters(params) => {
            out["parameters"] =
                Value::Array(params.records().map(|p| parameter(pdu.mode, p)).collect())
        }
        ObdPayload::Dtcs(dtcs) => {
            let codes = dtcs.codes().map(|c| c.to_string()).collect::<Vec<_>>();
            out["dtcs"] = json!(codes);
            out["display"] = json!(if codes.is_empty() {
                "No trouble codes".into()
            } else {
                codes.join(", ")
            });
        }
        ObdPayload::Negative(nrc) => out["nrc"] = json!(format!("{:02X}", nrc.raw())),
        ObdPayload::Empty => {}
    }
    out
}

// Decorate the requested page only. The capture stores one copy of the wire data.
pub fn annotate(row: &mut Value) {
    if matches!(row["dir"].as_str(), Some("TX" | "RX"))
        && let Some(text) = row["data"].as_str()
        && let Ok(data) = bytes(text)
    {
        row["decoded"] = analyze(&data);
    }
}

pub fn virtual_reply(request: &[u8]) -> Vec<u8> {
    match request {
        [1, ids @ ..] if !ids.is_empty() => {
            let mut out = vec![0x41];
            for &id in ids {
                out.push(id);
                out.extend_from_slice(match id {
                    0 => &[0x88, 0x18, 0, 0],
                    1 => &[0x82, 0x07, 0x65, 0x04],
                    5 => &[0x82],
                    0x0c => &[0x1a, 0xf8],
                    0x0d => &[88],
                    _ => return vec![0x7f, 1, 0x31],
                });
            }
            out
        }
        [2, 5, n] => vec![0x42, 5, *n, 0x78],
        [3] => vec![0x43, 2, 0x01, 0x33, 0x03, 0],
        [7 | 10] => vec![request[0] + 0x40, 0],
        [9, 0] => vec![0x49, 0, 0x40, 0, 0, 0],
        [9, 2] => b"\x49\x02\x01COMMKT12345678901".to_vec(),
        _ => vec![0x7f, request[0], 0x31],
    }
}
