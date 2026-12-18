# Automating Commtool

## Share a workspace

Open **IPC** in the desktop toolbar, choose a name and click **Start IPC**. You can also start a session from a terminal.

```sh
commtool --gui --ipc bench
```

Omit `--gui` for a headless host. Use `--config <file.ctcfg>` to load a saved stack. Saved interfaces start disconnected.

The host owns the hardware, configuration, tester present timers and trace. Clients can come and go. Closing a client releases its monitors and waits. **Stop IPC** disconnects clients and keeps the GUI running. Any client with access to the endpoint can change the workspace and transmit.

## Connect from another program

The following snippet uses the [IPC session helper](examples/bench.py). It sends requests to a connected transport named `t` and a diagnostic layer named `d`. Use the layer IDs from your workspace.

```python
from examples.bench import session

with session("bench") as call:
    tx = call("send", layer="t", data="3E 00", wait_ms=1000)
    print(call("receive", layer="t", after=tx["after"]))
    print(call("diagnostic_request", layer="d", data="22 69 6A"))
```

Any language can open the local byte stream directly.

| Platform | Endpoint for `bench` |
| --- | --- |
| Windows | `\\.\pipe\commtool-bench` |
| Linux and macOS | `~/.commtool/bench.sock` |

Send one UTF-8 JSON-RPC 2.0 object per line, ending with LF. Use the tool name as `method` and its arguments as `params`. Match replies by `id` and check `result` or `error`. Waits may finish out of order. Use unique request IDs. Each request can occupy up to 4 MiB including LF. The host supports 32 simultaneous clients and 16 outstanding waits per client.

For a shell or subprocess, `--attach` forwards stdin and stdout to the same session. This PowerShell example reads the current filters.

```powershell
'{"jsonrpc":"2.0","id":1,"method":"filters","params":{"layer":"a"}}' | commtool --attach bench
```

## Connect an MCP agent

```json
{
  "mcpServers": {
    "commtool": {
      "command": "commtool",
      "args": ["--mcp", "--attach", "bench"]
    }
  }
}
```

Start the host first. Use just `--mcp` for an isolated workspace owned by the MCP process. Discover schemas with `tools/list` or `commtool --tools`. For `tools/call`, put the tool name in `params.name` and the arguments in `params.arguments`. Check `isError` and read `structuredContent`. Arrays and null use a `value` wrapper.

## Configure CAN filters

Call `filters` on any CAN stack layer. The result includes the root interface ID, revision, raw subscription, per-layer stores, reduced subscriptions and effective combined filters. `applied` indicates an active interface with the filter bank installed. A monitor temporarily opens both ID formats. While it is open, `reduced` shows what will be restored and `combined` shows the override.

```python
view = call("filters", layer="d")
call("filters_configure", layer=view["root"], revision=view["revision"],
     filters=[{"id": "340", "mask": "7F0"}, {"id": "18DAF910", "mask": "1FFFFFFF"}])
```

This subscribes to standard IDs 340–34F and one extended ID. Use three hex digits for standard IDs and eight for extended IDs. A set mask bit requires a match. Supply up to 16 entries, `[]` for transport subscriptions only, or JSON `null` for all IDs.

Changes affect the shared interface and preserve ongoing requests. Pass the latest revision to avoid overwriting another client's edit. ISO-TP adds its RX ID and, when passive, TX ID. Change those with `transport_configure`. Diagnostics inherit their transport's filters. For a local read only, pass `can_id` or `prefix` to `receive` or `trace_read`.

## Build a stack

