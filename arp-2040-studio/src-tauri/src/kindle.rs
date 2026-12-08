//! Kindle (Fire tablet) support for the USB-host (OTG) test, all over ADB: readiness checks,
//! building and installing the Wearables app (`wearables-android/`, package `com.luci.wearables`),
//! wireless ADB so the Kindle's only USB port is free for the OTG adapter, and collecting the
//! post-test report. Ported from `tools/kindle-otg-check.ps1`; nothing on the tablet is changed
//! except by an explicit install. MobileAgents is not the wearable host (ADR 0003).

use crate::board::{quiet_command, run_streaming, run_streaming_env};
use crate::jobs;
use crate::tools::locate_adb;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

pub const WEARABLES_PACKAGE: &str = "com.luci.wearables";
pub const WEARABLES_ACTIVITY: &str = "com.luci.wearables/.MainActivity";

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub wireless: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ApkCandidate {
    pub path: String,
    pub size: u64,
    pub modified_ms: u64,
    pub label: String,
}

fn adb() -> Result<PathBuf, String> {
    locate_adb().map(|(path, _)| path).ok_or_else(|| {
        "adb (Android platform-tools) was not found. Use Doctor to locate or install it.".to_owned()
    })
}

fn adb_output(adb: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = quiet_command(adb)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run adb: {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                return Err(format!("adb {} did not answer in time.", args.join(" ")));
            }
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(text.trim().to_owned())
    }
}

fn shell(adb: &Path, serial: &str, args: &[&str]) -> String {
    let mut full = vec!["-s", serial, "shell"];
    full.extend_from_slice(args);
    adb_output(adb, &full, Duration::from_secs(20))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub fn parse_devices(output: &str) -> Vec<AdbDevice> {
    output
        .lines()
        .skip_while(|line| !line.starts_with("List of devices"))
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let serial = parts.next()?.to_owned();
            let state = parts.next()?.to_owned();
            let model = parts
                .find_map(|p| p.strip_prefix("model:"))
                .map(str::to_owned);
            Some(AdbDevice {
                wireless: serial.contains(':'),
                serial,
                state,
                model,
            })
        })
        .collect()
}

pub fn parse_wlan_ip(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("inet ")?;
        let ip = rest.split(['/', ' ']).next()?;
        (ip.split('.').count() == 4 && !ip.starts_with("127.")).then(|| ip.to_owned())
    })
}

fn port_mode_lines(dumpsys: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    for line in dumpsys.lines() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if [
            "supported_modes",
            "current_mode",
            "host_connected",
            "data_role",
        ]
        .iter()
        .any(|k| lower.contains(k))
            && !seen.iter().any(|s| s == line)
        {
            seen.push(line.to_owned());
        }
    }
    seen.join("; ")
}

fn device_report(adb: &Path, serial: &str) -> Value {
    let model = shell(adb, serial, &["getprop", "ro.product.model"]);
    let api = shell(adb, serial, &["getprop", "ro.build.version.sdk"]);
    let release = shell(adb, serial, &["getprop", "ro.build.version.release"]);
    let usb_host = shell(
        adb,
        serial,
        &["pm", "has-feature", "android.hardware.usb.host"],
    );
    let packages = shell(adb, serial, &["pm", "list", "packages", WEARABLES_PACKAGE]);
    let installed = packages
        .lines()
        .any(|l| l.trim() == format!("package:{WEARABLES_PACKAGE}"));
    let version = if installed {
        shell(adb, serial, &["dumpsys", "package", WEARABLES_PACKAGE])
            .lines()
            .find_map(|l| l.trim().strip_prefix("versionName=").map(str::to_owned))
    } else {
        None
    };
    let usb = shell(adb, serial, &["dumpsys", "usb"]);
    let ip = parse_wlan_ip(&shell(
        adb,
        serial,
        &["ip", "-f", "inet", "addr", "show", "wlan0"],
    ));
    json!({
        "serial": serial,
        "model": model,
        "api": api,
        "androidRelease": release,
        "usbHost": usb_host == "true",
        "usbHostRaw": usb_host,
        "wearables": if installed { "installed" } else { "not installed" },
        "wearablesVersion": version,
        "portModes": port_mode_lines(&usb),
        "wifiIp": ip,
        "ready": usb_host == "true" && installed,
    })
}

#[tauri::command]
pub async fn kindle_status() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let adb = adb()?;
        let devices = parse_devices(&adb_output(
            &adb,
            &["devices", "-l"],
            Duration::from_secs(15),
        )?);
        let online: Vec<&AdbDevice> = devices.iter().filter(|d| d.state == "device").collect();
        let reports: Vec<Value> = online
            .iter()
            .map(|d| device_report(&adb, &d.serial))
            .collect();
        Ok(json!({"adb": adb.display().to_string(), "devices": devices, "reports": reports}))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn modified_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Candidate Wearables project folders (the Gradle root that holds `gradlew.bat`): the configured
