//! TransferDaemon control-hub client: contacts (pairing by public key, safety numbers, removal) and file
//! transfers, through the daemon's local hub (`/v1/call/<operation>`, bearer token from `control.json`).
//!
//! Only a fixed list of operations is used; the hub's generic catalog is never forwarded. Reads run
//! directly. Every change (add or remove a contact, send a file, cancel a transfer) is prepared first
//! and sent only after a single-use confirmation that expires after two minutes. The hub token stays in
//! the native backend and is never returned to the webview.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const CONFIRMATION_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 8;
const MAX_CONTROL_FILE_BYTES: u64 = 8192;
const MAX_SEND_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 64;
const MAX_ADDRESS_CHARS: usize = 255;

#[derive(Clone)]
pub struct HubAccess {
    base_url: String,
    token: String,
}

#[derive(Deserialize)]
struct ControlFile {
    url: String,
    token: String,
}

fn control_file_path() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("TRANSFERD_DATA_DIR").filter(|value| !value.is_empty()) {
        return Some(
            PathBuf::from(dir)
                .join("transferdaemon")
                .join("control.json"),
        );
    }
    if cfg!(target_os = "macos") {
        if let Some(home) = env::var_os("HOME").filter(|value| !value.is_empty()) {
            return Some(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("transferdaemon")
                    .join("control.json"),
            );
        }
    }
    let local = env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("XDG_DATA_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local").join("share"))
        })?;
    Some(local.join("transferdaemon").join("control.json"))
}

pub fn validate_hub(url: &str, token: &str) -> Result<HubAccess, String> {
    let parsed =
        Url::parse(url).map_err(|_| "The TransferDaemon control hub URL is invalid.".to_owned())?;
    let loopback = matches!(
        parsed.host_str(),
        Some("127.0.0.1") | Some("localhost") | Some("[::1]") | Some("::1")
    );
    if parsed.scheme() != "http"
        || !loopback
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("Studio only talks to a TransferDaemon control hub on this computer (http://127.0.0.1).".to_owned());
    }
    if token.len() < 16 || token.len() > 256 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("The TransferDaemon control token is missing or malformed.".to_owned());
    }
    Ok(HubAccess {
        base_url: url.trim_end_matches('/').to_owned(),
        token: token.to_owned(),
    })
}

fn read_control_file(path: &Path) -> Result<HubAccess, String> {
    let metadata = std::fs::metadata(path).map_err(|_| {
        format!(
            "TransferDaemon is not running here, or has never run: {} was not found.",
            path.display()
        )
    })?;
    if !metadata.is_file() || metadata.len() > MAX_CONTROL_FILE_BYTES {
        return Err("The TransferDaemon control file is not a small regular file.".to_owned());
    }
    let contents = std::fs::read(path)
        .map_err(|error| format!("Could not read the TransferDaemon control file: {error}"))?;
    let control: ControlFile = serde_json::from_slice(&contents)
        .map_err(|_| "The TransferDaemon control file is invalid.".to_owned())?;
    validate_hub(&control.url, &control.token)
}

pub fn discover_hub() -> Result<HubAccess, String> {
    if let (Ok(url), Ok(token)) = (
        env::var("TRANSFERD_CONTROL_URL"),
        env::var("TRANSFERD_CONTROL_TOKEN"),
    ) {
        return validate_hub(&url, &token);
    }
    let path = control_file_path()
        .ok_or_else(|| "Could not locate the TransferDaemon data folder.".to_owned())?;
    read_control_file(&path)
}

fn client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("Could not create the TransferDaemon HTTP client: {error}"))
}

pub async fn call(
    client: &Client,
    hub: &HubAccess,
    operation: &str,
    args: Value,
) -> Result<Value, String> {
    let response = client
        .post(format!("{}/v1/call/{operation}", hub.base_url))
        .bearer_auth(&hub.token)
        .json(&args)
        .send()
        .await
        .map_err(|error| {
            if error.is_connect() {
                "TransferDaemon's control hub refused the connection. Either TransferDaemon is stopped, or the running build has no control hub (an older build); the Services tab shows which.".to_owned()
            } else {
                format!("Could not reach the TransferDaemon control hub for {operation}: {}", error.without_url())
            }
        })?;
    let status = response.status();
    if status.is_redirection() {
        return Err("TransferDaemon control hub redirects are refused.".to_owned());
    }
    let envelope = response
        .json::<Value>()
        .await
        .map_err(|_| format!("TransferDaemon returned invalid JSON for {operation}."))?;
    if !status.is_success() {
        let code = envelope
            .pointer("/error/code")
            .and_then(Value::as_str)
            .unwrap_or("error");
        let message = envelope
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("request rejected");
        return Err(format!(
            "TransferDaemon {operation} failed (HTTP {status}, {code}): {message}"
        ));
    }
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| format!("TransferDaemon {operation} returned no result."))
}

