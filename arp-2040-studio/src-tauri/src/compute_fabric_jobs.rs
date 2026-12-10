//! Typed, bounded ComputeFabric job submit and cancel with a native confirmation step.
//!
//! Studio never forwards arbitrary operation names or job specs. It builds a single-task job from
//! the safe builtin operations (`echo`, `sleep`) only; `exec` and `wasm` tasks are not offered because
//! they run programs on worker nodes. Every state change is split into `prepare` (validate and
//! summarize, nothing sent) and `confirm` (send), joined by a single-use confirmation id that
//! expires after two minutes and is bound to the endpoint and the exact request.

use std::collections::HashMap;
use std::env;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::integrations::{compute_fabric_client, validate_local_http_url};

pub const CONFIRMATION_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 8;
const MAX_ECHO_BYTES: usize = 4096;
const MAX_SLEEP_MS: u64 = 600_000;
const MAX_TIMEOUT_MS: u64 = 3_600_000;
const MAX_ATTEMPTS: u32 = 5;
const MAX_NAME_CHARS: usize = 100;
const MAX_JOB_ID_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum JobTask {
    Echo { text: String },
    Sleep { ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobRequest {
    pub name: String,
    #[serde(default)]
    pub priority: i32,
    pub task: JobTask,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub max_attempts: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
enum PendingAction {
    Submit {
        spec: Value,
    },
    Cancel {
        id: String,
    },
    PairingInvite {
        ttl_s: u64,
    },
    PairingAccept {
        invite: String,
        name: String,
    },
    PublishFirmware {
        data_base64: String,
        sha256: String,
        size: u64,
        version: String,
    },
}

struct Pending {
    endpoint: String,
    action: PendingAction,
    created: Instant,
}

#[derive(Default)]
pub struct ComputeFabricConfirmations {
    pending: Mutex<HashMap<String, Pending>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedAction {
    confirmation_id: String,
    endpoint: String,
    summary: String,
    request: Value,
    expires_in_ms: u64,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    action: String,
    job_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<Value>,
}

fn is_safe_name(value: &str) -> bool {
    value.chars().count() <= MAX_NAME_CHARS && !value.chars().any(char::is_control)
}

pub fn build_job_spec(request: &JobRequest) -> Result<Value, String> {
    let name = request.name.trim();
    if !is_safe_name(name) {
        return Err(format!(
            "The job name must be at most {MAX_NAME_CHARS} characters without control characters."
        ));
    }
    if !(-100..=100).contains(&request.priority) {
        return Err("Priority must be between -100 and 100.".to_owned());
    }
    let task_spec = match &request.task {
        JobTask::Echo { text } => {
            if text.is_empty() || text.len() > MAX_ECHO_BYTES {
                return Err(format!("Echo text must be 1 to {MAX_ECHO_BYTES} bytes."));
            }
            json!({"kind": "builtin", "op": "echo", "args": {"text": text}})
        }
        JobTask::Sleep { ms } => {
            if *ms == 0 || *ms > MAX_SLEEP_MS {
                return Err(format!("Sleep must be 1 to {MAX_SLEEP_MS} ms."));
            }
            json!({"kind": "builtin", "op": "sleep", "args": {"ms": ms}})
        }
    };
    let mut policy = serde_json::Map::new();
    if let Some(timeout) = request.timeout_ms {
        if timeout == 0 || timeout > MAX_TIMEOUT_MS {
            return Err(format!("Timeout must be 1 to {MAX_TIMEOUT_MS} ms."));
        }
        policy.insert("timeout_ms".into(), json!(timeout));
    }
    if let Some(attempts) = request.max_attempts {
        if attempts == 0 || attempts > MAX_ATTEMPTS {
            return Err(format!("Max attempts must be 1 to {MAX_ATTEMPTS}."));
        }
        policy.insert("max_attempts".into(), json!(attempts));
    }
    Ok(json!({
        "name": name,
        "priority": request.priority,
        "tasks": [{
            "id": "main",
            "spec": task_spec,
            "requires": {"slots": 1},
            "policy": Value::Object(policy),
        }]
    }))
}

pub fn validate_job_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= MAX_JOB_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if ok {
        Ok(())
    } else {
        Err("The job id is not a valid ComputeFabric job id.".to_owned())
    }
}

fn normalize_endpoint(base_url: &str) -> Result<String, String> {
    let endpoint = base_url.trim().trim_end_matches('/').to_owned();
    validate_local_http_url(&endpoint, "ComputeFabric")?;
    Ok(endpoint)
}

fn new_confirmation_id() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| format!("Could not create a confirmation id: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl ComputeFabricConfirmations {
    fn insert(
        &self,
        endpoint: String,
        action: PendingAction,
        now: Instant,
    ) -> Result<String, String> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "Confirmation state is unavailable.".to_owned())?;
        pending.retain(|_, entry| now.duration_since(entry.created) < CONFIRMATION_TTL);
        if pending.len() >= MAX_PENDING {
            return Err(
                "Too many unconfirmed ComputeFabric actions; confirm or wait for them to expire."
                    .to_owned(),
            );
        }
        let id = new_confirmation_id()?;
        pending.insert(
            id.clone(),
            Pending {
                endpoint,
                action,
                created: now,
            },
        );
        Ok(id)
    }

    fn take(&self, confirmation_id: &str, now: Instant) -> Result<(String, PendingAction), String> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "Confirmation state is unavailable.".to_owned())?;
        let entry = pending.remove(confirmation_id).ok_or_else(|| {
            "This confirmation is unknown or was already used. Prepare the action again.".to_owned()
        })?;
        if now.duration_since(entry.created) >= CONFIRMATION_TTL {
            return Err("This confirmation expired. Prepare the action again.".to_owned());
        }
        Ok((entry.endpoint, entry.action))
    }

    fn cancel(&self, confirmation_id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(confirmation_id);
        }
    }
}

