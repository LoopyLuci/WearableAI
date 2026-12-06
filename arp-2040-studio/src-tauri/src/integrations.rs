use reqwest::{Client, Url};
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::env;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Deserialize)]
struct HubControl {
    url: String,
    token: String,
}

/// Catalog, plan, and unload calls are metadata operations and should answer quickly; a short
/// bound keeps the Models screen responsive when the hub is busy or wedged.
const MODEL_METADATA_TIMEOUT: Duration = Duration::from_secs(20);
/// Loading and bounded generation can be slow on weaker hosts, so they get a longer bound.
const MODEL_WORK_TIMEOUT: Duration = Duration::from_secs(300);

struct HubConnection {
    client: Client,
    base_url: String,
    token: String,
    metadata_timeout: Duration,
}

fn hub_request_error(error: reqwest::Error, what: &str, timeout: Duration) -> String {
    if error.is_timeout() {
        format!(
            "{what} did not respond within {} s; the hub may be busy loading a model. Try again shortly.",
            timeout.as_secs()
        )
    } else {
        format!("Could not reach {what}: {error}")
    }
}

impl HubConnection {
    fn discover() -> Result<Self, String> {
        let env_url = env::var("MODELMISTRESS_URL").ok();
        let env_token = env::var("MODELMISTRESS_TOKEN").ok();
        let (base_url, token) = match env_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(url) => (
                url.to_owned(),
                env_token
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        "MODELMISTRESS_URL is set without MODELMISTRESS_TOKEN.".to_owned()
                    })?,
            ),
            None => {
                let path = control_file_path()?;
                let contents = std::fs::read_to_string(&path).map_err(|error| {
                    format!(
                        "Could not read ModelMistress control file {}: {error}",
                        path.display()
                    )
                })?;
                let control: HubControl = serde_json::from_str(&contents)
                    .map_err(|error| format!("ModelMistress control file is invalid: {error}"))?;
                (control.url, control.token)
            }
        };

        validate_loopback_url(&base_url)?;
        if token.trim().is_empty() {
            return Err("ModelMistress control file has no API token.".to_owned());
        }

        let client = Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(MODEL_WORK_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("Could not create ModelMistress HTTP client: {error}"))?;

        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
            metadata_timeout: MODEL_METADATA_TIMEOUT,
        })
    }

    async fn get_protocols(&self) -> Result<Value, String> {
        let response = self
            .client
            .get(format!("{}/v1/protocols", self.base_url))
            .bearer_auth(&self.token)
            .timeout(self.metadata_timeout)
            .send()
            .await
            .map_err(|error| {
                hub_request_error(error, "ModelMistress protocol API", self.metadata_timeout)
            })?;
        reject_redirect(response, "ModelMistress protocol API")?
            .error_for_status()
            .map_err(|error| format!("ModelMistress protocol API rejected the request: {error}"))?
            .json()
            .await
            .map_err(|error| format!("ModelMistress returned invalid protocol data: {error}"))
    }

    async fn get_models(&self) -> Result<Value, String> {
        let response = self
            .client
            .get(format!("{}/v1/models", self.base_url))
            .bearer_auth(&self.token)
            .timeout(self.metadata_timeout)
            .send()
            .await
            .map_err(|error| {
                hub_request_error(error, "ModelMistress model catalog", self.metadata_timeout)
            })?;
        reject_redirect(response, "ModelMistress model catalog")?
            .error_for_status()
            .map_err(|error| format!("ModelMistress model catalog rejected the request: {error}"))?
            .json()
            .await
            .map_err(|error| format!("ModelMistress returned invalid model catalog data: {error}"))
    }

    async fn check_protocols(&self) -> Result<Value, String> {
        let response = self
            .client
            .post(format!("{}/v1/protocols/check", self.base_url))
            .bearer_auth(&self.token)
            .json(&serde_json::json!({}))
            .send()
            .await
            .map_err(|error| format!("Could not reach ModelMistress protocol checks: {error}"))?;
        reject_redirect(response, "ModelMistress protocol checks")?
            .error_for_status()
            .map_err(|error| {
                format!("ModelMistress protocol checks rejected the request: {error}")
            })?
            .json()
            .await
            .map_err(|error| format!("ModelMistress returned invalid protocol-check data: {error}"))
    }

    async fn call_owner_operation(&self, operation: &str, args: &Value) -> Result<Value, String> {
        if !matches!(operation, "model.plan" | "model.load" | "model.unload") {
            return Err("Unsupported ModelMistress owner operation.".to_owned());
        }
        let timeout = if operation == "model.load" {
            MODEL_WORK_TIMEOUT
        } else {
            self.metadata_timeout
        };
        let response = self
            .client
            .post(format!("{}/v1/call/{operation}", self.base_url))
            .bearer_auth(&self.token)
            .json(args)
            .timeout(timeout)
            .send()
            .await
            .map_err(|error| {
                hub_request_error(error, &format!("ModelMistress {operation}"), timeout)
            })?;
        let status = response.status();
        let envelope = reject_redirect(response, "ModelMistress owner operation")?
            .json::<Value>()
            .await
            .map_err(|error| {
                format!("ModelMistress returned invalid {operation} response data: {error}")
            })?;
        if !status.is_success() {
            let message = envelope
                .get("error")
                .and_then(|error| error.get("message").or(Some(error)))
                .and_then(Value::as_str)
                .unwrap_or("request rejected");
            return Err(format!(
                "ModelMistress {operation} returned HTTP {status}: {message}"
            ));
        }
        envelope
            .get("result")
            .cloned()
            .ok_or_else(|| format!("ModelMistress {operation} response has no result."))
    }

    async fn complete_chat(&self, body: &Value) -> Result<Value, String> {
        let response = self
            .client
            .post(format!("{}/v1/chat/completions", self.base_url))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await
            .map_err(|error| {
                hub_request_error(error, "ModelMistress inference API", MODEL_WORK_TIMEOUT)
            })?;
        let status = response.status();
        if status.is_redirection() {
            return Err("ModelMistress inference redirects are refused.".to_owned());
        }
        if response
            .content_length()
            .is_some_and(|length| length > 1_048_576)
        {
            return Err("ModelMistress inference response exceeded the 1 MiB limit.".to_owned());
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| format!("Could not read ModelMistress inference response: {error}"))?;
        if bytes.len() > 1_048_576 {
            return Err("ModelMistress inference response exceeded the 1 MiB limit.".to_owned());
        }
        let envelope: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("ModelMistress returned invalid inference JSON: {error}"))?;
        if !status.is_success() {
            let message = envelope
                .get("error")
                .and_then(|error| error.get("message").or(Some(error)))
                .and_then(Value::as_str)
                .unwrap_or("request rejected");
            return Err(format!(
                "ModelMistress inference returned HTTP {status}: {message}"
            ));
        }
        Ok(envelope)
    }
}

fn reject_redirect(
    response: reqwest::Response,
    operation: &str,
) -> Result<reqwest::Response, String> {
    if response.status().is_redirection() {
        return Err(format!("{operation} redirects are refused."));
    }
    Ok(response)
}

fn control_file_path() -> Result<PathBuf, String> {
    if let Some(home) = env::var_os("MM_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home).join("control.json"));
    }
    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(local_app_data)
            .join("ModelMistress")
            .join("control.json"));
    }
    if let Some(home) = env::var_os("HOME") {
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("ModelMistress")
            .join("control.json"));
    }
    Err("Could not locate ModelMistress control.json; set MM_HOME or MODELMISTRESS_URL and MODELMISTRESS_TOKEN.".to_owned())
}

