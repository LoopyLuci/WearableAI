//! Direct, job-side access to the Nano RP2040 Connect: finding it, talking the command channel
//! line by line, entering the ROM bootloader (1200-baud touch) and running picotool.

use crate::device_commands::build_command;
use crate::jobs::JobHandle;
use serde_json::Value;
use serialport::{SerialPort, SerialPortType};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const ARDUINO_VID: u16 = 0x2341;
pub const NANO_RP2040_PID: u16 = 0x005E;
pub const SEEED_VID: u16 = 0x2886;
pub const WIO_TERMINAL_PID: u16 = 0x802D;
pub const BAUD: u32 = 921_600;

/// The board's runtime (application) serial port, if one is attached.
pub fn find_runtime_port() -> Option<String> {
    serialport::available_ports()
        .ok()?
        .into_iter()
        .find_map(|port| match port.port_type {
            SerialPortType::UsbPort(usb)
                if (usb.vid == ARDUINO_VID && usb.pid == NANO_RP2040_PID)
                    || (usb.vid == SEEED_VID && usb.pid == WIO_TERMINAL_PID) =>
            {
                Some(port.port_name)
            }
            _ => None,
        })
}

pub fn wait_for_runtime_port(timeout: Duration, job: Option<&JobHandle>) -> Option<String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(port) = find_runtime_port() {
            return Some(port);
        }
        if job.is_some_and(JobHandle::is_cancelled) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    None
}

/// Opens the port at 1200 baud and drops DTR: the Arduino core reboots into the RP2040 ROM
/// bootloader (USB mass storage + PICOBOOT), which is what picotool talks to.
pub fn touch_1200(port_name: &str) -> Result<(), String> {
    let mut port = serialport::new(port_name, 1200)
        .dtr_on_open(true)
        .timeout(Duration::from_millis(100))
        .open()
        .map_err(|error| {
            format!("Could not open {port_name} for the bootloader request: {error}")
        })?;
    std::thread::sleep(Duration::from_millis(100));
    let _ = port.write_data_terminal_ready(false);
    std::thread::sleep(Duration::from_millis(300));
    drop(port);
    Ok(())
}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

pub fn quiet_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    hide_window(&mut command);
    command
}

/// Runs a tool, streaming its output into the job log. `\r` progress updates (picotool) are
/// turned into percentages. Returns the full output.
pub fn run_streaming(
    job: &JobHandle,
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    run_streaming_env(job, program, args, &[], None, timeout)
}

