//! Locating and installing the host tools Studio drives (picotool, PlatformIO, ADB).
//!
//! Studio prefers its own app-managed copies (`<local app data>/tools`), then the ones
//! PlatformIO and the Android SDK install, then PATH. Installs go into the app-managed folder.

use crate::jobs::JobHandle;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const PICOTOOL_URL: &str =
    "https://github.com/raspberrypi/pico-sdk-tools/releases/download/v2.3.1-0/picotool-2.3.1-x64-win.zip";
const PICOTOOL_ZIP_SHA256: &str =
    "68730be0813f8f35be2cca147cf7f1572662d5dcf0f5ba468e02a6dd9e85db2b";
const PLATFORMIO_INSTALLER_URL: &str =
    "https://raw.githubusercontent.com/platformio/platformio-core-installer/master/get-platformio.py";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub name: String,
    pub path: Option<String>,
    /// app | platformio | sdk | path
    pub source: Option<String>,
    pub installable: bool,
    pub detail: String,
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

pub fn tools_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Could not locate the Studio tools folder: {error}"))?
        .join("tools");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    Ok(dir)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

pub fn on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(exe(name)))
        .find(|candidate| candidate.is_file())
}

pub fn locate_picotool(app: &AppHandle) -> Option<(PathBuf, &'static str)> {
    if let Ok(dir) = tools_dir(app) {
        let own = dir.join("picotool").join(exe("picotool"));
        if own.is_file() {
            return Some((own, "app"));
        }
    }
    if let Some(home) = home() {
        let pio = home
            .join(".platformio")
            .join("packages")
            .join("tool-rp2040tools")
            .join(exe("picotool"));
        if pio.is_file() {
            return Some((pio, "platformio"));
        }
    }
    on_path("picotool").map(|path| (path, "path"))
}

/// Environment for running an app-installed PlatformIO (its core lives in Studio's folder).
pub fn pio_core_dir(app: &AppHandle, source: &str) -> Option<PathBuf> {
    (source == "app")
        .then(|| tools_dir(app).ok().map(|d| d.join("platformio")))
        .flatten()
}

pub fn locate_pio(app: &AppHandle) -> Option<(PathBuf, &'static str)> {
    let scripts = if cfg!(windows) { "Scripts" } else { "bin" };
    if let Ok(dir) = tools_dir(app) {
        let own = dir
            .join("platformio")
            .join("penv")
            .join(scripts)
            .join(exe("pio"));
        if own.is_file() {
            return Some((own, "app"));
        }
    }
    if let Some(home) = home() {
        let pio = home
            .join(".platformio")
            .join("penv")
            .join(scripts)
            .join(exe("pio"));
        if pio.is_file() {
            return Some((pio, "platformio"));
        }
    }
    on_path("pio")
        .or_else(|| on_path("platformio"))
        .map(|path| (path, "path"))
}

pub fn locate_adb() -> Option<(PathBuf, &'static str)> {
    let mut roots = Vec::new();
    for variable in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(root) = std::env::var_os(variable) {
            roots.push(PathBuf::from(root));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Android").join("Sdk"));
    }
    roots
        .into_iter()
        .map(|root| root.join("platform-tools").join(exe("adb")))
        .find(|candidate| candidate.is_file())
        .map(|path| (path, "sdk"))
        .or_else(|| on_path("adb").map(|path| (path, "path")))
}

fn locate_python() -> Option<PathBuf> {
    on_path("python")
        .or_else(|| on_path("python3"))
        .or_else(|| on_path("py"))
}

pub fn tool_overview(app: &AppHandle) -> Vec<ToolInfo> {
    let picotool = locate_picotool(app);
    let pio = locate_pio(app);
    let adb = locate_adb();
    vec![
        ToolInfo {
            name: "picotool".into(),
            path: picotool.as_ref().map(|(p, _)| p.display().to_string()),
            source: picotool.as_ref().map(|(_, s)| (*s).to_owned()),
            installable: true,
            detail: "Backs up, flashes and verifies the RP2040 in its ROM bootloader.".into(),
        },
        ToolInfo {
            name: "PlatformIO".into(),
            path: pio.as_ref().map(|(p, _)| p.display().to_string()),
            source: pio.as_ref().map(|(_, s)| (*s).to_owned()),
            installable: locate_python().is_some(),
            detail: "Builds firmware from source (optional; Studio bundles a firmware build)."
                .into(),
        },
        ToolInfo {
            name: "ADB".into(),
            path: adb.as_ref().map(|(p, _)| p.display().to_string()),
            source: adb.as_ref().map(|(_, s)| (*s).to_owned()),
            installable: false,
            detail: "Talks to Android phones, tablets and e-readers (install the Android platform-tools if missing).".into(),
        },
    ]
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloads `url` with progress into memory (bounded), checking the SHA-256 when given.
pub fn download(
    job: &JobHandle,
    url: &str,
    expected_sha256: Option<&str>,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    job.log(format!("Downloading {url}"));
    let url = url.to_owned();
    let bytes = tauri::async_runtime::block_on(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|e| e.to_string())?;
        let mut response = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Download failed: {e}"))?;
        if !response.status().is_success() {
            return Err(format!("Download failed: HTTP {}", response.status()));
        }
        let total = response.content_length();
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("Download failed: {e}"))?
        {
            data.extend_from_slice(&chunk);
            if data.len() > max_bytes {
                return Err("The download is larger than expected; stopped.".to_owned());
            }
            if let Some(total) = total.filter(|t| *t > 0) {
                job.set_percent(Some(data.len() as f32 * 100.0 / total as f32));
            }
            if job.is_cancelled() {
                return Err("Cancelled.".to_owned());
            }
        }
        Ok(data)
    })?;
    job.set_percent(None);
    if let Some(expected) = expected_sha256 {
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(format!(
                "The download's SHA-256 ({actual}) does not match the pinned value; refusing to use it."
            ));
        }
        job.log(format!("SHA-256 verified ({expected})."));
    }
    Ok(bytes)
}

