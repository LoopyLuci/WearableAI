//! Switch the TransferDaemon scheduled task to a different transferd.exe.
//!
//! The current task definition is exported to an XML backup first so it can be
//! reverted. The old binary and TransferDaemon's data directory are never
//! deleted or overwritten. Changing the task requests administrator approval.

use crate::jobs::{self, JobHandle};
use crate::services::{port_open, powershell, ps_quote, run_powershell};
use crate::tools;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub const TASK_NAME: &str = "TransferDaemon_Daemon";
const HUB_PORT: u16 = 50060;
const GRPC_PORT: u16 = 50051;
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BinaryInfo {
    pub path: String,
    pub exists: bool,
    pub size: u64,
    pub sha256: Option<String>,
    pub modified_ms: Option<u64>,
    pub is_pe: bool,
    pub has_control_hub: bool,
    pub label: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BinaryPlan {
    pub task_name: String,
    pub task_found: bool,
    pub current: Option<BinaryInfo>,
    pub recommended: Option<BinaryInfo>,
    pub previous: Option<PreviousBinary>,
    pub already_on_recommended: bool,
    pub can_use_recommended: bool,
    pub can_revert: bool,
    pub notes: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PreviousBinary {
    pub execute: String,
    pub working_directory: Option<String>,
    pub backup_xml: String,
    pub switched_at_ms: u64,
    pub switched_to: String,
}

pub fn contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub fn is_pe(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == b'M' && bytes[1] == b'Z'
}

pub fn has_control_hub(bytes: &[u8]) -> bool {
    contains_ascii(bytes, b"control hub") && contains_ascii(bytes, b"control.json")
}

pub fn paths_equal(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.canonicalize()
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

pub fn recommended_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let path = PathBuf::from(local)
        .join("transferdaemon")
        .join("bin")
        .join("transferd.exe");
    path.is_file().then_some(path)
}

fn file_modified_ms(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

pub fn inspect_binary(path: &Path, label: &str) -> BinaryInfo {
    let exists = path.is_file();
    let mut info = BinaryInfo {
        path: path.display().to_string(),
        exists,
        size: 0,
        sha256: None,
        modified_ms: None,
        is_pe: false,
        has_control_hub: false,
        label: label.to_owned(),
    };
    if !exists {
        return info;
    }
    match std::fs::read(path) {
        Ok(bytes) => {
            info.size = bytes.len() as u64;
            info.sha256 = Some(tools::sha256_hex(&bytes));
            info.is_pe = is_pe(&bytes);
            info.has_control_hub = has_control_hub(&bytes);
            if let Ok(meta) = std::fs::metadata(path) {
                info.modified_ms = file_modified_ms(&meta);
            }
        }
        Err(_) => {}
    }
    info
}

fn validate_forward(path: &Path) -> Result<BinaryInfo, String> {
    if !path.is_absolute() {
        return Err("The binary path must be an absolute path.".into());
    }
    let text = path.to_string_lossy();
    if text.starts_with("\\\\") {
        return Err("Network paths are not allowed; choose a local executable.".into());
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("exe"))
        != Some(true)
    {
        return Err("The file must be a .exe.".into());
    }
    if !path.is_file() {
        return Err(format!("{} was not found.", path.display()));
    }
    let info = inspect_binary(path, "selected");
    if !info.is_pe {
        return Err("The file is not a Windows executable.".into());
    }
    if !info.has_control_hub {
        return Err(
            "This binary does not include the control hub Studio's TransferDaemon panel needs. Choose the build in %LOCALAPPDATA%\\transferdaemon\\bin.".into(),
        );
    }
    Ok(info)
}

fn history_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not locate the Studio data folder: {e}"))?
        .join("services");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    Ok(dir.join("transferdaemon-task.json"))
}

fn backup_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not locate the Studio data folder: {e}"))?
        .join("services")
        .join("task-backups");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn load_history(app: &AppHandle) -> Option<PreviousBinary> {
    let path = history_path(app).ok()?;
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_history(app: &AppHandle, history: &PreviousBinary) -> Result<(), String> {
    let path = history_path(app)?;
    let text = serde_json::to_string_pretty(history).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("Could not save the revert record: {e}"))
}

fn current_execute() -> Option<(String, Option<String>)> {
    let script = format!(
        "$t = Get-ScheduledTask -TaskName {name} -ErrorAction SilentlyContinue; \
         if ($null -eq $t) {{ '{{\"found\":false}}' }} else {{ \
           [pscustomobject]@{{ found = $true; execute = $t.Actions[0].Execute; \
             workingDirectory = $t.Actions[0].WorkingDirectory }} | ConvertTo-Json -Compress }}",
        name = ps_quote(TASK_NAME)
    );
    let text = run_powershell(&script, Duration::from_secs(15)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    if value.get("found").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let execute = value
        .get("execute")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let wd = value
        .get("workingDirectory")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((execute, wd))
}

fn export_task_xml(dest: &Path) -> Result<(), String> {
    let script = format!(
        "Export-ScheduledTask -TaskName {name} | Set-Content -LiteralPath {dest} -Encoding Unicode",
        name = ps_quote(TASK_NAME),
        dest = ps_quote(&dest.display().to_string())
    );
    run_powershell(&script, Duration::from_secs(20))?;
    if !dest.is_file() || std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0) < 32 {
        return Err("The task definition could not be exported.".into());
    }
    Ok(())
}

fn run_elevated(
    job: &JobHandle,
    script: &str,
    result_path: &Path,
    timeout: Duration,
) -> Result<Value, String> {
    let script_path = std::env::temp_dir().join(format!("arp2040-td-task-{}.ps1", jobs::now_ms()));
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    std::fs::write(&script_path, &bytes)
        .map_err(|e| format!("Could not write the approval script: {e}"))?;
    let _ = std::fs::remove_file(result_path);
    job.log("Waiting for administrator approval in the Windows prompt (up to 5 minutes). Approve it to change the scheduled task.");
    let launcher = format!(
        "$p = Start-Process -FilePath {ps} -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList '-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',{file}; if ($null -eq $p) {{ throw 'Administrator approval was declined.' }}; exit $p.ExitCode",
        ps = ps_quote(&powershell().display().to_string()),
        file = ps_quote(&script_path.display().to_string()),
    );
    let started = Instant::now();
    let launched = run_powershell(&launcher, timeout);
    if let Err(error) = &launched {
        let _ = std::fs::remove_file(&script_path);
        if let Ok(text) = std::fs::read_to_string(result_path) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                if let Some(msg) = value.get("error").and_then(Value::as_str) {
                    return Err(msg.to_owned());
                }
            }
        }
        let lower = error.to_ascii_lowercase();
        if lower.contains("canceled")
            || lower.contains("cancelled")
            || lower.contains("declined")
            || lower.contains("was cancelled by the user")
            || lower.contains("1223")
        {
            return Err("Administrator approval was declined.".into());
        }
        if lower.contains("did not answer in time") {
            return Err("The administrator prompt was not approved in time (5 minutes). The task was not changed.".into());
        }
        return Err(error.clone());
    }
    // Start-Process -Wait can return before the elevated script flushes its result file.
    let deadline = Instant::now()
        + timeout
            .saturating_sub(started.elapsed())
            .max(Duration::from_secs(20));
    let mut last_err = "The elevated script produced no result.".to_owned();
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(result_path) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                let _ = std::fs::remove_file(&script_path);
                if value.get("ok").and_then(Value::as_bool) == Some(true) {
                    return Ok(value);
                }
                return Err(value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("The task was not updated.")
                    .to_owned());
            }
            last_err = "The elevated script wrote a result that was not valid JSON.".into();
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = std::fs::remove_file(&script_path);
    Err(last_err)
}