fn prepared(
    confirmation_id: String,
    endpoint: String,
    summary: String,
    request: Value,
) -> PreparedAction {
    PreparedAction {
        confirmation_id,
        endpoint,
        summary,
        request,
        expires_in_ms: CONFIRMATION_TTL.as_millis() as u64,
    }
}

pub fn prepare_submit(
    store: &ComputeFabricConfirmations,
    base_url: &str,
    request: &JobRequest,
    now: Instant,
) -> Result<PreparedAction, String> {
    let endpoint = normalize_endpoint(base_url)?;
    let spec = build_job_spec(request)?;
    let what = match &request.task {
        JobTask::Echo { text } => format!("echo {} byte(s)", text.len()),
        JobTask::Sleep { ms } => format!("sleep {ms} ms"),
    };
    let summary = format!(
        "Submit job \"{}\" ({what}, priority {}) to ComputeFabric at {endpoint}. The fabric may run it on any paired worker.",
        request.name.trim(),
        request.priority
    );
    let id = store.insert(
        endpoint.clone(),
        PendingAction::Submit { spec: spec.clone() },
        now,
    )?;
    Ok(prepared(id, endpoint, summary, json!({"spec": spec})))
}

pub fn prepare_cancel(
    store: &ComputeFabricConfirmations,
    base_url: &str,
    job_id: &str,
    now: Instant,
) -> Result<PreparedAction, String> {
    let endpoint = normalize_endpoint(base_url)?;
    validate_job_id(job_id)?;
    let summary = format!(
        "Cancel job {job_id} on ComputeFabric at {endpoint} and stop its running attempts."
    );
    let id = store.insert(
        endpoint.clone(),
        PendingAction::Cancel {
            id: job_id.to_owned(),
        },
        now,
    )?;
    Ok(prepared(id, endpoint, summary, json!({"id": job_id})))
}

async fn call_mutating(
    client: &Client,
    endpoint: &str,
    token: Option<&str>,
    operation: &str,
    args: &Value,
) -> Result<Value, String> {
    let mut request = client
        .post(format!("{endpoint}/api/v1/{operation}"))
        .json(args);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("Could not reach ComputeFabric {operation} API: {error}"))?;
    let status = response.status();
    if status.is_redirection() {
        return Err(format!(
            "ComputeFabric {operation} API redirects are refused."
        ));
    }
    let envelope = response
        .json::<Value>()
        .await
        .map_err(|error| format!("ComputeFabric returned invalid {operation} JSON: {error}"))?;
    if !status.is_success() || envelope.get("ok").and_then(Value::as_bool) != Some(true) {
        let code = envelope
            .pointer("/error/code")
            .and_then(Value::as_str)
            .unwrap_or("error");
        let message = envelope
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("request rejected");
        return Err(format!(
            "ComputeFabric {operation} returned HTTP {status} ({code}): {message}"
        ));
    }
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| format!("ComputeFabric {operation} response has no result."))
}

