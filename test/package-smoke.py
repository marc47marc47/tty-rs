"""Extract a portable package and test its real hidden desktop backend."""
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request

archive = Path(sys.argv[1]).resolve()
work = Path(tempfile.mkdtemp(prefix="deploy.", dir=archive.parent))
with tarfile.open(archive) as bundle:
    bundle.extractall(work, filter="data")
root, = [path for path in work.iterdir() if path.is_dir()]
with socket.socket() as reservation:
    reservation.bind(("127.0.0.1", 0))
    port = reservation.getsockname()[1]
(root / "etc/app.json").write_text(json.dumps({"port": port}), encoding="utf-8")
executable = root / "bin" / ("serial-assistant-rust.exe" if os.name == "nt" else "serial-assistant-rust")
environment = dict(os.environ, TTY_RS_HOME=str(root))
process = subprocess.Popen(
    [str(executable), "--hidden"], env=environment, cwd=work,
    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0,
)
try:
    deadline = time.monotonic() + 20
    while True:
        if process.poll() is not None:
            raise RuntimeError(process.stderr.read().decode(errors="replace"))
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=1):
                break
        except OSError:
            if time.monotonic() >= deadline:
                raise RuntimeError(f"App service startup timed out; inspect {root / 'logs'}")
            time.sleep(0.1)
    sys.argv = ["deploy-smoke.py", str(port)]
    runpy.run_path(str(root / "test/deploy-smoke.py"), run_name="__main__")
    messages = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "package-smoke", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "get_status", "arguments": {}}},
    ]
    bridge = subprocess.run([str(executable), "--mcp"], input="\n".join(map(json.dumps, messages)) + "\n", text=True, encoding="utf-8", capture_output=True, env=environment, timeout=10)
    assert bridge.returncode == 0, bridge.stderr
    responses = [json.loads(line) for line in bridge.stdout.splitlines()]
    assert len(responses) == 3, bridge.stdout
    assert responses[-1]["result"]["structuredContent"]["program"] == "tty-rs"
    print("PASS: packaged stdio MCP bridge returns live app state")
    launcher = root / ("tty-rs.exe" if os.name == "nt" else "tty-rs.app/Contents/MacOS/tty-rs" if sys.platform == "darwin" else "tty-rs")
    webview = subprocess.run([str(launcher), "--check-webview"], capture_output=True, env=environment, timeout=25)
    assert webview.returncode == 0, webview.stderr.decode(errors="replace")
    print("PASS: native WebView engine loads the packaged dashboard")
    request = urllib.request.Request(f"http://127.0.0.1:{port}/api/shutdown", data=b"")
    with urllib.request.urlopen(request, timeout=3):
        pass
    assert process.wait(timeout=10) == 0
    assert (root / "etc/settings.json").exists()
    assert list((root / "logs").glob("tty-rs_????????.log"))
    print(f"PASS: extracted installation, hidden startup, graceful shutdown, etc/settings and daily log: {root}")
finally:
    print(f"Backend exit status before cleanup: {process.poll()}")
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=5)
    stderr = process.stderr.read().decode(errors="replace")
    if stderr:
        print(stderr, file=sys.stderr)
    process.stderr.close()