Read `workspace_state` and `devices`. Use a device's `id` as `device` and its port's `key` as `interface`. For example, to use Classic CAN ISO-TP on an FD-capable interface, send these calls in order. Replace the device ID and port key with the values from discovery and choose rates and CAN IDs appropriate for your network.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"interface_configure","params":{"layer":"bus","type":"CAN","device":"<device ID>","interface":"<port key>","rate":500000,"fd":true,"data_rate":2000000}}
{"jsonrpc":"2.0","id":2,"method":"transport_configure","params":{"layer":"tp","type":"ISO-TP","parent":"bus","tx":"7E0","rx":"7E8","fd":false}}
{"jsonrpc":"2.0","id":3,"method":"diagnostic_configure","params":{"layer":"ecu","type":"UDS","parent":"tp"}}
{"jsonrpc":"2.0","id":4,"method":"interface_connect","params":{"layer":"bus"}}
```

Calls with an existing layer ID patch its settings. Physical changes require a reconnect. Use `device_connect` for all configured ports of a device. A passive ancestor makes its children receive-only. CAN supports ISO-TP and J1939-TP. Each transport selects its own frame format. J1939-TP accepts J1939 diagnostic layers. UART supports one COBS channel and one Terminal. ISO-TP and COBS accept multiple UDS, KWP2000 and OBD-II layers. They observe the same messages and share one request slot per transport. Tester present defaults to "3E 00" for UDS and "3E" for KWP2000. Explicit messages in existing workspaces are preserved.

- `layer_status` shows settings, connectivity, effective passive mode, and the latest trace cursor.
- `layer_remove` removes one layer. Set `cascade` to remove its descendants and clean up loggers.
- Save the `workspace` object from `workspace_state` as a .ctcfg file. Use `workspace_validate` to check a complete configuration before `workspace_apply` with the current revision.

## Serial terminal

A UART can have a Terminal and a COBS channel at the same time. With an existing UART named `serial`, use the following calls to send a line and wait for a prompt.

```python
with session("bench") as call:
    call("terminal_configure", layer="console", parent="serial", terminal={"enter": "CRLF"})
    call("interface_connect", layer="serial")
    call("terminal_write", layer="console", text="help", enter=True, wait_ms=1000)
    print(call("terminal_wait", layer="console", text="> ", wait_ms=2000)["text"])
```

`terminal_read` returns the screen and cursor. Use `offset` to scroll back. `terminal_key` accepts names like `ArrowUp` or `Ctrl+C`. `terminal_clear` resets the display and keeps the UART trace. Query replies are opt-in and disabled during replay or passive monitoring.

## Work with traffic

| Tool | Usage |
| --- | --- |
| `send` | Send hex `data` on any active layer. Include `can_id` on CAN. Defaults to queueing. Set `wait_ms` for confirmation. |
| `receive` | Wait for one RX event on a layer. Pass the send result's `after` to include fast replies. Without a cursor, only new traffic counts. Filter by `dir`, `prefix`, or `can_id`. |
| `services`, `encode` | Set `protocol` to UDS, KWP2000 or OBD-II and `service` to two hex digits. Inspect fields and validate ordered hex values offline. OBD-II modes include a list of known parameters. |
| `obd_decode` | Decode an OBD-II payload offline, e.g. `data="41 0C 1A F8"`. Omit ISO-TP headers and padding. |
| `diagnostic_request` | Send raw `data` or `service` plus `fields`. Returns a matched reply, including `nrc` for a negative response. |
| `request_result` | Continue waiting on the original `layer` and `request` when status is `waiting`. |
| `tester_present` | Set `enabled` to start or stop the diagnostic layer's periodic message. Configure `message`, `interval`, `no_response_timeout_ms`, and `timeout_ms` with `diagnostic_configure`. |
| `trace_read`, `trace_inspect` | Filter by `layers`, direction, CAN ID, prefix, or request. Page in sequence order with `cursor` as `after`, check `lost`, and inspect a `seq` for backing frames. |
| `can_monitor` | Set `action` to `open`, `read`, `pause`, `play`, `learn`, `stop`, `clear` or `close`. Each connection has independent monitor state. |

OBD-II replies and trace events include a `decoded` object. For example, on the connected ISO-TP channel above, read engine speed in rpm with

```python
with session("bench") as call:
    call("diagnostic_configure", layer="obd", type="OBD-II", parent="tp")
    reply = call("diagnostic_request", layer="obd", data="01 0C")
    print(reply["decoded"]["parameters"][0]["value"])
```

A positive `wait_ms` waits for TX confirmation on interfaces and transports, or a matched outcome on diagnostics. A confirmed send includes its trace `seq`. An `unconfirmed` send may still transmit. Cancelling an MCP wait or reaching its deadline stops waiting and never retries the transmission. Disconnecting the interface cancels pending work.
