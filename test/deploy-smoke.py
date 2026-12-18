"""Run against a live installation: python test/deploy-smoke.py [PORT]."""
import json
import sys
import time
import urllib.request

port = int(sys.argv[1]) if len(sys.argv) > 1 else 17777
base = f"http://127.0.0.1:{port}"


def get(path):
    with urllib.request.urlopen(base + path, timeout=5) as response:
        return json.load(response)


def rpc(method, params=None):
    payload = {"jsonrpc": "2.0", "id": 1, "method": method}
    if params is not None:
        payload["params"] = params
    request = urllib.request.Request(
        base + "/mcp", data=json.dumps(payload).encode(),
        headers={"Content-Type": "application/json", "Accept": "application/json, text/event-stream"},
    )
    with urllib.request.urlopen(request, timeout=5) as response:
        return json.load(response)


assert get("/health")["program"] == "tty-rs"
deadline = time.monotonic() + 10
while True:
    state = get("/api/state")
    if state.get("updated_at"):
        break
    assert time.monotonic() < deadline, "Desktop event loop did not publish live status"
    time.sleep(0.1)
assert state["program"] == "tty-rs"
assert isinstance(state["connected"], bool)
assert isinstance(get("/api/logs")["log"], str)
assert rpc("initialize")["result"]["serverInfo"]["name"] == "tty-rs"
tools = rpc("tools/list")["result"]["tools"]
assert len(tools) == 4
for tool in tools:
    result = rpc("tools/call", {"name": tool["name"], "arguments": {}})
    assert not result["result"].get("isError"), result
    assert tool["annotations"]["readOnlyHint"]
print("PASS: live health, state, log, MCP lifecycle and all 4 tools")
