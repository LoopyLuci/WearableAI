//! One-click "Doctor": checks everything Studio depends on (tools, the board and its firmware,
//! the serial port, local services, the model runtime, a phone, tablet or e-reader) and repairs what it can.

use crate::board;
use crate::jobs::{self, JobHandle};
use crate::serial::SerialConnection;
use crate::services;
use crate::tools;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Fix {
    /// `install:<tool>`, `service:start:<id>` (Studio can do these) or `open:<tab>` (navigation).
    pub action: String,
    pub label: String,
    /// Whether "Repair all" applies it without asking.
    pub automatic: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: String,
    pub area: String,
    pub title: String,
    /// ok | warn | fail | info
    pub status: String,
    pub detail: String,
    pub fix: Option<Fix>,
}

fn finding(
    id: &str,
    area: &str,
    title: &str,
    status: &str,
    detail: impl Into<String>,
    fix: Option<Fix>,
) -> Finding {
    Finding {
        id: id.into(),
        area: area.into(),
        title: title.into(),
        status: status.into(),
        detail: detail.into(),
        fix,
    }
}

fn fix(action: &str, label: &str, automatic: bool) -> Option<Fix> {
    Some(Fix {
        action: action.into(),
        label: label.into(),
        automatic,
    })
}

fn check_tools(app: &AppHandle, out: &mut Vec<Finding>) {
    for tool in tools::tool_overview(app) {
        let id = format!("tool-{}", tool.name.to_ascii_lowercase());
        match (&tool.path, tool.name.as_str()) {
            (Some(path), _) => out.push(finding(
                &id,
                "Tools",
                &tool.name,
                "ok",
                format!("{path} ({})", tool.source.clone().unwrap_or_default()),
                None,
            )),
            (None, "picotool") => out.push(finding(
                &id,
                "Tools",
                "picotool",
                "fail",
                "Needed to back up and flash the board.",
                fix("install:picotool", "Install picotool", true),
            )),
            (None, "PlatformIO") => out.push(finding(
                &id,
                "Tools",
                "PlatformIO",
                "info",
                "Only needed to build firmware from source; Studio bundles a firmware build.",
                if tool.installable {
                    fix("install:PlatformIO", "Install PlatformIO", false)
                } else {
                    None
                },
            )),
            (None, _) => out.push(finding(
                &id,
                "Tools",
                &tool.name,
                "warn",
                "Install Android platform-tools to use the Mobile panel.",
                None,
            )),
        }
    }
}

fn check_board(app: &AppHandle, job: &JobHandle, out: &mut Vec<Finding>) {
    let bundled = crate::firmware::bundled_manifest().version;
    let Some(port) = board::find_runtime_port() else {
        let in_boot = tools::locate_picotool(app)
            .map(|(p, _)| {
                board::quiet_command(&p)
                    .arg("info")
                    .output()
                    .is_ok_and(|o| {
                        o.status.success()
                            && !String::from_utf8_lossy(&o.stdout).contains("No accessible")
                    })
            })
            .unwrap_or(false);
        if in_boot {
            out.push(finding(
                "board",
                "Board",
                "Nano RP2040 Connect",
                "warn",
                "The board is waiting in its bootloader.",
                fix("open:firmware", "Restart or flash it from Firmware", false),
            ));
        } else {
            out.push(finding(
                "board",
                "Board",
                "Nano RP2040 Connect",
                "warn",
                "Not connected. Plug the board into this PC with a USB data cable.",
                None,
            ));
        }
        return;
    };
    out.push(finding(
        "board",
        "Board",
        "Nano RP2040 Connect",
        "ok",
        format!("Connected on {port}"),
        None,
    ));
    if app.state::<jobs::Jobs>().hardware_job().is_some() {
        out.push(finding(
            "board-firmware",
            "Board",
            "Firmware version",
            "info",
            "Skipped: a board operation is running.",
            None,
        ));
        return;
    }
    let serial = app.state::<SerialConnection>();
    let probe = match serial.lease("Doctor is reading the firmware version") {
        Ok(lease) => {
            let result = board::probe(&port);
            drop(lease);
            result
        }
        Err(error) => Err(error),
    };
    match probe {
        Ok(info) => {
            let version = info
                .get("firmware")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            if version == bundled {
                out.push(finding(
                    "board-firmware",
                    "Board",
                    "Firmware version",
                    "ok",
                    format!("{version} (matches Studio's bundled build)"),
                    None,
                ));
            } else {
                out.push(finding(
                    "board-firmware",
                    "Board",
                    "Firmware version",
                    "warn",
                    format!("The board runs {version}; Studio bundles {bundled}."),
                    fix("open:firmware", "Update in Firmware", false),
                ));
            }
            if let Some(mode) = info.get("confirm_mode").and_then(Value::as_str) {
                out.push(finding(
                    "board-confirm",
                    "Board",
                    "Pairing confirmation",
                    "info",
                    if mode == "host" {
                        "Studio confirmation over USB (default)".to_owned()
                    } else {
                        "Strict mode: face-down hold required".to_owned()
                    },
                    None,
                ));
            }
            match info.get("radios").and_then(Value::as_str) {
                None | Some("disabled") => {}
                // Firmware 0.5.0: Bluetooth and Wi-Fi serve only paired hosts (authenticated, encrypted sessions).
                Some("ble+wifi") => out.push(finding(
                    "board-radios",
                    "Board",
                    "Radios",
                    "info",
                    "Bluetooth and Wi-Fi are available; every session needs a pairing.",
                    None,
                )),
                Some(_) => out.push(finding(
                    "board-radios",
                    "Board",
                    "Radios",
                    "warn",
                    "The firmware reports radios enabled.",
                    None,
                )),
            }
        }
        Err(error) => out.push(finding(
            "board-firmware",
            "Board",
            "Firmware version",
            "fail",
            error,
            None,
        )),
    }
    job.log("Board checked; Studio's serial view resumes automatically.");
}