fn as_u64(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number.as_u64().unwrap_or(0),
        Some(Value::String(text)) => text.parse().unwrap_or(0),
        _ => 0,
    }
}

fn as_str(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().to_owned()
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    id: String,
    name: String,
    online: bool,
    blocked: bool,
    last_seen_ts: u64,
    has_address: bool,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    id: String,
    contact_name: String,
    file_name: String,
    size_bytes: u64,
    transferred_bytes: u64,
    outbound: bool,
    lanes_active: u64,
    bps: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    endpoint: String,
    public_key_hex: String,
    contacts: Vec<Contact>,
    transfers: Vec<Transfer>,
}

pub fn project_contacts(result: &Value) -> Vec<Contact> {
    result
        .get("contacts")
        .and_then(Value::as_array)
        .map(|contacts| {
            contacts
                .iter()
                .filter_map(|contact| {
                    let id = as_str(contact.get("id"));
                    if id.is_empty() {
                        return None;
                    }
                    Some(Contact {
                        id,
                        name: as_str(contact.get("name")),
                        online: contact
                            .get("online")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        blocked: contact
                            .get("blocked")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        last_seen_ts: as_u64(contact.get("last_seen_ts")),
                        has_address: !as_str(contact.get("address")).is_empty(),
                    })
                })
                .take(1000)
                .collect()
        })
        .unwrap_or_default()
}

