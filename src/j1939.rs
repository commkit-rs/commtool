//! J1939-specific routing and presentation shared by the workbench and MCP.
use crate::{
    Result,
    config::{Layer, hex, hex_digits},
};
use commkit::{Instant, Transport, TxStatus, TxToken};
use commkit_diag_sae_j1939::{
    J1939Transport, Mode, Pgn,
    diagnostic::{self as dm, Diagnostic},
};
use commkit_link_can::CanFrame;
use serde_json::{Value, json};

pub fn addresses(l: &Layer) -> Result<(u8, u8)> {
    let parse = |s: &str| {
        u8::from_str_radix(hex_digits(s.trim()), 16)
            .ok()
            .filter(|n| *n < 254)
            .ok_or("J1939 addresses must be 00–FD hex")
    };
    let pair = (parse(&l.tx)?, parse(&l.rx)?);
    if pair.0 == pair.1 {
        return Err("J1939 local and peer addresses must differ".into());
    }
    Ok(pair)
}
pub fn id(pg: Pgn) -> String {
    format!("{:04X}", pg.raw())
}
pub fn descriptor(s: &str) -> Result<dm::Service> {
    u32::from_str_radix(hex_digits(s), 16)
        .ok()
        .and_then(|n| Pgn::new(n).ok())
        .and_then(dm::service)
        .ok_or("Unknown J1939 PGN".into())
}
pub fn catalog(editor: bool) -> Value {
    Value::Array(
        dm::SERVICES
            .iter()
            .map(|s| {
                if editor {
                    json!({"sid":id(s.pgn),"name":s.name,"fields":[]})
                } else {
                    json!([id(s.pgn), s.name])
                }
            })
            .collect(),
    )
}
pub fn requested(data: &[u8]) -> Result<Pgn> {
    let (Pgn::REQUEST, payload) = Pgn::split(data).map_err(|_| "Invalid PGN")? else {
        return Err(
            "Use a PGN request (00 EA 00 + PGN little-endian), or send data on J1939-TP".into(),
        );
    };
    Pgn::parse(payload).map_err(|_| "Expected three requested PGN bytes".into())
}
pub fn analyze(data: &[u8]) -> Value {
    let Ok((pg, b)) = Pgn::split(data) else {
        return json!({"warning":"Invalid J1939 PGN"});
    };
    let name = |p| dm::service(p).map_or_else(|| format!("PGN {}", id(p)), |s| s.name.to_owned());
    let mut out = json!({"pgn":id(pg),"name":name(pg),"raw":hex(b)});
    let value = match dm::decode(pg, b) {
        Err(e) => {
            out["warning"] = json!(format!("{e:?}"));
            return out;
        }
        Ok(Diagnostic::Request(p)) => {
            out["requested"] = json!(id(p));
            out["name"] = json!(format!("Request {}", name(p)));
            return out;
        }
        Ok(Diagnostic::Ack(ack)) => {
            out["name"] = json!(format!("{:?} ACK · {}", ack.ack, name(ack.pgn)));
            json!({"ack":format!("{:?}",ack.ack),"requested":id(ack.pgn),"address":format!("{:02X}",ack.address)})
        }
        Ok(Diagnostic::Trouble(t)) => {
            let codes=t.codes().map(|d|json!({"spn":d.spn(),"spn_bits":d.spn_bits,"legacy":d.legacy,"fmi":d.fmi,"occurrences":d.occurrences})).collect::<Vec<_>>();
            let lamps=t.lamps.map(|l|json!({"status":(["Off","On","Reserved","Unavailable"][l.status as usize]),"flash":(["Slow","Fast","Reserved","None"][l.flash as usize])}));
            json!({"dtcs":codes,"lamps":{"MIL":lamps[0],"Red stop":lamps[1],"Amber warning":lamps[2],"Protect":lamps[3]}})
        }
        Ok(Diagnostic::Readiness {
            active,
            previous,
            compliance,
            continuous,
            supported,
            incomplete,
        }) => {
            json!({"active":active,"previous":previous,"compliance":compliance,"continuous":continuous,"supported":supported,"incomplete":incomplete})
        }
        Ok(Diagnostic::Readiness2 {
            mil_km,
            cleared_km,
            mil_minutes,
            cleared_minutes,
        }) => {
            json!({"mil_km":mil_km,"cleared_km":cleared_km,"mil_minutes":mil_minutes,"cleared_minutes":cleared_minutes})
        }
        Ok(Diagnostic::Freeze(frames)) => json!({"freeze_frames":frames.map(|(dtc,bytes)|json!({
            "spn":dtc.spn(),"spn_bits":dtc.spn_bits,"fmi":dtc.fmi,"occurrences":dtc.occurrences,"data":hex(bytes)
        })).collect::<Vec<_>>()}),
        Ok(Diagnostic::Performance {
            ignitions,
            conditions,
            ratios,
        }) => json!({
            "ignitions":ignitions,"conditions":conditions,"ratios":ratios.iter().map(|r|{
                let m=dm::MonitorRatio::from(*r);
                json!({"spn":m.spn,"numerator":m.numerator,"denominator":m.denominator})
            }).collect::<Vec<_>>()
        }),
        Ok(Diagnostic::Readiness3 {
            seconds,
            warmups,
            continuous,
            enabled,
            incomplete,
        }) => json!({
            "seconds":seconds,"warmups":warmups,"continuous":continuous,"enabled":enabled,"incomplete":incomplete
        }),
        Ok(Diagnostic::Readiness4 {
            mil_hours,
            cleared_hours,
        }) => json!({"mil_hours":mil_hours,"cleared_hours":cleared_hours}),
        Ok(Diagnostic::ObdInformation {
            warmup,
            hybrid_ignitions,
        }) => json!({"warmup":warmup,"hybrid_ignitions":hybrid_ignitions}),
        Ok(Diagnostic::Associations(entries)) => {
            json!({"associations":entries.iter().map(|&[a,b,c,d,status,flash]|{
            let dtc=dm::Dtc::parse([a,b,c,d]);
            json!({"spn":dtc.spn(),"spn_bits":dtc.spn_bits,"fmi":dtc.fmi,"occurrences":dtc.occurrences,
            "lamps":dm::Lamp::parse(status,flash).map(|l|json!({"status":l.status,"flash":l.flash}))})
        }).collect::<Vec<_>>()})
        }
        Ok(Diagnostic::Counts([pending, all, mil, previous, permanent])) => {
            json!({"emissions_pending":pending,"all_pending":all,"mil_on":mil,"previous":previous,"permanent":permanent})
        }
        Ok(Diagnostic::Calibrations(records)) => {
            json!({"calibrations":records.iter().map(|r|json!({"cvn":hex(&r[..4]),"id":String::from_utf8_lossy(&r[4..]).trim()})).collect::<Vec<_>>()})
        }
        Ok(Diagnostic::Supported(records)) => {
            json!({"supported":records.iter().map(|r|{let s=dm::SupportedSpn::from(*r);json!({"spn":s.spn,"length":s.length,"flags":s.flags,"freeze_frame":s.flags&1==0,"stream":s.flags&2==0,"scaled_tests":s.flags&4==0,"rationality":s.flags&8==0})}).collect::<Vec<_>>()})
        }
        Ok(Diagnostic::Identification(b)) => {
            json!({"text":String::from_utf8_lossy(if pg==Pgn::SOFTWARE_ID{&b[1..]}else{b}).trim_end_matches(['*','\0',' '])})
        }
        Ok(Diagnostic::Name(n)) => {
            json!({"NAME":format!("{n:016X}"),"manufacturer":(n>>21)&2047,"identity":n&0x1fffff,"function":(n>>40)&255})
        }
        Ok(Diagnostic::Raw(_)) => return out,
    };
    out["values"] = value;
    out
}