fn check_services(out: &mut Vec<Finding>) {
    for def in services::SERVICES {
        let status = services::status_of(def, false);
        let (level, detail) = match status.overall.as_str() {
            "running" => ("ok", "Running".to_owned()),
            "partial" => (
                "warn",
                status
                    .notes
                    .last()
                    .cloned()
                    .unwrap_or_else(|| "Partly running".into()),
            ),
            "missing" => ("info", "Not installed on this PC".to_owned()),
            _ => ("warn", "Stopped".to_owned()),
        };
        let fix = if status.can_start && status.overall != "running" {
            fix(
                &format!("service:start:{}", def.id),
                &format!("Start {}", def.name),
                !status.needs_elevation,
            )
        } else {
            None
        };
        out.push(finding(
            &format!("service-{}", def.id),
            "Services",
            def.name,
            level,
            detail,
            fix,
        ));
    }
}

fn check_models(out: &mut Vec<Finding>) {
    if !services::port_open(7871) {
        out.push(finding(
            "models",
            "Models",
            "ModelMistress models",
            "warn",
            "ModelMistress is not running, so no models are available.",
            None,
        ));
        return;
    }
    match tauri::async_runtime::block_on(crate::integrations::model_mistress_models()) {
        Ok(inv) => out.push(finding(
            "models",
            "Models",
            "ModelMistress models",
            if inv.total_count > 0 { "ok" } else { "warn" },
            format!("{} model(s), {} loaded", inv.total_count, inv.loaded_count),
            None,
        )),
        Err(error) => out.push(finding(
            "models",
            "Models",
            "ModelMistress models",
            "warn",
            error,
            None,
        )),
    }
}

