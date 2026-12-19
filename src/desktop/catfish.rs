use super::{Client, Result, Value, json, logfile};
use crate::{
    catfish::{Profile, Rules},
    config::Workspace,
    engine::string,
    trace::Capture,
};
use std::fs::File;

pub const ICON: &str = include_str!("../../resources/catfish.svg");

pub fn document() -> String {
    include_str!("../../ui/catfish.html")
        .replace("/*CATFISH_ICON*/", ICON)
        .replace("/*STYLE*/", include_str!("../../ui/app.css"))
        .replace("/*TOOL_STYLE*/", include_str!("../../ui/catfish.css"))
        .replace("/*SCRIPT*/", include_str!("../../ui/catfish.js"))
}

#[derive(Default)]
pub struct Session {
    running: Option<Run>,
    workspace: Workspace,
    file: Option<(Workspace, Capture)>,
}

struct Run {
    layer: String,
    ids: Vec<usize>,
    next_id: usize,
}

impl Run {
    fn replace(
        &mut self,
        client: &Client,
        mut rules: Rules,
        count: usize,
        removed: Option<usize>,
        reload: bool,
    ) -> Result<()> {
        let mut ids = if reload { Vec::new() } else { self.ids.clone() };
        if let Some(i) = removed {
            if i >= ids.len() {
                return Err("Unknown rule".into());
            }
            ids.remove(i);
        }
        let added = count.checked_sub(ids.len()).ok_or("Rule list changed")?;
        let next = self.next_id + added;
        ids.extend(self.next_id..next);
        rules.bind_ids(&ids);
        client.update_responder(self.layer.clone(), Box::new(rules))?;
        self.next_id = next;
        self.ids = ids;
        Ok(())
    }
}

fn streams(ws: &Workspace) -> Result<Vec<Value>> {
    let mut streams = Vec::new();
    for t in ws.nodes.iter().filter(|l| l.kind.transport()) {
        let label = format!("{} / {}", ws.get(&t.parent)?.name, t.name);
        let mut diagnostics = ws
            .children(&t.id)
            .filter(|l| l.kind.diagnostic())
            .peekable();
        if diagnostics.peek().is_some() {
            streams.push(
                json!({"id":t.id,"stack":true,"kind":t.kind,"label":format!("{label} · Auto")}),
            );
        }
        for d in diagnostics {
            streams.push(json!({"id":d.id,"kind":t.kind,"label":format!("{label} / {}",d.name),"protocol":d.kind}));
        }
        streams.push(json!({"id":t.id,"kind":t.kind,"label":format!("{label} · Transport")}));
    }
    Ok(streams)
}

fn picker() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("ECU Catfish profile", &["catfish"])
}

fn save(profile: &Profile) -> Result<Value> {
    let Some(mut path) = picker().set_file_name("ECU.catfish").save_file() else {
        return Ok(Value::Null);
    };
    if path.extension().is_none() {
        path.set_extension("catfish");
    }
    logfile::save(&path, |w| {
        serde_json::to_writer_pretty(w, profile).map_err(|e| e.to_string())
    })?;
    Ok(json!(
        path.file_name().unwrap_or_default().to_string_lossy()
    ))
}

impl Session {
    fn sync(&mut self, client: &Client, args: &Value) -> Result<Value> {
        let (revision, workspace, links) = client.endpoints(args["revision"].as_u64())?;
        let mut state = json!({"revision":revision,"links":links});
        if let Some(ws) = workspace {
            let mut endpoints = Vec::new();
            for t in ws.nodes.iter().filter(|n| n.kind.transport()) {
                let bus = ws.get(&t.parent)?;
                endpoints.push(json!({
                    "id":t.id,"bus":bus.id,"name":format!("{} / {}",bus.name,t.name),
                    "protocol":t.kind.describe_transport(),"route":t.route(),
                    "passive":ws.active(&t.id).is_err(),"binding":ws.endpoint_key(&t.id)?
                }));
            }
            if let Some(layer) = args["layer"].as_str().and_then(|id| ws.get(id).ok()) {
                state["selected"] = json!(if layer.kind.diagnostic() {
                    &layer.parent
                } else {
                    &layer.id
                });
            }
            state["endpoints"] = Value::Array(endpoints);
            state["streams"] = Value::Array(streams(&ws)?);
            self.workspace = ws;
        }
        Ok(state)
    }