fn validate_loopback_url(value: &str) -> Result<(), String> {
    validate_local_http_url(value, "ModelMistress")
}

pub(crate) fn validate_local_http_url(value: &str, integration: &str) -> Result<(), String> {
    let url =
        Url::parse(value).map_err(|error| format!("{integration} URL is invalid: {error}"))?;
    let is_loopback = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .map(|address| address.is_loopback())
                .unwrap_or(false)
    });
    if url.scheme() != "http"
        || !is_loopback
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return Err(format!("{integration} API must be a plain HTTP loopback URL with no credentials, query, or path."));
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeFabricStatus {
    endpoint: String,
    node_name: String,
    node_id: String,
    peer_count: usize,
    linked_peer_count: usize,
    peers: Vec<ComputeFabricPeer>,
    link_count: usize,
    uptime_ms: u64,
    transferd_name: Option<String>,
    transferd_version: Option<String>,
    transferd_connection_count: Option<usize>,
    transferd_relay_count: Option<usize>,
    resources: ComputeFabricResources,
    jobs: Vec<ComputeFabricJob>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ComputeFabricResources {
    hardware_cpu_threads: u64,
    hardware_memory_mb: u64,
    hardware_gpu_count: usize,
    free_cpu_threads: u64,
    free_memory_mb: u64,
    free_gpu_count: usize,
    free_slots: u64,
    offered_cpu_threads: u64,
    offered_memory_mb: u64,
    offered_slots: u64,
    offer_mode: String,
    offer_paused: bool,
    cpu_used_pct: Option<f64>,
    memory_available_mb: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ComputeFabricJob {
    id: String,
    name: String,
    phase: String,
    task_count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeFabricOperation {
    name: String,
    summary: String,
    mutates: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferdBridgeControl {
    version: u64,
    host: String,
    port: u16,
    token: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferdStatusSummary {
    identity_ready: bool,
    node_name: String,
    node_id: String,
    listener_active: bool,
    listener_port: Option<u16>,
    relay_configured: bool,
    relay_state: String,
    session_count: usize,
    ready_peer_count: usize,
    route_count: usize,
    routes_up: usize,
    peers: Vec<TransferdPeer>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferdPeer {
    node_id: String,
    name: String,
    state: String,
    services: Vec<String>,
    route_count: usize,
    routes_up: usize,
    routes: Vec<TransferdRoute>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferdRoute {
    kind: String,
    up: bool,
    rtt_ms: Option<f64>,
    loss: Option<f64>,
    mbps: Option<f64>,
    sent_bytes: u64,
    received_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInventory {
    base: String,
    pub(crate) total_count: usize,
    pub(crate) loaded_count: usize,
    unloaded_count: usize,
    unreported_state_count: usize,
    models: Vec<ModelInventoryEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelLoadResult {
    model_id: String,
    context_length: u32,
    load_ms: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInferenceResult {
    model_id: String,
    text: String,
    completion_tokens: Option<u64>,
    duration_ms: Option<u64>,
    tokens_per_second: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelInventoryEntry {
    id: String,
    owned_by: String,
    loaded: Option<bool>,
    input_modalities: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ComputeFabricPeer {
    name: String,
    node_id: String,
    linked: bool,
    alive: bool,
    rtt_ms: Option<f64>,
}

fn project_compute_fabric_status(
    endpoint: &str,
    envelope: &Value,
    resources_envelope: &Value,
    jobs_envelope: &Value,
) -> Result<ComputeFabricStatus, String> {
    if envelope.get("ok").and_then(Value::as_bool) != Some(true) {
        let message = envelope
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("the API returned an unsuccessful response");
        return Err(format!("ComputeFabric status request failed: {message}"));
    }

    let result = envelope
        .get("result")
        .ok_or_else(|| "ComputeFabric status response has no result.".to_owned())?;
    let node_name = result
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "ComputeFabric status response has no node name.".to_owned())?;
    let node_id = result
        .get("node_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "ComputeFabric status response has no node id.".to_owned())?;
    let peers = result
        .get("peers")
        .and_then(Value::as_array)
        .ok_or_else(|| "ComputeFabric status response has an invalid peers list.".to_owned())?;
    let links = result
        .get("links")
        .and_then(Value::as_array)
        .ok_or_else(|| "ComputeFabric status response has an invalid links list.".to_owned())?;
    let uptime_ms = result
        .get("uptime_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| "ComputeFabric status response has an invalid uptime.".to_owned())?;
    let peers = peers
        .iter()
        .map(|peer| {
            let name = peer.get("name").and_then(Value::as_str).ok_or_else(|| {
                "ComputeFabric status response has an invalid peer name.".to_owned()
            })?;
            let node_id = peer
                .get("node_id")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "ComputeFabric status response has an invalid peer id.".to_owned()
                })?;
            let linked = peer.get("linked").and_then(Value::as_bool).ok_or_else(|| {
                "ComputeFabric status response has an invalid peer link state.".to_owned()
            })?;
            let alive = peer.get("alive").and_then(Value::as_bool).ok_or_else(|| {
                "ComputeFabric status response has an invalid peer liveness state.".to_owned()
            })?;
            let rtt_ms = match peer.get("rtt_ms") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_f64()
                        .filter(|rtt| rtt.is_finite() && *rtt >= 0.0)
                        .ok_or_else(|| {
                            "ComputeFabric status response has an invalid peer RTT.".to_owned()
                        })?,
                ),
            };
            Ok::<ComputeFabricPeer, String>(ComputeFabricPeer {
                name: name.to_owned(),
                node_id: node_id.to_owned(),
                linked,
                alive,
                rtt_ms,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let linked_peer_count = peers.iter().filter(|peer| peer.linked).count();
    let overlay = result.get("overlay").and_then(Value::as_object);

    Ok(ComputeFabricStatus {
        endpoint: endpoint.to_owned(),
        node_name: node_name.to_owned(),
        node_id: node_id.to_owned(),
        peer_count: peers.len(),
        linked_peer_count,
        peers,
        link_count: links.len(),
        uptime_ms,
        transferd_name: overlay
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        transferd_version: overlay
            .and_then(|value| value.get("version"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        transferd_connection_count: overlay
            .and_then(|value| value.get("connects"))
            .and_then(Value::as_array)
            .map(Vec::len),
        transferd_relay_count: overlay
            .and_then(|value| value.get("relays"))
            .and_then(Value::as_array)
            .map(Vec::len),
        resources: project_compute_fabric_resources(resources_envelope)?,
        jobs: project_compute_fabric_jobs(jobs_envelope)?,
    })
}

fn operation_result<'a>(envelope: &'a Value, operation: &str) -> Result<&'a Value, String> {
    if envelope.get("ok").and_then(Value::as_bool) != Some(true) {
        let message = envelope
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("the API returned an unsuccessful response");
        return Err(format!(
            "ComputeFabric {operation} request failed: {message}"
        ));
    }
    envelope
        .get("result")
        .ok_or_else(|| format!("ComputeFabric {operation} response has no result."))
}

fn required_u64(value: &Value, key: &str, operation: &str) -> Result<u64, String> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("ComputeFabric {operation} response has an invalid {key}."))
}

fn required_gpu_count(value: &Value, key: &str, operation: &str) -> Result<usize, String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::len)
        .ok_or_else(|| format!("ComputeFabric {operation} response has an invalid {key}."))
}

fn optional_u64(value: &Value, key: &str, operation: &str) -> Result<Option<u64>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("ComputeFabric {operation} response has an invalid {key}.")),
    }
}

fn project_compute_fabric_resources(envelope: &Value) -> Result<ComputeFabricResources, String> {
    let result = operation_result(envelope, "resources.get")?;
    let hardware = result
        .get("hardware")
        .ok_or_else(|| "ComputeFabric resources.get response has no hardware.".to_owned())?;
    let free = result
        .get("free")
        .ok_or_else(|| "ComputeFabric resources.get response has no free resources.".to_owned())?;
    let offer = result
        .get("offer")
        .ok_or_else(|| "ComputeFabric resources.get response has no resource offer.".to_owned())?;
    let live = result
        .get("live")
        .ok_or_else(|| "ComputeFabric resources.get response has no live metrics.".to_owned())?;
    let offer_mode = offer.get("mode").and_then(Value::as_str).ok_or_else(|| {
        "ComputeFabric resources.get response has an invalid offer mode.".to_owned()
    })?;
    let offer_paused = offer
        .get("paused")
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            "ComputeFabric resources.get response has an invalid offer paused state.".to_owned()
        })?;
    let cpu_used_pct = match live.get("cpu_used_pct") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0)
                .ok_or_else(|| {
                    "ComputeFabric resources.get response has an invalid CPU usage metric."
                        .to_owned()
                })?,
        ),
    };

    Ok(ComputeFabricResources {
        hardware_cpu_threads: required_u64(hardware, "cpu_threads", "resources.get")?,
        hardware_memory_mb: required_u64(hardware, "memory_mb", "resources.get")?,
        hardware_gpu_count: required_gpu_count(hardware, "gpus", "resources.get")?,
        free_cpu_threads: required_u64(free, "cpu_threads", "resources.get")?,
        free_memory_mb: required_u64(free, "memory_mb", "resources.get")?,
        free_gpu_count: required_gpu_count(free, "gpus", "resources.get")?,
        free_slots: required_u64(free, "slots", "resources.get")?,
        offered_cpu_threads: required_u64(offer, "cpu_threads", "resources.get")?,
        offered_memory_mb: required_u64(offer, "memory_mb", "resources.get")?,
        offered_slots: required_u64(offer, "slots", "resources.get")?,
        offer_mode: offer_mode.to_owned(),
        offer_paused,
        cpu_used_pct,
        memory_available_mb: optional_u64(live, "memory_available_mb", "resources.get")?,
    })
}

fn project_compute_fabric_jobs(envelope: &Value) -> Result<Vec<ComputeFabricJob>, String> {
    let result = operation_result(envelope, "jobs.list")?;
    let jobs = result
        .as_array()
        .ok_or_else(|| "ComputeFabric jobs.list response has an invalid job list.".to_owned())?;
    jobs.iter()
        .map(|job| {
            let id = job
                .get("id")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "ComputeFabric jobs.list contains a job without an id.".to_owned()
                })?;
            let name = job
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("ComputeFabric job {id} has an invalid name."))?;
            let phase = job
                .get("phase")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("ComputeFabric job {id} has an invalid phase."))?;
            let task_count = match job.get("tasks") {
                Some(Value::Array(tasks)) => tasks.len(),
                Some(Value::Object(tasks)) => tasks.len(),
                _ => return Err(format!("ComputeFabric job {id} has an invalid task list.")),
            };
            Ok(ComputeFabricJob {
                id: id.to_owned(),
                name: name.to_owned(),
                phase: phase.to_owned(),
                task_count,
            })
        })
        .collect()
}

