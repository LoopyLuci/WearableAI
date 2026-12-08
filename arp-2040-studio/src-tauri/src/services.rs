//! Start, stop and check the local services WearableAI works with (ComputeFabric node and relay,
//! TransferDaemon, ModelMistress) from Studio. Services are found through their Windows scheduled
//! tasks and their loopback ports. TransferDaemon's scheduled task can be pointed at a newer
//! binary (with a task-XML backup and a revert) after administrator approval; binaries and data are not overwritten.

use crate::board::quiet_command;
use crate::jobs::{self, JobHandle};
use serde::Serialize;
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::AppHandle;

pub struct ServiceDef {
    pub id: &'static str,
    pub name: &'static str,
    pub task: Option<&'static str>,
    pub ports: &'static [(u16, &'static str)],
    pub description: &'static str,
}

pub const SERVICES: &[ServiceDef] = &[
    ServiceDef {
        id: "computefabric",
        name: "ComputeFabric node",
        task: Some("ComputeFabric"),
        ports: &[(7878, "node API")],
        description: "Runs jobs and hosts the pairing API Studio uses.",
    },
    ServiceDef {
        id: "computefabric-relay",
        name: "ComputeFabric relay",
        task: Some("ComputeFabric Relay"),
        ports: &[],
        description: "Relays fabric traffic between nodes that cannot reach each other directly.",
    },
    ServiceDef {
        id: "transferdaemon",
        name: "TransferDaemon",
        task: Some("TransferDaemon_Daemon"),
        ports: &[(50051, "gRPC"), (50060, "control hub")],
        description:
            "Peer-to-peer file transfer. Studio's TransferDaemon panel uses its control hub.",
    },
    ServiceDef {
        id: "modelmistress",
        name: "ModelMistress",
        task: None,
        ports: &[(7871, "model API")],
        description: "Local model runtime used by the Models tab.",
    },
];

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub found: bool,
    pub state: Option<String>,
    pub execute: Option<String>,
    pub arguments: Option<String>,
    pub run_level: Option<String>,
    pub last_result: Option<i64>,
    pub last_run: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PortProbe {
    pub port: u16,
    pub label: String,
    pub open: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub id: String,
    pub name: String,
    pub description: String,
    pub task_name: Option<String>,
    pub task: Option<TaskInfo>,
    pub ports: Vec<PortProbe>,
    /// running | stopped | partial | unknown
    pub overall: String,
    pub needs_elevation: bool,
    pub executable_exists: Option<bool>,
    pub notes: Vec<String>,
    pub can_start: bool,
    pub can_stop: bool,
}

pub fn port_open(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

pub(crate) fn powershell() -> PathBuf {
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let path = system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if path.exists() {
            return path;
        }
        PathBuf::from("powershell.exe")
    } else {
        PathBuf::from("pwsh")
    }
}

