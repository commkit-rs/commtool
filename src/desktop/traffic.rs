use super::*;
fn reason(kwp: bool, v: &str) -> &str {
    if kwp {
        match v {
            "10" => "GeneralReject",
            "11" => "ServiceNotSupported",
            "12" => "SubFunctionNotSupportedInvalidFormat",
            "21" => "BusyRepeatRequest",
            "22" => "ConditionsNotCorrectOrRequestSequenceError",
            "23" => "RoutineNotComplete",
            "31" => "RequestOutOfRange",
            "33" => "SecurityAccessDenied",
            "35" => "InvalidKey",
            "36" => "ExceedNumberOfAttempts",
            "37" => "RequiredTimeDelayNotExpired",
            "40" => "DownloadNotAccepted",
            "41" => "ImproperDownloadType",
            "42" => "CannotDownloadToSpecifiedAddress",
            "43" => "CannotDownloadNumberOfBytesRequested",
            "50" => "UploadNotAccepted",
            "51" => "ImproperUploadType",
            "52" => "CannotUploadFromSpecifiedAddress",
            "53" => "CannotUploadNumberOfBytesRequested",
            "71" => "TransferSuspended",
            "72" => "TransferAborted",
            "74" => "IllegalAddressInBlockTransfer",
            "75" => "IllegalByteCountInBlockTransfer",
            "76" => "IllegalBlockTransferType",
            "77" => "BlockTransferDataChecksumError",
            "78" => "RequestCorrectlyReceivedResponsePending",
            "79" => "IncorrectByteCountDuringBlockTransfer",
            _ => "Unknown",
        }
    } else {
        match v {
            "10" => "GeneralReject",
            "11" => "ServiceNotSupported",
            "12" => "SubFunctionNotSupported",
            "13" => "IncorrectMessageLengthOrInvalidFormat",
            "14" => "ResponseTooLong",
            "21" => "BusyRepeatRequest",
            "22" => "ConditionsNotCorrect",
            "24" => "RequestSequenceError",
            "25" => "NoResponseFromSubnetComponent",
            "26" => "FailurePreventsExecutionOfRequestedAction",
            "31" => "RequestOutOfRange",
            "33" => "SecurityAccessDenied",
            "34" => "AuthenticationRequired",
            "35" => "InvalidKey",
            "36" => "ExceedNumberOfAttempts",
            "37" => "RequiredTimeDelayNotExpired",
            "38" => "SecureDataTransmissionRequired",
            "39" => "SecureDataTransmissionNotAllowed",
            "3A" => "SecureDataVerificationFailed",
            "50" => "CertificateVerificationFailedInvalidTimePeriod",
            "51" => "CertificateVerificationFailedInvalidSignature",
            "52" => "CertificateVerificationFailedInvalidChainOfTrust",
            "53" => "CertificateVerificationFailedInvalidType",
            "54" => "CertificateVerificationFailedInvalidFormat",
            "55" => "CertificateVerificationFailedInvalidContent",
            "56" => "CertificateVerificationFailedInvalidScope",
            "57" => "CertificateVerificationFailedInvalidCertificate",
            "58" => "OwnershipVerificationFailed",
            "59" => "ChallengeCalculationFailed",
            "5A" => "SettingAccessRightsFailed",
            "5B" => "SessionKeyCreationDerivationFailed",
            "5C" => "ConfigurationDataUsageFailed",
            "5D" => "DeauthenticationFailed",
            "70" => "UploadDownloadNotAccepted",
            "71" => "TransferDataSuspended",
            "72" => "GeneralProgrammingFailure",
            "73" => "WrongBlockSequenceCounter",
            "78" => "RequestCorrectlyReceivedResponsePending",
            "7E" => "SubFunctionNotSupportedInActiveSession",
            "7F" => "ServiceNotSupportedInActiveSession",
            "81" => "RPMTooHigh",
            "82" => "RPMTooLow",
            "83" => "EngineIsRunning",
            "84" => "EngineIsNotRunning",
            "85" => "EngineRunTimeTooLow",
            "86" => "TemperatureTooHigh",
            "87" => "TemperatureTooLow",
            "88" => "VehicleSpeedTooHigh",
            "89" => "VehicleSpeedTooLow",
            "8A" => "ThrottlePedalTooHigh",
            "8B" => "ThrottlePedalTooLow",
            "8C" => "TransmissionRangeNotInNeutral",
            "8D" => "TransmissionRangeNotInGear",
            "8F" => "BrakeSwitchNotClosed",
            "90" => "ShifterLeverNotInPark",
            "91" => "TorqueConverterClutchLocked",
            "92" => "VoltageTooHigh",
            "93" => "VoltageTooLow",
            "94" => "ResourceTemporarilyNotAvailable",
            _ => "Unknown",
        }
    }
}