fn project_compute_fabric_operations(
    envelope: &Value,
) -> Result<Vec<ComputeFabricOperation>, String> {
    let operations = operation_result(envelope, "operation catalog")?
        .as_array()
        .ok_or_else(|| {
            "ComputeFabric operation catalog has an invalid operation list.".to_owned()
        })?;
    let mut operations = operations
        .iter()
        .map(|operation| {
            let name = operation
                .get("name")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "ComputeFabric operation catalog contains an operation without a name."
                        .to_owned()
                })?;
            let summary = operation
                .get("summary")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    format!("ComputeFabric operation catalog entry {name} has no summary.")
                })?;
            let mutates = operation
                .get("mutates")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    format!("ComputeFabric operation catalog entry {name} has invalid mutation metadata.")
                })?;
            Ok::<ComputeFabricOperation, String>(ComputeFabricOperation {
                name: name.to_owned(),
                summary: summary.to_owned(),
                mutates,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    operations.sort_by(|left, right| {
        left.mutates
            .cmp(&right.mutates)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(operations)
}

fn project_transferd_status(envelope: &Value) -> Result<TransferdStatusSummary, String> {
    let result = operation_result(envelope, "Transferd status")?;
    let identity = result
        .get("identity")
        .ok_or_else(|| "Transferd status has no identity summary.".to_owned())?;
    let identity_ready = identity
        .get("ready")
        .and_then(Value::as_bool)
        .ok_or_else(|| "Transferd status has an invalid identity readiness field.".to_owned())?;
    let node_name = identity
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "Transferd status has an invalid node name.".to_owned())?;
    let node_id = identity
        .get("nodeId")
        .and_then(Value::as_str)
        .ok_or_else(|| "Transferd status has an invalid node id.".to_owned())?;
    let listener = result
        .get("listener")
        .ok_or_else(|| "Transferd status has no listener summary.".to_owned())?;
    let listener_active = listener
        .get("active")
        .and_then(Value::as_bool)
        .ok_or_else(|| "Transferd status has an invalid listener state.".to_owned())?;
    let listener_port = match listener.get("port") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let port = value
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port > 0)
                .ok_or_else(|| "Transferd status has an invalid listener port.".to_owned())?;
            Some(port)
        }
    };
    if listener_active && listener_port.is_none() {
        return Err("Transferd status marks a listener active without a port.".to_owned());
    }

    let relay = result
        .get("relay")
        .ok_or_else(|| "Transferd status has no relay summary.".to_owned())?;
    let relay_configured = relay
        .get("configured")
        .and_then(Value::as_bool)
        .ok_or_else(|| "Transferd status has an invalid relay configuration state.".to_owned())?;
    let relay_state = relay
        .get("state")
        .and_then(Value::as_str)
        .ok_or_else(|| "Transferd status has an invalid relay state.".to_owned())?;
    let peers = result
        .get("peers")
        .and_then(Value::as_array)
        .ok_or_else(|| "Transferd status has an invalid peer list.".to_owned())?;
    let peers = peers
        .iter()
        .map(|peer| {
            let node_id = peer
                .get("nodeId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Transferd status contains a peer without a node id.".to_owned())?;
            let name = peer
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Transferd peer {node_id} has an invalid name."))?;
            let state = peer
                .get("state")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Transferd peer {node_id} has an invalid state."))?;
            let services = peer
                .get("services")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("Transferd peer {node_id} has an invalid service list."))?
                .iter()
                .map(|service| {
                    service.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("Transferd peer {node_id} has an invalid service name.")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let routes = peer
                .get("routes")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("Transferd peer {node_id} has an invalid route list."))?;
            let routes = routes
                .iter()
                .map(|route| {
                    let kind = route
                        .get("kind")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            format!("Transferd peer {node_id} has a route without a type.")
                        })?;
                    let up = route.get("up").and_then(Value::as_bool).ok_or_else(|| {
                        format!("Transferd peer {node_id} has a route with invalid state.")
                    })?;
                    let sent_bytes =
                        route
                            .get("sentBytes")
                            .and_then(Value::as_u64)
                            .ok_or_else(|| {
                                format!("Transferd peer {node_id} has invalid route byte counts.")
                            })?;
                    let received_bytes = route
                        .get("receivedBytes")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            format!("Transferd peer {node_id} has invalid route byte counts.")
                        })?;
                    let rtt_ms = transferd_metric(route, "rttMs", node_id)?;
                    let loss = transferd_metric(route, "loss", node_id)?;
                    if loss.is_some_and(|value| value > 1.0) {
                        return Err(format!(
                            "Transferd peer {node_id} has an invalid route loss metric."
                        ));
                    }
                    let mbps = transferd_metric(route, "mbps", node_id)?;
                    Ok::<TransferdRoute, String>(TransferdRoute {
                        kind: kind.to_owned(),
                        up,
                        rtt_ms,
                        loss,
                        mbps,
                        sent_bytes,
                        received_bytes,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let routes_up = routes.iter().filter(|route| route.up).count();
            Ok::<TransferdPeer, String>(TransferdPeer {
                node_id: node_id.to_owned(),
                name: name.to_owned(),
                state: state.to_owned(),
                services,
                route_count: routes.len(),
                routes_up,
                routes,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let session_count = required_usize(result, "sessionCount", "Transferd status")?;
    let ready_peer_count = required_usize(result, "readyPeerCount", "Transferd status")?;
    let route_count = required_usize(result, "routeCount", "Transferd status")?;
    let routes_up = required_usize(result, "routesUp", "Transferd status")?;
    let actual_ready_peer_count = peers.iter().filter(|peer| peer.state == "ready").count();
    let actual_route_count: usize = peers.iter().map(|peer| peer.route_count).sum();
    let actual_routes_up: usize = peers.iter().map(|peer| peer.routes_up).sum();
    if session_count != peers.len()
        || ready_peer_count != actual_ready_peer_count
        || route_count != actual_route_count
        || routes_up != actual_routes_up
    {
        return Err(
            "Transferd status summary counts do not match its peer and route data.".to_owned(),
        );
    }

    Ok(TransferdStatusSummary {
        identity_ready,
        node_name: node_name.to_owned(),
        node_id: node_id.to_owned(),
        listener_active,
        listener_port,
        relay_configured,
        relay_state: relay_state.to_owned(),
        session_count,
        ready_peer_count,
        route_count,
        routes_up,
        peers,
    })
}

fn transferd_metric(route: &Value, key: &str, peer_id: &str) -> Result<Option<f64>, String> {
    match route.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|metric| metric.is_finite() && *metric >= 0.0)
            .map(Some)
            .ok_or_else(|| format!("Transferd peer {peer_id} has an invalid route {key} metric.")),
    }
}

fn required_usize(value: &Value, key: &str, context: &str) -> Result<usize, String> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|number| usize::try_from(number).ok())
        .ok_or_else(|| format!("{context} has an invalid {key}."))
}