pub fn project_transfers(result: &Value) -> Vec<Transfer> {
    result
        .get("transfers")
        .and_then(Value::as_array)
        .map(|transfers| {
            transfers
                .iter()
                .filter_map(|transfer| {
                    let id = as_str(transfer.get("id"));
                    if id.is_empty() {
                        return None;
                    }
                    Some(Transfer {
                        id,
                        contact_name: as_str(transfer.get("contact_name")),
                        file_name: as_str(transfer.get("file_name")),
                        size_bytes: as_u64(transfer.get("size_bytes")),
                        transferred_bytes: as_u64(transfer.get("transferred_bytes")),
                        outbound: transfer
                            .get("outbound")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        lanes_active: as_u64(transfer.get("lanes_active")),
                        bps: as_u64(transfer.get("bps")),
                    })
                })
                .take(1000)
                .collect()
        })
        .unwrap_or_default()
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn valid_public_key(value: &str) -> bool {
    // An Ed25519 key (64 hex) or the 2624-byte hybrid key (5248 hex).
    (value.len() == 64 || value.len() == 5248) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum TransferAction {
    #[serde(rename_all = "camelCase")]
    AddContact {
        public_key: String,
        name: String,
        #[serde(default)]
        address: String,
    },
    #[serde(rename_all = "camelCase")]
    RemoveContact { contact_id: String },
    #[serde(rename_all = "camelCase")]
    SendFile {
        contact_id: String,
        file_path: String,
    },
    #[serde(rename_all = "camelCase")]
    CancelTransfer { transfer_id: String },
    #[serde(rename_all = "camelCase")]
    CreateInvite { ttl_s: u64 },
    #[serde(rename_all = "camelCase")]
    AcceptInvite {
        invite: String,
        #[serde(default)]
        name: String,
    },
}

/// Validates an action and returns (operation, arguments, human summary).
pub fn plan_action(action: &TransferAction) -> Result<(&'static str, Value, String), String> {
    match action {
        TransferAction::AddContact {
            public_key,
            name,
            address,
        } => {
            let key = public_key.trim().to_ascii_lowercase();
            if !valid_public_key(&key) {
                return Err(
                    "The public key must be the contact's 64- or 5248-character hex key."
                        .to_owned(),
                );
            }
            let name = name.trim();
            if name.is_empty()
                || name.chars().count() > MAX_NAME_CHARS
                || name.chars().any(char::is_control)
            {
                return Err(format!(
                    "The contact name must be 1 to {MAX_NAME_CHARS} characters."
                ));
            }
            let address = address.trim();
            if address.chars().count() > MAX_ADDRESS_CHARS
                || address.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(
                    "The direct address must be host:port, tcp://… or ws(s)://… without spaces."
                        .to_owned(),
                );
            }
            let summary = format!(
                "Add contact \"{name}\" with key {}…{}{}. After the first session, compare the safety number with them out of band.",
                &key[..8],
                &key[key.len() - 8..],
                if address.is_empty() { String::new() } else { format!(" at {address}") }
            );
            Ok((
                "contacts.add_contact",
                json!({"public_key": key, "name": name, "address": address}),
                summary,
            ))
        }
        TransferAction::RemoveContact { contact_id } => {
            if !valid_id(contact_id) {
                return Err("The contact id is invalid.".to_owned());
            }
            Ok(("contacts.remove_contact", json!({"contact_id": contact_id}), format!("Remove contact {contact_id}. They can no longer reach this device until added again.")))
        }
        TransferAction::SendFile {
            contact_id,
            file_path,
        } => {
            if !valid_id(contact_id) {
                return Err("The contact id is invalid.".to_owned());
            }
            let path = PathBuf::from(file_path.trim());
            if !path.is_absolute() {
                return Err("Choose the file by its full path.".to_owned());
            }
            let metadata =
                std::fs::metadata(&path).map_err(|_| "The file was not found.".to_owned())?;
            if !metadata.is_file() {
                return Err("Only regular files can be sent.".to_owned());
            }
            if metadata.len() == 0 || metadata.len() > MAX_SEND_BYTES {
                return Err("The file must be between 1 byte and 64 GiB.".to_owned());
            }
            let display = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok((
                "transfers.send_file",
                json!({"contact_id": contact_id, "file_path": path.to_string_lossy()}),
                format!(
                    "Send {display} ({} bytes) to contact {contact_id}.",
                    metadata.len()
                ),
            ))
        }
        TransferAction::CreateInvite { ttl_s } => {
            if !(30..=86_400).contains(ttl_s) {
                return Err("An invite must be valid for 30 seconds to 24 hours.".to_owned());
            }
            Ok((
                "overlay.invite_create",
                json!({"ttl_s": ttl_s}),
                format!("Create a one-time overlay pairing invite valid for {ttl_s} s. Anyone who receives it can pair with this node until it expires, so share it only over a channel you trust."),
            ))
        }
        TransferAction::AcceptInvite { invite, name } => {
            let invite = invite.trim();
            if !invite.starts_with("tdov2:")
                || invite.len() > 4096
                || invite.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err("The invite must be a tdov2: invite (at most 4 KB).".to_owned());
            }
            let name = name.trim();
            if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
                return Err(format!(
                    "The peer name must be at most {MAX_NAME_CHARS} characters."
                ));
            }
            let mut args = json!({"invite": invite});
            if !name.is_empty() {
                args["name"] = json!(name);
            }
            Ok((
                "overlay.invite_accept",
                args,
                "Pair with the node in this invite (trust on first use; a later identity change is refused).".to_owned(),
            ))
        }
        TransferAction::CancelTransfer { transfer_id } => {
            if !valid_id(transfer_id) {
                return Err("The transfer id is invalid.".to_owned());
            }
            Ok((
                "transfers.cancel_transfer",
                json!({"transfer_id": transfer_id}),
                format!("Cancel transfer {transfer_id}."),
            ))
        }
    }
}

struct Pending {
    operation: &'static str,
    args: Value,
    created: Instant,
}

#[derive(Default)]
pub struct TransferConfirmations {
    pending: Mutex<HashMap<String, Pending>>,
}