fn check_mobile(out: &mut Vec<Finding>) {
    let Some((adb, _)) = tools::locate_adb() else {
        return;
    };
    let output = board::quiet_command(&adb).args(["devices", "-l"]).output();
    let devices = output
        .map(|o| crate::kindle::parse_devices(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    let online: Vec<_> = devices.iter().filter(|d| d.state == "device").collect();
    if online.is_empty() {
        out.push(finding(
            "mobile",
            "Mobile",
            "Mobile device over ADB",
            "info",
            "No Android device connected (only needed for the OTG test).",
            None,
        ));
    } else {
        let names: Vec<String> = online
            .iter()
            .map(|d| format!("{} {}", d.model.clone().unwrap_or_default(), d.serial))
            .collect();
        out.push(finding(
            "mobile",
            "Mobile",
            "Mobile device over ADB",
            "ok",
            names.join(", "),
            None,
        ));
    }
}

fn check_storage(app: &AppHandle, out: &mut Vec<Finding>) {
    let dir = app.path().app_data_dir().map(|d| d.join("logs"));
    let ok = dir.as_ref().is_ok_and(|d| {
        std::fs::create_dir_all(d).is_ok() && std::fs::write(d.join(".doctor"), b"ok").is_ok()
    });
    out.push(finding(
        "storage",
        "Studio",
        "Data folder",
        if ok { "ok" } else { "fail" },
        dir.map(|d| {
            d.parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default(),
        None,
    ));
}

pub fn run_checks(app: &AppHandle, job: &JobHandle) -> Vec<Finding> {
    let mut out = Vec::new();
    job.step("Tools");
    check_tools(app, &mut out);
    job.step_done("Tools", true, "");
    job.step("Board");
    check_board(app, job, &mut out);
    job.step_done("Board", true, "");
    job.step("Services");
    check_services(&mut out);
    job.step_done("Services", true, "");
    job.step("Models");
    check_models(&mut out);
    job.step_done("Models", true, "");
    job.step("Mobile");
    check_mobile(&mut out);
    job.step_done("Mobile", true, "");
    job.step("Studio data");
    check_storage(app, &mut out);
    job.step_done("Studio data", true, "");
    for f in &out {
        job.log(format!(
            "[{}] {}: {} — {}",
            f.status, f.area, f.title, f.detail
        ));
    }
    out
}

fn summary(findings: &[Finding]) -> Value {
    let count = |s: &str| findings.iter().filter(|f| f.status == s).count();
    json!({"findings": findings, "ok": count("ok"), "warn": count("warn"), "fail": count("fail"), "info": count("info")})
}

fn apply_fix(app: &AppHandle, job: &JobHandle, action: &str) -> Result<(), String> {
    if let Some(tool) = action.strip_prefix("install:") {
        return match tool {
            "picotool" => tools::install_picotool(app, job).map(|_| ()),
            "PlatformIO" => tools::install_platformio(app, job).map(|_| ()),
            _ => Err("Unknown tool.".into()),
        };
    }
    if let Some(id) = action.strip_prefix("service:start:") {
        let def = services::SERVICES
            .iter()
            .find(|d| d.id == id)
            .ok_or("Unknown service.")?;
        let task = def
            .task
            .ok_or("This service cannot be started from Studio.")?;
        services::run_powershell(
            &format!("Start-ScheduledTask -TaskName {}", services::ps_quote(task)),
            Duration::from_secs(30),
        )?;
        std::thread::sleep(Duration::from_secs(3));
        return Ok(());
    }
    Err("Studio cannot apply that fix automatically.".into())
}

#[tauri::command]
pub fn doctor_run(app: AppHandle, repair: bool) -> Result<u64, String> {
    let mut steps = vec![
        "Tools",
        "Board",
        "Services",
        "Models",
        "Mobile",
        "Studio data",
    ];
    if repair {
        steps.push("Repair");
    }
    let title = if repair {
        "Doctor: check and repair"
    } else {
        "Doctor: check"
    };
    jobs::start(&app, "doctor", title, &steps, false, move |app, job| {
        let findings = run_checks(app, job);
        if !repair {
            return Ok(summary(&findings));
        }
        job.step("Repair");
        let fixes: Vec<Fix> = findings
            .iter()
            .filter_map(|f| f.fix.clone())
            .filter(|f| f.automatic)
            .collect();
        if fixes.is_empty() {
            job.step_done("Repair", true, "Nothing to repair automatically");
            return Ok(summary(&findings));
        }
        let mut repaired = Vec::new();
        let mut failed = Vec::new();
        for f in fixes {
            job.log(format!("Repair: {}", f.label));
            match apply_fix(app, job, &f.action) {
                Ok(()) => repaired.push(f.label),
                Err(e) => failed.push(format!("{}: {e}", f.label)),
            }
        }
        job.step_done(
            "Repair",
            failed.is_empty(),
            format!("{} repaired, {} failed", repaired.len(), failed.len()),
        );
        job.log("Checking again after repairs…");
        let after = run_checks(app, job);
        let mut result = summary(&after);
        result["repaired"] = json!(repaired);
        result["repairFailures"] = json!(failed);
        Ok(result)
    })
}

#[tauri::command]
pub fn doctor_fix(app: AppHandle, action: String) -> Result<u64, String> {
    if !(action.starts_with("install:") || action.starts_with("service:start:")) {
        return Err("Studio cannot apply that fix automatically.".into());
    }
    jobs::start(
        &app,
        "doctor-fix",
        "Doctor: repair",
        &["Repair"],
        false,
        move |app, job| {
            job.step("Repair");
            apply_fix(app, job, &action)?;
            job.step_done("Repair", true, action.clone());
            Ok(json!({"action": action}))
        },
    )
}