/// one, the `wearables-android` folder next to Studio in this repository, then
/// `<drive>:\Projects\WearableAI\wearables-android`.
pub fn wearables_roots(hint: Option<&str>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let push = |candidate: PathBuf, roots: &mut Vec<PathBuf>| {
        if candidate.join("settings.gradle.kts").is_file() && !roots.contains(&candidate) {
            roots.push(candidate);
        }
    };
    if let Some(hint) = hint.map(str::trim).filter(|h| !h.is_empty()) {
        let hinted = PathBuf::from(hint);
        push(hinted.join("wearables-android"), &mut roots);
        push(hinted, &mut roots);
    }
    for start in [std::env::current_exe().ok(), std::env::current_dir().ok()]
        .into_iter()
        .flatten()
    {
        for ancestor in start.ancestors().take(8) {
            push(ancestor.join("wearables-android"), &mut roots);
        }
    }
    if cfg!(windows) {
        for letter in b'C'..=b'Z' {
            push(
                PathBuf::from(format!(
                    "{}:\\Projects\\WearableAI\\wearables-android",
                    letter as char
                )),
                &mut roots,
            );
        }
    }
    roots
}

fn collect_apks(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                collect_apks(&path, depth - 1, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("apk"))
        {
            out.push(path);
        }
    }
}

/// Installable app APKs (debug builds of the app module; test and unsigned APKs are skipped).
pub fn installable(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    name.ends_with(".apk")
        && name.starts_with("app-")
        && !name.contains("androidtest")
        && !name.contains("unsigned")
}

#[tauri::command]
pub fn kindle_find_apks(project_path: Option<String>) -> Vec<ApkCandidate> {
    let mut found = Vec::new();
    for root in wearables_roots(project_path.as_deref()) {
        collect_apks(
            &root.join("app").join("build").join("outputs").join("apk"),
            3,
            &mut found,
        );
    }
    found.retain(|p| installable(p));
    found.sort();
    found.dedup();
    let mut list: Vec<ApkCandidate> = found
        .into_iter()
        .map(|path| {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let label = path
                .components()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            ApkCandidate {
                modified_ms: modified_ms(&path),
                path: path.display().to_string(),
                size,
                label,
            }
        })
        .collect();
    list.sort_by_key(|e| std::cmp::Reverse(e.modified_ms));
    list
}

fn check_serial(serial: &str) -> Result<(), String> {
    if serial.is_empty()
        || serial.len() > 64
        || !serial
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".:-_".contains(c))
    {
        return Err("Choose a connected Android device.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn kindle_install(app: AppHandle, serial: String, apk_path: String) -> Result<u64, String> {
    check_serial(&serial)?;
    let apk = PathBuf::from(&apk_path);
    if !apk.is_file() || !installable(&apk) {
        return Err("Choose a Wearables debug APK from the list.".into());
    }
    jobs::start(
        &app,
        "kindle-install",
        "Install and open Wearables on the Kindle",
        &[
            "Check the tablet",
            "Install the APK",
            "Verify",
            "Open Wearables",
        ],
        false,
        move |_app, job| {
            let adb = adb()?;
            job.step("Check the tablet");
            let report = device_report(&adb, &serial);
            job.step_done(
                "Check the tablet",
                true,
                format!(
                    "{} (API {})",
                    report["model"].as_str().unwrap_or("?"),
                    report["api"].as_str().unwrap_or("?")
                ),
            );
            job.step("Install the APK");
            let size_mb = std::fs::metadata(&apk)
                .map(|m| m.len() / 1_048_576)
                .unwrap_or(0);
            job.log(format!(
                "Installing {} ({size_mb} MB). Large debug builds take a few minutes.",
                apk.display()
            ));
            let path = apk.display().to_string();
            let output = run_streaming(
                job,
                &adb,
                &["-s", &serial, "install", "-r", &path],
                Duration::from_secs(900),
            )?;
            if !output.contains("Success") {
                job.step_done("Install the APK", false, "adb did not report Success");
                return Err(format!(
                    "The install did not succeed: {}",
                    output.lines().last().unwrap_or("").trim()
                ));
            }
            job.step_done("Install the APK", true, "");
            job.step("Verify");
            let after = device_report(&adb, &serial);
            let ok = after["wearables"] == "installed";
            job.step_done(
                "Verify",
                ok,
                after["wearablesVersion"].as_str().unwrap_or("").to_owned(),
            );
            if !ok {
                return Err("The package is not listed after the install.".into());
            }
            job.step("Open Wearables");
            let started = adb_output(
                &adb,
                &[
                    "-s",
                    &serial,
                    "shell",
                    "am",
                    "start",
                    "-W",
                    "-n",
                    WEARABLES_ACTIVITY,
                ],
                Duration::from_secs(30),
            )
            .unwrap_or_default();
            job.log(started.trim());
            std::thread::sleep(Duration::from_secs(2));
            let pid = shell(&adb, &serial, &["pidof", WEARABLES_PACKAGE]);
            let running = !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit() || c == ' ');
            job.step_done(
                "Open Wearables",
                running,
                if running {
                    format!("running (pid {pid})")
                } else {
                    "not running".to_owned()
                },
            );
            if !running {
                return Err("Wearables did not stay open after launch. Collect the report to see the tablet's log.".into());
            }
            Ok(after)
        },
    )
}

