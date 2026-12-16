#![cfg_attr(
    all(windows, feature = "desktop", not(test)),
    windows_subsystem = "windows"
)]

mod bus;
mod channel;
mod config;
mod diag;
mod engine;
mod filters;
mod io;
mod kwp;
mod trace;
mod uds;
type Result<T> = std::result::Result<T, String>;
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
mod logfile;
mod mcp;
mod monitor;
#[cfg(test)]
mod tests;
use serde_json::{Value, json};
use std::{env, path::Path};

fn read_workspace(path: &Path) -> Result<Value> {
    let file = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut ws: config::Workspace = serde_json::from_slice(&file).map_err(|e| e.to_string())?;
    if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
        ws.name = name.into()
    }
    ws.validate()?;
    Ok(json!(ws))
}
fn run() -> Result<()> {
    let client = engine::Client::spawn();
    let mut args = env::args().skip(1);
    let (mut gui, mut mcp, mut demo, mut config) = (false, false, false, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--help" | "-h" => {
                println!(
                    "commtool [--config <file.ctcfg> | --demo] [--mcp] [--gui]\ncommtool --list | --services [UDS|KWP2000]"
                );
                return Ok(());
            }
            "--list" => {
                println!("{}", client.call("interfaces", json!({}))?);
                return Ok(());
            }
            "--services" => {
                let protocol = args
                    .next()
                    .unwrap_or_else(|| "UDS".into())
                    .to_ascii_uppercase();
                println!(
                    "{}",
                    client.call("services", json!({"protocol": protocol}))?
                );
                return Ok(());
            }
            "--mcp" => mcp = true,
            "--gui" => gui = true,
            "--demo" => demo = true,
            "--config" => config = Some(args.next().ok_or("Expected a .ctcfg file")?),
            path if path.ends_with(".ctcfg") => config = Some(path.into()),
            _ => return Err(format!("Unknown argument: {a}")),
        }
    }
    if let Some(file) = config {
        if demo {
            return Err("Choose --demo or --config".into());
        }
        client.call(
            "workspace_load",
            json!({"workspace":read_workspace(Path::new(&file))?}),
        )?;
    } else if demo {
        client.call("demo", json!({}))?;
    }
    if mcp && !gui {
        return mcp::serve(client);
    }
    if mcp {
        let shared = client.clone();
        std::thread::spawn(move || {
            if let Err(e) = mcp::serve(shared) {
                eprintln!("{e}")
            }
        });
    }
    #[cfg(feature = "desktop")]
    {
        desktop::run(client)
    }
    #[cfg(not(feature = "desktop"))]
    {
        Err("Built without the desktop feature. Use --mcp for headless operation.".into())
    }
}
fn main() -> std::process::ExitCode {
    #[cfg(all(windows, feature = "desktop", not(test)))]
    if env::args_os().len() > 1 {
        use windows_sys::Win32::{
            Foundation::INVALID_HANDLE_VALUE,
            System::Console::{
                ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
            },
        };
        // Reuse the invoking terminal for CLI output. Leave inherited MCP pipes alone.
        // SAFETY: Both calls take documented constants and require no borrowed pointers.
        unsafe {
            let stdout = GetStdHandle(STD_OUTPUT_HANDLE);
            if stdout.is_null() || stdout == INVALID_HANDLE_VALUE {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("commtool: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