    fn open_log(&mut self, client: &Client) -> Result<Value> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Commtool logs", &["ctlog"])
            .pick_file()
        else {
            return Ok(Value::Null);
        };
        let file = File::open(&path).map_err(|e| e.to_string())?;
        let (ws, trace, _) = logfile::read_log(file, client.buffer_limits()?)?;
        let result = json!({"name":path.file_name().unwrap_or_default().to_string_lossy(),"streams":streams(&ws)?});
        self.file = Some((ws, trace.capture));
        Ok(result)
    }
}

impl super::Tool for Session {
    fn stop(&mut self, client: &Client) -> Result<()> {
        if let Some(run) = self.running.take() {
            client.stop_responder(run.layer)?;
        }
        Ok(())
    }
    fn call(&mut self, client: &Client, method: &str, args: &Value) -> Result<Value> {
        match method {
            "endpoints" => return self.sync(client, args),
            "save" => {
                return save(
                    &serde_json::from_value(args["profile"].clone()).map_err(|e| e.to_string())?,
                );
            }
            "stop" => {
                self.stop(client)?;
                return Ok(Value::Null);
            }
            "poll" => {
                let Some(run) = &self.running else {
                    return Ok(Value::Null);
                };
                let status = client.responder_status(
                    run.layer.clone(),
                    args["after"].as_u64().unwrap_or_default(),
                )?;
                if status.is_null() {
                    self.running = None;
                }
                return Ok(status);
            }
            "start" if self.running.is_some() => return Err("Responder running".into()),
            "open_log" => return self.open_log(client),
            _ => {}
        }
        let id = string(args, "layer")?;
        if let Some(run) = &self.running
            && run.layer != id
        {
            return Err("Transport changed".into());
        }
        let target = self.workspace.get(id)?;
        let mut profile: Profile = if method == "load" {
            let Some(path) = picker().pick_file() else {
                return Ok(Value::Null);
            };
            serde_json::from_reader(std::io::BufReader::new(
                File::open(path).map_err(|e| e.to_string())?,
            ))
            .map_err(|e| e.to_string())?
        } else {
            serde_json::from_value(args["profile"].clone()).map_err(|e| e.to_string())?
        };
        let removed = match method {
            "remove" => {
                let index = args["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&i| i < profile.rules.len())
                    .ok_or("Unknown rule")?;
                profile.rules.remove(index);
                Some(index)
            }
            "start" | "apply" | "load" | "import" => None,
            _ => return Err("Unknown tool action".into()),
        };
        let (rules, report) = if method == "import" {
            // Local menus need only layer metadata. Freeze the actual log at Import.
            let current;
            let (source, log) = if args["file"] == true {
                self.file.as_ref().ok_or("No log open")?
            } else {
                current = client.snapshot(None)?;
                &current
            };
            let (rules, report) = profile.import(
                target,
                source,
                log,
                string(args, "source")?,
                args["stack"] == true,
            )?;
            (rules, Some(report))
        } else {
            (profile.compile(target)?, None)
        };
        if method == "start" {
            let binding = self.workspace.endpoint_key(id)?;
            if binding != args["binding"] {
                return Err("Transport changed".into());
            }
            client.serve(id.into(), binding, Box::new(rules))?;
            let next_id = profile.rules.len();
            self.running = Some(Run {
                layer: id.into(),
                ids: (0..next_id).collect(),
                next_id,
            });
            return Ok(Value::Null);
        }
        if let Some(run) = &mut self.running {
            run.replace(
                client,
                rules,
                profile.rules.len(),
                removed,
                method == "load",
            )?;
        }
        Ok(
            json!({"profile":profile,"report":report,"ids":self.running.as_ref().map(|run|&run.ids)}),
        )
    }
}