/// Builds the Wearables debug APK with the project's Gradle wrapper (`assembleDebug`), so the
/// Install card always has a fresh build without a terminal.
#[tauri::command]
pub fn kindle_build_wearables(app: AppHandle, project_path: Option<String>) -> Result<u64, String> {
    let root = wearables_roots(project_path.as_deref())
        .into_iter()
        .next()
        .ok_or("The Wearables project (wearables-android) was not found. Set the WearableAI folder in Settings.")?;
    let wrapper = root.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    });
    if !wrapper.is_file() {
        return Err(format!("{} has no Gradle wrapper.", root.display()));
    }
    jobs::start(
        &app,
        "kindle-build",
        "Build the Wearables app",
        &["Build the debug APK", "Find the APK"],
        false,
        move |_app, job| {
            job.step("Build the debug APK");
            job.log(format!("Project: {}. The first build downloads Gradle dependencies and can take several minutes.", root.display()));
            // A stray quote in a PATH entry breaks the JVM's command line on Windows; pass a cleaned copy.
            let path =
                std::env::var_os("PATH")
                    .map(|value| {
                        std::env::join_paths(std::env::split_paths(&value).map(|p| {
                            PathBuf::from(p.to_string_lossy().trim_matches('"').to_owned())
                        }))
                        .unwrap_or(value)
                    })
                    .unwrap_or_default();
            let output = run_streaming_env(
                job,
                &wrapper,
                &[":app:assembleDebug", "--console=plain", "--no-daemon"],
                &[("PATH", path.as_os_str())],
                Some(&root),
                Duration::from_secs(1800),
            )?;
            let ok = output.contains("BUILD SUCCESSFUL");
            job.step_done(
                "Build the debug APK",
                ok,
                if ok {
                    "BUILD SUCCESSFUL"
                } else {
                    "Gradle reported a failure"
                },
            );
            if !ok {
                return Err("The Wearables build failed. See the log above.".into());
            }
            job.step("Find the APK");
            let apk = root
                .join("app")
                .join("build")
                .join("outputs")
                .join("apk")
                .join("debug")
                .join("app-debug.apk");
            let found = apk.is_file();
            job.step_done("Find the APK", found, apk.display().to_string());
            if !found {
                return Err("The build finished but app-debug.apk is missing.".into());
            }
            Ok(json!({"apk": apk.display().to_string()}))
        },
    )
}