type Endpoint = J1939Transport<4095>;
pub struct Route {
    pub host: Endpoint,
    reverse: Option<Endpoint>,
    frames: [Vec<u64>; 2],
}
impl Route {
    pub fn new(l: &Layer, passive: bool) -> Result<Box<Self>> {
        let (local, remote) = addresses(l)?;
        let mode = if l.fd { Mode::Fd } else { Mode::Classic };
        let endpoint = |a, b| Endpoint::new(a, b, mode).map_err(|e| format!("J1939: {e:?}"));
        let host = endpoint(local, remote)?;
        Ok(Box::new(Self {
            host: if passive { host.passive() } else { host },
            reverse: if passive {
                Some(endpoint(remote, local)?.passive())
            } else {
                None
            },
            frames: Default::default(),
        }))
    }
    pub fn reset(&mut self) {
        self.host.reset();
        if let Some(e) = &mut self.reverse {
            e.reset();
        }
        self.frames = Default::default();
    }
    pub fn poll(&mut self, at: Instant) -> Option<String> {
        let mut error = None;
        for (i, e) in std::iter::once(&mut self.host)
            .chain(self.reverse.iter_mut())
            .enumerate()
        {
            e.poll(at);
            if let Some(err) = e.take_error() {
                if e.incoming().is_none() {
                    self.frames[i].clear();
                }
                error = Some(format!("J1939: {err:?}"));
            }
        }
        error
    }
    pub fn inbound(
        &mut self,
        f: CanFrame,
        at: Instant,
        seq: u64,
        ready: &mut Vec<(Vec<u8>, Vec<u64>, bool)>,
    ) -> Result<()> {
        let reverse = !self.host.accepts(&f);
        let endpoint = if reverse {
            let Some(r) = self.reverse.as_mut().filter(|r| r.accepts(&f)) else {
                return Ok(());
            };
            r
        } else {
            &mut self.host
        };
        let frames = &mut self.frames[usize::from(reverse)];
        let before = endpoint.received_segments();
        endpoint
            .packet_rx(f, at)
            .map_err(|e| format!("J1939: {e:?}"))?;
        let after = endpoint.received_segments();
        // Ignore unrelated PGs, CTS traffic for our own TX, and other sessions.
        if after != before
            && let Some(count) = after
        {
            if count == 0 {
                frames.clear()
            }
            frames.push(seq);
        }
        while let Some(data) = endpoint.received() {
            let mut ids = if before.is_some() && after.is_none() {
                std::mem::take(frames)
            } else {
                vec![]
            };
            ids.push(seq);
            ready.push((data.to_vec(), ids, reverse));
            endpoint.release_received();
        }
        Ok(())
    }
    pub fn confirm(&mut self, token: TxToken, at: Instant) -> Result<bool> {
        let sending = !self.host.responding();
        self.host
            .packet_tx_done(token, at)
            .map_err(|e| format!("J1939 TX: {e:?}"))?;
        Ok(sending)
    }
    pub fn complete(&self) -> bool {
        matches!(self.host.tx_status(), TxStatus::Complete(_))
    }
}
