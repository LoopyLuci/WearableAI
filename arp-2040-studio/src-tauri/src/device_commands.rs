//! Host side of the arp2040 USB command channel v1 (see arp-2040/docs/docs/command-protocol.md).
//!
//! The webview never sees key material: it orchestrates the flow (send, wait for the
//! matching `resp` record from `serial_read`, continue) while this module builds lines,
//! derives pairing keys and signs authenticated commands.

use crate::serial::SerialConnection;
use blake2::digest::consts::U32;
use blake2::digest::{Digest, KeyInit, Mac};
use blake2::{Blake2b, Blake2bMac};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State};
use x25519_dalek::{PublicKey, StaticSecret};

pub const MAX_COMMAND_LINE: usize = 512;
const PAIR_KEY_LABEL: &[u8] = b"arp2040-pair-v1";
const PAIR_CODE_LABEL: &[u8] = b"arp2040-pair-code-v1";
const CMD_MAC_LABEL: &[u8] = b"arp2040-cmd-v1\n";
/// Sealed with the OS (DPAPI on Windows); the `.json` names are the old plaintext files, migrated on first read.
const IDENTITY_FILE: &str = "device-host-identity.sealed";
const PAIRINGS_FILE: &str = "device-pairings.sealed";
const LEGACY_IDENTITY_FILE: &str = "device-host-identity.json";
const LEGACY_PAIRINGS_FILE: &str = "device-pairings.json";
/// Operations the UI may send without a pairing key. Everything else is signed here.
const UNAUTHENTICATED_OPS: [&str; 7] = [
    "ping",
    "info",
    "status",
    "challenge",
    "pair_cancel",
    "reset_pairings",
    "cal_get",
];
const STREAM_RATES: [u16; 4] = [5, 10, 20, 50];

struct PendingPairing {
    device_pub: [u8; 32],
    key: [u8; 32],
    nonce: [u8; 16],
}

#[derive(Default)]
pub struct DeviceCommandState {
    next_id: AtomicU32,
    pending: Mutex<Option<PendingPairing>>,
}

