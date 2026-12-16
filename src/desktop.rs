use crate::{Result, engine::Client, formats, logfile, read_workspace};
use serde_json::{Value, json};
use std::{path::Path, sync::mpsc, thread};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Window, WindowBuilder, WindowId},
};
use wry::WebViewBuilder;

fn html() -> String {
    macro_rules! icons {
        ($($name:literal),+) => {
            json!({ $($name: include_str!(concat!("../resources/", $name, ".svg"))),+ })
        }
    }
    let icons = icons!(
        "device",
        "interface",
        "transport",
        "diagnostics",
        "passive",
        "logger",
        "add",
        "remove",
        "expand",
        "collapse",
        "arrow-down",
        "close",
        "icon"
    );
    let page = include_str!("../ui/index.html")
        .replace("/*STYLE*/", include_str!("../ui/app.css"))
        .replace("/*ICONS*/", &icons.to_string())
        .replace("/*FORMATS*/", &formats::catalog().to_string())
        .replace("/*SCRIPT*/", include_str!("../ui/app.js"));
    #[cfg(target_os = "macos")]
    let page = page.replace("Ctrl+", "⌘+");
    page
}
fn dispatch(client: &Client, method: &str, args: Value) -> Result<Value> {
    if method == "import_capture" {
        let revision = args["revision"]
            .as_u64()
            .ok_or("Missing workspace revision")?;
        let mut dialog = rfd::FileDialog::new();
        let extensions = formats::PROVIDERS
            .iter()
            .flat_map(|p| p.supported_extensions().iter().copied())
            .collect::<Vec<_>>();
        dialog = dialog.add_filter("CAN captures", &extensions);
        for provider in formats::PROVIDERS {
            dialog = dialog.add_filter(provider.name(), provider.supported_extensions());
        }
        let Some(path) = dialog.pick_file() else {
            return Ok(Value::Null);
        };
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .ok_or("Missing capture extension")?;
        let provider = formats::provider(ext)?;
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let import =
            provider.try_from_file(&mut std::io::BufReader::with_capacity(256 * 1024, file))?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut state = client.import(revision, &name, import)?;
        state["file"] = json!(name);
        return Ok(state);
    }
    let (label, ext) = match method {
        "save" | "load" => ("Commtool configuration", "ctcfg"),
        "save_log" | "load_log" => ("Commtool log", "ctlog"),
        "export_capture" => {
            let ext = args["extension"].as_str().ok_or("Missing export format")?;
            (formats::provider(ext)?.name(), ext)
        }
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
        "export_capture" => {
            let provider = formats::provider(ext)?;
            let source = formats::Export::new(&ws, &capture);
            let (rows, skipped) = logfile::save(&path, |w| provider.try_to_file(w, &source))?;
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
    ws["nodes"][2]["type"] = json!("KWP2000");
    save_workspace(&path, &ws).unwrap();
    ws["nodes"][0]["rate"] = json!(250000);
    ws["device_names"] = json!({"virtual-board:1":"Bench module"});
    for (index, key) in [(0, "can0"), (4, "can1"), (5, "uart")] {
        ws["nodes"][index]["device"] = json!("virtual-board:1");
        ws["nodes"][index]["interface"] = json!(key);
    }
    ws["columns"] = json!({"a":["time","id","ascii","hex"],"#all":["layer","ascii"]});
    save_workspace(&path, &ws).unwrap();
    let config = read_workspace(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(config["nodes"], ws["nodes"]);
    assert_eq!(config["logs"], ws["logs"]);
    assert_eq!(config["columns"], ws["columns"]);
    assert_eq!(config["device_names"], ws["device_names"]);
}
enum UiEvent {
    Open(Value),
    Reply(WindowId, Value),
    Dismiss(WindowId),
}

struct Popup {
    view: wry::WebView,
    window: Window,
    layer: String,
}

type Sender = mpsc::Sender<(WindowId, String)>;

fn window_builder() -> Result<WindowBuilder> {
    let builder = WindowBuilder::new();
    #[cfg(windows)]
    let builder = {
        use tao::{
            dpi::PhysicalSize,
            platform::windows::{IconExtWindows, WindowBuilderExtWindows},
            window::Icon,
        };
        let icon = |size| {
            Icon::from_resource(1, Some(PhysicalSize::new(size, size))).map_err(|e| e.to_string())
        };
        builder
            .with_window_icon(Some(icon(32)?))
            .with_taskbar_icon(Some(icon(64)?))
    };
    #[cfg(target_os = "linux")]
    let builder = {
        let rgba = include_bytes!(concat!(env!("OUT_DIR"), "/commkit.rgba"));
        let icon =
            tao::window::Icon::from_rgba(rgba.to_vec(), 64, 64).map_err(|e| e.to_string())?;
        builder.with_window_icon(Some(icon))
    };
    Ok(builder.with_visible(!cfg!(all(test, windows))))
}

fn webview(window: &Window, document: String, tx: Sender) -> Result<wry::WebView> {
    let id = window.id();
    // WebView2 reports NavigateToString as a data URL on Windows.
    let initial = std::cell::Cell::new(true);
    let builder = WebViewBuilder::new()
        .with_html(document)
        .with_navigation_handler(move |url| {
            (url == "about:blank" || url.starts_with("data:text/html")) && initial.replace(false)
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_ipc_handler(move |message| {
            let _ = tx.send((id, message.body().to_owned()));
        });
    #[cfg(target_os = "linux")]
    let view = {
        // Embed the WebKitGTK widget directly for Wayland and X11.
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(
            window
                .default_vbox()
                .ok_or("Missing GTK window container")?,
        )
    };
    #[cfg(not(target_os = "linux"))]
    let view = builder.build(window);
    view.map_err(|e| e.to_string())
}

fn monitor_html(layer: &str) -> String {
    let icons = json!({
        "eye":include_str!("../resources/passive.svg"),
        "hide":include_str!("../resources/hide.svg"),
        "pause":include_str!("../resources/pause.svg"),
        "play":include_str!("../resources/play.svg"),
        "clock":include_str!("../resources/clock.svg"),
    });
    let page = include_str!("../ui/monitor.html")
        .replace("/*STYLE*/", include_str!("../ui/app.css"))
        .replace("/*MONITOR*/", include_str!("../ui/monitor.css"))
        .replace("/*ICONS*/", &icons.to_string())
        .replace(
            "/*LAYER*/",
            &json!(layer).to_string().replace('<', "\\u003c"),
        )
        .replace("/*SCRIPT*/", include_str!("../ui/monitor.js"));
    #[cfg(test)]
    let page = page.replace("</body>", r#"<script>
    (async () => {
        const wait = async test => {
            const end = performance.now() + 5000;
            while (!test()) {
                if (performance.now() > end) throw Error(test.toString());
                await new Promise(resolve => setTimeout(resolve, 15));
            }
        };
        await wait(() => body.querySelector('.hex')?.textContent === '81');
        el('mode').value = 'Delta';
        el('keep').value = '10000';
        el('keep').dispatchEvent(new Event('change', {bubbles:true}));
        el('bits').click();
        await wait(() => body.querySelectorAll('.bits i').length === 8);
        if (body.querySelectorAll('.on.up').length !== 2 || !body.querySelector('.hex.up') ||
            body.firstChild.offsetHeight !== 43 || !body.querySelector('.bits i').offsetWidth)
            throw Error('CAN monitor bits or delta highlighting');
        el('toggle').click();
        await wait(() => el('status').textContent === 'Paused');
        el('toggle').click();
        await wait(() => el('status').textContent.startsWith('Live'));
        window.ipc.postMessage(JSON.stringify({method:'monitor_test_done'}));
    })().catch(e => window.ipc.postMessage(JSON.stringify({method:'desktop_report',args:String(e)})));
    </script></body>"#);
    page
}

fn open_monitor(
    target: &tao::event_loop::EventLoopWindowTarget<UiEvent>,
    client: &Client,
    tx: &Sender,
    monitors: &mut std::collections::HashMap<WindowId, Popup>,
    args: Value,
) -> Result<()> {
    let layer = crate::engine::string(&args, "layer")?.to_owned();
    if let Some(popup) = monitors.values().find(|p| p.layer == layer) {
        popup.window.set_minimized(false);
        popup.window.set_focus();
        return Ok(());
    }
    let name = client.call("monitor_open", args)?;
    let create = || -> Result<Popup> {
        let window = window_builder()?
            .with_title(format!("CAN Monitor · {}", name.as_str().unwrap_or(&layer)))
            .with_inner_size(LogicalSize::new(1040., 560.))
            .with_min_inner_size(LogicalSize::new(640., 350.))
            .build(target)
            .map_err(|e| e.to_string())?;
        let view = webview(&window, monitor_html(&layer), tx.clone())?;
        Ok(Popup {
            view,
            window,
            layer: layer.clone(),
        })
    };
    let popup = create().inspect_err(|_| {
        let _ = client.call("monitor_close", json!({"layer":layer}));
    })?;
    monitors.insert(popup.window.id(), popup);
    Ok(())
}

pub fn run(client: Client, listen: Option<String>) -> Result<()> {
    use crate::ipc::Server;
    let server = listen
        .map(|name| Server::start(client.clone(), &name))
        .transpose()?;
    let ipc = std::sync::Arc::new(std::sync::Mutex::new(server));
    use tao::platform::run_return::EventLoopExtRunReturn;
    let mut event_loop = EventLoopBuilder::<UiEvent>::with_user_event();
    #[cfg(all(test, any(windows, target_os = "linux")))]
    {
        #[cfg(target_os = "linux")]
        use tao::platform::unix::EventLoopBuilderExtUnix;
        #[cfg(windows)]
        use tao::platform::windows::EventLoopBuilderExtWindows;
        event_loop.with_any_thread(true);
    }
    let mut event_loop = event_loop.build();
    let window = window_builder()?
        .with_title("Commtool")
        .with_inner_size(LogicalSize::new(1180., 770.))
        .with_min_inner_size(LogicalSize::new(800., 620.))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let (tx, rx) = mpsc::channel::<(WindowId, String)>();
    let worker = client.clone();
    let sessions = ipc.clone();
    thread::spawn(move || {
        for (window_id, raw) in rx {
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let method = value["method"].as_str().unwrap_or_default();
            if matches!(method, "ipc_start" | "ipc_stop" | "ipc_status") {
                let result = match Server::control(
                    &mut sessions.lock().unwrap(),
                    &worker,
                    method,
                    &value["args"],
                ) {
                    Ok(v) => json!({"id":value["id"],"value":v}),
                    Err(e) => json!({"id":value["id"],"error":e}),
                };
                let _ = proxy.send_event(UiEvent::Reply(window_id, result));
                continue;
            }
            #[cfg(test)]
            if method == "monitor_test_done" {
                let _ = proxy.send_event(UiEvent::Dismiss(window_id));
                continue;
            }
            #[cfg(test)]
            if method == "desktop_report" {
                eprintln!("WebView {}", value["args"]);
            }
            if method == "monitor_open" {
                let _ = proxy.send_event(UiEvent::Open(value));
                continue;
            }
            let file_op = matches!(
                method,
                "save" | "load" | "save_log" | "load_log" | "import_capture" | "export_capture"
            );
            let client = worker.clone();
            let proxy = proxy.clone();
            let respond = move || {
                let id = &value["id"];
                let method = value["method"].as_str().unwrap_or_default();
                let result = match dispatch(&client, method, value["args"].clone()) {
                    Ok(v) => json!({"id":id,"value":v}),
                    Err(e) => json!({"id":id,"error":e}),
                };
                let event =
                    if method == "monitor_update" && result.get("value") == Some(&Value::Null) {
                        UiEvent::Dismiss(window_id)
                    } else {
                        UiEvent::Reply(window_id, result)
                    };
                let _ = proxy.send_event(event);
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
        const clock=()=>q('clock').textContent;
        const first=clock();
        if(!/^\d{2}:\d{2}:\d{2}\.\d{6}$/.test(first)) throw Error('Invalid trace clock: '+first);
        await wait(()=>clock()!==first);
        if(!retained){
            await action('ipc');
            el('ipcname').value='desktop-test-'+Date.now();
            await apply();
            if(!(await rpc('ipc_status'))?.endpoint) throw Error('IPC failed to start');
            await action('ipc');
            await apply();
            if(await rpc('ipc_status')) throw Error('IPC failed to stop');
            await action('time');
            await wait(()=>/^\d{2}:\d{2}:\d{8}$/.test(clock()));
            await action('time');
        }
        if(retained===500000){
            select('l1');
            await wait(()=>total===500000 && box.querySelector('[data-row="500000"]'));
            if(box.querySelector('td.ascii')?.textContent!=='........') throw Error('Default ASCII data missing');
            const dom=box.querySelectorAll('[data-row]').length;
            const height=box.querySelector('[data-row]').getBoundingClientRect().height;
            report({dom,height,scrollHeight:box.scrollHeight});
            if(dom>256 || height!==rowHeight) throw Error('Row layout');
            const jump=q('latest');
            if(jump.offsetWidth) throw Error('Jump button shown while following');
            const then=performance.now();
            box.scrollTop=250000*rowHeight;
            await wait(()=>box.querySelector('[data-row="250001"]'));
            const row=box.querySelector('[data-row="250001"]');
            const top=row.getBoundingClientRect().top-box.getBoundingClientRect().top;
            report({middleMs:performance.now()-then,top});
            if(top<24 || top>36) throw Error('Middle row misaligned');
            const rect=jump.getBoundingClientRect(), viewport=box.getBoundingClientRect();
            if(!jump.querySelector('svg') || !rect.width || rect.width!==rect.height ||
               viewport.bottom-rect.bottom!==16 || viewport.right-rect.right!==16 ||
               !jump.contains(document.elementFromPoint(rect.x+rect.width/2,rect.y+rect.height/2)))
                throw Error('Jump button not visible at bottom right');
            await rpc('virtual_receive',{layer:'a',can_id:'123',data:'01 02'});
            await wait(()=>total===500001);
            const same=box.querySelector('[data-row="250001"]');
            if(following || !same || same.getBoundingClientRect().top-box.getBoundingClientRect().top!==top) throw Error('Scroll position lost on receive');
            box.scrollTop=0;
            await wait(()=>box.querySelector('[data-row="1"]'));
            if(jump.getBoundingClientRect().top!==rect.top) throw Error('Jump button moved with rows');
            jump.click();
            await wait(()=>box.querySelector('[data-row="500001"]'));
            if(!following || jump.offsetWidth || !atBottom()) throw Error('Jump did not resume autoscroll');
            await rpc('virtual_receive',{layer:'a',can_id:'123',data:'3C 20 2E 00 7F 80 FF 7E'});
            await wait(()=>box.querySelector('[data-row="500002"]'));
            const ascii=box.querySelector('[data-row="500002"] .ascii');
            if(ascii.textContent!=='< .....~' || ascii.querySelector('.nonprint')?.textContent!=='....')
                throw Error('ASCII byte mapping');
            if(getComputedStyle(ascii).color===getComputedStyle(ascii.querySelector('.nonprint')).color)
                throw Error('Placeholder color');
            if(!following || box.scrollHeight-box.clientHeight-box.scrollTop>2) throw Error('Follow stopped');
            chooseColumns();
            el('show-ascii').click();
            await apply();
            if(box.querySelector('td.ascii')) throw Error('ASCII column still visible');
            await expand(box.querySelector('[data-row="500002"]'));
            const detail=box.querySelector('.detail .payload .ascii');
            if(detail?.textContent!==ascii.textContent || detail.querySelector('.nonprint')?.textContent!=='....')
                throw Error('Expanded ASCII missing or incorrect');
            chooseColumns();
            await action('reset-columns');
            await apply();
            if(!box.querySelector('td.ascii') || !box.querySelector('.detail .ascii'))
                throw Error('Restoring default columns lost ASCII data');
        }
        select('d');
        if(el('service').value!=='raw' || !el('manual')) throw Error('Expected manual UDS entry');
        await send(false);
        await wait(()=>box.querySelector('tr[data-row]:last-child .data')?.textContent.startsWith('62 69 6A'));
        if(!box.querySelector('tr[data-row]:last-child .ascii')?.textContent.startsWith('bij'))
            throw Error('Default UDS ASCII data missing');
        await rpc('send',{layer:'d',data:'22 FF FF',revision});
        await wait(()=>box.querySelector('tr[data-row]:last-child .data')?.textContent==='7F 22 31');
        const negative=box.querySelector('tr[data-row]:last-child');
        const reason=negative.querySelector('.label.err');
        if(reason?.textContent!=='NRC 31 · RequestOutOfRange' || reason.scrollWidth>reason.clientWidth)
            throw Error('Missing or clipped NRC description: '+[reason?.textContent,reason?.scrollWidth,reason?.clientWidth]);
        await expand(negative);
        const payload=box.querySelector('.detail .payload').textContent;
        if(!payload.includes('22 · ReadDataByIdentifier') || !payload.includes('31 · RequestOutOfRange'))
            throw Error('Expanded negative response missing service or NRC');
        if(diagnosticName({data:'7F 22 F1'})!=='NRC F1 · Unknown') throw Error('Unknown NRC lost its code');
        if(retained<500000){
            await commit(w=>Object.assign(w.nodes.find(n=>n.id==='d'),{
                message:'3E 80',interval:50,no_response_timeout_ms:650
            }));
            await timer(true);
            await wait(()=>channel(selected()).request);
            const sendButton=q('send').querySelector('[data-do=send]');
            if(sendButton.disabled) throw Error('Tester Present blocked Send');
            sendButton.click();
            await wait(()=>channel(selected()).queued);
            if(!sendButton.disabled) throw Error('Duplicate send allowed while queued');
            await timer(false);
            await wait(()=>!channel(selected()).busy && channel(selected()).last?.status==='positive');
            await wait(()=>box.querySelector('tr[data-row]:last-child .data')?.textContent.startsWith('62 69 6A'));
            await commit(w=>w.nodes.find(n=>n.id==='m').passive=false,'m');
            await action('diagnostic');
            const protocol=el('protocol');
            if(protocol.value!=='UDS'||protocol.options[1].value!=='KWP2000') throw Error('Diagnostic choices');
            protocol.value='KWP2000';
            protocol.dispatchEvent(new Event('change',{bubbles:true}));
            await apply();
            if(selected().type!=='KWP2000'||selected().name!=='KWP2000'||el('service').value!=='raw')
                throw Error('KWP2000 layer defaults');
            if(validParent(selected(),node('c'))) throw Error('KWP2000 allowed on COBS');
            el('service').value='21';
            el('service').dispatchEvent(new Event('change',{bubbles:true}));
            await wait(()=>el('preview').textContent==='21 01');
            await send(false);
            await wait(()=>box.querySelector('tr[data-row]:last-child .data')?.textContent==='61 01 42');
            if(box.querySelector('tr[data-row]:last-child .label').textContent!=='ReadDataByLocalIdentifier')
                throw Error('KWP2000 response label');
            if(diagnosticName({data:'7F 80 44 23'})!=='NRC 23 · RoutineNotComplete')
                throw Error('KWP2000 extended NRC');
            if(diagnosticName({data:'31 01',dir:'TX'},node('d'))!=='RoutineControl')
                throw Error('KWP2000 changed UDS decoding');
            await addInterface();
            const serial=devices.filter(d=>d.id.startsWith('uart:') && d.id!=='uart:');
            report({serialPorts:serial.length});
            for(const d of serial){
                el('newdev').value=d.id;
                addOptions();
                if(el('rate').value!=='115200'||el('fd')||pickedDevice().interfaces[0].type!=='UART')
                    throw Error('UART device missing or offered as CAN');
            }
            if(serial.length){
                const port=pickedDevice();
                await apply();
                if(selected().device!==port.id||selected().type!=='UART'||connection(selected()).connected)
                    throw Error('Discovered UART configuration');
                await addInterface();
                if(!Array.from(el('newdev').options).some(o=>o.disabled && o.textContent===port.interfaces[0].name+' (already added)'))
                    throw Error('Configured UART disappeared from the device list');
            }
            el('newdev').value='uart:';
            addOptions();
            el('uartpath').value='com9876';
            await apply();
            if(selected().device!=='uart:COM9876'||selected().type!=='UART'||connection(selected()).connected)
                throw Error('Manual UART configuration');
            const device='virtual-board:1';
            await addInterface(device);
            el('custom').value='Test module';
            el('portRate1').value='250000';
            el('newopts').querySelector('[name=port][value="2"]').click();
            await apply();
            const roots=()=>deviceRoots(device);
            if(roots().length!==3||roots()[1].rate!==250000||roots()[2].type!=='UART') throw Error('Device selection');
            q('tree').querySelector('[data-device]').click();
            await wait(()=>modal==='device');
            await action('device_connect');
            if(!roots().every(n=>connection(n).connected)) throw Error('Device connection');
            select(roots()[0].id);
            await action('connect');
            if(connection(roots()[0]).connected||!connection(roots()[1]).connected) throw Error('Sibling disconnected');
            await addInterface(device);
            await apply();
            if(roots().length!==4||connection(roots()[3]).connected||!connection(roots()[1]).connected) throw Error('Adding sibling');
            manageDevice(device);
            await action('device_disconnect');
            manageDevice(device);
            await action('remove-device');
            await apply();
            if(roots().length||ws.device_names?.[device]||!connection(node('a')).connected) throw Error('Removing module');
            select('u');
            if(q('head').querySelector('[data-do=monitor]')) throw Error('UART monitor');
            select('a');
            if(!q('head').querySelector('[data-do=monitor]')) throw Error('Missing CAN monitor');
            await action('monitor');
            await rpc('virtual_receive',{layer:'a',can_id:'123',data:'00'});
            await rpc('virtual_receive',{layer:'a',can_id:'123',data:'81'});
            while((await rpc('filters',{layer:'a'})).monitoring) {
                await new Promise(resolve=>setTimeout(resolve,25));
            }
        }
        window.ipc.postMessage(JSON.stringify({method:'desktop_ready',id:98765}));
    } catch(e) {report({error:String(e),status:q('status').textContent,selection,total,scheduled})}
 })();
 </script></body>"##,
    );
    let view = webview(&window, document, tx.clone())?;
    let mut monitors = std::collections::HashMap::<WindowId, Popup>::new();
    #[cfg(test)]
    let mut ready = false;
    #[cfg(test)]
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    event_loop.run_return(|event, target, flow| {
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
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            }
            | Event::UserEvent(UiEvent::Dismiss(window_id)) => {
                if window_id == window.id() {
                    *flow = ControlFlow::Exit;
                } else if let Some(popup) = monitors.get(&window_id) {
                    match client.call("monitor_close", json!({"layer":popup.layer})) {
                        Ok(_) => {
                            monitors.remove(&window_id);
                        }
                        Err(e) => {
                            let _ = popup
                                .view
                                .evaluate_script(&format!("showError({})", json!(e)));
                        }
                    }
                }
            }
            Event::UserEvent(UiEvent::Open(request)) => {
                let id = &request["id"];
                let result = match open_monitor(
                    target,
                    &client,
                    &tx,
                    &mut monitors,
                    request["args"].clone(),
                ) {
                    Ok(()) => json!({"id":id,"value":true}),
                    Err(e) => json!({"id":id,"error":e}),
                };
                let _ = view.evaluate_script(&format!("window.reply({result})"));
            }
            Event::UserEvent(UiEvent::Reply(window_id, result)) => {
                #[cfg(test)]
                if result["id"] == 98765 && window_id == window.id() {
                    ready = true;
                    *flow = ControlFlow::Exit;
                    return;
                }
                let target = if window_id == window.id() {
                    &view
                } else if let Some(popup) = monitors.get(&window_id) {
                    &popup.view
                } else {
                    return;
                };
                if let Err(e) = target.evaluate_script(&format!("window.reply({result})")) {
                    eprintln!("WebView: {e}")
                }
            }
            _ => {}
        }
    });
    ipc.lock().unwrap().take();
    for popup in monitors.values() {
        client.call("monitor_close", json!({"layer":popup.layer}))?;
    }
    #[cfg(test)]
    assert!(ready, "WebView did not complete the virtual exchange");
    Ok(())
}

#[test]
#[cfg(not(target_os = "macos"))]
#[ignore = "requires a desktop webview"]
fn desktop_exchange() {
    let client = Client::spawn();
    client.call("demo", json!({})).unwrap();
    run(client, None).unwrap()
}

#[test]
#[cfg(not(target_os = "macos"))]
#[ignore = "requires a desktop webview and a large synthetic capture"]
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
    run(client, None).unwrap()
}
