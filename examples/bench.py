"""Attach to an existing virtual bench with Python's standard library."""
import errno
import io
import itertools
import json
import os
import re
import socket
import sys
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path


def _open_pipe(name):
    # The Windows CRT reports EINVAL while the next pipe instance is being created.
    deadline = time.monotonic() + 1
    while True:
        try:
            return open(rf"\\.\pipe\commtool-{name}", "r+b", buffering=0)
        except OSError as error:
            if error.errno != errno.EINVAL or time.monotonic() >= deadline:
                raise
            time.sleep(0.01)


@contextmanager
def session(name="bench"):
    """Open one local IPC connection. Closing it leaves the workspace running."""
    if not re.fullmatch(r"[a-zA-Z0-9_-]{1,40}", name):
        raise ValueError("Invalid session name")
    with ExitStack() as stack:
        if os.name == "nt":
            pipe = stack.enter_context(_open_pipe(name))
            reader = stack.enter_context(io.BufferedReader(pipe))
            writer = stack.enter_context(io.BufferedWriter(pipe))
        else:
            sock = stack.enter_context(socket.socket(socket.AF_UNIX))
            sock.connect(str(Path.home() / ".commtool" / f"{name}.sock"))
            reader = writer = stack.enter_context(sock.makefile("rwb"))

        ids = itertools.count(1)

        def call(method, **params):
            request = dict(jsonrpc="2.0", id=next(ids), method=method, params=params)
            writer.write(json.dumps(request).encode() + b"\n")
            writer.flush()
            line = reader.readline()
            if not line:
                raise ConnectionError("Commtool closed the session")
            reply = json.loads(line)
            if reply["id"] != request["id"]:
                raise RuntimeError("Unexpected reply ID")
            if "error" in reply:
                raise RuntimeError(reply["error"]["message"])
            return reply["result"]

        yield call


def bench(call):
    state = call("workspace_state")
    nodes = {n["id"]: n for n in state["workspace"]["nodes"]}
    if (nodes.get("a", {}).get("device") != "virtual-can:1"
            or nodes.get("t", {}).get("parent") != "a"
            or nodes.get("d", {}).get("parent") != "t"):
        raise RuntimeError("Start the virtual demo with commtool --demo --ipc bench")

    filters = call("filters", layer="a")
    active = call("filters_configure", layer="a", revision=filters["revision"],
                  filters=[{"id": "340", "mask": "7F0"}])
    revision = active["revision"]
    try:
        print("CAN", call("send", layer="a", can_id="345", data="12 34",
                          wait_ms=1000, revision=revision))
        sent = call("send", layer="t", data="3E 00", wait_ms=1000, revision=revision)
        print("ISO-TP", call("receive", layer="t", after=sent["after"], prefix="7E"))
        print("UDS", call("diagnostic_request", layer="d", data="22 69 6A", revision=revision))
    finally:
        call("filters_configure", layer="a", revision=revision, filters=filters["filters"])


if __name__ == "__main__":
    with session(*sys.argv[1:]) as call:
        bench(call)