fn project_model_inventory(base: &str, response: &Value) -> Result<ModelInventory, String> {
    let models = response
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "ModelMistress model catalog has an invalid data list.".to_owned())?;
    let mut models = models
        .iter()
        .map(|model| {
            let id = model
                .get("id")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "ModelMistress catalog contains a model without an id.".to_owned()
                })?;
            let owned_by = model
                .get("owned_by")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("ModelMistress catalog entry {id} has no owner/source."))?;
            let loaded = match model.get("meta") {
                None | Some(Value::Null) => None,
                Some(Value::Object(meta)) => match meta.get("loaded") {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(value.as_bool().ok_or_else(|| {
                        format!("ModelMistress catalog entry {id} has invalid loaded state.")
                    })?),
                },
                Some(_) => {
                    return Err(format!(
                        "ModelMistress catalog entry {id} has invalid metadata."
                    ))
                }
            };
            let input_modalities = match model.get("input_modalities") {
                None | Some(Value::Null) => None,
                Some(Value::Array(values)) => Some(
                    values
                        .iter()
                        .map(|value| {
                            value.as_str().map(str::to_owned).ok_or_else(|| {
                                format!(
                                    "ModelMistress catalog entry {id} has invalid input modalities."
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                Some(_) => {
                    return Err(format!(
                        "ModelMistress catalog entry {id} has invalid input modalities."
                    ))
                }
            };

            Ok::<ModelInventoryEntry, String>(ModelInventoryEntry {
                id: id.to_owned(),
                owned_by: owned_by.to_owned(),
                loaded,
                input_modalities,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    models.sort_by(|left, right| left.id.cmp(&right.id));
    let loaded_count = models
        .iter()
        .filter(|model| model.loaded == Some(true))
        .count();
    let unloaded_count = models
        .iter()
        .filter(|model| model.loaded == Some(false))
        .count();
    let unreported_state_count = models.iter().filter(|model| model.loaded.is_none()).count();
    Ok(ModelInventory {
        base: base.to_owned(),
        total_count: models.len(),
        loaded_count,
        unloaded_count,
        unreported_state_count,
        models,
    })
}

#[tauri::command]
pub async fn compute_fabric_status(base_url: String) -> Result<ComputeFabricStatus, String> {
    let endpoint = base_url.trim().trim_end_matches('/').to_owned();
    validate_local_http_url(&endpoint, "ComputeFabric")?;

    let client = compute_fabric_client()?;

    let token = env::var("CF_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let status =
        call_compute_fabric_read_only(&client, &endpoint, token.as_deref(), "status").await?;
    let resources =
        call_compute_fabric_read_only(&client, &endpoint, token.as_deref(), "resources.get")
            .await?;
    let jobs =
        call_compute_fabric_read_only(&client, &endpoint, token.as_deref(), "jobs.list").await?;
    project_compute_fabric_status(&endpoint, &status, &resources, &jobs)
}

#[tauri::command]
pub async fn compute_fabric_operations(
    base_url: String,
) -> Result<Vec<ComputeFabricOperation>, String> {
    let endpoint = base_url.trim().trim_end_matches('/').to_owned();
    validate_local_http_url(&endpoint, "ComputeFabric")?;
    let client = compute_fabric_client()?;
    let mut request = client.get(format!("{endpoint}/api/v1/ops"));
    if let Some(token) = env::var("CF_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty())
    {
        request = request.bearer_auth(token);
    }

    let response = request
        .send()
        .await
        .map_err(|error| format!("Could not reach ComputeFabric operation catalog: {error}"))?;
    let status = response.status();
    if status.is_redirection() {
        return Err("ComputeFabric operation catalog redirects are refused.".to_owned());
    }
    let envelope = response.json::<Value>().await.map_err(|error| {
        format!("ComputeFabric returned invalid operation catalog JSON: {error}")
    })?;
    if !status.is_success() {
        let message = envelope
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("request rejected");
        return Err(format!(
            "ComputeFabric operation catalog returned HTTP {status}: {message}"
        ));
    }
    project_compute_fabric_operations(&envelope)
}

#[tauri::command]
pub async fn transferd_status(control_file_path: String) -> Result<TransferdStatusSummary, String> {
    let control_path = resolve_transferd_control_path(&control_file_path)?;
    let metadata = std::fs::metadata(&control_path).map_err(|error| {
        format!(
            "Could not read the Transferd bridge control file {}: {error}",
            control_path.display()
        )
    })?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err("The Transferd bridge control file is not a small regular file.".to_owned());
    }
    let contents = std::fs::read(&control_path).map_err(|error| {
        format!(
            "Could not read the Transferd bridge control file {}: {error}",
            control_path.display()
        )
    })?;
    let control: TransferdBridgeControl = serde_json::from_slice(&contents)
        .map_err(|error| format!("The Transferd bridge control file is invalid: {error}"))?;
    if control.version != 1
        || control.host != "127.0.0.1"
        || control.port == 0
        || !(32..=128).contains(&control.token.len())
        || !control
            .token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(
            "The Transferd bridge control file contains invalid connection details.".to_owned(),
        );
    }

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("Could not create Transferd HTTP client: {error}"))?;
    let response = client
        .get(format!("http://127.0.0.1:{}/v1/status", control.port))
        .bearer_auth(&control.token)
        .send()
        .await
        .map_err(|error| format!("Could not reach the Transferd status bridge: {error}"))?;
    let status = response.status();
    if status.is_redirection() {
        return Err(
            "The Transferd status bridge redirected the request; redirects are refused.".to_owned(),
        );
    }
    let envelope = response
        .json::<Value>()
        .await
        .map_err(|error| format!("Transferd returned invalid status JSON: {error}"))?;
    if !status.is_success() {
        let message = envelope
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("request rejected");
        return Err(format!(
            "Transferd status bridge returned HTTP {status}: {message}"
        ));
    }
    project_transferd_status(&envelope)
}

fn resolve_transferd_control_path(value: &str) -> Result<PathBuf, String> {
    let value = value.trim();
    if !value.is_empty() {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err("The Transferd bridge control file path must be absolute.".to_owned());
        }
        return Ok(path);
    }
    if let Some(home) = env::var_os("TRANSFERD_GUI_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home).join("studio-bridge.json"));
    }
    if let Some(app_data) = env::var_os("APPDATA").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(app_data)
            .join("Transferd")
            .join("studio-bridge.json"));
    }
    if cfg!(windows) {
        if let Some(profile) = env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(profile)
                .join("AppData")
                .join("Roaming")
                .join("Transferd")
                .join("studio-bridge.json"));
        }
    }
    if let Some(home) = env::var_os("HOME").filter(|value| !value.is_empty()) {
        let home = PathBuf::from(home);
        if cfg!(windows) {
            return Ok(home
                .join("AppData")
                .join("Roaming")
                .join("Transferd")
                .join("studio-bridge.json"));
        }
        return Ok(home
            .join(".local")
            .join("share")
            .join("transferd")
            .join("studio-bridge.json"));
    }
    Err(
        "Could not locate the Transferd bridge control file; set its path in Studio Settings."
            .to_owned(),
    )
}

pub(crate) fn compute_fabric_client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("Could not create ComputeFabric HTTP client: {error}"))
}

