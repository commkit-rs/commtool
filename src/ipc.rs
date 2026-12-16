//! A session belongs to the desktop or headless host. Peers only own their
//! outstanding waits and monitor windows. All other state lives on the bus worker.
use crate::{Result, engine::Client, mcp};
use interprocess::local_socket::{
    GenericFilePath, ListenerOptions,
    tokio::{Stream, prelude::*},
};
use serde_json::Value;
#[cfg(feature = "desktop")]
use serde_json::json;
use std::{
    collections::HashSet,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::Arc,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    runtime::{Builder, Runtime},
    sync::{Semaphore, mpsc},
};

fn endpoint(name: &str) -> Result<PathBuf> {
    if !(1..=40).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Use 1–40 letters, digits, hyphens or underscores for the IPC name".into());
    }
    #[cfg(windows)]
    return Ok(format!(r"\\.\pipe\commtool-{name}").into());
    #[cfg(unix)]
    {
        use std::{
            fs,
            os::unix::fs::{DirBuilderExt, PermissionsExt},
        };
        let dir = std::env::home_dir()
            .ok_or("Missing home directory")?
            .join(".commtool");
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e.to_string());
        }
        let meta = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "{} must be a private directory (0700)",
                dir.display()
            ));
        }
        Ok(dir.join(format!("{name}.sock")))
    }
}

pub struct Server {
    runtime: Runtime,
    #[cfg(feature = "desktop")]
    name: String,
    path: PathBuf,
}