pub fn run_streaming_env(
    job: &JobHandle,
    program: &Path,
    args: &[&str],
    envs: &[(&str, &std::ffi::OsStr)],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<String, String> {
    job.log(format!("$ {} {}", program.display(), args.join(" ")));
    let mut command = quiet_command(program);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start {}: {error}", program.display()))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let err_thread = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let out_thread = std::thread::spawn(move || {
        let mut buffer = [0_u8; 512];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buffer[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut all = String::new();
    let mut pending = String::new();
    let status = loop {
        while let Ok(chunk) = rx.try_recv() {
            let text = String::from_utf8_lossy(&chunk).to_string();
            all.push_str(&text);
            pending.push_str(&text);
            while let Some(index) = pending.find(['\r', '\n']) {
                let line: String = pending.drain(..=index).collect();
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Some(percent) = parse_percent(line) {
                    job.set_percent(Some(percent));
                } else {
                    job.log(line.to_owned());
                }
            }
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() > deadline || job.is_cancelled() {
            let _ = child.kill();
            if job.is_cancelled() {
                return Err("Cancelled.".to_owned());
            }
            return Err(format!(
                "{} did not finish in {} s.",
                program.display(),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let _ = out_thread.join();
    while let Ok(chunk) = rx.try_recv() {
        all.push_str(&String::from_utf8_lossy(&chunk));
    }
    if !pending.trim().is_empty() && parse_percent(pending.trim()).is_none() {
        job.log(pending.trim().to_owned());
    }
    let err = err_thread.join().unwrap_or_default();
    if !err.trim().is_empty() {
        job.log(err.trim().to_owned());
    }
    job.set_percent(None);
    if status.success() {
        Ok(all)
    } else {
        Err(format!(
            "{} failed ({status}): {}",
            program
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            last_meaningful_line(&err)
                .or_else(|| last_meaningful_line(&all))
                .unwrap_or_default()
        ))
    }
}

fn last_meaningful_line(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.split(['\r', '\n']).map(str::trim).collect();
    lines
        .into_iter()
        .rev()
        .find(|line| !line.is_empty() && parse_percent(line).is_none())
        .map(str::to_owned)
}

/// Extracts "NN%" from a progress line such as `Loading into Flash: [=====     ]  45%`.
pub fn parse_percent(line: &str) -> Option<f32> {
    let index = line.rfind('%')?;
    if !line.contains('[') {
        return None;
    }
    let digits: String = line[..index]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits
        .parse::<f32>()
        .ok()
        .filter(|v| (0.0..=100.0).contains(v))
}

/// A line-based session on the board's command channel, used by jobs (never by the webview).
pub struct BoardLink {
    port: Box<dyn SerialPort>,
    buffer: Vec<u8>,
    pub records: Vec<(Instant, Value)>,
    pub bad_lines: Vec<String>,
    next_id: u32,
}

impl BoardLink {
    pub fn open(port_name: &str) -> Result<Self, String> {
        let mut port = serialport::new(port_name, BAUD)
            .dtr_on_open(true)
            .timeout(Duration::from_millis(30))
            .open()
            .map_err(|error| format!("Could not open {port_name}: {error}"))?;
        let _ = port.write_request_to_send(true);
        Ok(Self {
            port,
            buffer: Vec::new(),
            records: Vec::new(),
            bad_lines: Vec::new(),
            next_id: 1000,
        })
    }

    fn read_some(&mut self) {
        let mut chunk = [0_u8; 4096];
        match self.port.read(&mut chunk) {
            Ok(n) if n > 0 => self.buffer.extend_from_slice(&chunk[..n]),
            _ => return,
        }
        while let Some(index) = self.buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=index).collect();
            let text = String::from_utf8_lossy(&line).trim().to_owned();
            if text.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&text) {
                Ok(value) if value.is_object() => self.records.push((Instant::now(), value)),
                _ => self.bad_lines.push(text.chars().take(80).collect()),
            }
        }
    }

    pub fn pump(&mut self, duration: Duration) {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            self.read_some();
        }
    }

    pub fn next_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    /// Sends a raw line and waits for the first `resp` with `id` (or any `resp` when id is 0).
    pub fn send_line(&mut self, line: &str, id: u32, timeout: Duration) -> Value {
        let start = self.records.len();
        if self
            .port
            .write_all(line.as_bytes())
            .and_then(|()| self.port.write_all(b"\n"))
            .and_then(|()| self.port.flush())
            .is_err()
        {
            return serde_json::json!({"type": "write_failed"});
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            self.read_some();
            if let Some((_, record)) = self.records[start..].iter().find(|(_, r)| {
                r.get("type").and_then(Value::as_str) == Some("resp")
                    && (id == 0 || r.get("id").and_then(Value::as_u64) == Some(u64::from(id)))
            }) {
                return record.clone();
            }
        }
        serde_json::json!({"type": "timeout"})
    }

    /// Sends an unauthenticated command and waits for its reply.
    pub fn command(&mut self, op: &str, args_json: Option<&str>) -> Value {
        let id = self.next_id();
        let line = build_command(id, op, args_json, None);
        self.send_line(&line, id, Duration::from_secs(3))
    }

    /// Waits until the board prints a capabilities record (it does so every second).
    pub fn wait_capabilities(&mut self, timeout: Duration) -> Option<Value> {
        let deadline = Instant::now() + timeout;
        let start = self.records.len();
        while Instant::now() < deadline {
            self.read_some();
            if let Some((_, record)) = self.records[start..]
                .iter()
                .rev()
                .find(|(_, r)| r.get("type").and_then(Value::as_str) == Some("capabilities"))
            {
                return Some(record.clone());
            }
        }
        None
    }
}

/// Reads firmware identity from a running board: `info` when the command channel exists,
/// otherwise what the capabilities record says.
pub fn probe(port_name: &str) -> Result<Value, String> {
    let mut link = BoardLink::open(port_name)?;
    link.pump(Duration::from_millis(300));
    let info = link.command("info", None);
    if info.get("ok").and_then(Value::as_bool) == Some(true) {
        let mut result = info.get("result").cloned().unwrap_or(Value::Null);
        result["port"] = Value::from(port_name);
        result["commandChannel"] = Value::from(true);
        return Ok(result);
    }
    let caps = link.wait_capabilities(Duration::from_millis(2500));
    Ok(serde_json::json!({
        "port": port_name,
        "commandChannel": false,
        "firmware": caps.as_ref().map(|_| "unknown (no command channel)"),
        "device": caps.as_ref().and_then(|c| c.get("device")).cloned(),
        "streaming": caps.is_some(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_picotool_progress() {
        assert_eq!(
            parse_percent("Loading into Flash: [=====       ]  45%"),
            Some(45.0)
        );
        assert_eq!(
            parse_percent("Verifying Flash:    [==============================]  100%"),
            Some(100.0)
        );
        assert_eq!(parse_percent("50% done"), None);
        assert_eq!(parse_percent("  OK"), None);
    }

    #[test]
    fn last_line_skips_progress() {
        let text = "Loading [====] 100%\r\nERROR: The device was not found\n";
        assert_eq!(
            last_meaningful_line(text).as_deref(),
            Some("ERROR: The device was not found")
        );
    }
}
