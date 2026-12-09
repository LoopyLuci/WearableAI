//! Firmware panel backend: images (bundled, built, backups, imported), board detection, and the
//! backup / flash / restore jobs. Flashing always takes a fresh backup first and restores it
//! automatically if the board does not come back with a working firmware.

use crate::board::{self, BoardLink};
use crate::jobs::{self, JobHandle};
use crate::serial::SerialConnection;
use crate::tools;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};

const BUNDLED_BIN: &[u8] = include_bytes!("../firmware/arp2040-firmware.bin");
const BUNDLED_MANIFEST: &str = include_str!("../firmware/manifest.json");

pub const FLASH_BASE: u32 = 0x1000_0000;
/// The firmware keeps its settings record (pairing confirmation mode) in the last 4 KB sector.
pub const SETTINGS_SECTOR: u32 = 0x10FF_F000;
const SETTINGS_SECTOR_SIZE: usize = 4096;
const MAX_PROGRAM_IMAGE: usize = 4 * 1024 * 1024;
const CONFIRMATION_TTL: Duration = Duration::from_secs(120);

const S_CHECK: &str = "Check the firmware image";
const S_TOOLS: &str = "Prepare picotool";
const S_PORT: &str = "Take over the USB port";
const S_IDENTIFY: &str = "Identify the running firmware";
const S_BOOTLOADER: &str = "Enter the bootloader";
const S_BACKUP: &str = "Back up the current firmware";
const S_SETTINGS: &str = "Clear device settings";
const S_WRITE: &str = "Write and verify";
const S_WAIT: &str = "Wait for the board to restart";
const S_RESTORE: &str = "Automatic restore";
const S_REBOOT: &str = "Return to the application";

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BundledManifest {
    pub version: String,
    pub sha256: String,
    pub size: u64,
    pub source_commit: String,
    pub board: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImageMeta {
    pub version: Option<String>,
    pub sha256: String,
    pub size: u64,
    pub created_at_ms: u64,
    pub note: Option<String>,
    /// program | full (backups only)
    pub backup_kind: Option<String>,
    pub source_port: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FirmwareImage {
    pub id: String,
    /// bundled | build | backup | imported
    pub kind: String,
    pub label: String,
    pub path: String,
    #[serde(flatten)]
    pub meta: ImageMeta,
}

/// The bundled firmware image bytes with their manifest (sha256, size, version).
pub fn bundled_image() -> (&'static [u8], BundledManifest) {
    (BUNDLED_BIN, bundled_manifest())
}

pub fn bundled_manifest() -> BundledManifest {
    serde_json::from_str(BUNDLED_MANIFEST).expect("valid bundled firmware manifest")
}

/// RP2040 boot2: the first 256 bytes end with a CRC-32 (MPEG-2) of the first 252. Any image
/// meant to be written at the start of flash must carry a valid one or the chip will not boot.
pub fn boot2_valid(image: &[u8]) -> bool {
    if image.len() < 256 {
        return false;
    }
    let mut crc: u32 = 0xFFFF_FFFF;
    for byte in &image[..252] {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc == u32::from_le_bytes([image[252], image[253], image[254], image[255]])
}

pub fn check_image(bytes: &[u8], allow_full: bool) -> Result<(), String> {
    if !boot2_valid(bytes) {
        return Err("This file is not an RP2040 flash image (its boot block checksum is wrong). Use a .bin built for the Nano RP2040 Connect or a Studio backup.".into());
    }
    let limit = if allow_full {
        16 * 1024 * 1024
    } else {
        MAX_PROGRAM_IMAGE
    };
    if bytes.len() > limit {
        return Err(format!(
            "The image is {} bytes, larger than this board's limit.",
            bytes.len()
        ));
    }
    Ok(())
}

fn data_dir(app: &AppHandle, sub: &str) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not locate the Studio data folder: {e}"))?
        .join("firmware")
        .join(sub);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn sidecar(path: &Path) -> PathBuf {
    path.with_extension("json")
}

fn read_meta(path: &Path) -> Option<ImageMeta> {
    serde_json::from_str(&std::fs::read_to_string(sidecar(path)).ok()?).ok()
}

fn write_meta(path: &Path, meta: &ImageMeta) -> Result<(), String> {
    let text = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    std::fs::write(sidecar(path), text).map_err(|e| format!("Could not save image details: {e}"))
}

/// Finds `arp-2040/firmware` next to the running Studio (a repo checkout) or at `hint`.
pub fn locate_firmware_project(hint: Option<&str>) -> Option<PathBuf> {
    if let Some(hint) = hint.map(str::trim).filter(|h| !h.is_empty()) {
        let path = PathBuf::from(hint);
        if path.join("platformio.ini").is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .map(|dir| dir.join("arp-2040").join("firmware"))
        .find(|candidate| candidate.join("platformio.ini").is_file())
}

pub fn source_version(project: &Path) -> Option<String> {
    let text = std::fs::read_to_string(
        project
            .join("src")
            .join("transport")
            .join("CommandProtocol.cpp"),
    )
    .ok()?;
    // The default lives in `#define ARP_FIRMWARE_VERSION "x.y.z"` (overridable per build); older sources held it in
    // `FIRMWARE_VERSION[] = "x.y.z"` directly.
    ["#define ARP_FIRMWARE_VERSION \"", "FIRMWARE_VERSION[] = \""]
        .iter()
        .find_map(|marker| {
            let start = text.find(marker)? + marker.len();
            let end = text[start..].find('"')? + start;
            Some(text[start..end].to_owned())
        })
}

fn bundled_path(app: &AppHandle) -> Result<PathBuf, String> {
    let manifest = bundled_manifest();
    let path = data_dir(app, "images")?.join(format!("bundled-{}.bin", manifest.version));
    let current = std::fs::read(&path).ok();
    if current.as_deref() != Some(BUNDLED_BIN) {
        std::fs::write(&path, BUNDLED_BIN)
            .map_err(|e| format!("Could not unpack the bundled firmware: {e}"))?;
    }
    Ok(path)
}

pub fn list_images(
    app: &AppHandle,
    project_hint: Option<&str>,
) -> Result<Vec<FirmwareImage>, String> {
    let mut images = Vec::new();
    let manifest = bundled_manifest();
    let bundled = bundled_path(app)?;
    images.push(FirmwareImage {
        id: "bundled".into(),
        kind: "bundled".into(),
        label: format!("Bundled firmware {}", manifest.version),
        path: bundled.display().to_string(),
        meta: ImageMeta {
            version: Some(manifest.version.clone()),
            sha256: manifest.sha256.clone(),
            size: manifest.size,
            created_at_ms: 0,
            note: Some(format!("Built from commit {}", manifest.source_commit)),
            ..ImageMeta::default()
        },
    });
    if let Some(project) = locate_firmware_project(project_hint) {
        let bin = project
            .join(".pio")
            .join("build")
            .join("nanorp2040connect")
            .join("firmware.bin");
        if let Ok(bytes) = std::fs::read(&bin) {
            let modified = std::fs::metadata(&bin)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            images.push(FirmwareImage {
                id: "build".into(),
                kind: "build".into(),
                label: format!(
                    "Local build {}",
                    source_version(&project).unwrap_or_else(|| "(version unknown)".into())
                ),
                path: bin.display().to_string(),
                meta: ImageMeta {
                    version: source_version(&project),
                    sha256: tools::sha256_hex(&bytes),
                    size: bytes.len() as u64,
                    created_at_ms: modified,
                    note: Some(format!("From {}", project.display())),
                    ..ImageMeta::default()
                },
            });
        }
    }
    for (kind, sub) in [("backup", "backups"), ("imported", "images")] {
        let dir = data_dir(app, sub)?;
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        entries.sort();
        entries.reverse();
        for path in entries {
            if path.extension().and_then(|e| e.to_str()) != Some("bin") {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if kind == "imported" && name.starts_with("bundled-") {
                continue;
            }
            let Some(meta) = read_meta(&path) else {
                continue;
            };
            let label = match kind {
                "backup" => format!(
                    "Backup of {} ({})",
                    meta.version
                        .clone()
                        .unwrap_or_else(|| "unknown firmware".into()),
                    meta.backup_kind.clone().unwrap_or_else(|| "program".into())
                ),
                _ => format!("Imported {name}"),
            };
            images.push(FirmwareImage {
                id: format!("{kind}:{name}"),
                kind: kind.into(),
                label,
                path: path.display().to_string(),
                meta,
            });
        }
    }
    Ok(images)
}

fn find_image(
    app: &AppHandle,
    id: &str,
    project_hint: Option<&str>,
) -> Result<FirmwareImage, String> {
    list_images(app, project_hint)?
        .into_iter()
        .find(|image| image.id == id)
        .ok_or_else(|| "That firmware image is no longer available. Refresh the list.".to_owned())
}

// ---------------------------------------------------------------------------------------------
// picotool helpers

fn bootloader_present(picotool: &Path) -> bool {
    board::quiet_command(picotool)
        .arg("info")
        .output()
        .map(|out| {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            out.status.success() && !text.contains("No accessible") && !text.contains("not found")
        })
        .unwrap_or(false)
}

fn wait_for_bootloader(picotool: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if bootloader_present(picotool) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// Ensures the board sits in the ROM bootloader. Returns the identity of the firmware that was
/// running (when it was running).
fn enter_bootloader(job: &JobHandle, picotool: &Path) -> Result<Option<Value>, String> {
    job.step(S_IDENTIFY);
    let identity = if let Some(port) = board::find_runtime_port() {
        match board::probe(&port) {
            Ok(info) => {
                job.step_done(
                    S_IDENTIFY,
                    true,
                    format!(
                        "{} on {port}",
                        info.get("firmware")
                            .and_then(Value::as_str)
                            .unwrap_or("firmware without version report")
                    ),
                );
                Some(info)
            }
            Err(error) => {
                job.step_done(
                    S_IDENTIFY,
                    true,
                    format!("Board on {port}; could not read its version ({error})"),
                );
                Some(json!({"port": port}))
            }
        }
    } else if bootloader_present(picotool) {
        job.step_done(S_IDENTIFY, true, "The board is already in its bootloader.");
        None
    } else {
        job.step_done(S_IDENTIFY, false, "No board found");
        return Err("No Nano RP2040 Connect was found on USB. Plug the board in (data cable) and try again.".into());
    };
    job.step(S_BOOTLOADER);
    if !bootloader_present(picotool) {
        let port = identity
            .as_ref()
            .and_then(|i| i.get("port"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(board::find_runtime_port)
            .ok_or("The board disappeared before it could enter its bootloader.")?;
        board::touch_1200(&port)?;
        if !wait_for_bootloader(picotool, Duration::from_secs(20)) {
            job.step_done(S_BOOTLOADER, false, "The bootloader did not appear");
            return Err("The board did not enter its bootloader after the 1200-baud request. Unplug and replug it, then retry.".into());
        }
    }
    job.step_done(
        S_BOOTLOADER,
        true,
        "RP2040 ROM bootloader (PICOBOOT) is ready",
    );
    Ok(identity)
}

fn save_backup(
    app: &AppHandle,
    job: &JobHandle,
    picotool: &Path,
    identity: Option<&Value>,
    full: bool,
    note: &str,
) -> Result<FirmwareImage, String> {
    job.step(S_BACKUP);
    let version = identity
        .and_then(|i| i.get("firmware"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let kind = if full { "full" } else { "program" };
    let stamp = jobs::now_ms();
    let safe_version: String = version
        .clone()
        .unwrap_or_else(|| "unknown".into())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = data_dir(app, "backups")?.join(format!("backup-{stamp}-{safe_version}-{kind}.bin"));
    let path_text = path.display().to_string();
    let result = if full {
        board::run_streaming(
            job,
            picotool,
            &["save", "-a", &path_text, "-t", "bin"],
            Duration::from_secs(900),
        )
    } else {
        board::run_streaming(
            job,
            picotool,
            &["save", "-p", &path_text, "-t", "bin"],
            Duration::from_secs(300),
        )
        .or_else(|error| {
            job.log(format!(
                "Program-only save was not possible ({error}); saving the first 1 MB instead."
            ));
            board::run_streaming(
                job,
                picotool,
                &[
                    "save",
                    "-r",
                    "0x10000000",
                    "0x10100000",
                    &path_text,
                    "-t",
                    "bin",
                ],
                Duration::from_secs(300),
            )
        })
    };
    if let Err(error) = result {
        job.step_done(S_BACKUP, false, error.clone());
        return Err(format!(
            "The backup failed, so nothing was changed on the board: {error}"
        ));
    }
    let bytes =
        std::fs::read(&path).map_err(|e| format!("The backup file could not be read back: {e}"))?;
    if !boot2_valid(&bytes) {
        job.step_done(S_BACKUP, false, "The saved image has no valid boot block");
        return Err(
            "The backup does not look like a bootable image, so nothing was changed on the board."
                .into(),
        );
    }
    let meta = ImageMeta {
        version,
        sha256: tools::sha256_hex(&bytes),
        size: bytes.len() as u64,
        created_at_ms: stamp,
        note: Some(note.to_owned()),
        backup_kind: Some(kind.into()),
        source_port: identity
            .and_then(|i| i.get("port"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    write_meta(&path, &meta)?;
    job.step_done(
        S_BACKUP,
        true,
        format!("{} bytes, SHA-256 {}…", meta.size, &meta.sha256[..16]),
    );
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    Ok(FirmwareImage {
        id: format!("backup:{name}"),
        kind: "backup".into(),
        label: format!(
            "Backup of {}",
            meta.version
                .clone()
                .unwrap_or_else(|| "unknown firmware".into())
        ),
        path: path_text,
        meta,
    })
}

fn clear_settings_sector(job: &JobHandle, picotool: &Path) -> Result<(), String> {
    job.step(S_SETTINGS);
    let blank = std::env::temp_dir().join("arp2040-blank-settings.bin");
    std::fs::write(&blank, vec![0xFF_u8; SETTINGS_SECTOR_SIZE]).map_err(|e| e.to_string())?;
    let offset = format!("0x{SETTINGS_SECTOR:08x}");
    let blank_text = blank.display().to_string();
    let result = board::run_streaming(
        job,
        picotool,
        &["load", "-v", &blank_text, "-t", "bin", "-o", &offset],
        Duration::from_secs(120),
    );
    let _ = std::fs::remove_file(&blank);
    match result {
        Ok(_) => {
            job.step_done(
                S_SETTINGS,
                true,
                "Pairing confirmation mode reset to the default (Studio confirmation)",
            );
            Ok(())
        }
        Err(error) => {
            job.step_done(S_SETTINGS, false, error.clone());
            Err(error)
        }
    }
}

fn write_image(job: &JobHandle, picotool: &Path, image: &Path) -> Result<(), String> {
    job.step(S_WRITE);
    let text = image.display().to_string();
    let offset = format!("0x{FLASH_BASE:08x}");
    match board::run_streaming(
        job,
        picotool,
        &["load", "-v", "-x", &text, "-t", "bin", "-o", &offset],
        Duration::from_secs(600),
    ) {
        Ok(output) => {
            let verified = output.contains("OK") || output.to_ascii_lowercase().contains("verif");
            job.step_done(
                S_WRITE,
                true,
                if verified {
                    "Written and verified"
                } else {
                    "Written"
                },
            );
            Ok(())
        }
        Err(error) => {
            job.step_done(S_WRITE, false, error.clone());
            Err(error)
        }
    }
}

/// Waits for the application to re-enumerate and prove it runs: a capabilities record, and
/// (with a command channel) the expected version from `info`.
fn wait_for_application(job: &JobHandle, expected_version: Option<&str>) -> Result<Value, String> {
    job.step(S_WAIT);
    let port = board::wait_for_runtime_port(Duration::from_secs(30), None).ok_or_else(|| {
        job.step_done(S_WAIT, false, "No USB serial port appeared");
        "The board did not come back on USB within 30 s.".to_owned()
    })?;
    // Windows may report the port slightly before it can be opened.
    let mut last_error = String::new();
    for _ in 0..10 {
        match BoardLink::open(&port) {
            Ok(mut link) => {
                let caps = link.wait_capabilities(Duration::from_secs(5));
                let info = link.command("info", None);
                drop(link);
                if caps.is_none() && info.get("ok").and_then(Value::as_bool) != Some(true) {
                    last_error = "the firmware is not printing anything".into();
                    break;
                }
                let version = info
                    .pointer("/result/firmware")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let (Some(expected), Some(actual)) = (expected_version, version.as_deref()) {
                    if expected != actual {
                        job.step_done(S_WAIT, false, format!("Runs {actual}, expected {expected}"));
                        return Err(format!(
                            "The board runs firmware {actual}, not the expected {expected}."
                        ));
                    }
                }
                let detail = format!(
                    "Running {} on {port}",
                    version
                        .clone()
                        .unwrap_or_else(|| "firmware without a command channel".into())
                );
                job.step_done(S_WAIT, true, detail);
                return Ok(
                    json!({"port": port, "firmware": version, "capabilities": caps, "info": info.get("result")}),
                );
            }
            Err(error) => {
                last_error = error;
                std::thread::sleep(Duration::from_millis(700));
            }
        }
    }
    job.step_done(S_WAIT, false, last_error.clone());
    Err(format!(
        "The board came back on {port} but did not respond: {last_error}."
    ))
}

fn auto_restore(job: &JobHandle, picotool: &Path, backup: &FirmwareImage) -> Result<Value, String> {
    job.step(S_RESTORE);
    job.set_cancellable(false);
    job.log(format!("Restoring {} automatically.", backup.label));
    if !bootloader_present(picotool) {
        if let Some(port) = board::find_runtime_port() {
            let _ = board::touch_1200(&port);
        }
        if !wait_for_bootloader(picotool, Duration::from_secs(25)) {
            job.step_done(S_RESTORE, false, "The bootloader did not appear");
            job.set_cancellable(true);
            return Err(format!(
                "Automatic restore could not reach the bootloader. Unplug and replug the board, then use Restore with {}.",
                backup.label
            ));
        }
    }
    let result = board::run_streaming(
        job,
        picotool,
        &[
            "load",
            "-v",
            "-x",
            &backup.path,
            "-t",
            "bin",
            "-o",
            "0x10000000",
        ],
        Duration::from_secs(600),
    );
    job.set_cancellable(true);
    if let Err(error) = result {
        job.step_done(S_RESTORE, false, error.clone());
        return Err(format!("Automatic restore failed: {error}"));
    }
    let port = board::wait_for_runtime_port(Duration::from_secs(30), None);
    job.step_done(
        S_RESTORE,
        port.is_some(),
        match &port {
            Some(port) => format!("Previous firmware restored and running on {port}"),
            None => "Restored, but the board has not re-appeared yet".into(),
        },
    );
    Ok(json!({"restored": backup.id, "port": port}))
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FlashOptions {
    #[serde(default)]
    pub clear_settings: bool,
    /// ComputeFabric URL (the Studio setting). When set, the fabric is asked to release the board's
    /// port before flashing, best effort.
    #[serde(default)]
    pub computefabric_url: Option<String>,
}

/// Backup, write, verify, wait; restore the backup automatically when the new image fails.
fn flash_job(
    app: &AppHandle,
    job: &JobHandle,
    image: FirmwareImage,
    options: FlashOptions,
) -> Result<Value, String> {
    job.step(S_CHECK);
    let bytes =
        std::fs::read(&image.path).map_err(|e| format!("Could not read {}: {e}", image.path))?;
    let full_image = image.meta.backup_kind.as_deref() == Some("full");
    check_image(&bytes, full_image)?;
    let sha = tools::sha256_hex(&bytes);
    if sha != image.meta.sha256 {
        job.step_done(S_CHECK, false, "Checksum mismatch");
        return Err(format!(
            "{} changed on disk since it was recorded (SHA-256 mismatch); refusing to flash it.",
            image.label
        ));
    }
    job.step_done(
        S_CHECK,
        true,
        format!(
            "{} bytes, SHA-256 {}…, boot block valid",
            bytes.len(),
            &sha[..16]
        ),
    );

    job.step(S_TOOLS);
    let picotool = tools::ensure_picotool(app, job)
        .inspect_err(|e| job.step_done(S_TOOLS, false, e.clone()))?;
    job.step_done(S_TOOLS, true, picotool.display().to_string());

    job.step(S_PORT);
    let released = options
        .computefabric_url
        .as_deref()
        .map(crate::compute_fabric_jobs::release_for_flashing)
        .unwrap_or_default();
    let serial = app.state::<SerialConnection>();
    let lease = serial.lease("flashing firmware")?;
    let released_note = if released.is_empty() {
        String::new()
    } else {
        format!("; asked ComputeFabric to release {}", released.join(", "))
    };
    job.step_done(
        S_PORT,
        true,
        lease
            .previous_port()
            .map(|p| {
                format!(
                    "Paused Studio's connection to {p}; it reconnects afterwards{released_note}"
                )
            })
            .unwrap_or_else(|| {
                format!("Studio was not connected; nothing to pause{released_note}")
            }),
    );
    job.check_cancelled()?;

    let identity = enter_bootloader(job, &picotool)?;
    let backup = save_backup(
        app,
        job,
        &picotool,
        identity.as_ref(),
        false,
        &format!("Automatic backup before flashing {}", image.label),
    )?;
    job.check_cancelled()?;

    job.set_cancellable(false);
    let mut outcome = Ok(());
    if options.clear_settings {
        outcome = clear_settings_sector(job, &picotool);
    }
    if outcome.is_ok() {
        outcome = write_image(job, &picotool, Path::new(&image.path));
    }
    job.set_cancellable(true);
    let expected = if image.kind == "backup" {
        None
    } else {
        image.meta.version.clone()
    };
    let booted = outcome.and_then(|()| wait_for_application(job, expected.as_deref()));
    match booted {
        Ok(state) => {
            job.step_skip(S_RESTORE, "Not needed");
            drop(lease);
            Ok(json!({
                "flashed": image.id,
                "label": image.label,
                "sha256": sha,
                "previousFirmware": identity.as_ref().and_then(|i| i.get("firmware")).cloned(),
                "backup": backup.id,
                "board": state,
            }))
        }
        Err(error) => {
            job.log(format!("Flashing did not produce a working board: {error}"));
            let restored = auto_restore(job, &picotool, &backup);
            drop(lease);
            match restored {
                Ok(_) => Err(format!(
                    "{error} The previous firmware was restored automatically from {}.",
                    backup.label
                )),
                Err(restore_error) => Err(format!("{error} {restore_error}")),
            }
        }
    }
}

fn backup_job(app: &AppHandle, job: &JobHandle, full: bool) -> Result<Value, String> {
    job.step(S_TOOLS);
    let picotool = tools::ensure_picotool(app, job)
        .inspect_err(|e| job.step_done(S_TOOLS, false, e.clone()))?;
    job.step_done(S_TOOLS, true, picotool.display().to_string());
    job.step(S_PORT);
    let serial = app.state::<SerialConnection>();
    let lease = serial.lease("backing up firmware")?;
    job.step_done(
        S_PORT,
        true,
        lease
            .previous_port()
            .map(|p| format!("Paused {p}"))
            .unwrap_or_default(),
    );
    let identity = enter_bootloader(job, &picotool)?;
    let backup = save_backup(
        app,
        job,
        &picotool,
        identity.as_ref(),
        full,
        if full {
            "Full 16 MB flash image"
        } else {
            "Firmware backup"
        },
    );
    job.step(S_REBOOT);
    let reboot = board::run_streaming(job, &picotool, &["reboot"], Duration::from_secs(30));
    let back = board::wait_for_runtime_port(Duration::from_secs(30), None);
    job.step_done(
        S_REBOOT,
        reboot.is_ok() && back.is_some(),
        back.map(|p| format!("Running again on {p}"))
            .unwrap_or_else(|| "The board has not re-appeared yet".into()),
    );
    drop(lease);
    let backup = backup?;
    Ok(json!({"backup": backup}))
}

fn reboot_job(app: &AppHandle, job: &JobHandle) -> Result<Value, String> {
    job.step(S_TOOLS);
    let picotool = tools::ensure_picotool(app, job)?;
    job.step_done(S_TOOLS, true, picotool.display().to_string());
    job.step(S_REBOOT);
    if !bootloader_present(&picotool) {
        job.step_done(
            S_REBOOT,
            true,
            "The board is not in its bootloader; nothing to do",
        );
        return Ok(json!({"rebooted": false}));
    }
    board::run_streaming(job, &picotool, &["reboot"], Duration::from_secs(30))?;
    let back = board::wait_for_runtime_port(Duration::from_secs(30), Some(job));
    job.step_done(
        S_REBOOT,
        back.is_some(),
        back.clone().unwrap_or_else(|| "Not back yet".into()),
    );
    Ok(json!({"rebooted": true, "port": back}))
}

// ---------------------------------------------------------------------------------------------
// Tauri commands

struct PendingFlash {
    image: FirmwareImage,
    options: FlashOptions,
    created: Instant,
}

#[derive(Default)]
pub struct FirmwareState {
    pending: Mutex<HashMap<String, PendingFlash>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirmwareOverview {
    images: Vec<FirmwareImage>,
    bundled: BundledManifest,
    picotool: tools::ToolInfo,
    pio: tools::ToolInfo,
    runtime_port: Option<String>,
    bootloader: bool,
    project: Option<String>,
    backups_dir: String,
    busy_job: Option<u64>,
}

#[tauri::command]
pub async fn firmware_overview(
    app: AppHandle,
    project_path: Option<String>,
) -> Result<FirmwareOverview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let tools = tools::tool_overview(&app);
        let picotool = tools[0].clone();
        let pio = tools[1].clone();
        let busy_job = app.state::<jobs::Jobs>().hardware_job();
        let runtime_port = board::find_runtime_port();
        // Never poke the bootloader while a job is driving it.
        let bootloader = busy_job.is_none()
            && runtime_port.is_none()
            && tools::locate_picotool(&app).is_some_and(|(p, _)| bootloader_present(&p));
        Ok(FirmwareOverview {
            images: list_images(&app, project_path.as_deref())?,
            bundled: bundled_manifest(),
            picotool,
            pio,
            runtime_port,
            bootloader,
            project: locate_firmware_project(project_path.as_deref())
                .map(|p| p.display().to_string()),
            backups_dir: data_dir(&app, "backups")?.display().to_string(),
            busy_job,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Reads the running firmware's identity. Briefly pauses Studio's own connection if needed.
#[tauri::command]
pub async fn firmware_board_probe(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if app.state::<jobs::Jobs>().hardware_job().is_some() {
            return Err("A board operation is running.".to_owned());
        }
        let port = board::find_runtime_port().ok_or("No Nano RP2040 Connect is running on USB.")?;
        let serial = app.state::<SerialConnection>();
        let lease = serial.lease("reading the firmware version")?;
        let result = board::probe(&port);
        drop(lease);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedFlash {
    token: String,
    image: FirmwareImage,
    summary: String,
    expires_in_ms: u64,
}

#[tauri::command]
pub fn firmware_prepare_flash(
    app: AppHandle,
    state: State<'_, FirmwareState>,
    image_id: String,
    project_path: Option<String>,
    options: Option<FlashOptions>,
) -> Result<PreparedFlash, String> {
    let image = find_image(&app, &image_id, project_path.as_deref())?;
    let bytes =
        std::fs::read(&image.path).map_err(|e| format!("Could not read {}: {e}", image.path))?;
    check_image(&bytes, image.meta.backup_kind.as_deref() == Some("full"))?;
    let options = options.unwrap_or_default();
    let verb = if image.kind == "backup" {
        "Restore"
    } else {
        "Flash"
    };
    let summary = format!(
        "{verb} {} ({} bytes, SHA-256 {}…). Studio first saves a backup of the firmware now on the board, then writes and verifies the image. If the board does not come back with a working firmware, Studio restores that backup automatically.{}",
        image.label,
        image.meta.size,
        &image.meta.sha256[..16.min(image.meta.sha256.len())],
        if options.clear_settings { " Device settings (the pairing confirmation mode) are reset to the default." } else { "" }
    );
    let mut token = [0_u8; 16];
    getrandom::getrandom(&mut token).map_err(|e| e.to_string())?;
    let token = crate::device_commands::to_hex(&token);
    let mut pending = state
        .pending
        .lock()
        .map_err(|_| "Firmware state is unavailable.".to_owned())?;
    pending.retain(|_, p| p.created.elapsed() < CONFIRMATION_TTL);
    pending.insert(
        token.clone(),
        PendingFlash {
            image: image.clone(),
            options,
            created: Instant::now(),
        },
    );
    Ok(PreparedFlash {
        token,
        image,
        summary,
        expires_in_ms: CONFIRMATION_TTL.as_millis() as u64,
    })
}

#[tauri::command]
pub fn firmware_start_flash(
    app: AppHandle,
    state: State<'_, FirmwareState>,
    token: String,
) -> Result<u64, String> {
    let pending = state
        .pending
        .lock()
        .map_err(|_| "Firmware state is unavailable.".to_owned())?
        .remove(&token)
        .ok_or("This confirmation is unknown or was already used. Choose the image again.")?;
    if pending.created.elapsed() >= CONFIRMATION_TTL {
        return Err("This confirmation expired. Choose the image again.".into());
    }
    let restore = pending.image.kind == "backup";
    let title = format!(
        "{} {}",
        if restore { "Restore" } else { "Flash" },
        pending.image.label
    );
    let mut steps = vec![S_CHECK, S_TOOLS, S_PORT, S_IDENTIFY, S_BOOTLOADER, S_BACKUP];
    if pending.options.clear_settings {
        steps.push(S_SETTINGS);
    }
    steps.extend([S_WRITE, S_WAIT, S_RESTORE]);
    jobs::start(
        &app,
        if restore { "restore" } else { "flash" },
        &title,
        &steps,
        true,
        move |app, job| flash_job(app, job, pending.image, pending.options),
    )
}

#[tauri::command]
pub fn firmware_discard_flash(state: State<'_, FirmwareState>, token: String) {
    if let Ok(mut pending) = state.pending.lock() {
        pending.remove(&token);
    }
}

#[tauri::command]
pub fn firmware_backup(app: AppHandle, full: bool) -> Result<u64, String> {
    let title = if full {
        "Back up the full flash (16 MB)"
    } else {
        "Back up the current firmware"
    };
    jobs::start(
        &app,
        "backup",
        title,
        &[
            S_TOOLS,
            S_PORT,
            S_IDENTIFY,
            S_BOOTLOADER,
            S_BACKUP,
            S_REBOOT,
        ],
        true,
        move |app, job| backup_job(app, job, full),
    )
}

/// Erases the device settings sector from the bootloader (no gesture needed). This is the
/// recovery path if strict (face-down) mode is on and the board cannot be held face down.
fn clear_settings_job(app: &AppHandle, job: &JobHandle) -> Result<Value, String> {
    job.step(S_TOOLS);
    let picotool = tools::ensure_picotool(app, job)
        .inspect_err(|e| job.step_done(S_TOOLS, false, e.clone()))?;
    job.step_done(S_TOOLS, true, picotool.display().to_string());
    job.step(S_PORT);
    let serial = app.state::<SerialConnection>();
    let lease = serial.lease("clearing device settings")?;
    job.step_done(
        S_PORT,
        true,
        lease
            .previous_port()
            .map(|p| format!("Paused {p}"))
            .unwrap_or_default(),
    );
    enter_bootloader(job, &picotool)?;
    let cleared = clear_settings_sector(job, &picotool);
    job.step(S_REBOOT);
    let reboot = board::run_streaming(job, &picotool, &["reboot"], Duration::from_secs(30));
    let back = board::wait_for_runtime_port(Duration::from_secs(30), Some(job));
    job.step_done(
        S_REBOOT,
        reboot.is_ok() && back.is_some(),
        back.clone()
            .map(|p| format!("Running again on {p}"))
            .unwrap_or_else(|| "The board has not re-appeared yet".into()),
    );
    cleared?;
    let info = back.as_deref().and_then(|p| board::probe(p).ok());
    drop(lease);
    Ok(json!({"cleared": true, "port": back, "info": info}))
}

#[tauri::command]
pub fn firmware_clear_settings(app: AppHandle) -> Result<u64, String> {
    jobs::start(
        &app,
        "clear-settings",
        "Clear device settings",
        &[
            S_TOOLS,
            S_PORT,
            S_IDENTIFY,
            S_BOOTLOADER,
            S_SETTINGS,
            S_REBOOT,
        ],
        true,
        clear_settings_job,
    )
}

#[tauri::command]
pub fn firmware_reboot_to_application(app: AppHandle) -> Result<u64, String> {
    jobs::start(
        &app,
        "reboot",
        "Leave the bootloader",
        &[S_TOOLS, S_REBOOT],
        true,
        reboot_job,
    )
}

#[tauri::command]
pub fn firmware_import(app: AppHandle, path: String) -> Result<FirmwareImage, String> {
    let source = PathBuf::from(path.trim());
    let bytes =
        std::fs::read(&source).map_err(|e| format!("Could not read {}: {e}", source.display()))?;
    check_image(&bytes, bytes.len() > MAX_PROGRAM_IMAGE)?;
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "image.bin".into());
    let stamp = jobs::now_ms();
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.ends_with(".bin") {
        safe
    } else {
        format!("{safe}.bin")
    };
    let target = data_dir(&app, "images")?.join(format!("{stamp}-{safe}"));
    std::fs::write(&target, &bytes).map_err(|e| format!("Could not import the image: {e}"))?;
    let meta = ImageMeta {
        version: None,
        sha256: tools::sha256_hex(&bytes),
        size: bytes.len() as u64,
        created_at_ms: stamp,
        note: Some(format!("Imported from {}", source.display())),
        backup_kind: (bytes.len() > MAX_PROGRAM_IMAGE).then(|| "full".to_owned()),
        source_port: None,
    };
    write_meta(&target, &meta)?;
    let file = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    Ok(FirmwareImage {
        id: format!("imported:{file}"),
        kind: "imported".into(),
        label: format!("Imported {file}"),
        path: target.display().to_string(),
        meta,
    })
}

#[tauri::command]
pub fn firmware_build(app: AppHandle, project_path: Option<String>) -> Result<u64, String> {
    let project = locate_firmware_project(project_path.as_deref())
        .ok_or("No firmware project (arp-2040/firmware with platformio.ini) was found. Set its folder in Settings.")?;
    jobs::start(
        &app,
        "build",
        "Build firmware from source",
        &["Prepare PlatformIO", "Compile"],
        false,
        move |app, job| {
            job.step("Prepare PlatformIO");
            let (pio, source) = match tools::locate_pio(app) {
                Some(found) => found,
                None => {
                    job.log(
                        "PlatformIO is not installed; installing it into Studio's tools folder.",
                    );
                    (tools::install_platformio(app, job)?, "app")
                }
            };
            job.step_done("Prepare PlatformIO", true, pio.display().to_string());
            job.step("Compile");
            let core = tools::pio_core_dir(app, source);
            let envs: Vec<(&str, &std::ffi::OsStr)> = core
                .as_ref()
                .map(|c| vec![("PLATFORMIO_CORE_DIR", c.as_os_str())])
                .unwrap_or_default();
            board::run_streaming_env(
                job,
                &pio,
                &["run", "-e", "nanorp2040connect"],
                &envs,
                Some(&project),
                Duration::from_secs(1800),
            )?;
            let bin = project
                .join(".pio")
                .join("build")
                .join("nanorp2040connect")
                .join("firmware.bin");
            let bytes = std::fs::read(&bin)
                .map_err(|e| format!("The build finished but {} is missing: {e}", bin.display()))?;
            job.step_done("Compile", true, format!("{} bytes", bytes.len()));
            Ok(
                json!({"path": bin.display().to_string(), "sha256": tools::sha256_hex(&bytes), "version": source_version(&project)}),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_firmware_matches_its_manifest() {
        let manifest = bundled_manifest();
        assert_eq!(tools::sha256_hex(BUNDLED_BIN), manifest.sha256);
        assert_eq!(BUNDLED_BIN.len() as u64, manifest.size);
        assert!(boot2_valid(BUNDLED_BIN));
        assert_eq!(manifest.board, "nano-rp2040-connect");
    }

    #[test]
    fn rejects_non_rp2040_images() {
        assert!(check_image(&[0_u8; 1024], false).is_err());
        assert!(check_image(b"short", false).is_err());
        let mut tampered = BUNDLED_BIN[..4096].to_vec();
        tampered[10] ^= 0xFF;
        assert!(!boot2_valid(&tampered));
        assert!(check_image(&BUNDLED_BIN[..4096], false).is_ok());
    }

    #[test]
    fn bundled_version_matches_firmware_source() {
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../arp-2040/firmware");
        assert_eq!(
            source_version(&project).as_deref(),
            Some(bundled_manifest().version.as_str())
        );
    }
}