/// Runs a short PowerShell script and returns trimmed stdout, or stderr as the error.
pub fn run_powershell(script: &str, timeout: Duration) -> Result<String, String> {
    let mut child = quiet_command(&powershell())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start PowerShell: {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return Err("PowerShell did not answer in time.".into());
            }
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

/// Quotes a value for a single-quoted PowerShell string.
pub fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn task_info(task: &str) -> TaskInfo {
    let script = format!(
        "$t = Get-ScheduledTask -TaskName {name} -ErrorAction SilentlyContinue; \
         if ($null -eq $t) {{ '{{\"found\":false}}' }} else {{ \
           $i = $t | Get-ScheduledTaskInfo -ErrorAction SilentlyContinue; \
           [pscustomobject]@{{ found = $true; state = \"$($t.State)\"; execute = $t.Actions[0].Execute; \
             arguments = $t.Actions[0].Arguments; runLevel = \"$($t.Principal.RunLevel)\"; \
             lastResult = $i.LastTaskResult; lastRun = if ($i.LastRunTime) {{ $i.LastRunTime.ToString('s') }} else {{ $null }} }} \
           | ConvertTo-Json -Compress }}",
        name = ps_quote(task)
    );
    match run_powershell(&script, Duration::from_secs(15)) {
        Ok(text) => parse_task_info(&text),
        Err(_) => TaskInfo::default(),
    }
}

pub fn parse_task_info(text: &str) -> TaskInfo {
    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let s = |k: &str| {
        value
            .get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .filter(|v| !v.is_empty())
    };
    TaskInfo {
        found: value.get("found").and_then(Value::as_bool).unwrap_or(false),
        state: s("state"),
        execute: s("execute"),
        arguments: s("arguments"),
        run_level: s("runLevel"),
        last_result: value.get("lastResult").and_then(Value::as_i64),
        last_run: s("lastRun"),
    }
}

fn studio_elevated() -> bool {
    if !cfg!(windows) {
        return false;
    }
    run_powershell(
        "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)",
        Duration::from_secs(10),
    )
    .map(|s| s.eq_ignore_ascii_case("true"))
    .unwrap_or(false)
}

fn transferdaemon_notes(status: &mut ServiceStatus) {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    if let Some(local) = &local {
        let control = local.join("transferdaemon").join("control.json");
        if control.exists() {
            status
                .notes
                .push(format!("Control file found: {}", control.display()));
        } else {
            status.notes.push("No control file (%LOCALAPPDATA%\\transferdaemon\\control.json); the TransferDaemon panel cannot connect.".into());
        }
    }
    let grpc = status.ports.iter().any(|p| p.port == 50051 && p.open);
    let hub = status.ports.iter().any(|p| p.port == 50060 && p.open);
    if grpc && !hub {
        status.notes.push(
            "The running TransferDaemon answers on gRPC but has no control hub (an older build). Use Services → TransferDaemon → Use newer build to point the scheduled task at the build in %LOCALAPPDATA%\\transferdaemon\\bin, which has the hub. The current binary and its data are left in place.".into(),
        );
    }
}

pub fn status_of(def: &ServiceDef, elevated: bool) -> ServiceStatus {
    let task = def.task.map(task_info);
    let ports: Vec<PortProbe> = def
        .ports
        .iter()
        .map(|(port, label)| PortProbe {
            port: *port,
            label: (*label).into(),
            open: port_open(*port),
        })
        .collect();
    let task_running = task.as_ref().and_then(|t| t.state.as_deref()) == Some("Running");
    let any_port = ports.iter().any(|p| p.open);
    let all_ports = !ports.is_empty() && ports.iter().all(|p| p.open);
    let overall = match (&task, ports.is_empty()) {
        (Some(t), _) if !t.found && !any_port => "missing",
        (_, true) if task_running => "running",
        (_, true) => "stopped",
        _ if all_ports => "running",
        _ if any_port || task_running => "partial",
        _ => "stopped",
    }
    .to_owned();
    let needs_elevation =
        task.as_ref().and_then(|t| t.run_level.as_deref()) == Some("Highest") && !elevated;
    let executable_exists = task.as_ref().and_then(|t| t.execute.as_deref()).map(|exe| {
        let exe = exe.trim_matches('"');
        let expanded = expand_env(exe);
        Path::new(&expanded).exists()
    });
    let mut status = ServiceStatus {
        id: def.id.into(),
        name: def.name.into(),
        description: def.description.into(),
        task_name: def.task.map(str::to_owned),
        can_start: task.as_ref().is_some_and(|t| t.found) && !task_running,
        can_stop: task.as_ref().is_some_and(|t| t.found) && task_running,
        task,
        ports,
        overall,
        needs_elevation,
        executable_exists,
        notes: Vec::new(),
    };
    if status.needs_elevation {
        status.notes.push("This task runs with highest privileges. Studio starts and stops it through Task Scheduler without elevation when Windows allows that, and asks for administrator approval only if Windows refuses.".into());
    }
    if status.executable_exists == Some(false) {
        status
            .notes
            .push("The task's program was not found at the configured path.".into());
    }
    if def.id == "transferdaemon" {
        transferdaemon_notes(&mut status);
    }
    if def.task.is_none() && !status.ports.iter().any(|p| p.open) {
        status
            .notes
            .push("Not running. Start it from its own app; Studio only checks it.".into());
    }
    status
}

fn expand_env(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            out.push_str(&std::env::var(name).unwrap_or_else(|_| format!("%{name}%")));
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

#[tauri::command]
pub async fn services_status() -> Result<Vec<ServiceStatus>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let elevated = studio_elevated();
        SERVICES
            .iter()
            .map(|def| status_of(def, elevated))
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

fn wait_for_state(
    job: &JobHandle,
    def: &ServiceDef,
    running: bool,
    timeout: Duration,
) -> ServiceStatus {
    let deadline = Instant::now() + timeout;
    loop {
        let status = status_of(def, false);
        let task_running = status.task.as_ref().and_then(|t| t.state.as_deref()) == Some("Running");
        let ports_ok = if running {
            status.ports.is_empty() || status.ports.iter().any(|p| p.open)
        } else {
            status.ports.iter().all(|p| !p.open)
        };
        if (task_running == running && ports_ok) || Instant::now() >= deadline || job.is_cancelled()
        {
            return status;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
}

fn control_task(job: &JobHandle, task: &str, start: bool, elevate: bool) -> Result<(), String> {
    let verb = if start {
        "Start-ScheduledTask"
    } else {
        "Stop-ScheduledTask"
    };
    let inner = format!("{verb} -TaskName {}", ps_quote(task));
    if elevate {
        job.log("Asking Windows for administrator approval…");
        let script = format!(
            "$p = Start-Process -FilePath powershell.exe -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList '-NoProfile','-NonInteractive','-Command',{}; exit $p.ExitCode",
            ps_quote(&inner)
        );
        return run_powershell(&script, Duration::from_secs(120))
            .map(|_| ())
            .map_err(|e| {
                if e.contains("canceled") || e.contains("cancelled") {
                    "Administrator approval was declined.".into()
                } else {
                    e
                }
            });
    }
    run_powershell(&inner, Duration::from_secs(30)).map(|_| ())
}

#[tauri::command]
pub fn services_control(app: AppHandle, id: String, action: String) -> Result<u64, String> {
    let def = SERVICES
        .iter()
        .find(|d| d.id == id)
        .ok_or("Unknown service.")?;
    let start = match action.as_str() {
        "start" => true,
        "stop" => false,
        "restart" => true,
        _ => return Err("Action must be start, stop or restart.".into()),
    };
    let task = def
        .task
        .ok_or("Studio can only check this service; start it from its own app.")?;
    let restart = action == "restart";
    let title = format!(
        "{} {}",
        match action.as_str() {
            "start" => "Start",
            "stop" => "Stop",
            _ => "Restart",
        },
        def.name
    );
    let mut steps = Vec::new();
    if restart || !start {
        steps.push("Stop");
    }
    if start {
        steps.push("Start");
    }
    jobs::start(&app, "service", &title, &steps, false, move |_app, job| {
        // Task Scheduler lets the task's owner start and stop even a highest-privilege task from a
        // normal token, so try that first and ask for administrator approval only when refused.
        let elevate = false;
        let phases: Vec<bool> = if restart {
            vec![false, true]
        } else {
            vec![start]
        };
        let mut last = None;
        for run in phases {
            let name = if run { "Start" } else { "Stop" };
            job.step(name);
            let mut result = control_task(job, task, run, elevate);
            if let Err(error) = &result {
                if !elevate && access_denied(error) {
                    job.log(
                        "Windows refused without administrator rights; retrying with approval.",
                    );
                    result = control_task(job, task, run, true);
                }
            }
            if let Err(error) = result {
                job.step_done(name, false, error.clone());
                return Err(error);
            }
            let status = wait_for_state(job, def, run, Duration::from_secs(20));
            let ok = if run {
                status.overall == "running" || status.overall == "partial"
            } else {
                status.overall == "stopped"
            };
            job.step_done(name, ok, format!("now {}", status.overall));
            if !ok {
                return Err(format!(
                    "{} did not {} in time (now {}).",
                    def.name,
                    if run { "start" } else { "stop" },
                    status.overall
                ));
            }
            last = Some(status);
        }
        Ok(json!(last))
    })
}

fn access_denied(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("access is denied")
        || lower.contains("access denied")
        || lower.contains("0x80070005")
        || lower.contains("unauthorizedaccess")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_access_denied() {
        assert!(access_denied("Stop-ScheduledTask : Access is denied."));
        assert!(access_denied("HRESULT 0x80070005"));
        assert!(!access_denied("The system cannot find the file specified."));
    }

    #[test]
    fn parses_task_json() {
        let info = parse_task_info(
            r#"{"found":true,"state":"Running","execute":"X:\\cfd.exe","arguments":"serve","runLevel":"Limited","lastResult":267009,"lastRun":"2026-12-04T09:00:00"}"#,
        );
        assert!(info.found);
        assert_eq!(info.state.as_deref(), Some("Running"));
        assert_eq!(info.last_result, Some(267009));
        assert!(!parse_task_info(r#"{"found":false}"#).found);
        assert!(!parse_task_info("garbage").found);
    }

    #[test]
    fn quoting_and_env_expansion() {
        assert_eq!(ps_quote("it's"), "'it''s'");
        std::env::set_var("WAI_TEST_DIR", "C:\\x");
        assert_eq!(
            expand_env("%WAI_TEST_DIR%\\bin\\a.exe"),
            "C:\\x\\bin\\a.exe"
        );
        assert_eq!(expand_env("100%"), "100%");
    }
}