fn switch_script(exe: &str, dir: &str, result: &Path) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $out = {out}\n\
         try {{\n\
           Stop-ScheduledTask -TaskName {task} -ErrorAction SilentlyContinue\n\
           $deadline = (Get-Date).AddSeconds(45)\n\
           do {{\n\
             $state = [string](Get-ScheduledTask -TaskName {task}).State\n\
             if ($state -ne 'Running') {{ break }}\n\
             Start-Sleep -Milliseconds 400\n\
           }} while ((Get-Date) -lt $deadline)\n\
           $action = New-ScheduledTaskAction -Execute {exe} -WorkingDirectory {dir}\n\
           Set-ScheduledTask -TaskName {task} -Action $action | Out-Null\n\
           Start-ScheduledTask -TaskName {task}\n\
           Start-Sleep -Seconds 2\n\
           $t = Get-ScheduledTask -TaskName {task}\n\
           [pscustomobject]@{{ ok = $true; execute = $t.Actions[0].Execute; workingDirectory = $t.Actions[0].WorkingDirectory; state = [string]$t.State }} |\n\
             ConvertTo-Json -Compress | Set-Content -LiteralPath $out -Encoding utf8\n\
         }} catch {{\n\
           [pscustomobject]@{{ ok = $false; error = [string]$_.Exception.Message }} | ConvertTo-Json -Compress | Set-Content -LiteralPath $out -Encoding utf8\n\
           exit 1\n\
         }}\n",
        out = ps_quote(&result.display().to_string()),
        task = ps_quote(TASK_NAME),
        exe = ps_quote(exe),
        dir = ps_quote(dir),
    )
}