async fn execute(
    client: &Client,
    endpoint: &str,
    token: Option<&str>,
    action: PendingAction,
) -> Result<ActionResult, String> {
    match action {
        PendingAction::Submit { spec } => {
            let result = call_mutating(
                client,
                endpoint,
                token,
                "jobs.submit",
                &json!({"spec": spec}),
            )
            .await?;
            let id = result.get("id").and_then(Value::as_str).unwrap_or_default();
            validate_job_id(id).map_err(|_| {
                "ComputeFabric accepted the job but returned no valid id.".to_owned()
            })?;
            Ok(ActionResult {
                action: "submitted".into(),
                job_id: id.to_owned(),
                detail: None,
            })
        }
        PendingAction::Cancel { id } => {
            let result =
                call_mutating(client, endpoint, token, "jobs.cancel", &json!({"id": id})).await?;
            if result.get("cancelled").and_then(Value::as_bool) != Some(true) {
                return Err(format!(
                    "ComputeFabric did not confirm that job {id} was cancelled."
                ));
            }
            Ok(ActionResult {
                action: "cancelled".into(),
                job_id: id,
                detail: None,
            })
        }
        PendingAction::PairingInvite { ttl_s } => {
            let result = call_mutating(
                client,
                endpoint,
                token,
                "pairing.invite",
                &json!({"ttl_s": ttl_s}),
            )
            .await?;
            Ok(ActionResult {
                action: "invited".into(),
                job_id: String::new(),
                detail: Some(result),
            })
        }
        PendingAction::PublishFirmware {
            data_base64,
            sha256,
            size,
            version,
        } => {
            let result = call_mutating(
                client,
                endpoint,
                token,
                "artifacts.put",
                &json!({"data_base64": data_base64}),
            )
            .await?;
            let stored = result.get("size").and_then(Value::as_u64);
            if stored != Some(size) {
                return Err(format!(
                    "ComputeFabric stored {stored:?} bytes for a {size}-byte firmware image; the artifact is not trusted."
                ));
            }
            let hash = result
                .get("hash")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if hash.is_empty() {
                return Err(
                    "ComputeFabric stored the firmware but returned no artifact hash.".to_owned(),
                );
            }
            Ok(ActionResult {
                action: "published".into(),
                job_id: String::new(),
                detail: Some(
                    json!({"artifact_hash": hash, "sha256": sha256, "size": size, "version": version}),
                ),
            })
        }
        PendingAction::PairingAccept { invite, name } => {
            let result = call_mutating(
                client,
                endpoint,
                token,
                "pairing.accept",
                &json!({"invite": invite, "name": name}),
            )
            .await?;
            Ok(ActionResult {
                action: "paired".into(),
                job_id: String::new(),
                detail: Some(result),
            })
        }
    }
}

const MAX_INVITE_TTL_S: u64 = 24 * 3600;
const MAX_INVITE_CHARS: usize = 4096;

pub fn prepare_pairing_invite(
    store: &ComputeFabricConfirmations,
    base_url: &str,
    ttl_s: u64,
    now: Instant,
) -> Result<PreparedAction, String> {
    let endpoint = normalize_endpoint(base_url)?;
    if ttl_s == 0 || ttl_s > MAX_INVITE_TTL_S {
        return Err("The invite lifetime must be between 1 second and 24 hours.".to_owned());
    }
    let summary = format!(
        "Create a ComputeFabric pairing invite on {endpoint}, valid for {} minute(s). Anyone holding the invite can join this fabric until it expires.",
        ttl_s.div_ceil(60)
    );
    let id = store.insert(
        endpoint.clone(),
        PendingAction::PairingInvite { ttl_s },
        now,
    )?;
    Ok(prepared(id, endpoint, summary, json!({"ttl_s": ttl_s})))
}

pub fn prepare_pairing_accept(
    store: &ComputeFabricConfirmations,
    base_url: &str,
    invite: &str,
    name: &str,
    now: Instant,
) -> Result<PreparedAction, String> {
    let endpoint = normalize_endpoint(base_url)?;
    let invite = invite.trim();
    let name = name.trim();
    if invite.is_empty() || invite.len() > MAX_INVITE_CHARS || invite.chars().any(char::is_control)
    {
        return Err("Paste a ComputeFabric invite.".to_owned());
    }
    if name.is_empty() || !is_safe_name(name) {
        return Err(format!(
            "Give this node a name of at most {MAX_NAME_CHARS} characters."
        ));
    }
    let summary = format!(
        "Join the fabric from the pasted invite as \"{name}\" using the node at {endpoint}. This node will then trust and accept work from that fabric."
    );
    let id = store.insert(
        endpoint.clone(),
        PendingAction::PairingAccept {
            invite: invite.to_owned(),
            name: name.to_owned(),
        },
        now,
    )?;
    Ok(prepared(id, endpoint, summary, json!({"name": name})))
}