impl TransferConfirmations {
    fn insert(&self, operation: &'static str, args: Value, now: Instant) -> Result<String, String> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "Confirmation state is unavailable.".to_owned())?;
        pending.retain(|_, entry| now.duration_since(entry.created) < CONFIRMATION_TTL);
        if pending.len() >= MAX_PENDING {
            return Err(
                "Too many unconfirmed TransferDaemon actions; confirm or wait for them to expire."
                    .to_owned(),
            );
        }
        let mut bytes = [0_u8; 16];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| format!("Could not create a confirmation id: {error}"))?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        pending.insert(
            id.clone(),
            Pending {
                operation,
                args,
                created: now,
            },
        );
        Ok(id)
    }

    fn take(&self, id: &str, now: Instant) -> Result<(&'static str, Value), String> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "Confirmation state is unavailable.".to_owned())?;
        let entry = pending.remove(id).ok_or_else(|| {
            "This confirmation is unknown or was already used. Prepare the action again.".to_owned()
        })?;
        if now.duration_since(entry.created) >= CONFIRMATION_TTL {
            return Err("This confirmation expired. Prepare the action again.".to_owned());
        }
        Ok((entry.operation, entry.args))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedTransferAction {
    confirmation_id: String,
    operation: String,
    summary: String,
    expires_in_ms: u64,
}

#[tauri::command]
pub async fn transferdaemon_overview() -> Result<Overview, String> {
    let hub = discover_hub()?;
    let client = client()?;
    let key = call(&client, &hub, "account.get_public_key_hex", json!({})).await?;
    let contacts = call(&client, &hub, "contacts.get_contacts", json!({})).await?;
    let transfers = call(&client, &hub, "transfers.get_transfers", json!({})).await?;
    Ok(Overview {
        endpoint: hub.base_url.clone(),
        public_key_hex: as_str(key.get("hex")),
        contacts: project_contacts(&contacts),
        transfers: project_transfers(&transfers),
    })
}

#[tauri::command]
pub async fn transferdaemon_safety_number(contact_id: String) -> Result<Value, String> {
    if !valid_id(&contact_id) {
        return Err("The contact id is invalid.".to_owned());
    }
    let hub = discover_hub()?;
    let result = call(
        &client()?,
        &hub,
        "contacts.get_safety_number",
        json!({"contact_id": contact_id}),
    )
    .await?;
    Ok(json!({
        "safetyNumber": as_str(result.get("safety_number")),
        "verified": result.get("verified").and_then(Value::as_bool).unwrap_or(false),
    }))
}

#[tauri::command]
pub fn transferdaemon_prepare(
    state: tauri::State<'_, TransferConfirmations>,
    action: TransferAction,
) -> Result<PreparedTransferAction, String> {
    let (operation, args, summary) = plan_action(&action)?;
    let confirmation_id = state.insert(operation, args, Instant::now())?;
    Ok(PreparedTransferAction {
        confirmation_id,
        operation: operation.to_owned(),
        summary,
        expires_in_ms: CONFIRMATION_TTL.as_millis() as u64,
    })
}

#[tauri::command]
pub async fn transferdaemon_confirm(
    state: tauri::State<'_, TransferConfirmations>,
    confirmation_id: String,
) -> Result<Value, String> {
    let (operation, args) = state.take(&confirmation_id, Instant::now())?;
    let hub = discover_hub()?;
    let result = call(&client()?, &hub, operation, args).await?;
    Ok(project_confirmed(operation, &result))
}

/// Only fields the UI needs are returned: the invite text for a created invite, the paired node for an accepted one.
pub fn project_confirmed(operation: &str, result: &Value) -> Value {
    match operation {
        "overlay.invite_create" => {
            json!({"operation": operation, "invite": as_str(result.get("invite"))})
        }
        "overlay.invite_accept" => json!({
            "operation": operation,
            "nodeId": as_str(result.get("node_id")),
            "name": as_str(result.get("name")),
        }),
        _ => json!({"operation": operation}),
    }
}

#[tauri::command]
pub fn transferdaemon_discard(
    state: tauri::State<'_, TransferConfirmations>,
    confirmation_id: String,
) {
    if let Ok(mut pending) = state.pending.lock() {
        pending.remove(&confirmation_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn accepts_only_loopback_hubs_and_sane_tokens() {
        assert!(validate_hub("http://127.0.0.1:50060", "0123456789abcdef0123").is_ok());
        assert!(validate_hub("http://localhost:50060/", "0123456789abcdef0123").is_ok());
        assert!(validate_hub("http://192.168.1.5:50060", "0123456789abcdef0123").is_err());
        assert!(validate_hub("https://127.0.0.1:50060", "0123456789abcdef0123").is_err());
        assert!(validate_hub("http://user:pw@127.0.0.1:50060", "0123456789abcdef0123").is_err());
        assert!(validate_hub("http://127.0.0.1:50060", "short").is_err());
    }

    #[test]
    fn reads_the_daemon_control_file_without_exposing_the_token() {
        let dir = std::env::temp_dir().join(format!("studio-td-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("control.json");
        std::fs::write(&file, r#"{"url":"http://127.0.0.1:50060","token":"tok-0123456789abcdef","pid":1,"version":"0.1.0","grpc":"","started_at":0}"#).unwrap();
        let hub = read_control_file(&file).unwrap();
        assert_eq!(hub.base_url, "http://127.0.0.1:50060");
        std::fs::write(
            &file,
            r#"{"url":"http://10.0.0.2:50060","token":"tok-0123456789abcdef"}"#,
        )
        .unwrap();
        let error = read_control_file(&file).err().unwrap();
        assert!(!error.contains("tok-0123456789abcdef"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn projects_contacts_and_transfers_from_proto_json() {
        let contacts = project_contacts(&json!({"contacts": [
            {"id": "c1", "name": "Phone", "online": true, "last_seen_ts": "1700000000", "address": "10.0.0.2:7000"},
            {"name": "no id"}
        ]}));
        assert_eq!(contacts.len(), 1);
        assert!(contacts[0].online && contacts[0].has_address);
        assert_eq!(contacts[0].last_seen_ts, 1_700_000_000);
        let transfers = project_transfers(&json!({"transfers": [
            {"id": "t1", "contact_name": "Phone", "file_name": "a.bin", "size_bytes": 10, "transferred_bytes": "4", "outbound": true}
        ]}));
        assert_eq!(transfers[0].transferred_bytes, 4);
        assert_eq!(transfers[0].lanes_active, 0);
        assert!(project_transfers(&json!({})).is_empty());
    }

    #[test]
    fn plans_only_validated_actions() {
        let key = "ab".repeat(32);
        let (operation, args, summary) = plan_action(&TransferAction::AddContact {
            public_key: key.to_uppercase(),
            name: "Kindle".into(),
            address: String::new(),
        })
        .unwrap();
        assert_eq!(operation, "contacts.add_contact");
        assert_eq!(args["public_key"], key);
        assert!(summary.contains("safety number"));
        assert!(plan_action(&TransferAction::AddContact {
            public_key: "xyz".into(),
            name: "a".into(),
            address: String::new()
        })
        .is_err());
        assert!(plan_action(&TransferAction::AddContact {
            public_key: key.clone(),
            name: "".into(),
            address: String::new()
        })
        .is_err());
        assert!(plan_action(&TransferAction::AddContact {
            public_key: key,
            name: "a".into(),
            address: "host 1".into()
        })
        .is_err());
        assert!(plan_action(&TransferAction::RemoveContact {
            contact_id: "../x".into()
        })
        .is_err());
        assert!(plan_action(&TransferAction::CancelTransfer {
            transfer_id: "t-1".into()
        })
        .is_ok());
        assert!(plan_action(&TransferAction::SendFile {
            contact_id: "c1".into(),
            file_path: "relative.txt".into()
        })
        .is_err());

        let file = std::env::temp_dir().join(format!("studio-td-send-{}.txt", std::process::id()));
        std::fs::write(&file, b"hello").unwrap();
        let (operation, args, _) = plan_action(&TransferAction::SendFile {
            contact_id: "c1".into(),
            file_path: file.to_string_lossy().into(),
        })
        .unwrap();
        assert_eq!(operation, "transfers.send_file");
        assert_eq!(args["contact_id"], "c1");
        std::fs::remove_file(&file).ok();
        // The webview's camelCase action shapes deserialize.
        let from_ui: TransferAction = serde_json::from_value(
            json!({"kind": "addContact", "publicKey": "ab", "name": "n", "address": ""}),
        )
        .unwrap();
        assert!(matches!(from_ui, TransferAction::AddContact { .. }));
        let from_ui: TransferAction = serde_json::from_value(
            json!({"kind": "sendFile", "contactId": "c", "filePath": "C:/x"}),
        )
        .unwrap();
        assert!(matches!(from_ui, TransferAction::SendFile { .. }));
        assert!(serde_json::from_value::<TransferAction>(
            json!({"kind": "cancelTransfer", "transferId": "t", "extra": 1})
        )
        .is_err());
        // Arbitrary operations cannot be expressed.
        assert!(
            serde_json::from_value::<TransferAction>(json!({"kind": "createIdentity"})).is_err()
        );
    }

    #[test]
    fn plans_overlay_invites_and_projects_only_needed_fields() {
        let (operation, args, _) =
            plan_action(&TransferAction::CreateInvite { ttl_s: 600 }).unwrap();
        assert_eq!(
            (operation, args),
            ("overlay.invite_create", json!({"ttl_s": 600}))
        );
        assert!(plan_action(&TransferAction::CreateInvite { ttl_s: 10 }).is_err());
        assert!(plan_action(&TransferAction::CreateInvite { ttl_s: 90_000 }).is_err());
        let (operation, args, _) = plan_action(&TransferAction::AcceptInvite {
            invite: " tdov2:abc ".into(),
            name: String::new(),
        })
        .unwrap();
        assert_eq!(
            (operation, args),
            ("overlay.invite_accept", json!({"invite": "tdov2:abc"}))
        );
        assert!(plan_action(&TransferAction::AcceptInvite {
            invite: "tdov1:abc".into(),
            name: String::new()
        })
        .is_err());
        assert!(plan_action(&TransferAction::AcceptInvite {
            invite: format!("tdov2:{}", "a".repeat(4096)),
            name: String::new()
        })
        .is_err());
        let projected = project_confirmed(
            "overlay.invite_accept",
            &json!({"node_id": "n1", "name": "Kindle", "secret": "x"}),
        );
        assert_eq!(
            projected,
            json!({"operation": "overlay.invite_accept", "nodeId": "n1", "name": "Kindle"})
        );
        assert_eq!(
            project_confirmed("contacts.remove_contact", &json!({"anything": 1})),
            json!({"operation": "contacts.remove_contact"})
        );
        let from_ui: TransferAction =
            serde_json::from_value(json!({"kind": "createInvite", "ttlS": 600})).unwrap();
        assert_eq!(from_ui, TransferAction::CreateInvite { ttl_s: 600 });
    }

    #[test]
    fn confirmations_are_single_use_and_expire() {
        let store = TransferConfirmations::default();
        let now = Instant::now();
        let id = store
            .insert(
                "transfers.cancel_transfer",
                json!({"transfer_id": "t"}),
                now,
            )
            .unwrap();
        assert!(store.take(&id, now).is_ok());
        assert!(store.take(&id, now).is_err());
        let id = store
            .insert("transfers.cancel_transfer", json!({}), now)
            .unwrap();
        assert!(store.take(&id, now + CONFIRMATION_TTL).is_err());
    }

    #[test]
    fn calls_the_hub_with_bearer_auth_and_reports_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let mut seen = Vec::new();
            for body in [
                r#"{"result":{"contacts":[]}}"#,
                r#"{"error":{"code":"bad_arguments","message":"nope"}}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = vec![0_u8; 4096];
                let mut read = 0;
                loop {
                    read += stream.read(&mut buffer[read..]).unwrap();
                    let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length: usize = text
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse().unwrap())
                            })
                            .unwrap_or(0);
                        if read >= end + 4 + length {
                            seen.push(text.to_ascii_lowercase());
                            break;
                        }
                    }
                }
                let status = if body.contains("error") {
                    "400 Bad Request"
                } else {
                    "200 OK"
                };
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            seen
        });
        let hub = validate_hub(
            &format!("http://127.0.0.1:{port}"),
            "token-0123456789abcdef",
        )
        .unwrap();
        let client = Client::new();
        let ok =
            tauri::async_runtime::block_on(call(&client, &hub, "contacts.get_contacts", json!({})))
                .unwrap();
        assert_eq!(ok, json!({"contacts": []}));
        let error = tauri::async_runtime::block_on(call(
            &client,
            &hub,
            "transfers.cancel_transfer",
            json!({"transfer_id": "t"}),
        ))
        .unwrap_err();
        assert!(
            error.contains("bad_arguments") && !error.contains("token-0123"),
            "{error}"
        );
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("post /v1/call/contacts.get_contacts "));
        assert!(seen[0].contains("authorization: bearer token-0123456789abcdef"));
        assert!(!seen[0].contains("origin:"));
        assert!(seen[1].starts_with("post /v1/call/transfers.cancel_transfer "));
    }
}