pub(crate) async fn call_compute_fabric_read_only(
    client: &Client,
    endpoint: &str,
    token: Option<&str>,
    operation: &str,
) -> Result<Value, String> {
    let mut request = client
        .post(format!("{endpoint}/api/v1/{operation}"))
        .json(&serde_json::json!({}));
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
    if !status.is_success() {
        let message = envelope
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("request rejected");
        return Err(format!(
            "ComputeFabric {operation} API returned HTTP {status}: {message}"
        ));
    }
    Ok(envelope)
}

#[tauri::command]
pub async fn model_mistress_models() -> Result<ModelInventory, String> {
    let hub = HubConnection::discover()?;
    let base = hub.base_url.clone();
    let response = hub.get_models().await?;
    project_model_inventory(&base, &response)
}

#[tauri::command]
pub async fn model_mistress_load(
    model_id: String,
    context_length: u32,
) -> Result<ModelLoadResult, String> {
    validate_model_context(context_length)?;
    let hub = HubConnection::discover()?;
    let catalog = hub.get_models().await?;
    let model = find_model(&catalog, &model_id)?;
    if model
        .get("meta")
        .and_then(|meta| meta.get("loaded"))
        .and_then(Value::as_bool)
        != Some(false)
    {
        return Err("Model must have a reported unloaded state before loading.".to_owned());
    }
    require_text_input(model)?;

    let args = serde_json::json!({"model": model_id, "ctx_per_slot": context_length});
    let plan = hub.call_owner_operation("model.plan", &args).await?;
    require_model_fits(&plan)?;

    let result = hub.call_owner_operation("model.load", &args).await?;
    if result.get("loaded").is_none() {
        return Err("ModelMistress load response did not confirm a loaded model.".to_owned());
    }
    Ok(ModelLoadResult {
        model_id,
        context_length,
        load_ms: result
            .get("load_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| "ModelMistress load response has no valid duration.".to_owned())?,
    })
}

#[tauri::command]
pub async fn model_mistress_unload(model_id: String) -> Result<(), String> {
    let hub = HubConnection::discover()?;
    let catalog = hub.get_models().await?;
    let model = find_model(&catalog, &model_id)?;
    if model
        .get("meta")
        .and_then(|meta| meta.get("loaded"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Err("Model must have a reported loaded state before unloading.".to_owned());
    }
    let result = hub
        .call_owner_operation("model.unload", &serde_json::json!({"model": model_id}))
        .await?;
    if result.get("unloaded").and_then(Value::as_u64).unwrap_or(0) == 0 {
        return Err("ModelMistress did not confirm that the model was unloaded.".to_owned());
    }
    Ok(())
}

#[tauri::command]
pub async fn model_mistress_infer(
    model_id: String,
    prompt: String,
) -> Result<ModelInferenceResult, String> {
    if prompt.trim().is_empty() {
        return Err("Enter a prompt before requesting inference.".to_owned());
    }
    if prompt.len() > 32_000 {
        return Err("Prompt exceeds the 32,000-byte limit.".to_owned());
    }
    let hub = HubConnection::discover()?;
    let catalog = hub.get_models().await?;
    let model = find_model(&catalog, &model_id)?;
    if model
        .get("meta")
        .and_then(|meta| meta.get("loaded"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Err("Load the selected model before requesting inference.".to_owned());
    }
    require_text_input(model)?;
    let response = hub
        .complete_chat(&serde_json::json!({
            "model": model_id,
            "messages": [{"role": "user", "content": prompt}],
            "stream": false,
            "max_tokens": 256,
            "temperature": 0.2
        }))
        .await?;
    project_model_inference(&model_id, &response)
}

fn validate_model_context(context_length: u32) -> Result<(), String> {
    if !(512..=8192).contains(&context_length) || context_length % 512 != 0 {
        return Err("Context length must be a multiple of 512 between 512 and 8192.".to_owned());
    }
    Ok(())
}

fn require_text_input(model: &Value) -> Result<(), String> {
    if model
        .get("input_modalities")
        .and_then(Value::as_array)
        .is_some_and(|modalities| {
            modalities
                .iter()
                .any(|value| value.as_str() == Some("text"))
        })
    {
        Ok(())
    } else {
        Err("Selected model is not reported as accepting text input.".to_owned())
    }
}

fn require_model_fits(plan: &Value) -> Result<(), String> {
    match plan.get("verdict").and_then(Value::as_str) {
        Some("fits") => Ok(()),
        Some("fits_after_unloading") => Err(
            "ModelMistress requires other models to be unloaded; unload them explicitly and retry."
                .to_owned(),
        ),
        Some("does_not_fit") => {
            Err("ModelMistress reports that this model does not fit available memory.".to_owned())
        }
        _ => {
            Err("ModelMistress could not verify that this model fits available memory.".to_owned())
        }
    }
}

fn find_model<'a>(catalog: &'a Value, model_id: &str) -> Result<&'a Value, String> {
    if model_id.is_empty() || model_id.len() > 256 || model_id.trim() != model_id {
        return Err("Model id is invalid.".to_owned());
    }
    catalog
        .get("data")
        .and_then(Value::as_array)
        .and_then(|models| {
            models
                .iter()
                .find(|model| model.get("id").and_then(Value::as_str) == Some(model_id))
        })
        .ok_or_else(|| "Selected model is not present in the ModelMistress catalog.".to_owned())
}

fn project_model_inference(
    model_id: &str,
    response: &Value,
) -> Result<ModelInferenceResult, String> {
    let text = response
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| "ModelMistress inference response contains no generated text.".to_owned())?;
    let usage = response.get("usage");
    let timings = response.get("timings");
    let timing = |key: &str| {
        timings
            .and_then(|value| value.get(key))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
    };
    // ModelMistress may report its own totals; llama.cpp-backed responses report
    // prompt/predicted phases under `timings` instead.
    let duration_ms = response
        .get("ms")
        .and_then(Value::as_u64)
        .or_else(|| {
            timings
                .and_then(|value| value.get("duration_ms"))
                .and_then(Value::as_u64)
        })
        .or_else(|| match (timing("prompt_ms"), timing("predicted_ms")) {
            (None, None) => None,
            (prompt, predicted) => {
                Some((prompt.unwrap_or(0.0) + predicted.unwrap_or(0.0)).round() as u64)
            }
        });
    Ok(ModelInferenceResult {
        model_id: model_id.to_owned(),
        text: text.to_owned(),
        completion_tokens: usage
            .and_then(|value| value.get("completion_tokens"))
            .and_then(Value::as_u64),
        duration_ms,
        tokens_per_second: response
            .get("tokens_per_s")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .or_else(|| timing("predicted_per_second")),
    })
}

