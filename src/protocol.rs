use serde_json::{Value, json};

pub fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub fn handle(request: &Value, snapshot: &Value) -> Option<Value> {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Some(error(id, -32600, "Invalid Request"));
    };
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(error(id, -32600, "Invalid JSON-RPC version"));
    }
    if !request
        .get("id")
        .is_some_and(|id| id.is_string() || id.is_number())
    {
        return None;
    }
    let result = match method {
        "initialize" => {
            json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"tty-rs","version":env!("CARGO_PKG_VERSION")},"instructions":"Read-only live diagnostics for the running tty-rs app."})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": [
            tool("get_status", "Get live connection, transfer, scheduling, errors and byte counters.", json!({})),
            tool("get_logs", "Read today's application log tail, at most 1000 lines.", json!({"lines":{"type":"integer","minimum":1,"maximum":1000,"default":100}})),
            tool("list_ports", "Get the most recently refreshed serial port list.", json!({})),
            tool("get_receive_history", "Get recent receive text and 500 raw byte waveform samples.", json!({}))
        ]}),
        "tools/call" => {
            let args = &request["params"]["arguments"];
            let data = match request["params"]["name"].as_str() {
                Some("get_status") => snapshot.clone(),
                Some("list_ports") => {
                    json!({"ports":snapshot["ports"],"updated_at":snapshot["updated_at"]})
                }
                Some("get_receive_history") => {
                    json!({"receive_text":snapshot["receive_text"],"samples":snapshot["samples"],"updated_at":snapshot["updated_at"]})
                }
                Some("get_logs") => {
                    let lines = match args.get("lines") {
                        None => 100,
                        Some(v) => match v.as_u64().filter(|n| (1..=1000).contains(n)) {
                            Some(n) => n as usize,
                            None => {
                                return Some(error(
                                    id,
                                    -32602,
                                    "lines must be an integer from 1 to 1000",
                                ));
                            }
                        },
                    };
                    match crate::layout::logs(lines) {
                        Ok(log) => json!({"log":log}),
                        Err(e) => {
                            return Some(
                                json!({"jsonrpc":"2.0","id":id,"result":{"isError":true,"content":[{"type":"text","text":e}]}}),
                            );
                        }
                    }
                }
                _ => return Some(error(id, -32602, "Unknown tool")),
            };
            json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data,"isError":false})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}})
}

pub fn stdio() -> Result<(), String> {
    use std::io::{self, BufRead, Write};
    let port = crate::runtime::config()?.port;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.len() > 1_048_576 {
            return Err("MCP request exceeds 1 MB".into());
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(request) if request["method"] == "tools/call" => {
                match crate::http::request(port, "POST", "/mcp", &request.to_string()) {
                    Ok(body) => serde_json::from_str(&body).ok(),
                    Err(e) => Some(
                        json!({"jsonrpc":"2.0","id":request["id"],"result":{"isError":true,"content":[{"type":"text","text":format!("tty-rs app unavailable: {e}")}]}}),
                    ),
                }
            }
            Ok(request) => handle(&request, &json!({})),
            Err(_) => Some(error(Value::Null, -32700, "Parse error")),
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}").map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_lifecycle_and_read_only_tools() {
        let call = |method: &str| {
            handle(&json!({"jsonrpc":"2.0","id":1,"method":method}), &json!({})).unwrap()
        };
        assert_eq!(
            call("initialize")["result"]["protocolVersion"],
            "2025-11-25"
        );
        assert_eq!(
            call("tools/list")["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(call("bad")["error"]["code"], -32601);
        assert!(
            handle(
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                &json!({})
            )
            .is_none()
        );
        let result = handle(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_status"}}),
            &json!({"connected":true,"received":123}),
        )
        .unwrap();
        assert_eq!(result["result"]["structuredContent"]["received"], 123);
        let result = handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_logs","arguments":{"lines":1001}}}), &json!({})).unwrap();
        assert_eq!(result["error"]["code"], -32602);
    }
}
