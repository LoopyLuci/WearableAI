use std::path::PathBuf;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use serialport;
use clap::{Parser, ValueEnum};
use serde_json::Value;

#[derive(Debug, Clone, Copy, ValueEnum, Default)]
pub enum Transport {
    #[default]
    Stdio,
    Tcp,
}

#[derive(Parser, Default)]
#[command(name = "arp-2040-mcp", about = "ARP-2040 Studio MCP Server", version)]
pub struct Args {
    #[arg(long, value_enum, default_value_t = Transport::Stdio)]
    pub transport: Transport,
    #[arg(long, default_value_t = 8765)]
    pub tcp_port: u16,
    #[arg(long, default_value_t = String::from("127.0.0.1"))]
    pub tcp_bind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    pub result: Option<Value>,
    pub error: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub content: Vec<ContentItem>,
    #[serde(rename = "isError", skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentItem {
    #[serde(rename = "type")]
    pub kind: String,
    pub text: String,
}

pub fn ok_result(id: Value, result: Value) -> Value {
    let resp = JsonRpcResponse {
        jsonrpc: "2.0".into(),
        id,
        result: Some(result),
        error: None,
    };
    serde_json::to_value(resp).unwrap()
}

pub fn err_result(id: Value, message: &str) -> Value {
    let resp = JsonRpcResponse {
        jsonrpc: "2.0".into(),
        id,
        result: None,
        error: Some(serde_json::json!({
            "code": -32600,
            "message": message
        })),
    };
    serde_json::to_value(resp).unwrap()
}

pub fn tool_result(content: Vec<ContentItem>, is_error: bool) -> Value {
    let tr = ToolResult {
        content,
        is_error: Some(is_error),
    };
    serde_json::to_value(tr).unwrap()
}

pub fn list_tools() -> Value {
    serde_json::json!({
        "tools": [
            { "name": "device_list", "description": "List supported RP2040 devices connected over USB.", "inputSchema": { "type": "object", "properties": {} } },
            { "name": "firmware_build", "description": "Build firmware with PlatformIO.", "inputSchema": { "type": "object", "properties": { "env": { "type": "string" } } } },
        ]
    })
}

fn supported_device_mode(vid: u16, pid: u16) -> Option<&'static str> {
    match (vid, pid) {
        (0x2341, 0x005e) | (0x2e8a, 0x0005) => Some("runtime"),
        (0x2e8a, 0x000a) => Some("bootloader"),
        _ => None,
    }
}

pub fn handle_device_list() -> Value {
    let mut devices = Vec::new();
    let ports = match serialport::available_ports() {
        Ok(ports) => ports,
        Err(error) => {
            return tool_result(
                vec![ContentItem {
                    kind: "text".into(),
                    text: format!("Could not enumerate serial ports: {error}"),
                }],
                true,
            );
        }
    };
    for port in ports {
        if let serialport::SerialPortType::UsbPort(info) = &port.port_type {
            if let Some(mode) = supported_device_mode(info.vid, info.pid) {
                devices.push(serde_json::json!({
                    "id": port.port_name,
                    "port": port.port_name,
                    "mode": mode
                }));
            }
        }
    }
    tool_result(
        vec![ContentItem {
            kind: "text".into(),
            text: serde_json::json!(devices).to_string(),
        }],
        false,
    )
}

pub fn handle_firmware_build(params: Value) -> Value {
    let env = params.get("env").and_then(|v| v.as_str()).unwrap_or("nanorp2040connect");
    let firmware_dir = std::env::current_dir()
        .ok()
        .and_then(|d| {
            let candidate = d.parent().and_then(|p| {
                let fw = p.join("arp-2040").join("firmware");
                if fw.exists() { Some(fw) } else { None }
            });
            candidate.or_else(|| {
                d.parent().and_then(|p| {
                    let fw = p.join("firmware");
                    if fw.exists() { Some(fw) } else { None }
                })
            })
        })
        .unwrap_or_else(|| PathBuf::from("arp-2040/firmware"));
    let output = Command::new("pio")
        .current_dir(&firmware_dir)
        .args(["run", "-e", env, "-j", "2"])
        .output();
    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let text = if out.status.success() {
                format!("Build succeeded for env={}
{}", env, stdout)
            } else {
                format!("Build failed for env={}
stderr:
{}
stdout:
{}", env, stderr, stdout)
            };
            tool_result(vec![ContentItem { kind: "text".into(), text }], !out.status.success())
        }
        Err(e) => tool_result(vec![ContentItem { kind: "text".into(), text: format!("Build command failed: {}", e) }], true),
    }
}

pub fn handle_tool_call(params: Value) -> Value {
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    match name {
        "device_list" => handle_device_list(),
        "firmware_build" => handle_firmware_build(arguments),
        _ => tool_result(
            vec![ContentItem {
                kind: "text".into(),
                text: format!("Unknown tool: {}", name),
            }],
            true,
        ),
    }
}

pub fn process_line(line: &str) -> Option<Value> {
    let req: JsonRpcRequest = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return None,
    };
    if req.jsonrpc != "2.0" {
        return req
            .id
            .map(|id| err_result(id, "Invalid JSON-RPC version; expected 2.0."));
    }
    let id = req.id?;
    let result = match req.method.as_str() {
        "initialize" => {
            let _params = req.params.unwrap_or(Value::Null);
            let server = serde_json::json!({
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "arp-2040-studio", "version": "0.1.0" }
            });
            ok_result(id, server)
        }
        "tools/list" => ok_result(id, list_tools()),
        "tools/call" => ok_result(id, handle_tool_call(req.params.unwrap_or(Value::Null))),
        "shutdown" => ok_result(id, serde_json::json!({})),
        _ => err_result(id, &format!("unsupported method: {}", req.method)),
    };
    Some(result)
}

pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut buffer = String::new();
    loop {
        buffer.clear();
        match stdin.read_line(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                if let Some(response) = process_line(buffer.trim()) {
                    stdout.write_all(response.to_string().as_bytes())?;
                    stdout.write_all(b"\n")?;
                    stdout.flush()?;
                }
            }
            Err(_) => break,
        }
    }
    Ok(())
}

pub fn run_tcp(port: u16, bind: &str) -> io::Result<()> {
    let addr = format!("{}:{}", bind, port);
    let listener = TcpListener::bind(&addr)?;
    eprintln!("MCP server listening on {}", addr);
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if let Ok(peer) = stream.peer_addr() {
                    eprintln!("MCP client connected: {}", peer);
                }
                let _ = handle_stream(stream);
            }
            Err(_) => continue,
        }
    }
    Ok(())
}

pub fn handle_stream(stream: TcpStream) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut buffer = String::new();
    loop {
        buffer.clear();
        match reader.read_line(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                if let Some(response) = process_line(buffer.trim()) {
                    let writer = reader.get_mut();
                    writer.write_all(response.to_string().as_bytes())?;
                    writer.write_all(b"\n")?;
                    writer.flush()?;
                }
            }
            Err(_) => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::supported_device_mode;

    #[test]
    fn recognizes_nano_rp2040_connect_runtime_usb_id() {
        assert_eq!(supported_device_mode(0x2341, 0x005e), Some("runtime"));
    }

    #[test]
    fn unknown_usb_ids_are_not_reported_as_rp2040_devices() {
        assert_eq!(supported_device_mode(0xffff, 0xffff), None);
    }
}