fn revert_script(backup_xml: &str, result: &Path) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $out = {out}\n\
         try {{\n\
           Stop-ScheduledTask -TaskName {task} -ErrorAction SilentlyContinue\n\
           $deadline = (Get-Date).AddSeconds(45)\n\
           do {{\n\
             $state = [string](Get-ScheduledTask -TaskName {task}).State\n\
             if ($state -ne 'Running') {{ break }}\n\
             Start-Sleep -Milliseconds 400\n\
           }} while ((Get-Date) -lt $deadline)\n\
           $xml = Get-Content -LiteralPath {xml} -Raw -Encoding Unicode\n\
           Register-ScheduledTask -TaskName {task} -Xml $xml -Force | Out-Null\n\
           Start-ScheduledTask -TaskName {task}\n\
           Start-Sleep -Seconds 2\n\
           $t = Get-ScheduledTask -TaskName {task}\n\
           [pscustomobject]@{{ ok = $true; execute = $t.Actions[0].Execute; workingDirectory = $t.Actions[0].WorkingDirectory; state = [string]$t.State }} |\n\
             ConvertTo-Json -Compress | Set-Content -LiteralPath $out -Encoding utf8\n\
         }} catch {{\n\
           [pscustomobject]@{{ ok = $false; error = [string]$_.Exception.Message }} | ConvertTo-Json -Compress | Set-Content -LiteralPath $out -Encoding utf8\n\
           exit 1\n\
         }}\n",
        out = ps_quote(&result.display().to_string()),
        task = ps_quote(TASK_NAME),
        xml = ps_quote(backup_xml),
    )
}

/// The elevated script sometimes finishes the task change before its result file is
/// visible, or Start-Process -Wait returns early. If the task already runs `target`
/// and the expected ports are open, the switch (or revert) succeeded.
pub fn switch_succeeded(
    result: Option<&Value>,
    current_exe: Option<&Path>,
    target: &Path,
    grpc: bool,
    hub: bool,
    want_hub: bool,
) -> bool {
    if result.and_then(|v| v.get("ok")).and_then(Value::as_bool) == Some(true) {
        return true;
    }
    current_exe.is_some_and(|c| paths_equal(c, target)) && grpc && (!want_hub || hub)
}

