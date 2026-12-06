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
    Submit { spec: Value },
    Cancel { id: String },
    PairingInvite { ttl_s: u64 },
    PairingAccept { invite: String, name: String },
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
            let result =
                call_mutating(client, endpoint, token, "pairing.invite", &json!({"ttl_s": ttl_s}))
                    .await?;
            Ok(ActionResult {
                action: "invited".into(),
                job_id: String::new(),
                detail: Some(result),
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
    let id = store.insert(endpoint.clone(), PendingAction::PairingInvite { ttl_s }, now)?;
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
    if invite.is_empty() || invite.len() > MAX_INVITE_CHARS || invite.chars().any(char::is_control) {
        return Err("Paste a ComputeFabric invite.".to_owned());
    }
    if name.is_empty() || !is_safe_name(name) {
        return Err(format!("Give this node a name of at most {MAX_NAME_CHARS} characters."));
    }
    let summary = format!(
        "Join the fabric from the pasted invite as \"{name}\" using the node at {endpoint}. This node will then trust and accept work from that fabric."
    );
    let id = store.insert(
        endpoint.clone(),
        PendingAction::PairingAccept { invite: invite.to_owned(), name: name.to_owned() },
        now,
    )?;
    Ok(prepared(id, endpoint, summary, json!({"name": name})))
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
        assert!(prepare_pairing_accept(&store, "http://127.0.0.1:7878", "cf-invite", "bad\u{7}", now).is_err());
        let accept = prepare_pairing_accept(&store, "http://127.0.0.1:7878", " cf-invite ", "studio", now).unwrap();
        let (_, action) = store.take(&accept.confirmation_id, now).unwrap();
        assert_eq!(action, PendingAction::PairingAccept { invite: "cf-invite".into(), name: "studio".into() });
    }
}
