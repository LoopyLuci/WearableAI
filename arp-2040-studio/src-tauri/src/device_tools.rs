use serde::Serialize;
use std::path::PathBuf;
use std::process::{Command, Output};

const ANDROID_SERIAL_ALLOWED: &str =
    "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ._:-";
const MAX_TEST_OUTPUT_CHARS: usize = 60_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliResult {
    ok: bool,
    output: String,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidDevice {
    serial: String,
    state: String,
    model: Option<String>,
    android_release: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInventory {
    arduino_cli: CliResult,
    adb: CliResult,
    android_devices: Vec<AndroidDevice>,
}

fn command_result(program: &std::path::Path, args: &[&str]) -> CliResult {
    match Command::new(program).args(args).output() {
        Ok(output) if output.status.success() => CliResult {
            ok: true,
            output: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            error: None,
        },
        Ok(output) => CliResult {
            ok: false,
            output: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            error: Some(format!(
                "{} exited with {}: {}",
                program.display(),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )),
        },
        Err(error) => CliResult {
            ok: false,
            output: String::new(),
            error: Some(format!("Could not start {}: {error}", program.display())),
        },
    }
}

fn adb_path_from_sdk_roots(
    sdk_roots: impl IntoIterator<Item = PathBuf>,
    fallback: PathBuf,
) -> PathBuf {
    let executable = if cfg!(windows) { "adb.exe" } else { "adb" };
    sdk_roots
        .into_iter()
        .map(|root| root.join("platform-tools").join(executable))
        .find(|candidate| candidate.is_file())
        .unwrap_or(fallback)
}

fn locate_adb() -> PathBuf {
    let mut sdk_roots = Vec::new();
    for variable in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(root) = std::env::var_os(variable) {
            sdk_roots.push(PathBuf::from(root));
        }
    }
    #[cfg(windows)]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        sdk_roots.push(PathBuf::from(local_app_data).join("Android").join("Sdk"));
    }
    adb_path_from_sdk_roots(sdk_roots, PathBuf::from("adb"))
}

fn get_property(adb: &std::path::Path, serial: &str, property: &str) -> Option<String> {
    let output = Command::new(adb)
        .args(["-s", serial, "shell", "getprop", property])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn parse_android_devices(output: &str) -> Vec<AndroidDevice> {
    output
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let serial = columns.next()?.to_owned();
            let state = columns.next()?.to_owned();
            if serial.is_empty()
                || !serial
                    .chars()
                    .all(|character| ANDROID_SERIAL_ALLOWED.contains(character))
            {
                return None;
            }
            Some(AndroidDevice {
                serial,
                state,
                model: None,
                android_release: None,
            })
        })
        .collect()
}

fn inspect() -> DeviceInventory {
    let arduino_cli = command_result(std::path::Path::new("arduino-cli"), &["board", "list"]);
    let adb_path = locate_adb();
    let adb = command_result(&adb_path, &["devices", "-l"]);
    let mut android_devices = if adb.ok {
        parse_android_devices(&adb.output)
    } else {
        Vec::new()
    };
    for device in android_devices
        .iter_mut()
        .filter(|device| device.state == "device")
    {
        device.model = get_property(&adb_path, &device.serial, "ro.product.model");
        device.android_release =
            get_property(&adb_path, &device.serial, "ro.build.version.release");
    }
    DeviceInventory {
        arduino_cli,
        adb,
        android_devices,
    }
}

#[tauri::command]
pub async fn inspect_connected_devices() -> Result<DeviceInventory, String> {
    tauri::async_runtime::spawn_blocking(inspect)
        .await
        .map_err(|error| format!("Device inspection task failed: {error}"))
}

fn validate_android_serial(serial: &str) -> Result<(), String> {
    if serial.is_empty()
        || !serial
            .chars()
            .all(|character| ANDROID_SERIAL_ALLOWED.contains(character))
    {
        return Err("Select a connected Android device with a valid ADB serial.".to_owned());
    }
    Ok(())
}

fn truncate_output(value: String) -> String {
    let characters = value.chars().count();
    if characters <= MAX_TEST_OUTPUT_CHARS {
        return value;
    }
    let skipped = characters.saturating_sub(MAX_TEST_OUTPUT_CHARS);
    format!(
        "[Earlier test output omitted]\n{}",
        value.chars().skip(skipped).collect::<String>()
    )
}

