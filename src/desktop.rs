use crate::{Result, engine::Client, logfile, read_workspace};
use serde_json::{Value, json};
use std::{path::Path, sync::mpsc, thread};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

fn html() -> String {
    macro_rules! icons {
        ($($name:literal),+) => {
            json!({ $($name: include_str!(concat!("../../commkit/resources/", $name, ".svg"))),+ })
        }
    }
    let icons = icons!(
        "interface",
        "transport",
        "diagnostics",
        "passive",
        "logger",
        "add",
        "remove",
        "expand",
        "collapse",
        "close",
        "icon"
    );
    include_str!("../ui/index.html")
        .replace("/*STYLE*/", include_str!("../ui/app.css"))
        .replace("/*ICONS*/", &icons.to_string())
        .replace("/*SCRIPT*/", include_str!("../ui/app.js"))
}
fn dispatch(client: &Client, method: &str, args: Value) -> Result<Value> {
    let (label, ext) = match method {
        "save" | "load" => ("Commtool configuration", "ctcfg"),
        "save_log" | "load_log" => ("Commtool log", "ctlog"),
        "export_can" => ("SavvyCAN CSV", "csv"),
        _ => return client.call(method, args),
    };
    let revision = args["revision"]
        .as_u64()
        .ok_or("Missing workspace revision")?;
    let dialog = rfd::FileDialog::new().add_filter(label, &[ext]);
    if matches!(method, "load" | "load_log") {
        let Some(path) = dialog.pick_file() else {
            return Ok(Value::Null);
        };
        if method == "load" {
            return client.call(
                "workspace_load",
                json!({"workspace":read_workspace(&path)?,"revision":revision}),
            );
        }
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let (ws, trace, request) = logfile::read_log(file)?;
        let mut state = client.restore(revision, ws, trace, request)?;
        state["file"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
        return Ok(state);
    }
    let state = client.call("workspace_state", json!({}))?;
    let suggested = Path::new(state["workspace"]["name"].as_str().unwrap_or("Untitled"))
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let Some(mut path) = dialog
        .set_file_name(format!("{suggested}.{ext}"))
        .save_file()
    else {
        return Ok(Value::Null);
    };
    if path.extension().is_none() {
        path.set_extension(ext);
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        return Err(format!("Use the .{ext} extension"));
    }
    let (mut ws, capture) = client.snapshot(revision)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match method {
        "save_log" => {
            logfile::save(&path, |w| logfile::write_log(w, ws, &capture))?;
            Ok(json!({"file":name,"rows":capture.len(),"lost":capture.lost}))
        }
        "export_can" => {
            let (rows, skipped) = logfile::save(&path, |w| logfile::write_csv(w, &ws, &capture))?;
            Ok(json!({"file":name,"rows":rows,"skipped":skipped}))
        }
        _ => {
            ws.name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            ws.validate()?;
            save_workspace(&path, &json!(ws))?;
            client.call(
                "workspace_apply",
                json!({"workspace":ws,"revision":revision}),
            )
        }
    }
}
fn save_workspace(path: &Path, ws: &Value) -> Result<()> {
    logfile::save(path, |w| {
        serde_json::to_writer_pretty(w, ws).map_err(|e| e.to_string())
    })
}

#[test]
fn configuration_file_roundtrip() {
    let path = std::env::temp_dir().join(format!(
        "commtool-test-{}-{}.ctcfg",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut ws = json!(crate::config::Workspace::demo());
    save_workspace(&path, &ws).unwrap();
    ws["nodes"][0]["rate"] = json!(250000);
    ws["columns"] = json!({"a":["time","id","ascii","hex"],"#all":["layer","ascii"]});
    save_workspace(&path, &ws).unwrap();
    let config = read_workspace(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(config["nodes"], ws["nodes"]);
    assert_eq!(config["logs"], ws["logs"]);
    assert_eq!(config["columns"], ws["columns"]);
}
pub fn run(client: Client) -> Result<()> {
    use tao::platform::run_return::EventLoopExtRunReturn;
    let mut builder = EventLoopBuilder::<String>::with_user_event();
    #[cfg(test)]
    {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        builder.with_any_thread(true);
    }
    let mut event_loop = builder.build();
    let window = WindowBuilder::new()
        .with_visible(!cfg!(test))
        .with_title("Commtool")
        .with_inner_size(LogicalSize::new(1180., 770.))
        .with_min_inner_size(LogicalSize::new(800., 620.))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for raw in rx {
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let method = value["method"].as_str().unwrap_or_default();
            #[cfg(test)]
            if method == "desktop_report" {
                eprintln!("WebView2 {}", value["args"]);
            }
            let file_op = matches!(
                method,
                "save" | "load" | "save_log" | "load_log" | "export_can"
            );
            let client = client.clone();
            let proxy = proxy.clone();
            let respond = move || {
                let id = &value["id"];
                let method = value["method"].as_str().unwrap_or_default();
                let result = match dispatch(&client, method, value["args"].clone()) {
                    Ok(v) => json!({"id":id,"value":v}),
                    Err(e) => json!({"id":id,"error":e}),
                };
                let _ = proxy.send_event(format!("window.reply({result})"));
            };
            // File pickers and disk I/O must not stall traffic or GUI updates.
            if file_op {
                thread::spawn(respond);
            } else {
                respond()
            }
        }
    });
    let document = html();
    #[cfg(test)]
    let document = document.replace(
        "</body>",
        r##"<script>
 (async()=>{
    const wait=async predicate=>{
        const timeout=performance.now()+8000;
        while(!predicate()){
            if(performance.now()>timeout) throw Error(predicate.toString());
            await new Promise(done=>setTimeout(done,10));
        }
    };
    const report=args=>window.ipc.postMessage(JSON.stringify({method:'desktop_report',args,id:98764}));
    try {
        await wait(()=>node('d'));
        if(retained===500000){
            select('l1');
            await wait(()=>total===500000 && box.querySelector('[data-row="500000"]'));
            chooseColumns();
            el('show-ascii').click();
            await apply();
            if(box.querySelector('.ascii')?.textContent!=='........') throw Error('ASCII data missing');
            const dom=box.querySelectorAll('[data-row]').length;
            const height=box.querySelector('[data-row]').getBoundingClientRect().height;
            report({dom,height,scrollHeight:box.scrollHeight});
            if(dom>256 || height!==rowHeight) throw Error('Row layout');
            const then=performance.now();
            box.scrollTop=250000*rowHeight;
            await wait(()=>box.querySelector('[data-row="250001"]'));
            const row=box.querySelector('[data-row="250001"]');
            const top=row.getBoundingClientRect().top-box.getBoundingClientRect().top;
            report({middleMs:performance.now()-then,top});
            if(top<24 || top>36) throw Error('Middle row misaligned');
            await rpc('virtual_receive',{layer:'a',can_id:'123',data:'01 02'});
            await wait(()=>total===500001);
            const same=box.querySelector('[data-row="250001"]');
            if(following || !same || same.getBoundingClientRect().top-box.getBoundingClientRect().top!==top) throw Error('Scroll position lost on receive');
            box.scrollTop=0;
            await wait(()=>box.querySelector('[data-row="1"]'));
            latest();
            await wait(()=>box.querySelector('[data-row="500001"]'));
            await rpc('virtual_receive',{layer:'a',can_id:'123',data:'3C 20 2E 00 7F 80 FF 7E'});
            await wait(()=>box.querySelector('[data-row="500002"]'));
            const ascii=box.querySelector('[data-row="500002"] .ascii');
            if(ascii.textContent!=='< .....~' || ascii.querySelector('.nonprint')?.textContent!=='....')
                throw Error('ASCII byte mapping');
            if(getComputedStyle(ascii).color===getComputedStyle(ascii.querySelector('.nonprint')).color)
                throw Error('Placeholder color');
            if(!following || box.scrollHeight-box.clientHeight-box.scrollTop>2) throw Error('Follow stopped');
        }
        select('d');
        await send(false);
        await wait(()=>box.querySelector('tr[data-row]:last-child .data')?.textContent.startsWith('62 69 6A'));
        if(box.querySelector('.ascii')) throw Error('Unexpected column on UDS view');
        window.ipc.postMessage(JSON.stringify({method:'desktop_ready',id:98765}));
    } catch(e) {report(String(e))}
 })();
 </script></body>"##,
    );
    // WebView2 reports NavigateToString as a data URL on Windows.
    let initial = std::cell::Cell::new(true);
    let view = WebViewBuilder::new()
        .with_html(document)
        .with_navigation_handler(move |url| {
            (url == "about:blank" || url.starts_with("data:text/html")) && initial.replace(false)
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_ipc_handler(move |message| {
            let _ = tx.send(message.body().to_owned());
        })
        .build(&window)
        .map_err(|e| e.to_string())?;
    #[cfg(test)]
    let mut ready = false;
    #[cfg(test)]
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    event_loop.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        #[cfg(test)]
        {
            *flow = ControlFlow::WaitUntil(deadline);
            if std::time::Instant::now() >= deadline {
                *flow = ControlFlow::Exit;
                return;
            }
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::Exit,
            Event::UserEvent(script) => {
                #[cfg(test)]
                if script.contains("\"id\":98765") {
                    ready = true;
                    *flow = ControlFlow::Exit;
                    return;
                }
                if let Err(e) = view.evaluate_script(&script) {
                    eprintln!("WebView: {e}")
                }
            }
            _ => {}
        }
    });
    #[cfg(test)]
    assert!(ready, "WebView2 did not complete the virtual exchange");
    Ok(())
}

#[test]
#[ignore = "requires an interactive Windows desktop with WebView2"]
fn desktop_exchange() {
    let client = Client::spawn();
    client.call("demo", json!({})).unwrap();
    run(client).unwrap()
}

#[test]
#[ignore = "requires a Windows desktop with WebView2 and a large synthetic capture"]
fn desktop_exchange_scale() {
    let client = Client::spawn();
    let mut ws = crate::config::Workspace::demo();
    ws.logs[0].sources.push("b".into());
    client
        .restore(0, ws, logfile::tests::large_capture(), 0)
        .unwrap();
    client
        .call("interface_connect", json!({"layer":"a"}))
        .unwrap();
    run(client).unwrap()
}