impl DeviceCommandState {
    fn next_id(&self) -> u32 {
        // Ids are 1..=i32::MAX on the wire.
        (self.next_id.fetch_add(1, Ordering::Relaxed) % 0x7FFF_FFFE) + 1
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct StoredPairing {
    key: String,
    paired_at_unix: u64,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
struct PairingStore {
    pairings: BTreeMap<String, StoredPairing>,
}

#[derive(Serialize, Deserialize)]
struct IdentityFile {
    private_key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePairingSummary {
    device_pub: String,
    paired_at_unix: u64,
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn from_hex<const N: usize>(value: &str) -> Result<[u8; N], String> {
    if value.len() != N * 2
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(format!("Expected {} lowercase hex characters.", N * 2));
    }
    let mut out = [0_u8; N];
    for (index, chunk) in value.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(chunk).map_err(|_| "Invalid hex.".to_owned())?;
        out[index] = u8::from_str_radix(text, 16).map_err(|_| "Invalid hex.".to_owned())?;
    }
    Ok(out)
}

fn keyed_blake2b(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac =
        <Blake2bMac<U32> as KeyInit>::new_from_slice(key).expect("valid BLAKE2b key length");
    for part in parts {
        Mac::update(&mut mac, part);
    }
    mac.finalize().into_bytes().into()
}

pub(crate) fn derive_key(
    shared: &[u8; 32],
    host_pub: &[u8; 32],
    device_pub: &[u8; 32],
) -> [u8; 32] {
    keyed_blake2b(shared, &[PAIR_KEY_LABEL, host_pub, device_pub])
}

pub(crate) fn comparison_code(host_pub: &[u8; 32], device_pub: &[u8; 32]) -> String {
    let mut hasher = Blake2b::<U32>::new();
    Digest::update(&mut hasher, PAIR_CODE_LABEL);
    Digest::update(&mut hasher, host_pub);
    Digest::update(&mut hasher, device_pub);
    let digest = hasher.finalize();
    let value = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("{:06}", value % 1_000_000)
}

pub(crate) fn command_mac(key: &[u8; 32], prefix: &str) -> [u8; 32] {
    keyed_blake2b(key, &[CMD_MAC_LABEL, prefix.as_bytes()])
}

/// Builds one command line. `args_json` must be a compact JSON object produced by this module.
pub(crate) fn build_command(
    id: u32,
    op: &str,
    args_json: Option<&str>,
    auth: Option<(&[u8; 32], &[u8; 32], &[u8; 16])>,
) -> String {
    let mut prefix = format!(r#"{{"v":1,"id":{id},"op":"{op}""#);
    if let Some(args) = args_json {
        prefix.push_str(r#","args":"#);
        prefix.push_str(args);
    }
    match auth {
        None => {
            prefix.push('}');
            prefix
        }
        Some((key, host_pub, nonce)) => {
            prefix.push_str(&format!(
                r#","host":"{}","nonce":"{}""#,
                to_hex(host_pub),
                to_hex(nonce)
            ));
            let mac = command_mac(key, &prefix);
            format!(r#"{prefix},"mac":"{}"}}"#, to_hex(&mac))
        }
    }
}

fn storage_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not locate the Studio data folder: {error}"))?;
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create the Studio data folder: {error}"))?;
    Ok(dir)
}

fn load_or_create_identity(dir: &Path) -> Result<StaticSecret, String> {
    let path = dir.join(IDENTITY_FILE);
    if let Some(bytes) = crate::secret_file::read_secret(&path, &dir.join(LEGACY_IDENTITY_FILE))? {
        let file: IdentityFile = serde_json::from_slice(&bytes)
            .map_err(|error| format!("Studio device identity file is invalid: {error}"))?;
        return Ok(StaticSecret::from(from_hex::<32>(&file.private_key)?));
    }
    let mut private = [0_u8; 32];
    getrandom::getrandom(&mut private)
        .map_err(|error| format!("Could not generate a Studio device identity: {error}"))?;
    let contents = serde_json::to_string(&IdentityFile {
        private_key: to_hex(&private),
    })
    .map_err(|error| error.to_string())?;
    crate::secret_file::write_secret(&path, contents.as_bytes())?;
    Ok(StaticSecret::from(private))
}

fn load_store(dir: &Path) -> Result<PairingStore, String> {
    match crate::secret_file::read_secret(
        &dir.join(PAIRINGS_FILE),
        &dir.join(LEGACY_PAIRINGS_FILE),
    )? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Studio device pairing file is invalid: {error}")),
        None => Ok(PairingStore::default()),
    }
}

fn save_store(dir: &Path, store: &PairingStore) -> Result<(), String> {
    let contents = serde_json::to_string_pretty(store).map_err(|error| error.to_string())?;
    crate::secret_file::write_secret(&dir.join(PAIRINGS_FILE), contents.as_bytes())
}

fn stored_key(dir: &Path, device_pub: &str) -> Result<[u8; 32], String> {
    from_hex::<32>(device_pub)?;
    let store = load_store(dir)?;
    let pairing = store
        .pairings
        .get(device_pub)
        .ok_or_else(|| "This device is not paired with Studio.".to_owned())?;
    from_hex::<32>(&pairing.key)
}

#[tauri::command]
pub fn device_command(
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
    op: String,
) -> Result<u32, String> {
    if !UNAUTHENTICATED_OPS.contains(&op.as_str()) {
        return Err("That device operation is not available here.".to_owned());
    }
    let id = commands.next_id();
    serial.write_line(&build_command(id, &op, None, None))?;
    Ok(id)
}

#[tauri::command]
pub fn device_pair_begin(
    app: AppHandle,
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
) -> Result<u32, String> {
    let identity = load_or_create_identity(&storage_dir(&app)?)?;
    let host_pub = PublicKey::from(&identity);
    *commands
        .pending
        .lock()
        .map_err(|_| "Pairing state is unavailable.".to_owned())? = None;
    let id = commands.next_id();
    let args = format!(r#"{{"host_pub":"{}"}}"#, to_hex(host_pub.as_bytes()));
    serial.write_line(&build_command(id, "pair_begin", Some(&args), None))?;
    Ok(id)
}

/// Derives the pairing key from the device's `pair_begin` reply and returns the comparison code.
#[tauri::command]
pub fn device_pair_prepare(
    app: AppHandle,
    commands: State<'_, DeviceCommandState>,
    device_pub: String,
    pair_nonce: String,
    code: String,
) -> Result<String, String> {
    let identity = load_or_create_identity(&storage_dir(&app)?)?;
    let host_pub = PublicKey::from(&identity);
    let device_pub_bytes = from_hex::<32>(&device_pub)?;
    let nonce = from_hex::<16>(&pair_nonce)?;
    let shared = identity.diffie_hellman(&PublicKey::from(device_pub_bytes));
    if !shared.was_contributory() {
        return Err("The device offered an invalid public key; pairing cancelled.".to_owned());
    }
    let expected = comparison_code(host_pub.as_bytes(), &device_pub_bytes);
    if expected != code {
        return Err("The device's comparison code does not match; pairing cancelled.".to_owned());
    }
    *commands
        .pending
        .lock()
        .map_err(|_| "Pairing state is unavailable.".to_owned())? = Some(PendingPairing {
        device_pub: device_pub_bytes,
        key: derive_key(shared.as_bytes(), host_pub.as_bytes(), &device_pub_bytes),
        nonce,
    });
    Ok(expected)
}

#[tauri::command]
pub fn device_pair_confirm(
    app: AppHandle,
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
) -> Result<u32, String> {
    let identity = load_or_create_identity(&storage_dir(&app)?)?;
    let host_pub = PublicKey::from(&identity);
    let pending = commands
        .pending
        .lock()
        .map_err(|_| "Pairing state is unavailable.".to_owned())?;
    let pending = pending
        .as_ref()
        .ok_or_else(|| "Start pairing first.".to_owned())?;
    let id = commands.next_id();
    let line = build_command(
        id,
        "pair_confirm",
        None,
        Some((&pending.key, host_pub.as_bytes(), &pending.nonce)),
    );
    serial.write_line(&line)?;
    Ok(id)
}

/// Persists the pairing after the device replied `ok` to `pair_confirm`.
#[tauri::command]
pub fn device_pair_commit(
    app: AppHandle,
    commands: State<'_, DeviceCommandState>,
    device_pub: String,
) -> Result<(), String> {
    let dir = storage_dir(&app)?;
    let mut pending = commands
        .pending
        .lock()
        .map_err(|_| "Pairing state is unavailable.".to_owned())?;
    let device_pub_bytes = from_hex::<32>(&device_pub)?;
    let current = pending
        .take()
        .ok_or_else(|| "No pairing is waiting to be saved.".to_owned())?;
    if current.device_pub != device_pub_bytes {
        return Err("The pairing being saved does not match the device.".to_owned());
    }
    let mut store = load_store(&dir)?;
    let paired_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    store.pairings.insert(
        device_pub,
        StoredPairing {
            key: to_hex(&current.key),
            paired_at_unix,
        },
    );
    save_store(&dir, &store)
}

#[tauri::command]
pub fn device_set_stream(
    app: AppHandle,
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
    device_pub: String,
    nonce: String,
    enabled: bool,
    rate_hz: u16,
) -> Result<u32, String> {
    if !STREAM_RATES.contains(&rate_hz) {
        return Err("Sample rate must be 5, 10, 20 or 50 Hz.".to_owned());
    }
    send_authenticated(
        &app,
        &serial,
        &commands,
        &device_pub,
        &nonce,
        "set_stream",
        Some(&format!(r#"{{"enabled":{enabled},"rate_hz":{rate_hz}}}"#)),
    )
}

#[tauri::command]
pub fn device_unpair(
    app: AppHandle,
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
    device_pub: String,
    nonce: String,
) -> Result<u32, String> {
    send_authenticated(
        &app,
        &serial,
        &commands,
        &device_pub,
        &nonce,
        "unpair",
        None,
    )
}

pub(crate) fn send_authenticated(
    app: &AppHandle,
    serial: &SerialConnection,
    commands: &DeviceCommandState,
    device_pub: &str,
    nonce: &str,
    op: &str,
    args: Option<&str>,
) -> Result<u32, String> {
    let dir = storage_dir(app)?;
    let identity = load_or_create_identity(&dir)?;
    let host_pub = PublicKey::from(&identity);
    let key = stored_key(&dir, device_pub)?;
    let nonce = from_hex::<16>(nonce)?;
    let id = commands.next_id();
    serial.write_line(&build_command(
        id,
        op,
        args,
        Some((&key, host_pub.as_bytes(), &nonce)),
    ))?;
    Ok(id)
}

/// Removes Studio's stored key for a device identity (e.g. after the device reset its pairings).
pub(crate) fn forget_pairing(app: &AppHandle, device_pub: &str) -> Result<(), String> {
    let dir = storage_dir(app)?;
    let mut store = load_store(&dir)?;
    store.pairings.remove(device_pub);
    save_store(&dir, &store)
}

#[tauri::command]
pub fn device_forget_pairing(app: AppHandle, device_pub: String) -> Result<(), String> {
    forget_pairing(&app, &device_pub)
}

/// Confirms a pending `reset_pairings` from Studio (host confirmation mode). The nonce ties the
/// confirmation to the request the device issued on this USB session; the board refuses it over
/// the radio and when strict (face-down) mode is on.
#[tauri::command]
pub fn device_reset_confirm(
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
    reset_nonce: String,
) -> Result<u32, String> {
    let nonce = from_hex::<16>(&reset_nonce)?;
    let id = commands.next_id();
    let args = format!(r#"{{"reset_nonce":"{}"}}"#, to_hex(&nonce));
    serial.write_line(&build_command(id, "reset_confirm", Some(&args), None))?;
    Ok(id)
}

/// Switches how the device confirms pairing and reset: `host` (Studio confirmation over USB,
/// the default) or `face_down` (strict mode: the physical hold is also required).
#[tauri::command]
pub fn device_set_confirm_mode(
    app: AppHandle,
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
    device_pub: String,
    nonce: String,
    mode: String,
) -> Result<u32, String> {
    if mode != "host" && mode != "face_down" {
        return Err("Confirmation mode must be host or face_down.".to_owned());
    }
    send_authenticated(
        &app,
        &serial,
        &commands,
        &device_pub,
        &nonce,
        "set_confirm_mode",
        Some(&format!(r#"{{"mode":"{mode}"}}"#)),
    )
}

#[tauri::command]
pub fn device_pairings(app: AppHandle) -> Result<Vec<DevicePairingSummary>, String> {
    let store = load_store(&storage_dir(&app)?)?;
    Ok(store
        .pairings
        .into_iter()
        .map(|(device_pub, pairing)| DevicePairingSummary {
            device_pub,
            paired_at_unix: pairing.paired_at_unix,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../../arp-2040/tests/vectors/command_protocol_v1.json");

    fn vector(name: &str) -> String {
        let value: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
        value[name].as_str().unwrap().to_owned()
    }

    #[test]
    fn matches_firmware_and_python_vectors() {
        let host_secret = StaticSecret::from(from_hex::<32>(&vector("host_priv")).unwrap());
        let host_pub = PublicKey::from(&host_secret);
        assert_eq!(to_hex(host_pub.as_bytes()), vector("host_pub"));
        let device_pub = from_hex::<32>(&vector("device_pub")).unwrap();
        let shared = host_secret.diffie_hellman(&PublicKey::from(device_pub));
        assert_eq!(to_hex(shared.as_bytes()), vector("shared"));
        let key = derive_key(shared.as_bytes(), host_pub.as_bytes(), &device_pub);
        assert_eq!(to_hex(&key), vector("key"));
        assert_eq!(
            comparison_code(host_pub.as_bytes(), &device_pub),
            vector("code")
        );
        let nonce = from_hex::<16>(&vector("nonce")).unwrap();
        let line = build_command(
            7,
            "set_stream",
            Some(r#"{"enabled":true,"rate_hz":10}"#),
            Some((&key, host_pub.as_bytes(), &nonce)),
        );
        assert_eq!(line, vector("set_stream_line"));
        assert!(line.len() <= MAX_COMMAND_LINE);
    }

    #[test]
    fn unauthenticated_lines_have_no_key_material() {
        assert_eq!(
            build_command(3, "ping", None, None),
            r#"{"v":1,"id":3,"op":"ping"}"#
        );
    }

    #[test]
    fn hex_parsing_is_strict() {
        assert!(from_hex::<2>("0aff").is_ok());
        assert!(from_hex::<2>("0AFF").is_err());
        assert!(from_hex::<2>("0af").is_err());
        assert!(from_hex::<2>("0agf").is_err());
    }

    #[test]
    fn identity_and_pairings_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("arp2040-pairing-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = load_or_create_identity(&dir).unwrap();
        let second = load_or_create_identity(&dir).unwrap();
        assert_eq!(
            PublicKey::from(&first).as_bytes(),
            PublicKey::from(&second).as_bytes()
        );
        let mut store = PairingStore::default();
        let device = "11".repeat(32);
        store.pairings.insert(
            device.clone(),
            StoredPairing {
                key: "22".repeat(32),
                paired_at_unix: 1,
            },
        );
        save_store(&dir, &store).unwrap();
        assert_eq!(load_store(&dir).unwrap(), store);
        assert_eq!(stored_key(&dir, &device).unwrap(), [0x22; 32]);
        assert!(stored_key(&dir, &"33".repeat(32)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plaintext_identity_is_migrated_and_removed() {
        let dir = std::env::temp_dir().join(format!("arp2040-migrate-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hex = "07".repeat(32);
        std::fs::write(
            dir.join(LEGACY_IDENTITY_FILE),
            format!(r#"{{"private_key":"{hex}"}}"#),
        )
        .unwrap();
        let secret = load_or_create_identity(&dir).unwrap();
        assert_eq!(secret.to_bytes(), [7_u8; 32]);
        assert!(!dir.join(LEGACY_IDENTITY_FILE).exists());
        let sealed = std::fs::read(dir.join(IDENTITY_FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains(&hex));
        assert_eq!(
            load_or_create_identity(&dir).unwrap().to_bytes(),
            [7_u8; 32]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ids_stay_in_wire_range() {
        let state = DeviceCommandState::default();
        assert_eq!(state.next_id(), 1);
        state.next_id.store(0x7FFF_FFFD, Ordering::Relaxed);
        assert_eq!(state.next_id(), 0x7FFF_FFFE);
        assert_eq!(state.next_id(), 1);
    }
}