fn run_test_command(project: PathBuf, serial: String) -> Result<String, String> {
    let output: Output;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        output = Command::new("cmd.exe")
            .args([
                "/d",
                "/c",
                "gradlew.bat --init-script .build\\local-ci-isolation.gradle :app:connectedDebugAndroidTest --rerun-tasks --no-daemon --console=plain --max-workers=2 --offline",
            ])
            .current_dir(&project)
            .env("ANDROID_SERIAL", serial)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|error| format!("Could not run MobileAgents instrumentation tests: {error}"))?;
    }
    #[cfg(not(windows))]
    {
        output = Command::new("./gradlew")
            .args([
                "--init-script",
                ".build/local-ci-isolation.gradle",
                ":app:connectedDebugAndroidTest",
                "--rerun-tasks",
                "--no-daemon",
                "--console=plain",
                "--max-workers=2",
                "--offline",
            ])
            .current_dir(&project)
            .env("ANDROID_SERIAL", serial)
            .output()
            .map_err(|error| {
                format!("Could not run MobileAgents instrumentation tests: {error}")
            })?;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}").trim().to_owned();
    if output.status.success() {
        Ok(truncate_output(combined))
    } else {
        Err(format!(
            "Instrumentation tests failed with {}:\n{}",
            output.status,
            truncate_output(combined)
        ))
    }
}

fn locate_platformio() -> PathBuf {
    #[cfg(windows)]
    if let Some(user_profile) = std::env::var_os("USERPROFILE") {
        let candidate = PathBuf::from(user_profile)
            .join(".platformio")
            .join("penv")
            .join("Scripts")
            .join("pio.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(if cfg!(windows) { "pio.exe" } else { "pio" })
}

fn run_firmware_build(project: PathBuf) -> Result<String, String> {
    if !project.join("platformio.ini").is_file() {
        return Err("Select a PlatformIO project folder containing platformio.ini.".to_owned());
    }
    let pio = locate_platformio();
    let output = Command::new(&pio)
        .args(["run", "-e", "nanorp2040connect", "-j", "2"])
        .current_dir(&project)
        .output()
        .map_err(|error| format!("Could not run {}: {error}", pio.display()))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}").trim().to_owned();
    if output.status.success() {
        Ok(truncate_output(combined))
    } else {
        Err(format!(
            "PlatformIO build failed with {}:\n{}",
            output.status,
            truncate_output(combined)
        ))
    }
}

#[tauri::command]
pub async fn compile_firmware(project_path: String) -> Result<String, String> {
    let project = PathBuf::from(project_path)
        .canonicalize()
        .map_err(|error| format!("Could not resolve PlatformIO project folder: {error}"))?;
    tauri::async_runtime::spawn_blocking(move || run_firmware_build(project))
        .await
        .map_err(|error| format!("PlatformIO build task failed: {error}"))?
}

#[tauri::command]
pub async fn run_mobileagents_instrumentation(
    mobile_agents_path: String,
    device_serial: String,
) -> Result<String, String> {
    validate_android_serial(&device_serial)?;
    let project = PathBuf::from(mobile_agents_path)
        .canonicalize()
        .map_err(|error| format!("Could not resolve MobileAgents project folder: {error}"))?;
    if !project.join("gradlew.bat").is_file()
        || !project
            .join(".build")
            .join("local-ci-isolation.gradle")
            .is_file()
    {
        return Err(
            "The selected folder must contain gradlew.bat and .build/local-ci-isolation.gradle."
                .to_owned(),
        );
    }

    tauri::async_runtime::spawn_blocking(move || run_test_command(project, device_serial))
        .await
        .map_err(|error| format!("Instrumentation test task failed: {error}"))?
}

#[cfg(test)]
mod tests {
    use super::{adb_path_from_sdk_roots, parse_android_devices, validate_android_serial};
    use std::path::PathBuf;

    #[test]
    fn parses_connected_android_devices_and_excludes_invalid_serials() {
        let devices = parse_android_devices(
            "List of devices attached\nG8S1KT06151202JN device product:KFTRWI model:KFTRWI transport_id:1\nbad;serial device\n",
        );
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].serial, "G8S1KT06151202JN");
        assert_eq!(devices[0].state, "device");
    }

    #[test]
    fn accepts_adb_serials_without_shell_metacharacters() {
        assert!(validate_android_serial("G8S1KT06151202JN").is_ok());
        assert!(validate_android_serial("device;whoami").is_err());
        assert!(validate_android_serial("").is_err());
    }

    #[test]
    fn resolves_adb_from_an_android_sdk_root() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let sdk_root = std::env::temp_dir().join(format!(
            "wearableai-adb-path-{}-{unique}",
            std::process::id()
        ));
        let adb_name = if cfg!(windows) { "adb.exe" } else { "adb" };
        let adb_path = sdk_root.join("platform-tools").join(adb_name);
        std::fs::create_dir_all(adb_path.parent().expect("adb path should have a parent"))
            .expect("temporary SDK directory should be created");
        std::fs::write(&adb_path, b"").expect("temporary adb file should be created");

        assert_eq!(
            adb_path_from_sdk_roots([sdk_root.clone()], PathBuf::from("adb")),
            adb_path
        );

        std::fs::remove_dir_all(sdk_root).expect("temporary SDK directory should be removed");
    }
}
