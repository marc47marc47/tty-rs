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
assert {"get_status", "get_logs", "list_ports", "get_receive_history", "list_sessions", "get_session_status", "list_transfers"} <= {tool["name"] for tool in tools}
for tool in tools:
    arguments = {"session_id": state["sessions"][0]["id"]} if tool["name"] == "get_session_status" else {}
    result = rpc("tools/call", {"name": tool["name"], "arguments": arguments})
    assert not result["result"].get("isError"), result
    assert tool["annotations"]["readOnlyHint"]
transfers = rpc("tools/call", {"name": "list_transfers", "arguments": {}})["result"]["structuredContent"]["transfers"]
assert [entry["id"] for entry in transfers] == [session["id"] for session in state["sessions"]], transfers
assert all("transfer" in entry and "last_transfer" in entry for entry in transfers), transfers
# Each program of the installation has its own daily log.
for program in ("tty-rs", "rzsz"):
    result = rpc("tools/call", {"name": "get_logs", "arguments": {"program": program, "lines": 5}})
    assert result["result"]["structuredContent"]["program"] == program, result
assert "error" in rpc("tools/call", {"name": "get_logs", "arguments": {"program": "../tty-rs"}})
print("PASS: live health, state, log, MCP lifecycle and all session tools")