#[tauri::command]
pub async fn model_mistress_protocol_status() -> Result<Value, String> {
    HubConnection::discover()?.get_protocols().await
}

#[tauri::command]
pub async fn model_mistress_protocol_check() -> Result<Value, String> {
    HubConnection::discover()?.check_protocols().await
}

#[cfg(test)]
mod tests {
    use super::{
        project_compute_fabric_operations, project_compute_fabric_status, project_model_inference,
        project_model_inventory, project_transferd_status, require_model_fits,
        resolve_transferd_control_path, validate_local_http_url, validate_loopback_url,
        validate_model_context, HubConnection,
    };
    use reqwest::Client;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn compute_fabric_resources() -> serde_json::Value {
        json!({
            "ok": true,
            "result": {
                "hardware": {"cpu_threads": 8, "memory_mb": 16384, "gpus": ["gpu0"]},
                "free": {"cpu_threads": 4, "memory_mb": 8192, "gpus": ["gpu0"], "slots": 2},
                "offer": {
                    "cpu_threads": 4,
                    "memory_mb": 8192,
                    "gpus": ["gpu0"],
                    "slots": 2,
                    "mode": "manual",
                    "paused": false
                },
                "live": {"cpu_used_pct": 12.5, "memory_available_mb": 12000},
                "config": {"private_path": "not returned"}
            }
        })
    }

    fn compute_fabric_jobs() -> serde_json::Value {
        json!({
            "ok": true,
            "result": [{
                "id": "job-1",
                "name": "sample",
                "phase": "running",
                "tasks": {"task-1": {"id": "task-1"}},
                "error": "not returned"
            }]
        })
    }

    #[test]
    fn accepts_local_modelmistress_urls() {
        assert!(validate_loopback_url("http://127.0.0.1:7871").is_ok());
        assert!(validate_loopback_url("http://[::1]:7871").is_ok());
        assert!(validate_loopback_url("http://localhost:7871").is_ok());
    }

    #[test]
    fn refuses_remote_or_credential_bearing_urls() {
        assert!(validate_loopback_url("http://192.168.1.10:7871").is_err());
        assert!(validate_loopback_url("https://127.0.0.1:7871").is_err());
        assert!(validate_loopback_url("http://user:secret@127.0.0.1:7871").is_err());
        assert!(validate_loopback_url("http://127.0.0.1:7871/api").is_err());
    }

    #[test]
    fn computes_compute_fabric_status_is_loopback_only() {
        assert!(validate_local_http_url("http://127.0.0.1:7878", "ComputeFabric").is_ok());
        assert!(validate_local_http_url("http://[::1]:7878", "ComputeFabric").is_ok());
        assert!(validate_local_http_url("http://192.168.1.10:7878", "ComputeFabric").is_err());
        assert!(validate_local_http_url("https://127.0.0.1:7878", "ComputeFabric").is_err());
        assert!(validate_local_http_url("http://127.0.0.1:7878/path", "ComputeFabric").is_err());
    }

    #[test]
    fn projects_only_expected_compute_fabric_and_transferd_status() {
        let envelope = json!({
            "ok": true,
            "result": {
                "name": "node-a",
                "node_id": "node-id",
                "uptime_ms": 1200,
                "peers": [
                    {"name": "peer-a", "node_id": "peer-id-a", "linked": true, "alive": true, "rtt_ms": 3.5},
                    {"name": "peer-b", "node_id": "peer-id-b", "linked": false, "alive": false, "rtt_ms": null}
                ],
                "links": ["peer-1"],
                "overlay": {
                    "name": "overlay-a",
                    "version": "0.1.0",
                    "connects": ["peer-1"],
                    "relays": ["relay-1"]
                },
                "unneeded_private_data": "not returned"
            }
        });

        let status = project_compute_fabric_status(
            "http://127.0.0.1:7878",
            &envelope,
            &compute_fabric_resources(),
            &compute_fabric_jobs(),
        )
        .unwrap();
        assert_eq!(status.node_name, "node-a");
        assert_eq!(status.peer_count, 2);
        assert_eq!(status.linked_peer_count, 1);
        assert_eq!(status.peers[0].name, "peer-a");
        assert_eq!(status.peers[0].rtt_ms, Some(3.5));
        assert_eq!(status.link_count, 1);
        assert_eq!(status.transferd_version.as_deref(), Some("0.1.0"));
        assert_eq!(status.transferd_connection_count, Some(1));
        assert_eq!(status.transferd_relay_count, Some(1));
        assert_eq!(status.resources.hardware_cpu_threads, 8);
        assert_eq!(status.resources.hardware_gpu_count, 1);
        assert_eq!(status.resources.free_memory_mb, 8192);
        assert_eq!(status.resources.cpu_used_pct, Some(12.5));
        assert_eq!(status.jobs.len(), 1);
        assert_eq!(status.jobs[0].name, "sample");
        assert_eq!(status.jobs[0].task_count, 1);
        let payload = serde_json::to_value(&status).unwrap();
        assert_eq!(payload["peerCount"], 2);
        assert_eq!(payload["linkedPeerCount"], 1);
        assert_eq!(payload["peers"][0]["nodeId"], "peer-id-a");
        assert_eq!(payload["peers"][0]["rttMs"], 3.5);
        assert!(payload.get("unneeded_private_data").is_none());
        assert!(payload["resources"].get("config").is_none());
        assert!(payload["jobs"][0].get("error").is_none());
    }