pub(super) fn description(key: &str, v: &str, kinds: &[Kind], ws: &Workspace) -> String {
    match key {
        "pgn" => crate::j1939::parse(v)
            .map(crate::j1939::name)
            .unwrap_or_default(),
        "layer" => ws.get(v).map(|l| l.name.clone()).unwrap_or_default(),
        "nrc" => reason(kinds.contains(&Kind::Kwp), v).into(),
        "sid" | "service" | "mode" => {
            let Ok(id) = u8::from_str_radix(v, 16) else {
                return String::new();
            };
            if key == "sid" && id == 0x7f {
                return "Negative response".into();
            }
            let mut names = Vec::new();
            for &kind in kinds {
                if !matches!(kind, Kind::Obd | Kind::Uds | Kind::Kwp)
                    || key == "mode" && kind != Kind::Obd
                {
                    continue;
                }
                if let Some(spec) = crate::diag::specs(kind)
                    .iter()
                    .find(|s| s.sid == id & !0x40)
                    && !names.contains(&spec.name)
                {
                    names.push(spec.name);
                }
            }
            let name = names.join(" / ");
            if key == "sid" && id & 0x40 != 0 && !name.is_empty() {
                format!("Positive · {name}")
            } else {
                name
            }
        }
        _ => String::new(),
    }
}
pub(super) fn request(e: &Value) -> bool {
    e["note"] == "Observed request" || e["dir"] == "TX" && e["note"] != "Served response"
}
fn defaults(k: Option<Kind>) -> Vec<Column> {
    use Column::*;
    use Kind::*;
    let mut v = vec![Time, Dir];
    match k {
        None => v.extend([Layer, Id]),
        Some(Can) => v.push(Id),
        Some(Obd) => v.extend([Id, Pid, Service, Value]),
        Some(J1939 | J1939Tp | Uds | Kwp) => v.extend([Id, Service]),
        _ => {}
    }
    v.extend([Bytes, Hex, Ascii]);
    v
}
fn table_text(ui: &Ui, r: Rect, label: &str, color: Color32, code: bool, right: bool) {
    let rect = r.shrink2(vec2(8., 0.));
    let (pos, align) = if right {
        (rect.right_center(), Align2::RIGHT_CENTER)
    } else {
        (rect.left_center(), Align2::LEFT_CENTER)
    };
    let font = if code {
        FontId::monospace(13.)
    } else {
        FontId::proportional(12.)
    };
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .text(pos, align, label, font, color);
}
fn title(col: Column, k: Option<Kind>) -> &'static str {
    use Column::*;
    use Kind::*;
    match col {
        Time => "Time",
        Dir => "Dir",
        Layer => "Layer",
        Bytes => "Bytes",
        Pid => "PID / ID",
        Value => "Value",
        Hex => "Data (hex)",
        Ascii => "Data (ASCII)",
        Id => match k {
            Some(Can) => "CAN ID",
            Some(J1939 | J1939Tp) => "PGN",
            Some(Obd) => "Mode",
            Some(Kwp | Uds) => "SID",
            _ => "ID / PGN",
        },
        Service => match k {
            Some(J1939 | J1939Tp) => "PGN name",
            Some(Obd) => "Parameter",
            _ => "Service",
        },
    }
}
pub(super) fn column_picker(ui: &mut Ui, k: Option<Kind>, v: &mut Vec<Column>) {
    for (i, col) in v.clone().into_iter().enumerate() {
        ui.horizontal(|ui| {
            let mut yes = true;
            if ui.checkbox(&mut yes, title(col, k)).changed() && v.len() > 1 {
                v.remove(i);
            }
            right(ui, |ui| {
                if ui.add_enabled(i + 1 < v.len(), Button::new("↓")).clicked() {
                    v.swap(i, i + 1)
                }
                if ui.add_enabled(i > 0, Button::new("↑")).clicked() {
                    v.swap(i, i - 1)
                }
            });
        });
    }
    for col in defaults(k) {
        if !v.contains(&col) && ui.checkbox(&mut false, title(col, k)).changed() {
            v.push(col)
        }
    }
    if ui.button("Restore defaults").clicked() {
        *v = defaults(k);
    }
}