/// Makes picotool available in Studio's tools folder: copied from PlatformIO when present,
/// otherwise downloaded from the Raspberry Pi release (pinned SHA-256).
pub fn install_picotool(app: &AppHandle, job: &JobHandle) -> Result<PathBuf, String> {
    let target_dir = tools_dir(app)?.join("picotool");
    std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
    let target = target_dir.join(exe("picotool"));
    if let Some(home) = home() {
        let pio = home
            .join(".platformio")
            .join("packages")
            .join("tool-rp2040tools")
            .join(exe("picotool"));
        if pio.is_file() {
            std::fs::copy(&pio, &target)
                .map_err(|e| format!("Could not copy picotool into Studio's tools folder: {e}"))?;
            job.log(format!(
                "Copied picotool from {} to {}",
                pio.display(),
                target.display()
            ));
            return Ok(target);
        }
    }
    if !cfg!(windows) {
        return Err("Automatic picotool download is only set up for Windows; install picotool and put it on PATH.".into());
    }
    let zip_bytes = download(
        job,
        PICOTOOL_URL,
        Some(PICOTOOL_ZIP_SHA256),
        32 * 1024 * 1024,
    )?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|e| format!("The picotool archive is invalid: {e}"))?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let Some(file_name) = name.file_name().map(|n| n.to_owned()) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let out = target_dir.join(file_name);
        let mut file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
    }
    if !target.is_file() {
        return Err("The picotool archive did not contain picotool.exe.".into());
    }
    job.log(format!("Installed picotool into {}", target.display()));
    Ok(target)
}

pub fn ensure_picotool(app: &AppHandle, job: &JobHandle) -> Result<PathBuf, String> {
    if let Some((path, source)) = locate_picotool(app) {
        job.log(format!("Using picotool from {source}: {}", path.display()));
        return Ok(path);
    }
    job.log("picotool is not installed; installing it into Studio's tools folder.");
    install_picotool(app, job)
}

/// Installs PlatformIO Core into Studio's tools folder with the official installer script.
pub fn install_platformio(app: &AppHandle, job: &JobHandle) -> Result<PathBuf, String> {
    let python = locate_python().ok_or_else(|| {
        "PlatformIO needs Python 3, which was not found. Flashing still works with the bundled firmware."
            .to_owned()
    })?;
    let core_dir = tools_dir(app)?.join("platformio");
    std::fs::create_dir_all(&core_dir).map_err(|e| e.to_string())?;
    let script = download(job, PLATFORMIO_INSTALLER_URL, None, 4 * 1024 * 1024)?;
    let script_path = core_dir.join("get-platformio.py");
    std::fs::write(&script_path, script).map_err(|e| e.to_string())?;
    crate::board::run_streaming_env(
        job,
        &python,
        &[script_path.to_string_lossy().as_ref()],
        &[("PLATFORMIO_CORE_DIR", core_dir.as_os_str())],
        None,
        Duration::from_secs(1800),
    )?;
    locate_pio(app)
        .map(|(path, _)| path)
        .ok_or_else(|| "PlatformIO installed, but pio was not found afterwards.".to_owned())
}

#[tauri::command]
pub fn tools_overview(app: AppHandle) -> Vec<ToolInfo> {
    tool_overview(&app)
}

#[tauri::command]
pub fn tools_install(app: AppHandle, name: String) -> Result<u64, String> {
    match name.as_str() {
        "picotool" => crate::jobs::start(
            &app,
            "tools",
            "Install picotool",
            &["Install picotool"],
            false,
            |app, job| {
                job.step("Install picotool");
                let path = install_picotool(app, job)?;
                job.step_done("Install picotool", true, path.display().to_string());
                Ok(serde_json::json!({"path": path.display().to_string()}))
            },
        ),
        "PlatformIO" => crate::jobs::start(
            &app,
            "tools",
            "Install PlatformIO",
            &["Install PlatformIO"],
            false,
            |app, job| {
                job.step("Install PlatformIO");
                let path = install_platformio(app, job)?;
                job.step_done("Install PlatformIO", true, path.display().to_string());
                Ok(serde_json::json!({"path": path.display().to_string()}))
            },
        ),
        _ => Err("Studio cannot install that tool automatically.".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
