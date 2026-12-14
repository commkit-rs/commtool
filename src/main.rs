mod bus;
mod channel;
mod config;
mod engine;
mod filters;
mod io;
mod trace;
mod uds;
type Result<T> = std::result::Result<T, String>;
#[cfg(all(windows, feature = "desktop"))]
mod desktop;
#[cfg(all(windows, feature = "desktop"))]
mod logfile;
mod mcp;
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
                    "commtool [--config <file.ctcfg> | --demo] [--mcp] [--gui]\ncommtool --list | --services"
                );
                return Ok(());
            }
            "--list" | "--services" => {
                println!(
                    "{}",
                    client.call(
                        if a == "--list" {
                            "interfaces"
                        } else {
                            "services"
                        },
                        json!({})
                    )?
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
    #[cfg(all(windows, feature = "desktop"))]
    {
        desktop::run(client)
    }
    #[cfg(not(all(windows, feature = "desktop")))]
    {
        Err("The desktop feature requires Windows. Use --mcp for headless operation.".into())
    }
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("commtool: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