struct Query {
    args: Value,
    epoch: u64,
    fetch: bool,
    latest: u64,
    lost: u64,
    counts: bool,
}
struct Batch {
    state: Value,
    page: Option<Value>,
    counts: Option<Vec<(String, u64)>>,
}
fn refresh(view: &mut view::LogView, client: &Client, q: &Query) -> Result<Batch> {
    let state = view.call(client, "view_sync", &q.args)?;
    let mut batch = Batch {
        state,
        page: None,
        counts: None,
    };
    if batch.state["view"].is_null() {
        return Ok(batch);
    }
    let changed =
        number(&batch.state["latest"]) != q.latest || number(&batch.state["lost"]) != q.lost;
    if changed || q.fetch {
        batch.page = Some(view.call(client, "view_page", &q.args)?);
    }
    if q.counts {
        let data = view.call(client, "view_values", &q.args)?;
        let mut counts = data["counts"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, n)| (k.clone(), number(n)))
            .collect::<Vec<_>>();
        counts.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        batch.counts = Some(counts);
    }
    Ok(batch)
}

pub(super) struct Traffic {
    tx: mpsc::Sender<Query>,
    rx: mpsc::Receiver<(Query, Result<Batch>)>,
    busy: bool,
    epoch: u64,
    pub total: usize,
    pub scope: usize,
    page: Value,
    first: usize,
    tail: bool,
    offset: f32,
    inspection: Value,
    selection: u64,
    previous: Value,
    field: String,
    last: Instant,
    last_counts: Instant,
    jump: Option<u64>,
    scroll: Option<usize>,
    widths: HashMap<Column, f32>,
}
impl Traffic {
    pub fn new(client: Client) -> Self {
        let (tx, input) = mpsc::channel::<Query>();
        let (output, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut log = view::LogView::default();
            while let Ok(q) = input.recv() {
                let data = refresh(&mut log, &client, &q);
                if output.send((q, data)).is_err() {
                    break;
                }
            }
        });
        Self {
            tx,
            rx,
            busy: false,
            epoch: 0,
            total: 0,
            scope: 0,
            page: Value::Null,
            first: 0,
            tail: true,
            offset: 0.,
            inspection: Value::Null,
            selection: 0,
            previous: Value::Null,
            field: String::new(),
            last: Instant::now(),
            last_counts: Instant::now(),
            jump: None,
            scroll: None,
            widths: HashMap::new(),
        }
    }
    pub fn latest(&mut self) {
        self.jump = None;
        self.inspection = Value::Null;
        self.tail = true;
        self.scroll = Some(self.total);
    }
    pub fn reset(&mut self) {
        self.epoch += 1;
        self.page = Value::Null;
        self.first = 0;
        self.tail = true;
        self.total = 0;
        self.scope = 0;
        self.selection = 0;
        self.inspection = Value::Null;
        self.previous = Value::Null;
        self.field.clear();
        self.jump = None;
        self.scroll = None;
        self.offset = 0.;
    }
    pub fn sync(
        &mut self,
        revision: u64,
        layers: Vec<String>,
        filter: &mut filter::Filter,
    ) -> Result<Option<Value>> {
        let mut args =
            json!({"revision":revision,"layers":layers,"filter":filter.expr(),"near":filter.near});
        if self.previous != args {
            self.epoch += 1;
            self.previous = args.clone();
            self.inspection = Value::Null;
            self.page = Value::Null;
            self.field.clear();
            if !self.tail && self.jump.is_none() {
                self.jump = (self.selection != 0).then_some(self.selection);
            }
        }
        let mut state = None;
        if let Ok((q, data)) = self.rx.try_recv() {
            self.busy = false;
            if q.epoch == self.epoch {
                let b = data?;
                self.total = number(&b.state["view"]["total"]) as usize;
                self.scope = number(&b.state["view"]["unfiltered"]) as usize;
                if let Some(page) = b.page {
                    if q.args["anchor"].as_u64().is_some() && q.args["anchor"].as_u64() == self.jump
                    {
                        self.jump = None;
                        self.scroll = Some((number(&page["before"]) as usize).saturating_sub(3));
                    }
                    self.page = page;
                }
                if let Some(counts) = b.counts
                    && q.args["field"] == filter.field
                {
                    filter.values = counts;
                    self.field.clone_from(&filter.field);
                }
                state = Some(b.state);
            }
        }
        let start = number(&self.page["start"]) as usize;
        let end = start + list(&self.page["events"]).len();
        let fetch = self.page.is_null()
            || self.jump.is_some()
            || if self.tail {
                end < self.total
            } else {
                self.first < start || self.first.saturating_add(100).min(self.total) > end
            };
        if filter.field.is_empty() {
            self.field.clear()
        }
        let counts = !filter.field.is_empty()
            && (self.field != filter.field || self.last_counts.elapsed().as_millis() > 750);
        if !self.busy && (fetch || counts || self.last.elapsed().as_millis() >= 55) {
            args["field"] = json!(filter.field);
            args["limit"] = json!(256);
            args["anchor"] = json!(self.jump);
            if !self.tail {
                args["start"] = json!(self.first.saturating_sub(64));
            }
            self.tx
                .send(Query {
                    args,
                    epoch: self.epoch,
                    fetch,
                    counts,
                    latest: number(&self.page["latest"]),
                    lost: number(&self.page["lost"]),
                })
                .map_err(|_| "Log view stopped")?;
            self.busy = true;
            self.last = Instant::now();
            if counts {
                self.last_counts = self.last;
            }
        }
        Ok(state)
    }
}
fn service(e: &Value, k: Kind, ws: &Workspace) -> String {
    if !k.diagnostic() && k != Kind::J1939Tp {
        return String::new();
    }
    let d = &e["decoded"];
    if matches!(k, Kind::J1939 | Kind::J1939Tp) {
        return d["name"].as_str().unwrap_or(text(&d["warning"])).into();
    }
    let data = text(&e["data"]);
    if data.starts_with("7F ") {
        let kwp = k == Kind::Kwp;
        let i = if kwp && data.starts_with("7F 80 ") {
            9
        } else {
            6
        };
        let code = data.get(i..i + 2).unwrap_or("?");
        return format!("NRC {code} · {}", reason(kwp, code));
    }
    if !list(&d["parameters"]).is_empty() {
        return parameters(e, "name");
    }
    if let Some(name) = d["name"].as_str() {
        return name.into();
    }
    let name = description("service", data.get(..2).unwrap_or(""), &[k], ws);
    if name.is_empty() && !data.is_empty() {
        "Unknown".into()
    } else {
        name
    }
}
fn parameters(e: &Value, key: &str) -> String {
    list(&e["decoded"]["parameters"])
        .iter()
        .filter_map(|p| p[key].as_str())
        .collect::<Vec<_>>()
        .join(" · ")
}
fn cell(col: Column, e: &Value, n: &Layer, ws: &Workspace) -> String {
    use Column::*;
    let data = text(&e["data"]);
    match col {
        Time => stamp(number(&e["time"]), ws.clock == "micro"),
        Dir => text(&e["dir"]).into(),
        Layer => n.name.clone(),
        Id if e["pgn"].is_string() => text(&e["pgn"]).into(),
        Id if n.kind == Kind::Obd => text(&e["decoded"]["mode"]).into(),
        Id if n.kind.diagnostic() => data.get(..2).unwrap_or("").into(),
        Id => text(&e["can"]).into(),
        Service => {
            let mut label = service(e, n.kind, ws);
            let note = text(&e["note"]);
            if !label.is_empty() && !matches!(note, "" | "positive" | "negative" | "pending") {
                label.push_str(" · ");
                label.push_str(note);
            }
            label
        }
        Pid => parameters(e, "pid"),
        Value => {
            let d = &e["decoded"];
            let values = parameters(e, "display");
            d["display"]
                .as_str()
                .unwrap_or_else(|| {
                    if values.is_empty() {
                        text(&d["warning"])
                    } else {
                        &values
                    }
                })
                .into()
        }
        Bytes => ((data.len() + 1) / 3).to_string(),
        Hex if data.is_empty() => text(&e["note"]).into(),
        Hex => data.chars().take(768).collect(),
        Ascii => data
            .split_whitespace()
            .take(256)
            .filter_map(|h| u8::from_str_radix(h, 16).ok())
            .map(|b| {
                if (32..127).contains(&b) {
                    char::from(b)
                } else {
                    '.'
                }
            })
            .collect(),
    }
}