    #[test]
    fn rejects_unsuccessful_or_incomplete_compute_fabric_status() {
        assert!(project_compute_fabric_status(
            "http://127.0.0.1:7878",
            &json!({"ok": false, "error": {"message": "unauthorized"}}),
            &compute_fabric_resources(),
            &compute_fabric_jobs()
        )
        .unwrap_err()
        .contains("unauthorized"));
        assert!(project_compute_fabric_status(
            "http://127.0.0.1:7878",
            &json!({"ok": true, "result": {"name": "node-a"}}),
            &compute_fabric_resources(),
            &compute_fabric_jobs()
        )
        .is_err());
        assert!(project_compute_fabric_status(
            "http://127.0.0.1:7878",
            &json!({
                "ok": true,
                "result": {
                    "name": "node-a",
                    "node_id": "id",
                    "uptime_ms": 1,
                    "peers": [{
                        "name": "peer",
                        "node_id": "peer-id",
                        "linked": "yes",
                        "alive": true,
                        "rtt_ms": 1.0
                    }],
                    "links": [],
                    "overlay": {}
                }
            }),
            &compute_fabric_resources(),
            &compute_fabric_jobs()
        )
        .is_err());
    }

    #[test]
    fn rejects_malformed_read_only_compute_fabric_data() {
        let status = json!({"ok": true, "result": {
            "name": "node-a",
            "node_id": "id",
            "uptime_ms": 1,
            "peers": [],
            "links": [],
            "overlay": {}
        }});
        let invalid_resources = json!({"ok": true, "result": {"hardware": {}}});
        assert!(project_compute_fabric_status(
            "http://127.0.0.1:7878",
            &status,
            &invalid_resources,
            &compute_fabric_jobs()
        )
        .unwrap_err()
        .contains("free resources"));

        let invalid_jobs = json!({"ok": true, "result": [{"name": "missing id"}]});
        assert!(project_compute_fabric_status(
            "http://127.0.0.1:7878",
            &status,
            &compute_fabric_resources(),
            &invalid_jobs
        )
        .unwrap_err()
        .contains("without an id"));
    }

    #[test]
    fn projects_operation_catalog_metadata_without_input_schemas() {
        let response = json!({
            "ok": true,
            "result": [
                {
                    "name": "jobs.submit",
                    "summary": "Submit a job.",
                    "mutates": true,
                    "input": {"spec": {"type": "object"}}
                },
                {
                    "name": "status",
                    "summary": "Read node status.",
                    "mutates": false,
                    "input": {}
                }
            ]
        });

        let operations = project_compute_fabric_operations(&response).unwrap();
        assert_eq!(operations.len(), 2);
        assert_eq!(operations[0].name, "status");
        assert!(!operations[0].mutates);
        assert_eq!(operations[1].name, "jobs.submit");
        assert!(operations[1].mutates);
        let payload = serde_json::to_value(&operations).unwrap();
        assert!(payload.get("input").is_none());
        assert!(payload.to_string().contains("Submit a job."));
    }

    #[test]
    fn rejects_operation_catalog_without_trustworthy_mutation_metadata() {
        assert!(project_compute_fabric_operations(&json!({
            "ok": true,
            "result": [{"name": "unsafe", "summary": "Unknown safety", "mutates": "false"}]
        }))
        .unwrap_err()
        .contains("invalid mutation metadata"));
    }

    fn transferd_status_envelope() -> serde_json::Value {
        json!({
            "ok": true,
            "result": {
                "takenAt": 123.0,
                "identity": {
                    "ready": true,
                    "name": "transfer-node",
                    "nodeId": "node-a",
                    "relayToken": "must not pass through",
                    "ed25519Public": "must not pass through"
                },
                "listener": {"active": true, "port": 4471, "detail": "private listener detail"},
                "relay": {
                    "configured": true,
                    "state": "registered",
                    "registrationsOk": 3,
                    "registrationFailures": 0,
                    "address": "private-relay.example:7000"
                },
                "sessionCount": 1,
                "readyPeerCount": 1,
                "routeCount": 1,
                "routesUp": 1,
                "peers": [{
                    "nodeId": "peer-a",
                    "name": "Wearable",
                    "state": "ready",
                    "services": ["file", "stream"],
                    "routeCount": 1,
                    "routesUp": 1,
                    "routes": [{
                        "kind": "wifi",
                        "up": true,
                        "rttMs": 4.5,
                        "loss": 0.01,
                        "mbps": 12.0,
                        "sentBytes": 100,
                        "receivedBytes": 200,
                        "label": "private route label"
                    }]
                }],
                "transfers": [{"name": "private-file.txt"}],
                "debug": {"deviceId": "private-device"}
            }
        })
    }

    #[test]
    fn projects_only_authenticated_transferd_status_fields() {
        let status = project_transferd_status(&transferd_status_envelope()).unwrap();
        assert!(status.identity_ready);
        assert_eq!(status.node_name, "transfer-node");
        assert_eq!(status.listener_port, Some(4471));
        assert_eq!(status.relay_state, "registered");
        assert_eq!(status.ready_peer_count, 1);
        assert_eq!(status.routes_up, 1);
        assert_eq!(status.peers[0].routes[0].rtt_ms, Some(4.5));
        let payload = serde_json::to_value(&status).unwrap();
        assert!(payload.get("relayToken").is_none());
        assert!(payload.to_string().contains("node-a"));
        assert!(!payload.to_string().contains("must not pass through"));
        assert!(!payload.to_string().contains("private-file.txt"));
        assert!(!payload.to_string().contains("private-device"));
        assert!(!payload.to_string().contains("private route label"));
    }

    #[test]
    fn refuses_inconsistent_or_invalid_transferd_status() {
        let mut response = transferd_status_envelope();
        response["result"]["routesUp"] = json!(0);
        assert!(project_transferd_status(&response)
            .unwrap_err()
            .contains("counts do not match"));

        let mut response = transferd_status_envelope();
        response["result"]["peers"][0]["routes"][0]["loss"] = json!(1.5);
        assert!(project_transferd_status(&response)
            .unwrap_err()
            .contains("invalid route loss"));
    }

    #[test]
    fn requires_absolute_custom_transferd_control_file_paths() {
        assert!(resolve_transferd_control_path("relative\\studio-bridge.json").is_err());
        assert!(resolve_transferd_control_path("C:\\Transferd\\studio-bridge.json").is_ok());
    }