fn wait_for_ports(job: &JobHandle, want_hub: bool) -> (bool, bool) {
    job.log("Waiting for TransferDaemon to listen on its ports.");
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut grpc = false;
    let mut hub = false;
    while Instant::now() < deadline {
        grpc = port_open(GRPC_PORT);
        hub = port_open(HUB_PORT);
        if grpc && (!want_hub || hub) {
            break;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    (grpc, hub)
}

#[tauri::command]
pub fn services_transferdaemon_binary(app: AppHandle) -> Result<BinaryPlan, String> {
    let current = current_execute();
    let current_info = current
        .as_ref()
        .map(|(exe, _)| inspect_binary(Path::new(exe), "current"));
    let recommended = recommended_path().map(|p| inspect_binary(&p, "recommended"));
    let previous = load_history(&app);
    let already = match (&current_info, &recommended) {
        (Some(c), Some(r)) if c.exists && r.exists => {
            paths_equal(Path::new(&c.path), Path::new(&r.path))
        }
        _ => false,
    };
    let can_use = recommended
        .as_ref()
        .is_some_and(|r| r.exists && r.is_pe && r.has_control_hub && !already);
    let can_revert = previous
        .as_ref()
        .is_some_and(|p| Path::new(&p.backup_xml).is_file() && Path::new(&p.execute).is_file());
    let mut notes = Vec::new();
    if let Some(r) = &recommended {
        if r.has_control_hub {
            notes.push("The recommended build is the transferd.exe in %LOCALAPPDATA%\\transferdaemon\\bin. It includes the control hub Studio's TransferDaemon panel uses.".into());
        }
    } else {
        notes.push(
            "No recommended build was found at %LOCALAPPDATA%\\transferdaemon\\bin\\transferd.exe."
                .into(),
        );
    }
    if already {
        notes.push("The scheduled task already runs the recommended build.".into());
    }
    if let Some(c) = &current_info {
        if c.exists && !c.has_control_hub {
            notes.push("The binary the task runs now has no control hub (an older build).".into());
        }
    }
    if can_revert {
        notes.push("Revert restores the previous task definition from a backup XML; the newer binary is left in place.".into());
    }
    notes.push("Switching stops and starts the task, asks Windows for administrator approval, and does not delete or overwrite the old binary or TransferDaemon's data.".into());
    Ok(BinaryPlan {
        task_name: TASK_NAME.into(),
        task_found: current.is_some(),
        current: current_info,
        recommended,
        previous,
        already_on_recommended: already,
        can_use_recommended: can_use,
        can_revert,
        notes,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchArgs {
    pub path: Option<String>,
    #[serde(default)]
    pub revert: bool,
}

#[tauri::command]
pub fn services_switch_binary(app: AppHandle, args: SwitchArgs) -> Result<u64, String> {
    if args.revert {
        let previous =
            load_history(&app).ok_or("There is no previous task definition to revert to.")?;
        if !Path::new(&previous.backup_xml).is_file() {
            return Err(format!(
                "The backup of the previous task is missing ({})",
                previous.backup_xml
            ));
        }
        if !Path::new(&previous.execute).is_file() {
            return Err(format!(
                "The previous binary is missing ({})",
                previous.execute
            ));
        }
        return jobs::start(
            &app,
            "service-binary",
            "Revert TransferDaemon to the previous binary",
            &[
                "Back up the current task",
                "Restore the previous task",
                "Wait for TransferDaemon",
            ],
            false,
            move |app, job| revert_job(app, job, previous),
        );
    }
    let raw = args.path.ok_or("Choose a TransferDaemon binary.")?;
    let path = PathBuf::from(raw.trim());
    let info = validate_forward(&path)?;
    if let Some((exe, _)) = current_execute() {
        if paths_equal(Path::new(&exe), &path) {
            return Err("The scheduled task already runs this binary.".into());
        }
    }
    let dir = path
        .parent()
        .ok_or("The binary has no parent folder.")?
        .to_path_buf();
    jobs::start(
        &app,
        "service-binary",
        &format!("Use TransferDaemon {}", info.path),
        &[
            "Check the binary",
            "Back up the current task",
            "Switch the scheduled task",
            "Wait for TransferDaemon",
        ],
        false,
        move |app, job| switch_job(app, job, info, dir),
    )
}

fn switch_job(
    app: &AppHandle,
    job: &JobHandle,
    info: BinaryInfo,
    dir: PathBuf,
) -> Result<Value, String> {
    job.step("Check the binary");
    job.step_done(
        "Check the binary",
        true,
        format!(
            "{} bytes, SHA-256 {}…, control hub present",
            info.size,
            info.sha256
                .as_deref()
                .unwrap_or("?")
                .chars()
                .take(16)
                .collect::<String>()
        ),
    );

    job.step("Back up the current task");
    let previous_task = current_execute().ok_or_else(|| {
        job.step_done("Back up the current task", false, "Task not found");
        "The TransferDaemon_Daemon scheduled task was not found.".to_owned()
    })?;
    let backup = backup_dir(app)?.join(format!("TransferDaemon_Daemon.{}.xml", jobs::now_ms()));
    export_task_xml(&backup)?;
    let history = PreviousBinary {
        execute: previous_task.0.clone(),
        working_directory: previous_task.1.clone(),
        backup_xml: backup.display().to_string(),
        switched_at_ms: jobs::now_ms(),
        switched_to: info.path.clone(),
    };
    save_history(app, &history)?;
    job.step_done(
        "Back up the current task",
        true,
        format!("Saved {}", backup.display()),
    );
    job.log(format!(
        "Previous binary left in place: {}",
        previous_task.0
    ));

    job.step("Switch the scheduled task");
    let result_path =
        std::env::temp_dir().join(format!("arp2040-td-task-result-{}.json", jobs::now_ms()));
    let script = switch_script(&info.path, &dir.display().to_string(), &result_path);
    let outcome = run_elevated(job, &script, &result_path, APPROVAL_TIMEOUT);
    let _ = std::fs::remove_file(&result_path);
    let (grpc, hub) = (port_open(GRPC_PORT), port_open(HUB_PORT));
    let now_exe = current_execute().map(|(exe, _)| PathBuf::from(exe));
    if switch_succeeded(
        outcome.as_ref().ok(),
        now_exe.as_deref(),
        Path::new(&info.path),
        grpc,
        hub,
        true,
    ) {
        let detail = outcome
            .as_ref()
            .ok()
            .and_then(|v| v.get("execute").and_then(Value::as_str))
            .unwrap_or(&info.path)
            .to_owned();
        if outcome.is_err() {
            job.log("The task already runs the requested binary and the control hub is listening; treating the switch as succeeded.");
        }
        job.step_done("Switch the scheduled task", true, detail);
    } else {
        let error = outcome
            .err()
            .unwrap_or_else(|| "The task was not updated.".into());
        job.step_done("Switch the scheduled task", false, error.clone());
        return Err(error);
    }

    job.step("Wait for TransferDaemon");
    let (grpc, hub) = wait_for_ports(job, true);
    if grpc && hub {
        job.step_done(
            "Wait for TransferDaemon",
            true,
            format!("gRPC :{GRPC_PORT} and control hub :{HUB_PORT} are listening"),
        );
        return Ok(json!({
            "execute": info.path,
            "backupXml": backup.display().to_string(),
            "previous": previous_task.0,
            "grpc": grpc,
            "hub": hub,
        }));
    }
    job.log("The new binary did not come up with a control hub; restoring the previous task automatically.");
    let revert_result =
        std::env::temp_dir().join(format!("arp2040-td-task-revert-{}.json", jobs::now_ms()));
    let revert = run_elevated(
        job,
        &revert_script(&backup.display().to_string(), &revert_result),
        &revert_result,
        APPROVAL_TIMEOUT,
    );
    let _ = std::fs::remove_file(&revert_result);
    let restored = revert.is_ok();
    job.step_done(
        "Wait for TransferDaemon",
        false,
        format!(
            "gRPC={grpc} hub={hub}; previous task {}",
            if restored {
                "restored"
            } else {
                "could not be restored automatically"
            }
        ),
    );
    if restored {
        Err("The newer build did not open the control hub in time. The previous task definition was restored automatically.".into())
    } else {
        Err("The newer build did not open the control hub in time, and automatic restore of the previous task failed. Use Revert, or Import the backup XML in Task Scheduler.".into())
    }
}

fn revert_job(app: &AppHandle, job: &JobHandle, previous: PreviousBinary) -> Result<Value, String> {
    job.step("Back up the current task");
    let safety = backup_dir(app)?.join(format!(
        "TransferDaemon_Daemon.pre-revert.{}.xml",
        jobs::now_ms()
    ));
    export_task_xml(&safety)?;
    job.step_done(
        "Back up the current task",
        true,
        format!("Saved {}", safety.display()),
    );

    job.step("Restore the previous task");
    let result_path =
        std::env::temp_dir().join(format!("arp2040-td-task-result-{}.json", jobs::now_ms()));
    let outcome = run_elevated(
        job,
        &revert_script(&previous.backup_xml, &result_path),
        &result_path,
        APPROVAL_TIMEOUT,
    );
    let _ = std::fs::remove_file(&result_path);
    match outcome {
        Ok(value) if value.get("ok").and_then(Value::as_bool) == Some(true) => {
            job.step_done("Restore the previous task", true, previous.execute.clone());
        }
        Ok(value) => {
            let error = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Restore failed.")
                .to_owned();
            job.step_done("Restore the previous task", false, error.clone());
            return Err(error);
        }
        Err(error) => {
            job.step_done("Restore the previous task", false, error.clone());
            return Err(error);
        }
    }

    job.step("Wait for TransferDaemon");
    let (grpc, hub) = wait_for_ports(job, false);
    job.step_done(
        "Wait for TransferDaemon",
        grpc,
        format!(
            "gRPC :{GRPC_PORT} {} listening (this older build has no control hub)",
            if grpc { "is" } else { "is not" }
        ),
    );
    if !grpc {
        return Err(
            "The previous binary was restored but TransferDaemon did not start listening in time."
                .into(),
        );
    }
    let _ = hub;
    Ok(
        json!({ "execute": previous.execute, "grpc": grpc, "hub": hub, "safetyBackup": safety.display().to_string() }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pe_and_control_hub_detection() {
        let mut good = b"MZ".to_vec();
        good.extend_from_slice(b"padding control hub padding control.json end");
        assert!(is_pe(&good));
        assert!(has_control_hub(&good));
        assert!(!has_control_hub(b"MZ no hub here"));
        assert!(!is_pe(b"\x7fELF"));
        assert!(!contains_ascii(b"abc", b"control hub"));
    }

    #[test]
    fn validate_forward_rejects_bad_paths() {
        assert!(validate_forward(Path::new("transferd.exe")).is_err());
        assert!(validate_forward(Path::new("\\\\server\\share\\transferd.exe")).is_err());
        let dir = std::env::temp_dir().join("arp2040-td-validate");
        let _ = std::fs::create_dir_all(&dir);
        let not_exe = dir.join("notes.txt");
        std::fs::write(&not_exe, b"MZ control hub control.json").unwrap();
        assert!(validate_forward(&not_exe).unwrap_err().contains(".exe"));
        let missing = dir.join("missing.exe");
        let _ = std::fs::remove_file(&missing);
        assert!(validate_forward(&missing)
            .unwrap_err()
            .contains("was not found"));
        let no_hub = dir.join("old.exe");
        std::fs::write(&no_hub, b"MZ this is an old daemon without a hub").unwrap();
        assert!(validate_forward(&no_hub)
            .unwrap_err()
            .contains("control hub"));
        let good = dir.join("transferd.exe");
        std::fs::write(&good, b"MZ padding control hub padding control.json").unwrap();
        let info = validate_forward(&good).unwrap();
        assert!(info.has_control_hub && info.is_pe);
    }

    #[test]
    fn switch_succeeded_accepts_ports_when_result_file_is_missing() {
        let target = Path::new(r"C:\Users\x\transferd.exe");
        assert!(switch_succeeded(
            None,
            Some(target),
            target,
            true,
            true,
            true
        ));
        assert!(!switch_succeeded(
            None,
            Some(target),
            target,
            true,
            false,
            true
        ));
        assert!(switch_succeeded(
            None,
            Some(target),
            target,
            true,
            false,
            false
        ));
        let other = Path::new(r"Z:\old\transferd.exe");
        assert!(!switch_succeeded(
            None,
            Some(other),
            target,
            true,
            true,
            true
        ));
        let ok = json!({"ok": true, "execute": "C:\\Users\\x\\transferd.exe"});
        assert!(switch_succeeded(
            Some(&ok),
            None,
            target,
            false,
            false,
            true
        ));
        let bad = json!({"ok": false, "error": "nope"});
        assert!(!switch_succeeded(
            Some(&bad),
            Some(other),
            target,
            true,
            true,
            true
        ));
        // even a failed result file is overridden when the task and ports already match
        assert!(switch_succeeded(
            Some(&bad),
            Some(target),
            target,
            true,
            true,
            true
        ));
    }

    #[test]
    fn path_comparison_is_case_insensitive_on_slashes() {
        let a = Path::new(r"C:\Users\x\transferd.exe");
        let b = Path::new(r"c:/Users/x/transferd.exe");
        // canonicalize fails if the file does not exist, so the fallback still compares the lexical form
        assert!(paths_equal(a, b));
    }
}