fn term(col: Option<Column>, e: &Value, n: &Layer) -> String {
    let data = text(&e["data"]);
    match col {
        Some(Column::Time) => format!("time:{}", e["time"]),
        Some(Column::Dir) => format!("dir:{}", text(&e["dir"])),
        Some(Column::Bytes) => format!("len:{}", (data.len() + 1) / 3),
        Some(Column::Layer) => format!("layer:{}", n.id),
        Some(Column::Hex | Column::Ascii) if !data.is_empty() && data.len() < 384 => {
            format!("data:\"{data}\"")
        }
        Some(Column::Id | Column::Service) if e["pgn"].is_string() => {
            format!("pgn:{}", text(&e["pgn"]))
        }
        Some(Column::Id) if !text(&e["can"]).is_empty() => format!("id:{}", text(&e["can"])),
        Some(Column::Id) if e["decoded"]["mode"].is_string() => {
            format!("mode:{}", text(&e["decoded"]["mode"]))
        }
        Some(Column::Id) if n.kind.diagnostic() && data.len() >= 2 => format!("sid:{}", &data[..2]),
        Some(Column::Service) if n.kind.diagnostic() && data.len() >= 2 => {
            let sid = if data.starts_with("7F ") && data.len() >= 5 {
                &data[3..5]
            } else {
                &data[..2]
            };
            format!(
                "service:{:02X}",
                u8::from_str_radix(sid, 16).unwrap_or(0) & !0x40
            )
        }
        _ => format!("seq:{}", e["seq"]),
    }
}
fn details(ui: &mut Ui, v: &Value) {
    if let Some(map) = v.as_object() {
        for (key, val) in map {
            if key == "raw" {
                continue;
            }
            if val.is_object() || val.is_array() {
                ui.strong(key);
                ui.indent(key, |ui| details(ui, val));
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(key);
                    ui.label(
                        val.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| val.to_string()),
                    );
                });
            }
        }
    } else if let Some(rows) = v.as_array() {
        if rows.is_empty() {
            ui.weak("None");
        }
        for (i, row) in rows.iter().enumerate() {
            ui.push_id(i, |ui| {
                details(ui, row);
                ui.separator();
            });
        }
    } else {
        ui.label(v.as_str().unwrap_or_default());
    }
}
fn inspector(ui: &mut Ui, data: &Value, ws: &Workspace) -> bool {
    let e = &data["event"];
    let mut close = false;
    let c = palette(ui.ctx());
    let raw = text(&e["data"]);
    ui.spacing_mut().item_spacing = vec2(7., 4.);
    ui.spacing_mut().interact_size.y = 20.;
    ui.horizontal(|ui| {
        ui.label(heading_text(&format!(
            "Payload · {} bytes",
            (raw.len() + 1) / 3
        )));
        for (flag, s) in [("fd", "FD"), ("brs", "BRS"), ("rtr", "RTR")] {
            if e[flag] == true {
                ui.label(heading_text(s));
            }
        }
        right(ui, |ui| {
            close = icon_button(ui, "close", "Close details");
            if ui.button("Copy data").clicked() {
                ui.ctx().copy_text(raw.to_owned());
            }
        });
    });
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if !text(&e["note"]).is_empty() {
                ui.label(text(&e["note"]));
            }
            if !e["decoded"].is_null() {
                details(ui, &e["decoded"]);
            }
            if raw.len() < 2048 {
                Grid::new("payload")
                    .num_columns(2)
                    .spacing(vec2(12., 4.))
                    .show(ui, |ui| {
                        ui.label(RichText::new("Data (hex)").size(12.).color(c.muted));
                        ui.monospace(raw);
                        ui.end_row();
                        if let Ok(n) = ws.get(text(&e["id"])) {
                            ui.label(RichText::new("Data (ASCII)").size(12.).color(c.muted));
                            ui.monospace(cell(Column::Ascii, e, n, ws));
                            ui.end_row();
                        }
                    });
            } else {
                ui.collapsing("Payload", |ui| {
                    ScrollArea::vertical().max_height(140.).show_rows(
                        ui,
                        18.,
                        raw.len().div_ceil(96),
                        |ui, r| {
                            for row in r {
                                ui.monospace(&raw[row * 96..((row + 1) * 96).min(raw.len())]);
                            }
                        },
                    );
                });
            }
            let frames = list(&data["frames"]);
            if !frames.is_empty() {
                ui.label(heading_text(&format!("Frames · {}", frames.len())));
                ScrollArea::both()
                    .id_salt("frames")
                    .max_height(180.)
                    .show_rows(ui, 18., frames.len(), |ui, rows| {
                        for i in rows {
                            let f = &frames[i];
                            if f.is_null() {
                                ui.weak("Frame expired");
                                continue;
                            }
                            ui.monospace(format!(
                                "{}   {}  {:8}  {}",
                                stamp(number(&f["time"]), ws.clock == "micro"),
                                text(&f["dir"]),
                                text(&f["can"]),
                                text(&f["data"])
                            ));
                        }
                    });
            }
        });
    close
}
impl App {
    fn columns(&self) -> Vec<Column> {
        self.ws
            .columns
            .get(&self.selected)
            .cloned()
            .unwrap_or_else(|| defaults(self.selected_layer().map(|n| n.kind)))
    }
    pub(super) fn columns_dialog(&mut self) {
        self.dialog = Some(dialogs::Dialog::Columns(
            self.selected.clone(),
            self.columns(),
        ));
    }
    pub(super) fn traffic_ui(&mut self, ui: &mut Ui) {
        let c = palette(ui.ctx());
        let columns = self.columns();
        let k = self.selected_layer().map(|n| n.kind);
        let layers = self.layers();
        let kinds = self
            .ws
            .nodes
            .iter()
            .filter(|n| layers.is_empty() || layers.contains(&n.id))
            .map(|n| n.kind)
            .collect::<Vec<_>>();
        let bus_error = text(&self.bus(&self.selected)["error"]).to_owned();
        let f = self.filters.entry(self.selected.clone()).or_default();
        f.ui(ui, &kinds, k.is_none(), &self.ws);
        let t = &mut self.traffic;
        let mut cols = vec![];
        let mut context_column = ui.data(|d| d.get_temp::<Column>(Id::new("cell_filter")));
        let mut width = 20.;
        let empty = t.total == 0 && t.widths.is_empty();
        // Like a content-sized table, distribute spare space over the header widths
        // until the first batch supplies data. Don't override manual column sizing.
        let mut clock_clicked = false;
        let hex_width = if empty {
            76.
        } else {
            let longest = list(&t.page["events"])
                .iter()
                .map(|e| text(&e["data"]).len())
                .max()
                .unwrap_or_default()
                .min(768);
            let advance = ui.fonts_mut(|fonts| fonts.glyph_width(&FontId::monospace(13.), '0'));
            (longest as f32 * advance + 17.).max(76.)
        };
        for col in columns {
            let w = t.widths.get(&col).copied().unwrap_or(if empty {
                match col {
                    Column::Time => {
                        if self.ws.clock == "micro" {
                            93.
                        } else {
                            70.
                        }
                    }
                    Column::Dir => 34.,
                    Column::Id => match k {
                        Some(Kind::Can) => 59.,
                        Some(Kind::Uds | Kind::Kwp) => 36.,
                        Some(Kind::J1939 | Kind::J1939Tp) => 43.,
                        _ => 61.,
                    },
                    Column::Bytes => 48.,
                    Column::Hex => 76.,
                    Column::Ascii => 86.,
                    Column::Layer => 45.,
                    Column::Service => {
                        if matches!(k, Some(Kind::Uds | Kind::Kwp)) {
                            57.
                        } else {
                            76.
                        }
                    }
                    Column::Pid => 61.,
                    Column::Value => 46.,
                }
            } else {
                match col {
                    Column::Time => 127.,
                    Column::Dir => 39.,
                    Column::Layer => 132.,
                    Column::Id if matches!(k, Some(Kind::Uds | Kind::Kwp | Kind::Obd)) => 50.,
                    Column::Id => 83.,
                    Column::Service => 175.,
                    Column::Pid => 80.,
                    Column::Value => 110.,
                    Column::Bytes => 48.,
                    Column::Hex => hex_width,
                    Column::Ascii => 140.,
                }
            });
            cols.push((col, width, w));
            width += w;
        }
        let extra = ui.available_width() - width;
        if extra > 0. && empty && !cols.is_empty() {
            let ratio = (ui.available_width() - 20.) / (width - 20.);
            width = 20.;
            for (_, x, w) in &mut cols {
                *x = width;
                *w *= ratio;
                width += *w;
            }
        } else if extra > 0.
            && let Some(i) = cols.iter().rposition(|v| {
                matches!(v.0, Column::Ascii | Column::Hex) && !t.widths.contains_key(&v.0)
            })
        {
            cols[i].2 += extra;
            for col in &mut cols[i + 1..] {
                col.1 += extra;
            }
            width += extra;
        }
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 27.), Sense::hover());
        ui.painter().rect_filled(header, 0., c.panel);
        ui.painter().hline(
            header.x_range(),
            header.bottom() - 0.5,
            Stroke::new(1_f32, c.line),
        );
        ui.painter().vline(
            header.left() + 19.5 - t.offset,
            header.y_range(),
            Stroke::new(1_f32, c.line),
        );
        for &(col, x, w) in &cols {
            let r = Rect::from_min_size(header.min + vec2(x - t.offset, 0.), vec2(w, 27.));
            let label = if col == Column::Time {
                clock_clicked = ui
                    .interact(
                        r.shrink2(vec2(4., 0.)),
                        ui.id().with("clock-header"),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Switch time format")
                    .clicked();
                if self.ws.clock == "micro" {
                    "Time (µs/min)"
                } else {
                    "Time (µs)"
                }
            } else {
                title(col, k)
            };
            table_text(ui, r, label, c.muted, false, false);
            ui.painter()
                .vline(r.right(), r.y_range(), Stroke::new(1.0_f32, c.line));
            let drag = ui
                .interact(
                    Rect::from_center_size(r.right_center(), vec2(8., 26.)),
                    ui.id().with(col),
                    Sense::drag(),
                )
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            if drag.dragged() {
                t.widths
                    .insert(col, (w + drag.drag_delta().x).clamp(38., 1500.));
            }
        }
        clip_table_body(ui);
        if t.total == 0 {
            ui.painter().text(
                header.left_bottom() + vec2(12., 10.),
                Align2::LEFT_TOP,
                if !bus_error.is_empty() {
                    &bus_error
                } else if f.expr().is_null() {
                    "No captured traffic."
                } else {
                    "No matches. Edit the display filter or choose Show all."
                },
                FontId::proportional(12.),
                c.muted,
            );
        }
        let mut inspect = None;
        let mut duplicate = None;
        let mut scroll = ScrollArea::both()
            .id_salt(("traffic", &self.selected))
            .auto_shrink([false; 2])
            .stick_to_bottom(t.tail);
        if let Some(i) = t.scroll.take() {
            scroll = scroll.vertical_scroll_offset(i as f32 * 26.);
        }
        // Reserve virtual rows below the expanded packet. Only the visible
        // page is searched, and the detail body scrolls independently for large PDUs.
        let events = list(&t.page["events"]);
        let start = number(&t.page["start"]) as usize;
        let expanded = t.inspection["event"]["seq"].as_u64().and_then(|seq| {
            events
                .iter()
                .position(|e| e["seq"] == seq)
                .map(|index| start + index + 1)
        });
        if expanded.is_none() {
            t.inspection = Value::Null;
        }
        let after = expanded.unwrap_or(t.total);
        let extra = if expanded.is_some() {
            let frames = list(&t.inspection["frames"]).len();
            let decoded = usize::from(!t.inspection["event"]["decoded"].is_null());
            4 + 3 * decoded + if frames > 0 { 1 + frames.min(4) } else { 0 }
        } else {
            0
        };
        let logical_row = |slot: usize| slot - extra.min(slot.saturating_sub(after));
        let mut close_detail = false;
        let result = scroll.show_rows(ui, 26., t.total + extra, |ui, rows| {
            t.first = logical_row(rows.start);
            ui.set_min_width(width);
            if extra > 0 && rows.start < after + extra && rows.end > after {
                let y = ui.cursor().top() + (after as f32 - rows.start as f32) * 26.;
                let rect = Rect::from_min_size(
                    pos2(ui.clip_rect().left(), y),
                    vec2(ui.clip_rect().width(), extra as f32 * 26.),
                );
                ui.painter().rect_filled(rect, 0., c.panel);
                let mut detail = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("inspection", t.selection))
                        .max_rect(rect.shrink2(vec2(12., 6.))),
                );
                detail.shrink_clip_rect(rect);
                close_detail = inspector(&mut detail, &t.inspection, &self.ws);
            }
            for slot in rows {
                if (after..after + extra).contains(&slot) {
                    ui.add_space(26.);
                    continue;
                }
                let i = logical_row(slot);
                let (r, response) = ui.allocate_exact_size(
                    vec2(width.max(ui.available_width()), 26.),
                    Sense::click(),
                );
                let Some(e) = i.checked_sub(start).and_then(|j| events.get(j)) else {
                    continue;
                };
                let seq = number(&e["seq"]);
                let Ok(n) = self.ws.get(text(&e["id"])) else {
                    continue;
                };
                let nearby = list(&t.page["neighbors"]).contains(&e["seq"]);
                if response.hovered() || t.selection == seq {
                    ui.painter().rect_filled(r, 0., c.sel);
                } else if nearby {
                    ui.painter().rect_filled(r, 0., c.panel);
                    ui.painter().rect_filled(
                        Rect::from_min_size(r.min, vec2(3., r.height())),
                        0.,
                        c.muted,
                    );
                }
                ui.painter()
                    .hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, c.rule));
                glyph(
                    ui,
                    if t.inspection["event"]["seq"] == seq {
                        "collapse"
                    } else {
                        "expand"
                    },
                    14.,
                )
                .tint(c.muted)
                .paint_at(
                    ui,
                    Rect::from_center_size(r.left_center() + vec2(10., 0.), Vec2::splat(14.)),
                );
                let dir = match text(&e["dir"]) {
                    "RX" => c.green,
                    "TX" => c.blue,
                    "ERR" => c.warn,
                    _ => c.muted,
                };
                for &(col, x, w) in &cols {
                    let bounds = Rect::from_min_size(r.min + vec2(x, 0.), vec2(w, 26.));
                    if !ui.is_rect_visible(bounds) {
                        continue;
                    }
                    if response.secondary_clicked()
                        && response
                            .interact_pointer_pos()
                            .is_some_and(|p| bounds.contains(p))
                    {
                        context_column = Some(col);
                        ui.data_mut(|d| d.insert_temp(Id::new("cell_filter"), col));
                    }
                    let color = if col == Column::Dir || e["dir"] == "ERR" {
                        dir
                    } else if nearby || col == Column::Time {
                        c.muted
                    } else {
                        c.ink
                    };
                    table_text(
                        ui,
                        bounds,
                        &cell(col, e, n, &self.ws),
                        color,
                        !matches!(col, Column::Layer | Column::Service | Column::Value),
                        col == Column::Bytes,
                    );
                }
                if response.double_clicked() {
                    duplicate = Some(e.clone())
                } else if response.clicked() {
                    t.selection = seq;
                    if response
                        .interact_pointer_pos()
                        .is_some_and(|p| p.x < r.left() + 20.)
                        || !t.inspection.is_null()
                    {
                        inspect = Some(seq);
                    }
                }
                response.context_menu(|ui| {
                    if ui.button("Inspect").clicked() {
                        inspect = Some(seq);
                        ui.close();
                    }
                    if ui.button("Copy data").clicked() {
                        ui.ctx().copy_text(text(&e["data"]).into());
                        ui.close();
                    }
                    if ui.button("Copy to Send").clicked() {
                        duplicate = Some(e.clone());
                        ui.close();
                    }
                    if f.cell_menu(ui, &term(context_column, e, n)) {
                        t.jump = Some(seq);
                        t.tail = false;
                    }
                    if !f.expr().is_null()
                        && ui
                            .button(if f.near.is_none() {
                                "Show nearby"
                            } else {
                                "Hide nearby"
                            })
                            .clicked()
                    {
                        f.near = if f.near.is_none() { Some(seq) } else { None };
                        t.jump = Some(seq);
                        t.tail = false;
                        ui.close();
                    }
                });
            }
        });
        t.offset = result.state.offset.x;
        if close_detail {
            t.inspection = Value::Null;
        }
        t.tail = t.inspection.is_null()
            && t.jump.is_none()
            && result.state.offset.y + result.inner_rect.height() >= result.content_size.y - 2.;
        if !t.tail {
            let r = Rect::from_min_size(
                result.inner_rect.right_bottom() - vec2(50., 50.),
                Vec2::splat(34.),
            );
            if ui
                .put(
                    r,
                    Button::image(glyph(ui, "arrow-down", 19.).tint(c.blue)).corner_radius(8.),
                )
                .on_hover_text("Latest")
                .clicked()
            {
                t.latest();
            }
        }
        if let Some(seq) = inspect {
            if t.inspection["event"]["seq"] == seq {
                t.inspection = Value::Null;
            } else {
                match self.client.call("trace_inspect", json!({"seq":seq})) {
                    Ok(v) => {
                        t.tail = false;
                        t.selection = seq;
                        if let Some(index) =
                            list(&t.page["events"]).iter().position(|e| e["seq"] == seq)
                        {
                            let row = start + index;
                            let bottom = (result.state.offset.y + result.inner_rect.height()) / 26.;
                            if row as f32 + 5. > bottom {
                                t.scroll = Some(row.saturating_sub(2));
                            }
                        }
                        t.inspection = v;
                    }
                    Err(e) => self.report(e),
                }
            }
        }
        if clock_clicked {
            let mut ws = self.ws.clone();
            ws.clock = if ws.clock == "micro" { "full" } else { "micro" }.into();
            if let Err(e) = self.commit(ws, &self.selected.clone()) {
                self.report(e);
            }
        }
        if let Some(e) = duplicate {
            self.duplicate(&e);
        }
    }
}