/// Prepare publishing a firmware image as a ComputeFabric artifact. The image must match the
/// sha256 and size in its manifest (the same check Studio makes before flashing). Publishing
/// only stores bytes on the fabric; flashing stays in Studio.
pub fn prepare_publish_firmware(
    store: &ComputeFabricConfirmations,
    base_url: &str,
    image: &[u8],
    manifest: &crate::firmware::BundledManifest,
    now: Instant,
) -> Result<PreparedAction, String> {
    use base64::Engine as _;
    let endpoint = normalize_endpoint(base_url)?;
    let digest = crate::tools::sha256_hex(image);
    if !digest.eq_ignore_ascii_case(&manifest.sha256) || image.len() as u64 != manifest.size {
        return Err("The firmware image does not match its manifest (sha256 or size); it will not be published.".to_owned());
    }
    if image.is_empty() || image.len() > MAX_FIRMWARE_ARTIFACT {
        return Err(format!(
            "A firmware artifact must be 1 to {MAX_FIRMWARE_ARTIFACT} bytes."
        ));
    }
    let summary = format!(
        "Store firmware {} ({} bytes, sha256 {}) as an artifact on ComputeFabric at {endpoint}. Nodes of the fabric can fetch it; nothing is flashed.",
        manifest.version,
        image.len(),
        &digest[..16.min(digest.len())]
    );
    let action = PendingAction::PublishFirmware {
        data_base64: base64::engine::general_purpose::STANDARD.encode(image),
        sha256: digest.clone(),
        size: image.len() as u64,
        version: manifest.version.clone(),
    };
    let id = store.insert(endpoint.clone(), action, now)?;
    Ok(prepared(
        id,
        endpoint,
        summary,
        json!({"sha256": digest, "size": image.len(), "version": manifest.version}),
    ))
}

const MAX_FIRMWARE_ARTIFACT: usize = 4 * 1024 * 1024;

#[tauri::command]
pub fn compute_fabric_prepare_publish_firmware(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    base_url: String,
) -> Result<PreparedAction, String> {
    let (image, manifest) = crate::firmware::bundled_image();
    prepare_publish_firmware(&state, &base_url, image, &manifest, Instant::now())
}

/// Entity ids of the `wearable` platform devices in a `devices.list` result.
pub fn wearable_entity_ids(devices: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    for device in devices
        .get("wearable")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(id) = device.get("entity_id").and_then(Value::as_str) {
            ids.push(id.to_owned());
        }
        for entity in device
            .get("entities")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = entity
                .as_str()
                .or_else(|| entity.get("entity_id").and_then(Value::as_str));
            if let Some(id) = id {
                ids.push(id.to_owned());
            }
        }
    }
    ids.sort();
    ids.dedup();
    ids.truncate(MAX_WEARABLE_ENTITIES);
    ids
}

const MAX_WEARABLE_ENTITIES: usize = 200;

/// Read-only: the `wearable` devices this fabric holds (`devices.list`) and the home states of
/// their entities (`home.states`). A fabric without the wearable platform answers with none.
pub async fn fetch_wearables(
    client: &Client,
    endpoint: &str,
    token: Option<&str>,
) -> Result<Value, String> {
    let all = call_mutating(
        client,
        endpoint,
        token,
        "devices.list",
        &json!({"fabric": true}),
    )
    .await?;
    let devices: Vec<Value> = all
        .get("wearable")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ids = wearable_entity_ids(&all);
    let states = if ids.is_empty() {
        json!([])
    } else {
        call_mutating(
            client,
            endpoint,
            token,
            "home.states",
            &json!({"entity_id": ids}),
        )
        .await?
    };
    Ok(json!({"endpoint": endpoint, "devices": devices, "states": states}))
}

/// Seconds a node keeps the port closed after `wearable.release` (the contract allows 5..600).
const RELEASE_SECONDS: u64 = 300;

