# Commtool

Commtool is a desktop (Windows/Linux/macOS) tool for the [commkit-rs](https://github.com/commkit-rs) Rust-based communication framework. You can open communication channels, transport protocols, and diagnostic interfaces from one UI. Configurations and logs can be saved and loaded, or logs can be exported to other tool formats.

All commkit-rs desktop-capable hardware is supported, and all commkit-rs transport/diagnostic protocols are supported.

![Commtool desktop interface](resources/screenshot.png)

- GUI: `cargo run`
- Demo: `cargo run -- --demo`
- MCP: `commtool.exe --mcp`
- MCP + GUI: `commtool.exe --mcp --gui`
- [Local IPC and MCP](AUTOMATION.md) · `commtool --gui --ipc bench`