impl Server {
    pub fn start(client: Client, name: &str) -> Result<Self> {
        let path = endpoint(name)?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let guard = runtime.enter();
        let address = path
            .as_path()
            .to_fs_name::<GenericFilePath>()
            .map_err(|e| e.to_string())?;
        let options = ListenerOptions::new().name(address);
        #[cfg(windows)]
        let options = {
            use interprocess::os::windows::{
                local_socket::ListenerOptionsExt, security_descriptor::SecurityDescriptor,
            };
            // Owner-only DACL. Remote clients are rejected by the local socket backend.
            let descriptor =
                SecurityDescriptor::deserialize(widestring::u16cstr!("D:P(A;;GA;;;OW)"))
                    .map_err(|e| e.to_string())?;
            options.security_descriptor(descriptor)
        };
        let listener = options.create_tokio().map_err(|e| {
            format!(
                "Cannot start {}: {e}. Check whether the session name is already in use.",
                path.display()
            )
        })?;
        runtime.spawn(async move {
            let slots = Arc::new(Semaphore::new(32));
            loop {
                let Ok(slot) = slots.clone().acquire_owned().await else {
                    break;
                };
                match listener.accept().await {
                    Ok(stream) => {
                        let peer = client.peer();
                        tokio::spawn(async move {
                            let _slot = slot;
                            let _ = connection(stream, peer).await;
                        });
                    }
                    Err(e) => {
                        eprintln!("IPC accept: {e}");
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                }
            }
        });
        drop(guard);
        Ok(Self {
            runtime,
            #[cfg(feature = "desktop")]
            name: name.to_owned(),
            path,
        })
    }

    #[cfg(feature = "desktop")]
    pub fn control(
        slot: &mut Option<Self>,
        client: &Client,
        method: &str,
        args: &Value,
    ) -> Result<Value> {
        match method {
            "ipc_start" if slot.is_some() => return Err("IPC is already running".into()),
            "ipc_start" => {
                *slot = Some(Self::start(
                    client.clone(),
                    args["name"].as_str().ok_or("Missing name")?,
                )?)
            }
            "ipc_stop" => *slot = None,
            "ipc_status" => (),
            _ => return Err("Unknown IPC operation".into()),
        }
        Ok(match slot {
            Some(server) => json!({"name":server.name,"endpoint":server.path}),
            None => Value::Null,
        })
    }
}

pub fn serve(client: Client, name: &str) -> Result<()> {
    let server = Server::start(client, name)?;
    eprintln!("Listening on {}", server.path.display());
    server
        .runtime
        .block_on(tokio::signal::ctrl_c())
        .map_err(|e| e.to_string())
}

async fn connection(stream: Stream, client: Client) -> io::Result<()> {
    // Bound both queues. Slow readers must never block the engine or other peers.
    let (requests, mut input) = mpsc::channel(16);
    let (output, mut responses) = mpsc::channel(16);
    tokio::task::spawn_blocking(move || {
        let lines = std::iter::from_fn(|| input.blocking_recv());
        let _ = mcp::serve_io(&client, lines, false, move |value| {
            output
                .blocking_send(value)
                .map_err(|_| "IPC closed".to_owned())
        });
        let _ = client.close_agent_monitors();
    });
    let read = async {
        let requests = requests;
        let mut reader = BufReader::new(&stream);
        loop {
            let mut line = Vec::new();
            let count = (&mut reader)
                .take(4 * 1024 * 1024)
                .read_until(b'\n', &mut line)
                .await?;
            if count == 0 {
                return Ok(());
            }
            if line.pop() != Some(b'\n') {
                return Err(io::Error::other("Incomplete or oversized IPC request"));
            }
            let line = String::from_utf8(line).map_err(io::Error::other)?;
            if requests.send(Ok(line)).await.is_err() {
                return Ok(());
            }
        }
    };
    let write = async {
        let mut writer = &stream;
        while let Some(value) = responses.recv().await {
            writer.write_all(format!("{value}\n").as_bytes()).await?;
        }
        Ok(())
    };
    tokio::try_join!(read, write)?;
    Ok(())
}

pub fn attach(name: &str) -> Result<()> {
    let path = endpoint(name)?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime
        .block_on(async {
            let stream = Stream::connect(path.as_path().to_fs_name::<GenericFilePath>()?).await?;
            bridge(stream).await
        })
        .map_err(|e| format!("{}: {e}", path.display()))
}

// Keep the stdio bridge full duplex for concurrent receives and MCP cancellation.
// On finite stdin pipelines drain only requests that still expect a reply.
async fn bridge(stream: Stream) -> io::Result<()> {
    let (tx, mut input) = mpsc::channel(16);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let mut replies = BufReader::new(&stream).lines();
    let mut writer = &stream;
    let mut pending = HashSet::new();
    let mut eof = false;
    while !eof || !pending.is_empty() {
        tokio::select! {
            line = input.recv(), if !eof => {
                let Some(line) = line else {eof=true; continue};
                let mut line = line?;
                let request = serde_json::from_str::<Value>(&line).unwrap_or(Value::Null);
                if request["method"] == "notifications/cancelled" {
                    pending.remove(&request["params"]["requestId"].to_string());
                } else if request.get("id").is_some() || request["jsonrpc"]!="2.0" || !request["method"].is_string() {
                    pending.insert(request["id"].to_string());
                }
                line.push('\n');
                writer.write_all(line.as_bytes()).await?;
            }
            reply = replies.next_line() => {
                let line = reply?.ok_or_else(||io::Error::other("Session closed"))?;
                let response: Value = serde_json::from_str(&line)?;
                pending.remove(&response["id"].to_string());
                let mut out = io::stdout().lock();
                writeln!(out,"{line}")?;
                out.flush()?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use interprocess::local_socket::{Stream as SyncStream, prelude::*};

    #[test]
    fn stopping_ipc_releases_monitors_without_closing_the_bus() {
        let name = format!("restart-{}", std::process::id());
        assert!(endpoint("../test").is_err());
        let client = Client::spawn();
        let layer = serde_json::json!({"layer":"a"});
        client.call("demo", serde_json::json!({})).unwrap();
        let server = Server::start(client.clone(), &name).unwrap();
        assert!(Server::start(client.clone(), &name).is_err());
        let address = server
            .path
            .as_path()
            .to_fs_name::<GenericFilePath>()
            .unwrap();
        let mut stream = SyncStream::connect(address).unwrap();
        let request = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"can_monitor","params":{"layer":"a","action":"open"}});
        writeln!(stream, "{request}").unwrap();
        let mut reply = String::new();
        io::BufReader::new(&stream).read_line(&mut reply).unwrap();
        assert!(
            serde_json::from_str::<Value>(&reply)
                .unwrap()
                .get("result")
                .is_some()
        );
        assert_eq!(
            client.call("filters", layer.clone()).unwrap()["monitoring"],
            true
        );
        drop(server);
        let filters = client.call("filters", layer).unwrap();
        assert_eq!(filters["monitoring"], false);
        assert_eq!(filters["applied"], true);
        drop(stream);
        Server::start(client, &name).unwrap();
    }
}
