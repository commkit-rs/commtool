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

mod catfish;
mod update;
mod view;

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
        "terminal",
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
        .replace("/*CATFISH_ICON*/", catfish::ICON)
        .replace("/*STYLE*/", include_str!("../ui/app.css"))
        .replace("/*VIEW_STYLE*/", include_str!("../ui/view.css"))
        .replace("/*VIEW_SCRIPT*/", include_str!("../ui/view.js"))
        .replace("/*TERMINAL_STYLE*/", include_str!("../ui/terminal.css"))
        .replace("/*TERMINAL_SCRIPT*/", include_str!("../ui/terminal.js"))
        .replace("/*ICONS*/", &icons.to_string())
        .replace("/*FORMATS*/", &formats::catalog().to_string())
        .replace("/*SCRIPT*/", include_str!("../ui/app.js"));
    #[cfg(target_os = "macos")]
    let page = page.replace("Ctrl+", "⌘+");
    page
}
fn dispatch(client: &Client, method: &str, args: Value) -> Result<Value> {
    if method == "check_update" {
        return Ok(update::check().unwrap_or(Value::Null));
    }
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
        let import = provider.try_from_file(
            &mut std::io::BufReader::with_capacity(256 * 1024, file),
            client.buffer_limits()?,
        )?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut state = client.import(revision, &name, import, || {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Buffer full")
                .set_description(format!("{name} fits in an empty buffer. Clear all captured rows from every layer and retry this import? Unsaved rows will be lost. Interfaces will stay connected."))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()==rfd::MessageDialogResult::Yes
        })?;
        if state.is_null() {
            return Ok(state);
        }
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
        let (ws, trace, request) = logfile::read_log(file, client.buffer_limits()?)?;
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
    let (mut ws, capture) = client.snapshot(Some(revision))?;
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

// Values match the Windows icon groups registered in build.rs.
#[derive(Clone, Copy)]
enum WindowIcon {
    Commtool = 1,
    Catfish = 2,
}

fn window_builder(_icon: WindowIcon) -> Result<WindowBuilder> {
    let builder = WindowBuilder::new();
    #[cfg(windows)]
    let builder = {
        use tao::{
            dpi::PhysicalSize,
            platform::windows::{IconExtWindows, WindowBuilderExtWindows},
            window::Icon,
        };
        let icon = |size| {
            Icon::from_resource(_icon as u16, Some(PhysicalSize::new(size, size)))
                .map_err(|e| e.to_string())
        };
        builder
            .with_window_icon(Some(icon(32)?))
            .with_taskbar_icon(Some(icon(64)?))
    };
    #[cfg(target_os = "linux")]
    let builder = {
        let rgba = match _icon {
            WindowIcon::Commtool => include_bytes!(concat!(env!("OUT_DIR"), "/commkit.rgba")),
            WindowIcon::Catfish => include_bytes!(concat!(env!("OUT_DIR"), "/catfish.rgba")),
        };
        let icon =
            tao::window::Icon::from_rgba(rgba.to_vec(), 64, 64).map_err(|e| e.to_string())?;
        builder.with_window_icon(Some(icon))
    };
    Ok(builder)
}

fn webview(window: &Window, document: String, tx: Sender) -> Result<wry::WebView> {
    let id = window.id();
    // WebView2 otherwise puts its writable profile beside the executable in Program Files.
    #[cfg(windows)]
    let mut context = {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let profile = if exe.with_extension("portable").is_file() {
            None
        } else {
            let local = std::env::var_os("LOCALAPPDATA").ok_or("Cannot locate Local AppData")?;
            Some(Path::new(&local).join("Commtool").join("WebView2"))
        };
        wry::WebContext::new(profile)
    };
    #[cfg(windows)]
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(not(windows))]
    let builder = WebViewBuilder::new();
    // WebView2 reports NavigateToString as a data URL on Windows.
    let initial = std::cell::Cell::new(true);
    let builder = builder
        .with_html(document)
        .with_navigation_handler(move |url| {
            if url == update::REPOSITORY {
                let _ = open::that_detached(update::REPOSITORY);
                return false;
            }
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
    include_str!("../ui/monitor.html")
        .replace("/*STYLE*/", include_str!("../ui/app.css"))
        .replace("/*MONITOR*/", include_str!("../ui/monitor.css"))
        .replace("/*ICONS*/", &icons.to_string())
        .replace(
            "/*LAYER*/",
            &json!(layer).to_string().replace('<', "\\u003c"),
        )
        .replace("/*SCRIPT*/", include_str!("../ui/monitor.js"))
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
        let window = window_builder(WindowIcon::Commtool)?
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

trait Tool: Send {
    fn call(&mut self, client: &Client, method: &str, args: &Value) -> Result<Value>;
    fn stop(&mut self, client: &Client) -> Result<()>;
}

// Serialize start, stop and shutdown even if the webview retains an IPC callback.
struct ToolWindow {
    tx: Sender,
    view: wry::WebView,
    window: Window,
    tool: String,
}
impl Drop for ToolWindow {
    fn drop(&mut self) {
        let _ = self.tx.send((self.window.id(), String::new()));
    }
}

fn open_tool(
    target: &tao::event_loop::EventLoopWindowTarget<UiEvent>,
    client: &Client,
    proxy: tao::event_loop::EventLoopProxy<UiEvent>,
    tools: &mut std::collections::HashMap<WindowId, ToolWindow>,
    args: &Value,
) -> Result<()> {
    let tool = crate::engine::string(args, "tool")?;
    if let Some(open) = tools.values().find(|p| p.tool == tool) {
        open.window.set_minimized(false);
        open.window.set_focus();
        return Ok(());
    }
    let (title, icon, document, session): (_, _, _, Box<dyn Tool>) = match tool {
        "catfish" => (
            "ECU Catfish",
            WindowIcon::Catfish,
            catfish::document(),
            Box::<catfish::Session>::default(),
        ),
        _ => return Err("Unknown tool".into()),
    };
    let window = window_builder(icon)?
        .with_title(format!("{title} · Commtool"))
        .with_inner_size(LogicalSize::new(1070., 690.))
        .with_min_inner_size(LogicalSize::new(800., 500.))
        .build(target)
        .map_err(|e| e.to_string())?;
    let document = document.replace(
        "/*SELECTION*/",
        &args["layer"].to_string().replace('<', "\\u003c"),
    );
    let (tx, rx) = mpsc::channel();
    let view = webview(&window, document, tx.clone())?;
    let client = client.clone();
    thread::spawn(move || {
        let mut session = std::mem::DropGuard::new(session, |mut s| {
            if let Err(e) = s.stop(&client) {
                eprintln!("{title}: {e}")
            }
        });
        for (id, raw) in rx {
            if raw.is_empty() {
                break;
            }
            let Ok(request) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let result = match session.call(
                &client,
                request["method"].as_str().unwrap_or_default(),
                &request["args"],
            ) {
                Ok(value) => json!({"id":request["id"],"value":value}),
                Err(error) => json!({"id":request["id"],"error":error}),
            };
            if proxy.send_event(UiEvent::Reply(id, result)).is_err() {
                break;
            }
        }
    });
    tools.insert(
        window.id(),
        ToolWindow {
            tx,
            view,
            window,
            tool: tool.to_string(),
        },
    );
    Ok(())
}

pub fn run(client: Client, listen: Option<String>) -> Result<()> {
    use crate::ipc::Server;
    let server = listen
        .map(|name| Server::start(client.clone(), &name))
        .transpose()?;
    let ipc = std::sync::Arc::new(std::sync::Mutex::new(server));
    use tao::platform::run_return::EventLoopExtRunReturn;
    let mut event_loop = EventLoopBuilder::<UiEvent>::with_user_event().build();
    let window = window_builder(WindowIcon::Commtool)?
        .with_title("Commtool")
        .with_inner_size(LogicalSize::new(1180., 770.))
        .with_min_inner_size(LogicalSize::new(800., 620.))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let tool_proxy = proxy.clone();
    let (tx, rx) = mpsc::channel::<(WindowId, String)>();
    let worker = client.clone();
    let sessions = ipc.clone();
    thread::spawn(move || {
        let mut log = view::LogView::default();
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
            if matches!(method, "monitor_open" | "tool_open") {
                let _ = proxy.send_event(UiEvent::Open(value));
                continue;
            }
            if matches!(method, "view_sync" | "view_page" | "view_values") {
                let result = match log.call(&worker, method, &value["args"]) {
                    Ok(v) => json!({"id":value["id"],"value":v}),
                    Err(e) => json!({"id":value["id"],"error":e}),
                };
                let _ = proxy.send_event(UiEvent::Reply(window_id, result));
                continue;
            }
            let background = matches!(
                method,
                "save"
                    | "load"
                    | "save_log"
                    | "load_log"
                    | "import_capture"
                    | "export_capture"
                    | "check_update"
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
            // File pickers, disk I/O and network requests must not stall the GUI.
            if background {
                thread::spawn(respond);
            } else {
                respond()
            }
        }
    });
    let document = html();
    let view = webview(&window, document, tx.clone())?;
    let mut tools = std::collections::HashMap::<WindowId, ToolWindow>::new();
    let mut monitors = std::collections::HashMap::<WindowId, Popup>::new();
    event_loop.run_return(|event, target, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            }
            | Event::UserEvent(UiEvent::Dismiss(window_id)) => {
                if window_id == window.id() {
                    *flow = ControlFlow::Exit;
                } else if tools.remove(&window_id).is_none()
                    && let Some(popup) = monitors.get(&window_id)
                {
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
                let opened = if request["method"] == "tool_open" {
                    open_tool(
                        target,
                        &client,
                        tool_proxy.clone(),
                        &mut tools,
                        &request["args"],
                    )
                } else {
                    open_monitor(target, &client, &tx, &mut monitors, request["args"].clone())
                };
                let result = match opened {
                    Ok(()) => json!({"id":id,"value":true}),
                    Err(e) => json!({"id":id,"error":e}),
                };
                let _ = view.evaluate_script(&format!("window.reply({result})"));
            }
            Event::UserEvent(UiEvent::Reply(window_id, result)) => {
                let target = if window_id == window.id() {
                    &view
                } else if let Some(tool) = tools.get(&window_id) {
                    &tool.view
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
    Ok(())
}
