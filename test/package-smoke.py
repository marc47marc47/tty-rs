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
    for member in bundle.getmembers():
        parts = Path(member.name).parts
        if member.isfile():
            assert len(parts) > 1
            assert parts[1] not in {"tmp", "data", "logs"}, member.name
            assert member.name.rsplit("/", 1)[-1] not in {"settings.json", "sessions.json", "ssh_known_hosts"}, member.name
            assert not member.name.endswith((".pem", ".key", ".ppk")), member.name
            payload = bundle.extractfile(member).read()
            for marker in [b"integration-only-" + b"password-", b"only-in-memory-" + b"passphrase"]:
                assert marker not in payload, f"Test secret leaked into {member.name}"
    assert any(m.name.endswith("/third-party/inventory.json") for m in bundle.getmembers())
    bundle.extractall(work, filter="data")
print("PASS: package contains dependency provenance and excludes user state, private-key files and test credentials")
root, = [path for path in work.iterdir() if path.is_dir()]
with socket.socket() as reservation:
    reservation.bind(("127.0.0.1", 0))
    port = reservation.getsockname()[1]
(root / "etc/app.json").write_text(json.dumps({"port": port}), encoding="utf-8")
executable = root / "bin" / ("serial-assistant-rust.exe" if os.name == "nt" else "serial-assistant-rust")
rzsz = root / "bin" / ("rzsz.exe" if os.name == "nt" else "rzsz")
usage = subprocess.run([str(rzsz), "--help"], capture_output=True, timeout=10)
assert usage.returncode == 0 and b"sz" in usage.stdout, usage
source = work / "rzsz-source.bin"
source.write_bytes(bytes(range(256)) * 400)
target = work / "rzsz-target"
target.mkdir()
sender = subprocess.Popen([str(rzsz), "sz", source.name], cwd=work, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
# Each program's output is the other one's input, as on a serial line.
receiver = subprocess.Popen([str(rzsz), "rz", "--directory", str(target)], stdin=sender.stdout,
                            stdout=sender.stdin, stderr=subprocess.DEVNULL)
sender.stdout.close()
sender.stdin.close()
assert receiver.wait(timeout=30) == 0 and sender.wait(timeout=30) == 0, (receiver.returncode, sender.returncode)
assert (target / source.name).read_bytes() == source.read_bytes()
print("PASS: packaged rzsz transfers a file between its sz and rz programs")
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
    try:
        webview = subprocess.run([str(launcher), "--check-webview"], capture_output=True, env=environment, timeout=25)
    except subprocess.TimeoutExpired as stuck:
        # Say what the launcher reported before it stopped answering.
        print("Launcher output:", (stuck.stderr or b"").decode(errors="replace"), file=sys.stderr)
        for log in sorted((root / "logs").glob("tty-rs_????????.log")):
            print(f"{log.name} (last lines):", *log.read_text(encoding="utf-8", errors="replace").splitlines()[-8:],
                  sep="\n  ", file=sys.stderr)
        # Diagnosis only: where is it waiting, and does it get past that by itself?
        started = time.monotonic()
        stuck_again = subprocess.Popen([str(launcher), "--check-webview"], env=environment,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(10)
        if stuck_again.poll() is None and sys.platform.startswith("linux"):
            stack = subprocess.run(["sudo", "gdb", "-p", str(stuck_again.pid), "-batch", "-ex", "thread apply all bt 30"],
                                   capture_output=True, timeout=120)
            frames = [line for line in stack.stdout.decode(errors="replace").splitlines()
                      if line.startswith(("Thread ", "#"))]
            print("Call stacks after 10 seconds:", *frames[:120], sep="\n  ", file=sys.stderr)
        try:
            code = stuck_again.wait(timeout=90)
            print(f"Left alone it ended with exit {code} after {time.monotonic() - started:.1f} seconds", file=sys.stderr)
        except subprocess.TimeoutExpired:
            stuck_again.kill()
            print("Left alone it was still waiting after 100 seconds", file=sys.stderr)
        for log in sorted((root / "logs").glob("tty-rs_????????.log")):
            print(f"{log.name} (after the second attempt):",
                  *log.read_text(encoding="utf-8", errors="replace").splitlines()[-12:], sep="\n  ", file=sys.stderr)
        raise
    assert webview.returncode == 0, webview.stderr.decode(errors="replace")
    print("PASS: native WebView engine loads the packaged dashboard")
    if sys.platform.startswith("linux"):
        # The launcher writes its clickable entry for wherever the package was extracted.
        entry = (root / "tty-rs.desktop").read_text(encoding="utf-8")
        assert f'Exec="{root / "tty-rs"}"' in entry.splitlines(), entry
        assert f'Icon={root / "assets/icon.png"}' in entry.splitlines(), entry
        assert os.access(root / "tty-rs.desktop", os.X_OK)
        home = root / "tmp/menu-home"
        menu = dict(environment, HOME=str(home), XDG_DATA_HOME="")
        installed = home / ".local/share/applications/tty-rs.desktop"
        subprocess.run([str(launcher), "--install-desktop-entry"], env=menu, check=True, timeout=10)
        assert installed.read_text(encoding="utf-8") == entry
        subprocess.run([str(launcher), "--remove-desktop-entry"], env=menu, check=True, timeout=10)
        assert not installed.exists()
        print("PASS: Linux desktop entry beside the launcher, and application-menu registration")
    subprocess.run([sys.executable, str(root / "test/ui-smoke.py"), str(executable)],
                   env=environment, check=True, timeout=25)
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