#[tauri::command]
pub fn kindle_wireless_adb(app: AppHandle, serial: String) -> Result<u64, String> {
    check_serial(&serial)?;
    jobs::start(
        &app,
        "kindle-wireless",
        "Switch the Kindle to wireless ADB",
        &[
            "Find the tablet's Wi-Fi address",
            "Enable ADB over Wi-Fi",
            "Connect",
        ],
        false,
        move |_app, job| {
            let adb = adb()?;
            job.step("Find the tablet's Wi-Fi address");
            let ip = parse_wlan_ip(&shell(
                &adb,
                &serial,
                &["ip", "-f", "inet", "addr", "show", "wlan0"],
            ))
            .ok_or(
                "The tablet has no Wi-Fi address. Connect it to the same Wi-Fi network as this PC.",
            )?;
            job.step_done("Find the tablet's Wi-Fi address", true, ip.clone());
            job.step("Enable ADB over Wi-Fi");
            let out = adb_output(
                &adb,
                &["-s", &serial, "tcpip", "5555"],
                Duration::from_secs(20),
            )?;
            job.log(out.trim());
            std::thread::sleep(Duration::from_secs(3));
            job.step_done("Enable ADB over Wi-Fi", true, "port 5555");
            job.step("Connect");
            let target = format!("{ip}:5555");
            let mut connected = false;
            for _ in 0..10 {
                let out = adb_output(&adb, &["connect", &target], Duration::from_secs(15))
                    .unwrap_or_default();
                job.log(out.trim());
                if out.contains("connected to") {
                    connected = true;
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            job.step_done("Connect", connected, target.clone());
            if !connected {
                return Err(format!("Could not connect to {target}."));
            }
            Ok(json!({"serial": target}))
        },
    )
}

#[tauri::command]
pub fn kindle_collect_report(app: AppHandle, serial: String) -> Result<u64, String> {
    check_serial(&serial)?;
    jobs::start(
        &app,
        "kindle-report",
        "Collect the Kindle OTG report",
        &[
            "Read the tablet's USB state",
            "Read Wearables logs",
            "Save the report",
        ],
        false,
        move |app, job| {
            let adb = adb()?;
            job.step("Read the tablet's USB state");
            let mut report = device_report(&adb, &serial);
            let usb = shell(&adb, &serial, &["dumpsys", "usb"]);
            let lower = usb.to_ascii_lowercase();
            let arduino = lower.contains("vid=0x2341")
                || lower.contains("2341:005e")
                || lower.contains("arduino")
                || lower.contains("vendorid=9025");
            let device_lines: Vec<String> = usb
                .lines()
                .filter(|l| {
                    let l = l.to_ascii_lowercase();
                    l.contains("2341") || l.contains("arduino") || l.contains("usbdevice[")
                })
                .take(20)
                .map(|l| l.trim().to_owned())
                .collect();
            report["arduinoSeen"] = json!(arduino);
            report["usbDeviceLines"] = json!(device_lines);
            job.step_done(
                "Read the tablet's USB state",
                true,
                if arduino {
                    "Arduino seen"
                } else {
                    "no Arduino in the USB history"
                },
            );
            job.step("Read Wearables logs");
            let log = adb_output(
                &adb,
                &["-s", &serial, "logcat", "-d", "-t", "2000"],
                Duration::from_secs(30),
            )
            .unwrap_or_default();
            let lines: Vec<String> = log
                .lines()
                .filter(|l| {
                    let l = l.to_ascii_lowercase();
                    ["luci.wearables", "wearables", "usbmanager", "usb_device"]
                        .iter()
                        .any(|k| l.contains(k))
                })
                .map(|l| l.trim_end().to_owned())
                .collect();
            let tail: Vec<String> = lines
                .iter()
                .skip(lines.len().saturating_sub(60))
                .cloned()
                .collect();
            job.step_done(
                "Read Wearables logs",
                true,
                format!("{} matching lines", tail.len()),
            );
            report["wearablesLog"] = json!(tail);
            job.step("Save the report");
            let dir = app
                .path()
                .app_data_dir()
                .map_err(|e| e.to_string())?
                .join("kindle-reports");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let file = dir.join(format!("kindle-otg-{}.json", jobs::now_ms()));
            std::fs::write(
                &file,
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            job.step_done("Save the report", true, file.display().to_string());
            report["reportFile"] = json!(file.display().to_string());
            Ok(report)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices() {
        let out = "* daemon started\nList of devices attached\nG8S1KT06151202JN       device product:trona model:KFTRWI device:trona transport_id:4\n192.168.1.20:5555 offline\n\n";
        let devices = parse_devices(out);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].model.as_deref(), Some("KFTRWI"));
        assert!(!devices[0].wireless);
        assert!(devices[1].wireless);
        assert_eq!(devices[1].state, "offline");
    }

    #[test]
    fn parses_wifi_address() {
        let out = "3: wlan0: <BROADCAST,UP> mtu 1500\n    inet 192.168.1.42/24 brd 192.168.1.255 scope global wlan0\n";
        assert_eq!(parse_wlan_ip(out).as_deref(), Some("192.168.1.42"));
        assert_eq!(parse_wlan_ip("Device \"wlan0\" does not exist."), None);
    }

    #[test]
    fn only_app_debug_apks_are_installable() {
        assert!(installable(Path::new("x/app-debug.apk")));
        assert!(!installable(Path::new("x/app-debug-androidTest.apk")));
        assert!(!installable(Path::new("x/app-release-unsigned.apk")));
        assert!(!installable(Path::new("x/memory-debug-androidTest.apk")));
    }

    #[test]
    fn finds_the_wearables_project_from_a_hint() {
        let dir = std::env::temp_dir().join(format!("wearables-root-test-{}", std::process::id()));
        let project = dir.join("wearables-android");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("settings.gradle.kts"),
            "rootProject.name = \"Wearables\"\n",
        )
        .unwrap();
        let roots = wearables_roots(Some(dir.to_str().unwrap()));
        assert_eq!(roots.first(), Some(&project));
        let direct = wearables_roots(Some(project.to_str().unwrap()));
        assert_eq!(direct.first(), Some(&project));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
