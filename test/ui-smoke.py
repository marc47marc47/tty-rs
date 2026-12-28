"""Check actual egui GPU output using the app's isolated render fixture.

Usage: ui-smoke.py BINARY [TAB]   (TAB is the main tab index 0-5, default 5)
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

binary = Path(sys.argv[1]).resolve()
tab = int(sys.argv[2]) if len(sys.argv) > 2 else 5
root = Path(os.environ.get("TTY_RS_HOME", Path(__file__).resolve().parent.parent)).resolve()
started = time.time() - 1
process = subprocess.Popen([str(binary), "--check-ui", f"--check-ui-tab={tab}"],
                           env=dict(os.environ, TTY_RS_HOME=str(root)),
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
try:
    _, error = process.communicate(timeout=20)
except subprocess.TimeoutExpired:
    process.terminate()
    process.wait(timeout=5)
    raise RuntimeError("Native UI rendering check timed out")
assert process.returncode == 0, error.decode(errors="replace")
# The file is named after the native process id, which a POSIX-emulating Python
# (MSYS/Cygwin) does not report; take the result this run produced instead.
produced = [path for path in (root / "tmp").glob("ui-check-*.json") if path.stat().st_mtime >= started]
assert produced, "The renderer check wrote no result"
path = max(produced, key=lambda item: item.stat().st_mtime)
result = json.loads(path.read_text(encoding="utf-8"))
assert result["passed"], result
assert result.get("tab") == tab, result
print(f"PASS: native egui renderer produced a nonblank fixture ({result['width']}x{result['height']}) "
      f"tab={tab} terminal_top={result.get('terminal_top')}; inspect tmp/{path.stem}.png")