/// Best effort before flashing: ask the fabric to close the USB port of every wearable it holds
/// (`wearable.release {id, seconds}`). Returns the ids that were released; failures are ignored
/// because the fabric may be off or may not hold the board at all.
pub async fn release_wearables(
    client: &Client,
    endpoint: &str,
    token: Option<&str>,
) -> Vec<String> {
    let Ok(all) = call_mutating(
        client,
        endpoint,
        token,
        "devices.list",
        &json!({"fabric": true}),
    )
    .await
    else {
        return Vec::new();
    };
    let ids: Vec<String> = all
        .get("wearable")
        .and_then(Value::as_array)
        .map(|devices| {
            devices
                .iter()
                .filter(|d| d.get("connected").and_then(Value::as_bool) != Some(false))
                .filter_map(|d| d.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mut released = Vec::new();
    for id in ids {
        let args = json!({"id": id, "seconds": RELEASE_SECONDS});
        if call_mutating(client, endpoint, token, "wearable.release", &args)
            .await
            .is_ok()
        {
            released.push(id);
        }
    }
    released
}

/// Synchronous wrapper for the flash job: a missing or invalid URL or an unreachable fabric just
/// means nothing was released.
pub fn release_for_flashing(base_url: &str) -> Vec<String> {
    let Ok(endpoint) = normalize_endpoint(base_url) else {
        return Vec::new();
    };
    let Ok(client) = compute_fabric_client() else {
        return Vec::new();
    };
    tauri::async_runtime::block_on(release_wearables(&client, &endpoint, cf_token().as_deref()))
}

#[tauri::command]
pub async fn compute_fabric_wearables(base_url: String) -> Result<Value, String> {
    let endpoint = normalize_endpoint(&base_url)?;
    let client = compute_fabric_client()?;
    fetch_wearables(&client, &endpoint, cf_token().as_deref()).await
}

fn cf_token() -> Option<String> {
    env::var("CF_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

#[tauri::command]
pub fn compute_fabric_prepare_submit(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    base_url: String,
    request: JobRequest,
) -> Result<PreparedAction, String> {
    prepare_submit(&state, &base_url, &request, Instant::now())
}

#[tauri::command]
pub fn compute_fabric_prepare_cancel(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    base_url: String,
    job_id: String,
) -> Result<PreparedAction, String> {
    prepare_cancel(&state, &base_url, job_id.trim(), Instant::now())
}

#[tauri::command]
pub fn compute_fabric_prepare_pairing_invite(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    base_url: String,
    ttl_s: u64,
) -> Result<PreparedAction, String> {
    prepare_pairing_invite(&state, &base_url, ttl_s, Instant::now())
}

#[tauri::command]
pub fn compute_fabric_prepare_pairing_accept(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    base_url: String,
    invite: String,
    name: String,
) -> Result<PreparedAction, String> {
    prepare_pairing_accept(&state, &base_url, &invite, &name, Instant::now())
}

/// Pairing state and known nodes, read-only.
#[tauri::command]
pub async fn compute_fabric_pairing_overview(base_url: String) -> Result<Value, String> {
    let endpoint = normalize_endpoint(&base_url)?;
    let client = compute_fabric_client()?;
    let token = cf_token();
    let pairing = crate::integrations::call_compute_fabric_read_only(
        &client,
        &endpoint,
        token.as_deref(),
        "pairing.status",
    )
    .await?;
    let nodes = crate::integrations::call_compute_fabric_read_only(
        &client,
        &endpoint,
        token.as_deref(),
        "nodes.list",
    )
    .await
    .unwrap_or(Value::Null);
    Ok(json!({
        "endpoint": endpoint,
        "pairing": pairing.get("result").cloned().unwrap_or(pairing),
        "nodes": nodes.get("result").cloned().unwrap_or(nodes),
    }))
}

#[tauri::command]
pub fn compute_fabric_discard(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    confirmation_id: String,
) {
    state.cancel(&confirmation_id);
}

#[tauri::command]
pub async fn compute_fabric_confirm(
    state: tauri::State<'_, ComputeFabricConfirmations>,
    confirmation_id: String,
) -> Result<ActionResult, String> {
    let (endpoint, action) = state.take(&confirmation_id, Instant::now())?;
    let client = compute_fabric_client()?;
    execute(&client, &endpoint, cf_token().as_deref(), action).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn echo_request() -> JobRequest {
        JobRequest {
            name: "studio echo".into(),
            priority: 0,
            task: JobTask::Echo {
                text: "hello".into(),
            },
            timeout_ms: Some(60_000),
            max_attempts: Some(2),
        }
    }

    #[test]
    fn builds_a_single_builtin_task_spec() {
        let spec = build_job_spec(&echo_request()).unwrap();
        assert_eq!(spec["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(spec["tasks"][0]["id"], "main");
        assert_eq!(
            spec["tasks"][0]["spec"],
            json!({"kind": "builtin", "op": "echo", "args": {"text": "hello"}})
        );
        assert_eq!(
            spec["tasks"][0]["policy"],
            json!({"timeout_ms": 60000, "max_attempts": 2})
        );
        assert_eq!(spec["tasks"][0]["requires"], json!({"slots": 1}));
    }

    #[test]
    fn refuses_unbounded_or_unsupported_requests() {
        let mut request = echo_request();
        request.task = JobTask::Echo {
            text: "x".repeat(MAX_ECHO_BYTES + 1),
        };
        assert!(build_job_spec(&request).is_err());
        request.task = JobTask::Sleep {
            ms: MAX_SLEEP_MS + 1,
        };
        assert!(build_job_spec(&request).is_err());
        request.task = JobTask::Sleep { ms: 10 };
        request.priority = 101;
        assert!(build_job_spec(&request).is_err());
        request.priority = 0;
        request.max_attempts = Some(0);
        assert!(build_job_spec(&request).is_err());
        request.max_attempts = None;
        request.name = "bad\nname".into();
        assert!(build_job_spec(&request).is_err());
        // Programs and wasm modules are not part of the typed request at all.
        let exec = serde_json::from_value::<JobRequest>(
            json!({"name": "x", "task": {"kind": "exec", "program": "cmd"}}),
        );
        assert!(exec.is_err());
        let extra = serde_json::from_value::<JobRequest>(
            json!({"name": "x", "task": {"kind": "sleep", "ms": 5}, "tasks": []}),
        );
        assert!(extra.is_err());
    }

    #[test]
    fn validates_job_ids() {
        assert!(validate_job_id("job-0193c0ffee1234567890abcdef").is_ok());
        assert!(validate_job_id("").is_err());
        assert!(validate_job_id("../etc").is_err());
        assert!(validate_job_id("job 1").is_err());
        assert!(validate_job_id(&"a".repeat(MAX_JOB_ID_LEN + 1)).is_err());
    }

    #[test]
    fn confirmations_are_single_use_bounded_and_expire() {
        let store = ComputeFabricConfirmations::default();
        let now = Instant::now();
        assert!(prepare_submit(&store, "http://192.0.2.1:7878", &echo_request(), now).is_err());
        let prepared =
            prepare_submit(&store, "http://127.0.0.1:7878/", &echo_request(), now).unwrap();
        assert_eq!(prepared.endpoint, "http://127.0.0.1:7878");
        let (endpoint, action) = store.take(&prepared.confirmation_id, now).unwrap();
        assert_eq!(endpoint, "http://127.0.0.1:7878");
        assert!(matches!(action, PendingAction::Submit { .. }));
        assert!(store.take(&prepared.confirmation_id, now).is_err());

        let cancel = prepare_cancel(&store, "http://127.0.0.1:7878", "job-1", now).unwrap();
        assert!(store
            .take(&cancel.confirmation_id, now + CONFIRMATION_TTL)
            .is_err());

        for _ in 0..MAX_PENDING {
            prepare_cancel(&store, "http://127.0.0.1:7878", "job-1", now).unwrap();
        }
        assert!(prepare_cancel(&store, "http://127.0.0.1:7878", "job-1", now).is_err());
        // Expired entries are pruned, so new actions can be prepared later.
        assert!(prepare_cancel(
            &store,
            "http://127.0.0.1:7878",
            "job-1",
            now + CONFIRMATION_TTL
        )
        .is_ok());
    }

    fn serve_once(
        response_status: &'static str,
        response_body: &'static str,
    ) -> (u16, thread::JoinHandle<(String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            let header_end = loop {
                let count = stream.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
                if let Some(position) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break position;
                }
            };
            let headers = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            while request.len() < header_end + 4 + length {
                let count = stream.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
            }
            let body = String::from_utf8_lossy(&request[header_end + 4..header_end + 4 + length])
                .to_string();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 {response_status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                        response_body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            (headers, body)
        });
        (port, handle)
    }

    #[test]
    fn submits_the_prepared_spec_with_the_token() {
        let (port, server) = serve_once(
            "200 OK",
            r#"{"ok":true,"result":{"id":"job-00000000017f00aabbccddeeff0011"}}"#,
        );
        let spec = build_job_spec(&echo_request()).unwrap();
        let result = tauri::async_runtime::block_on(execute(
            &Client::new(),
            &format!("http://127.0.0.1:{port}"),
            Some("operator-token"),
            PendingAction::Submit { spec: spec.clone() },
        ))
        .unwrap();
        let (headers, body) = server.join().unwrap();
        assert!(headers.starts_with("post /api/v1/jobs.submit "));
        assert!(headers.contains("authorization: bearer operator-token"));
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"spec": spec})
        );
        assert_eq!(
            result,
            ActionResult {
                action: "submitted".into(),
                job_id: "job-00000000017f00aabbccddeeff0011".into(),
                detail: None,
            }
        );
    }

    #[test]
    fn cancel_requires_a_positive_confirmation_from_the_fabric() {
        let (port, server) = serve_once(
            "200 OK",
            r#"{"ok":true,"result":{"id":"job-1","cancelled":true}}"#,
        );
        let result = tauri::async_runtime::block_on(execute(
            &Client::new(),
            &format!("http://127.0.0.1:{port}"),
            None,
            PendingAction::Cancel { id: "job-1".into() },
        ))
        .unwrap();
        let (headers, body) = server.join().unwrap();
        assert!(headers.starts_with("post /api/v1/jobs.cancel "));
        assert!(!headers.contains("authorization"));
        assert_eq!(body, r#"{"id":"job-1"}"#);
        assert_eq!(result.action, "cancelled");

        let (port, server) = serve_once(
            "403 Forbidden",
            r#"{"ok":false,"error":{"code":"forbidden","message":"needs operator"}}"#,
        );
        let error = tauri::async_runtime::block_on(execute(
            &Client::new(),
            &format!("http://127.0.0.1:{port}"),
            None,
            PendingAction::Cancel { id: "job-1".into() },
        ))
        .unwrap_err();
        server.join().unwrap();
        assert!(error.contains("forbidden"), "{error}");
    }

    #[test]
    fn pairing_actions_are_validated_before_confirmation() {
        let store = ComputeFabricConfirmations::default();
        let now = Instant::now();
        assert!(prepare_pairing_invite(&store, "http://127.0.0.1:7878", 0, now).is_err());
        assert!(prepare_pairing_invite(&store, "http://example.com:7878", 600, now).is_err());
        let invite = prepare_pairing_invite(&store, "http://127.0.0.1:7878", 600, now).unwrap();
        assert!(invite.summary.contains("10 minute"));
        assert!(prepare_pairing_accept(&store, "http://127.0.0.1:7878", "", "node", now).is_err());
        assert!(prepare_pairing_accept(
            &store,
            "http://127.0.0.1:7878",
            "cf-invite",
            "bad\u{7}",
            now
        )
        .is_err());
        let accept = prepare_pairing_accept(
            &store,
            "http://127.0.0.1:7878",
            " cf-invite ",
            "studio",
            now,
        )
        .unwrap();
        let (_, action) = store.take(&accept.confirmation_id, now).unwrap();
        assert_eq!(
            action,
            PendingAction::PairingAccept {
                invite: "cf-invite".into(),
                name: "studio".into()
            }
        );
    }

    fn manifest_for(image: &[u8]) -> crate::firmware::BundledManifest {
        crate::firmware::BundledManifest {
            version: "0.4.0".into(),
            sha256: crate::tools::sha256_hex(image),
            size: image.len() as u64,
            source_commit: "abc".into(),
            board: "nano-rp2040-connect".into(),
        }
    }

    #[test]
    fn publishing_firmware_checks_the_manifest_and_needs_confirmation() {
        let store = ComputeFabricConfirmations::default();
        let now = Instant::now();
        let image = vec![7_u8; 300];
        let mut manifest = manifest_for(&image);
        let prepared =
            prepare_publish_firmware(&store, "http://127.0.0.1:7878", &image, &manifest, now)
                .unwrap();
        assert!(prepared.summary.contains("nothing is flashed"));
        assert_eq!(prepared.request["sha256"], manifest.sha256);
        let (_, action) = store.take(&prepared.confirmation_id, now).unwrap();
        assert!(matches!(
            action,
            PendingAction::PublishFirmware { size: 300, .. }
        ));
        // The bundled image really matches its manifest, so the shipped path works.
        let (bundled, bundled_manifest) = crate::firmware::bundled_image();
        assert!(prepare_publish_firmware(
            &store,
            "http://127.0.0.1:7878",
            bundled,
            &bundled_manifest,
            now
        )
        .is_ok());
        // A tampered image, a wrong size and a remote endpoint are refused before anything is stored.
        manifest.sha256 = "0".repeat(64);
        assert!(
            prepare_publish_firmware(&store, "http://127.0.0.1:7878", &image, &manifest, now)
                .is_err()
        );
        let mut manifest = manifest_for(&image);
        manifest.size += 1;
        assert!(
            prepare_publish_firmware(&store, "http://127.0.0.1:7878", &image, &manifest, now)
                .is_err()
        );
        assert!(prepare_publish_firmware(
            &store,
            "http://example.com:7878",
            &image,
            &manifest_for(&image),
            now
        )
        .is_err());
    }

    #[test]
    fn publish_uploads_base64_and_verifies_the_stored_size() {
        let image = vec![1_u8, 2, 3, 4, 5];
        let manifest = manifest_for(&image);
        let store = ComputeFabricConfirmations::default();
        let now = Instant::now();
        let prepared =
            prepare_publish_firmware(&store, "http://127.0.0.1:1", &image, &manifest, now).unwrap();
        let (_, action) = store.take(&prepared.confirmation_id, now).unwrap();

        let (port, server) = serve_once(
            "200 OK",
            r#"{"ok":true,"result":{"hash":"b3hash","size":5}}"#,
        );
        let result = tauri::async_runtime::block_on(execute(
            &compute_fabric_client().unwrap(),
            &format!("http://127.0.0.1:{port}"),
            Some("tok"),
            action.clone(),
        ))
        .unwrap();
        let (headers, body) = server.join().unwrap();
        assert!(headers.contains("post /api/v1/artifacts.put"));
        assert!(headers.contains("authorization: bearer tok"));
        assert_eq!(body, r#"{"data_base64":"AQIDBAU="}"#);
        assert_eq!(result.action, "published");
        assert_eq!(result.detail.unwrap()["artifact_hash"], "b3hash");

        let (port, server) = serve_once(
            "200 OK",
            r#"{"ok":true,"result":{"hash":"b3hash","size":4}}"#,
        );
        let error = tauri::async_runtime::block_on(execute(
            &compute_fabric_client().unwrap(),
            &format!("http://127.0.0.1:{port}"),
            None,
            action,
        ))
        .unwrap_err();
        server.join().unwrap();
        assert!(error.contains("not trusted"));
    }

    #[test]
    fn finds_entities_of_wearable_devices_only() {
        let devices = json!({
            "wemo": [{"entity_id": "switch.plug"}],
            "wearable": [
                {"id": "w1", "entities": ["sensor.arp_accel_x", {"entity_id": "binary_sensor.arp_motion"}]},
                {"id": "w2", "entity_id": "sensor.arp_accel_x"}
            ]
        });
        assert_eq!(
            wearable_entity_ids(&devices),
            vec!["binary_sensor.arp_motion", "sensor.arp_accel_x"]
        );
        assert!(wearable_entity_ids(&json!({"wemo": []})).is_empty());
    }

    #[test]
    fn lists_wearables_then_reads_their_home_states() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let replies = [
            r#"{"ok":true,"result":{"wearable":[{"id":"w1","entities":["sensor.arp_accel_x"]}],"wemo":[]}}"#,
            r#"{"ok":true,"result":[{"entity_id":"sensor.arp_accel_x","state":"0.98"}]}"#,
        ];
        let server = thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut chunk = [0_u8; 1024];
                loop {
                    let count = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..count]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                seen.push(String::from_utf8_lossy(&request).to_string());
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                            reply.len()
                        )
                        .as_bytes(),
                    )
                    .unwrap();
            }
            seen
        });
        let out = tauri::async_runtime::block_on(fetch_wearables(
            &compute_fabric_client().unwrap(),
            &format!("http://127.0.0.1:{port}"),
            None,
        ))
        .unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0]
            .to_ascii_lowercase()
            .contains("post /api/v1/devices.list"));
        assert!(seen[1]
            .to_ascii_lowercase()
            .contains("post /api/v1/home.states"));
        assert!(seen[1].contains(r#"{"entity_id":["sensor.arp_accel_x"]}"#));
        assert_eq!(out["devices"][0]["id"], "w1");
        assert_eq!(out["states"][0]["state"], "0.98");
    }

    #[test]
    fn releases_connected_wearables_for_flashing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let replies = [
            r#"{"ok":true,"result":{"wearable":[{"id":"w1"},{"id":"w2","connected":false}]}}"#,
            r#"{"ok":true,"result":{"released":true}}"#,
        ];
        let server = thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut chunk = [0_u8; 1024];
                loop {
                    let count = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..count]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                seen.push(String::from_utf8_lossy(&request).to_string());
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                            reply.len()
                        )
                        .as_bytes(),
                    )
                    .unwrap();
            }
            seen
        });
        let released = tauri::async_runtime::block_on(release_wearables(
            &compute_fabric_client().unwrap(),
            &format!("http://127.0.0.1:{port}"),
            None,
        ));
        let seen = server.join().unwrap();
        assert_eq!(released, vec!["w1"]);
        assert!(seen[1]
            .to_ascii_lowercase()
            .contains("post /api/v1/wearable.release"));
        assert!(seen[1].contains(r#""id":"w1""#) && seen[1].contains(r#""seconds":300"#));
    }

    #[test]
    fn release_for_flashing_ignores_bad_or_unreachable_fabric() {
        assert!(release_for_flashing("not a url").is_empty());
        assert!(release_for_flashing("http://127.0.0.1:9").is_empty());
    }
}