    #[test]
    fn transferd_connector_reads_the_control_file_and_authenticates_the_loopback_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdef";
        let path = std::env::temp_dir().join(format!(
            "wearableai-transferd-bridge-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(
            &path,
            serde_json::to_vec(&json!({
                "version": 1,
                "host": "127.0.0.1",
                "port": port,
                "token": token
            }))
            .unwrap(),
        )
        .unwrap();
        let response_body = serde_json::to_vec(&transferd_status_envelope()).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 512];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = stream.read(&mut chunk).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..count]);
            }
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        response_body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            stream.write_all(&response_body).unwrap();
            String::from_utf8(request).unwrap().to_ascii_lowercase()
        });

        let status = tauri::async_runtime::block_on(super::transferd_status(
            path.to_string_lossy().into_owned(),
        ))
        .unwrap();
        let request = server.join().unwrap();
        std::fs::remove_file(path).unwrap();

        assert!(request.starts_with("get /v1/status "));
        assert!(request.contains("host: 127.0.0.1:"));
        assert!(request.contains(&format!(
            "authorization: bearer {}",
            token.to_ascii_lowercase()
        )));
        assert_eq!(status.node_name, "transfer-node");
        assert_eq!(status.routes_up, 1);
    }

    #[test]
    fn projects_model_inventory_without_raw_metadata() {
        let response = json!({
            "object": "list",
            "data": [
                {
                    "id": "z-model",
                    "owned_by": "local",
                    "meta": {"loaded": true, "path": "private-model-path"},
                    "input_modalities": ["text", "image"]
                },
                {
                    "id": "a-model",
                    "owned_by": "ollama",
                    "meta": {"loaded": false},
                    "input_modalities": ["text"]
                },
                {
                    "id": "m-auto",
                    "owned_by": "model-mistress",
                    "meta": {"router": true}
                }
            ]
        });

        let inventory = project_model_inventory("http://127.0.0.1:7871", &response).unwrap();
        assert_eq!(inventory.total_count, 3);
        assert_eq!(inventory.loaded_count, 1);
        assert_eq!(inventory.unloaded_count, 1);
        assert_eq!(inventory.unreported_state_count, 1);
        assert_eq!(inventory.models[0].id, "a-model");
        let modalities = inventory.models[2].input_modalities.as_ref().unwrap();
        assert_eq!(modalities.len(), 2);
        assert_eq!(modalities[0], "text");
        assert_eq!(modalities[1], "image");
        let payload = serde_json::to_value(&inventory).unwrap();
        assert!(payload.to_string().contains("z-model"));
        assert!(!payload.to_string().contains("private-model-path"));
    }

    #[test]
    fn rejects_incomplete_model_catalog_entries() {
        assert!(project_model_inventory(
            "http://127.0.0.1:7871",
            &json!({"data": [{"owned_by": "local"}]})
        )
        .is_err());
        assert!(project_model_inventory(
            "http://127.0.0.1:7871",
            &json!({
                "data": [{
                    "id": "model",
                    "owned_by": "local",
                    "meta": {"loaded": "yes"}
                }]
            })
        )
        .is_err());
    }

    #[test]
    fn model_load_context_is_bounded_and_aligned() {
        assert!(validate_model_context(512).is_ok());
        assert!(validate_model_context(8192).is_ok());
        assert!(validate_model_context(768).is_err());
        assert!(validate_model_context(8704).is_err());
    }

    #[test]
    fn model_loading_requires_a_positive_memory_plan() {
        assert!(require_model_fits(&json!({"verdict": "fits"})).is_ok());
        assert!(
            require_model_fits(&json!({"verdict": "fits_after_unloading"}))
                .unwrap_err()
                .contains("unloaded")
        );
        assert!(require_model_fits(&json!({"verdict": "does_not_fit"})).is_err());
        assert!(require_model_fits(&json!({"verdict": "unknown"})).is_err());
    }

    #[test]
    fn calls_modelmistress_owner_operations_with_its_result_envelope() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "local-modelmistress-token";
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 512];
            let header_end = loop {
                let count = stream.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
                if let Some(position) = request.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    break position;
                }
            };
            let headers = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
            let content_length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            while request.len() < header_end + 4 + content_length {
                let count = stream.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
            }
            let body = &request[header_end + 4..header_end + 4 + content_length];
            let result = String::from_utf8_lossy(body).to_string();
            let response = br#"{"result":{"verdict":"fits"}}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        response.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            stream.write_all(response).unwrap();
            (headers, result)
        });

        let hub = HubConnection {
            client: Client::new(),
            base_url: format!("http://127.0.0.1:{port}"),
            token: token.to_owned(),
            metadata_timeout: super::MODEL_METADATA_TIMEOUT,
        };
        let result = tauri::async_runtime::block_on(
            hub.call_owner_operation("model.plan", &json!({"model": "small"})),
        )
        .unwrap();
        let (headers, body) = server.join().unwrap();
        assert!(headers.starts_with("post /v1/call/model.plan "));
        assert!(headers.contains(&format!("authorization: bearer {token}")));
        assert_eq!(body, r#"{"model":"small"}"#);
        assert_eq!(result["verdict"], "fits");
    }

    #[test]
    fn slow_model_catalog_fails_with_a_bounded_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            // Accept the request but never answer, like a hub stuck behind a model load.
            let (stream, _) = listener.accept().unwrap();
            thread::sleep(std::time::Duration::from_millis(1500));
            drop(stream);
        });
        let hub = HubConnection {
            client: Client::new(),
            base_url: format!("http://127.0.0.1:{port}"),
            token: "local-modelmistress-token".to_owned(),
            metadata_timeout: std::time::Duration::from_millis(300),
        };
        let started = std::time::Instant::now();
        let error = tauri::async_runtime::block_on(hub.get_models()).unwrap_err();
        assert!(started.elapsed() < std::time::Duration::from_millis(1400));
        assert!(error.contains("did not respond within"), "{error}");
        assert!(!error.contains("local-modelmistress-token"));
        server.join().unwrap();
    }

    #[test]
    fn projects_only_text_and_bounded_inference_metadata() {
        let response = json!({
            "choices": [{"message": {"content": "local response", "reasoning_content": "private reasoning"}}],
            "usage": {"completion_tokens": 12},
            "tokens_per_s": 4.5,
            "ms": 2500
        });
        let result = project_model_inference("local-model", &response).unwrap();
        assert_eq!(result.text, "local response");
        assert_eq!(result.completion_tokens, Some(12));
        assert_eq!(result.duration_ms, Some(2500));
        assert_eq!(result.tokens_per_second, Some(4.5));
        let payload = serde_json::to_value(result).unwrap();
        assert!(!payload.to_string().contains("private reasoning"));
        assert!(project_model_inference("local-model", &json!({"choices": []})).is_err());
    }

    #[test]
    fn projects_llama_cpp_phase_timings_from_the_hub() {
        let response = json!({
            "choices": [{"message": {"content": "WAI-MODEL-READY"}}],
            "usage": {"completion_tokens": 8, "prompt_tokens": 15},
            "timings": {"prompt_ms": 20.284, "predicted_ms": 23.603, "predicted_per_second": 296.57, "cache_n": 3}
        });
        let result = project_model_inference("Bonsai-1.7B-Q2_K", &response).unwrap();
        assert_eq!(result.completion_tokens, Some(8));
        assert_eq!(result.duration_ms, Some(44));
        assert_eq!(result.tokens_per_second, Some(296.57));
        let payload = serde_json::to_value(result).unwrap();
        assert!(!payload.to_string().contains("cache_n"));
    }
}
