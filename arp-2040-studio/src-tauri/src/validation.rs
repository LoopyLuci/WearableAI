//! Hardware validation suite for the command channel, run from Studio's Validation panel.
//! A port of `arp-2040/tests/hardware/validate_command_channel.py`, extended with the
//! gesture-free pairing flow, the host-confirmed reset, the strict-mode switch and (optionally)
//! the settings persistence across reboots. Results are saved as JSON in the Studio data folder.

use crate::board::{self, BoardLink};
use crate::device_commands::{build_command, comparison_code, derive_key, to_hex};
use crate::jobs::{self, JobHandle};
use crate::serial::SerialConnection;
use crate::tools;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub group: String,
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ValidationOptions {
    /// Pairing, authenticated commands, strict-mode switch (no gesture needed).
    #[serde(default = "yes")]
    pub pairing: bool,
    /// Host-confirmed reset of all pairings (rotates the device identity).
    #[serde(default = "yes")]
    pub reset: bool,
    /// Strict mode survives a reboot, and Studio's "clear device settings" undoes it.
    #[serde(default)]
    pub persistence: bool,
}

fn yes() -> bool {
    true
}

struct Suite<'a> {
    job: &'a JobHandle,
    group: String,
    results: Vec<CheckResult>,
}

impl Suite<'_> {
    fn check(&mut self, name: &str, pass: bool, detail: impl Into<String>) -> bool {
        let detail = detail.into();
        self.job.log(format!(
            "{}  {name}{}",
            if pass { "PASS" } else { "FAIL" },
            if detail.is_empty() {
                String::new()
            } else {
                format!("  [{detail}]")
            }
        ));
        self.results.push(CheckResult {
            group: self.group.clone(),
            name: name.into(),
            pass,
            detail,
        });
        pass
    }

    fn group(&mut self, name: &str) {
        self.group = name.to_owned();
        self.job.step(name);
    }

    fn end_group(&mut self) {
        let failed = self
            .results
            .iter()
            .filter(|r| r.group == self.group && !r.pass)
            .count();
        let total = self
            .results
            .iter()
            .filter(|r| r.group == self.group)
            .count();
        self.job.step_done(
            &self.group.clone(),
            failed == 0,
            format!("{} of {total} passed", total - failed),
        );
    }
}

fn err(resp: &Value) -> (Option<bool>, Option<String>, Option<i64>) {
    (
        resp.get("ok").and_then(Value::as_bool),
        resp.get("error").and_then(Value::as_str).map(str::to_owned),
        resp.get("code").and_then(Value::as_i64),
    )
}

fn is_err(resp: &Value, error: &str, code: i64) -> bool {
    err(resp) == (Some(false), Some(error.to_owned()), Some(code))
}

fn ok(resp: &Value) -> bool {
    resp.get("ok").and_then(Value::as_bool) == Some(true)
}

fn res<'a>(resp: &'a Value, key: &str) -> &'a Value {
    resp.get("result")
        .and_then(|r| r.get(key))
        .unwrap_or(&Value::Null)
}

struct ImuStats {
    count: usize,
    gaps: usize,
    hz: f64,
}

fn imu_stats(records: &[(Instant, Value)]) -> ImuStats {
    let imu: Vec<&(Instant, Value)> = records
        .iter()
        .filter(|(_, r)| r.get("type").and_then(Value::as_str) == Some("imu"))
        .collect();
    let gaps = imu
        .windows(2)
        .filter(|w| {
            let a = w[0].1.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let b = w[1].1.get("seq").and_then(Value::as_u64).unwrap_or(0);
            b.wrapping_sub(a) & 0xFFFF_FFFF != 1
        })
        .count();
    let hz = if imu.len() > 1 {
        let span = imu[imu.len() - 1].0.duration_since(imu[0].0).as_secs_f64();
        if span > 0.0 {
            (imu.len() - 1) as f64 / span
        } else {
            0.0
        }
    } else {
        0.0
    };
    ImuStats {
        count: imu.len(),
        gaps,
        hz: (hz * 10.0).round() / 10.0,
    }
}

/// Telemetry kept up under command load: no gaps, no unparseable lines, at least 2 s of
/// samples (about 50 at 20 Hz; 30 allows for USB jitter) and a rate close to 20 Hz.
fn load_ok(stats: &ImuStats, bad_lines: usize) -> bool {
    stats.gaps == 0 && bad_lines == 0 && stats.count >= 30 && (17.0..=23.0).contains(&stats.hz)
}

fn stats_text(s: &ImuStats) -> String {
    format!("{} samples, {:.1} Hz, {} gaps", s.count, s.hz, s.gaps)
}

fn random32() -> Result<[u8; 32], String> {
    let mut bytes = [0_u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn hex16(value: &Value) -> Option<[u8; 16]> {
    crate::device_commands::from_hex::<16>(value.as_str()?).ok()
}

/// An ephemeral validation host: its own X25519 key, never stored.
struct Host {
    secret: StaticSecret,
    public: [u8; 32],
    key: Option<[u8; 32]>,
}

impl Host {
    fn new() -> Result<Self, String> {
        let secret = StaticSecret::from(random32()?);
        let public = *PublicKey::from(&secret).as_bytes();
        Ok(Self {
            secret,
            public,
            key: None,
        })
    }

    fn begin_args(&self) -> String {
        format!(r#"{{"host_pub":"{}"}}"#, to_hex(&self.public))
    }

    fn derive(&mut self, device_pub: &[u8; 32]) -> [u8; 32] {
        let shared = self.secret.diffie_hellman(&PublicKey::from(*device_pub));
        let key = derive_key(shared.as_bytes(), &self.public, device_pub);
        self.key = Some(key);
        key
    }
}

fn authed(
    link: &mut BoardLink,
    host: &Host,
    op: &str,
    args: Option<&str>,
    nonce: Option<[u8; 16]>,
) -> Value {
    let nonce = match nonce {
        Some(n) => n,
        None => match hex16(res(&link.command("challenge", None), "nonce")) {
            Some(n) => n,
            None => return json!({"type": "no_challenge"}),
        },
    };
    let key = host.key.unwrap_or([0; 32]);
    let id = link.next_id();
    let line = build_command(id, op, args, Some((&key, &host.public, &nonce)));
    link.send_line(&line, id, Duration::from_secs(3))
}

/// Pairs `host` using host confirmation (Studio's "Confirm"). Returns the device key.
fn pair_host_mode(link: &mut BoardLink, host: &mut Host) -> Result<Value, String> {
    let begin = link.command("pair_begin", Some(&host.begin_args()));
    if !ok(&begin) {
        return Err(format!("pair_begin failed: {begin}"));
    }
    let device_pub =
        crate::device_commands::from_hex::<32>(res(&begin, "device_pub").as_str().unwrap_or(""))?;
    host.derive(&device_pub);
    let nonce = hex16(res(&begin, "pair_nonce")).ok_or("pair_begin returned no nonce")?;
    let confirm = authed(link, host, "pair_confirm", None, Some(nonce));
    Ok(json!({"begin": begin, "confirm": confirm}))
}

fn phase_a(s: &mut Suite, link: &mut BoardLink, expected_version: &str) -> Result<Value, String> {
    s.group("Telemetry and read-only commands");
    link.pump(Duration::from_millis(500));
    let mark = link.records.len();
    link.pump(Duration::from_secs(5));
    let stats = imu_stats(&link.records[mark..]);
    s.check(
        "Telemetry streams at about 20 Hz with no sequence gaps",
        (15.0..=25.0).contains(&stats.hz) && stats.gaps == 0,
        stats_text(&stats),
    );
    let caps = link
        .records
        .iter()
        .rev()
        .find(|(_, r)| r.get("type").and_then(Value::as_str) == Some("capabilities"))
        .map(|(_, r)| r.clone());
    let caps_ok = caps.as_ref().is_some_and(|c| {
        c.get("commands").and_then(Value::as_u64) == Some(1)
            && c.get("protocol").and_then(Value::as_str) == Some("arp2040-jsonl")
            && c.get("version").and_then(Value::as_u64) == Some(1)
            && c.get("imu").and_then(Value::as_bool) == Some(true)
            && c.get("init_error").map_or(true, Value::is_null)
    });
    s.check(
        "Capabilities advertise commands:1 and keep the v1 fields",
        caps_ok,
        caps.map(|c| c.to_string()).unwrap_or_default(),
    );
    let ping = link.command("ping", None);
    s.check(
        "ping",
        ok(&ping) && res(&ping, "uptime_ms").is_u64(),
        res(&ping, "uptime_ms").to_string(),
    );
    let info = link.command("info", None);
    let info_ok = ok(&info)
        && res(&info, "firmware").as_str() == Some(expected_version)
        && res(&info, "commands").as_u64() == Some(1)
        && res(&info, "rng").as_str() == Some("ok")
        // 0.5.0 adds Bluetooth and Wi-Fi sessions that need a pairing; older images (and a board without a radio) say disabled.
        && matches!(res(&info, "radios").as_str(), Some("disabled" | "ble+wifi"))
        && res(&info, "pairing_persistence").as_str() == Some("ram")
        && matches!(res(&info, "pairing_transport").as_str(), Some("usb" | "usb+ble"))
        && res(&info, "device_pub")
            .as_str()
            .is_some_and(|p| p.len() == 64);
    s.check(
        &format!("info: firmware {expected_version}, rng ok, radios off or paired-only, RAM-only pairings, USB or BLE pairing"),
        info_ok,
        format!(
            "firmware={} confirm_mode={} paired_hosts={}",
            res(&info, "firmware"),
            res(&info, "confirm_mode"),
            res(&info, "paired_hosts")
        ),
    );
    s.check(
        "Pairing confirmation mode is the default (Studio confirmation)",
        res(&info, "confirm_mode").as_str() == Some("host"),
        res(&info, "confirm_mode").to_string(),
    );
    let status = link.command("status", None);
    s.check(
        "status: IMU ready, streaming at 20 Hz, nothing pending",
        ok(&status)
            && res(&status, "imu").as_bool() == Some(true)
            && res(&status, "stream").as_bool() == Some(true)
            && res(&status, "rate_hz").as_u64() == Some(20)
            && res(&status, "pairing_pending").as_bool() == Some(false)
            && res(&status, "reset_pending").as_bool() == Some(false),
        status
            .get("result")
            .map(Value::to_string)
            .unwrap_or_default(),
    );
    let challenge = link.command("challenge", None);
    s.check(
        "challenge returns a 16-byte nonce",
        hex16(res(&challenge, "nonce")).is_some(),
        "",
    );
    s.end_group();

    s.group("Rejections without a pairing");
    let mut stranger = Host::new()?;
    stranger.key = Some(random32().unwrap_or([7; 32]));
    let r = authed(
        link,
        &stranger,
        "set_stream",
        Some(r#"{"enabled":false,"rate_hz":20}"#),
        None,
    );
    s.check(
        "set_stream from an unpaired host is rejected (not_paired, -1)",
        is_err(&r, "not_paired", -1),
        format!("{:?}", err(&r)),
    );
    let id = link.next_id();
    let r = link.send_line(
        &build_command(
            id,
            "set_stream",
            Some(r#"{"enabled":false,"rate_hz":20}"#),
            None,
        ),
        id,
        Duration::from_secs(3),
    );
    s.check(
        "set_stream with no authentication is rejected (unauthorized, -9)",
        is_err(&r, "unauthorized", -9),
        format!("{:?}", err(&r)),
    );
    let r = authed(link, &stranger, "unpair", None, None);
    s.check(
        "unpair from an unpaired host is rejected (not_paired)",
        is_err(&r, "not_paired", -1),
        format!("{:?}", err(&r)),
    );
    let r = authed(link, &stranger, "pair_confirm", None, Some([9; 16]));
    s.check(
        "pair_confirm with nothing pending is rejected (-4)",
        is_err(&r, "no_pending_pairing", -4),
        format!("{:?}", err(&r)),
    );
    let r = authed(
        link,
        &stranger,
        "set_confirm_mode",
        Some(r#"{"mode":"face_down"}"#),
        None,
    );
    s.check(
        "set_confirm_mode from an unpaired host is rejected (not_paired)",
        is_err(&r, "not_paired", -1),
        format!("{:?}", err(&r)),
    );
    let r = link.command(
        "reset_confirm",
        Some(r#"{"reset_nonce":"00000000000000000000000000000000"}"#),
    );
    s.check(
        "reset_confirm with no pending reset is rejected (-4)",
        is_err(&r, "no_pending_reset", -4),
        format!("{:?}", err(&r)),
    );
    let st = link.command("status", None);
    s.check(
        "The stream was not changed by the rejected commands",
        res(&st, "stream").as_bool() == Some(true) && res(&st, "rate_hz").as_u64() == Some(20),
        "",
    );
    s.end_group();

    s.group("Malformed input");
    let r = link.send_line(r#"{"v":2,"id":900,"op":"ping"}"#, 0, Duration::from_secs(3));
    s.check(
        "Unsupported version is rejected (bad_version, -12)",
        is_err(&r, "bad_version", -12),
        format!("{:?}", err(&r)),
    );
    let r = link.send_line(
        r#"{"v":1,"id":901,"op":"format_flash"}"#,
        0,
        Duration::from_secs(3),
    );
    s.check(
        "Unknown op is rejected and not echoed (unknown_op, -3)",
        is_err(&r, "unknown_op", -3) && r.get("op").and_then(Value::as_str) == Some(""),
        r.to_string(),
    );
    let r = link.send_line("this is not json", 0, Duration::from_secs(3));
    s.check(
        "A garbage line is rejected (bad_frame, -3)",
        is_err(&r, "bad_frame", -3),
        format!("{:?}", err(&r)),
    );
    let r = link.send_line(
        r#"{"v":1,"id":902,"op":"pair_begin","args":{"host_pub":"zz"}}"#,
        0,
        Duration::from_secs(3),
    );
    s.check(
        "pair_begin with a bad key is rejected (bad_args, -3)",
        is_err(&r, "bad_args", -3),
        format!("{:?}", err(&r)),
    );
    let long = format!(
        r#"{{"v":1,"id":903,"op":"ping","pad":"{}"}}"#,
        "a".repeat(600)
    );
    let r = link.send_line(&long, 0, Duration::from_secs(3));
    let after = link.command("ping", None);
    s.check(
        "An oversize line (>512 B) is rejected (line_too_long) and the next command works",
        is_err(&r, "line_too_long", -3) && ok(&after),
        format!("{:?}", err(&r)),
    );
    s.end_group();

    s.group("Pairing request handling");
    let mut host = Host::new()?;
    let begin = link.command("pair_begin", Some(&host.begin_args()));
    let device_pub_hex = res(&begin, "device_pub").as_str().unwrap_or("").to_owned();
    s.check(
        "pair_begin returns the device key reported by info",
        ok(&begin) && device_pub_hex == res(&info, "device_pub").as_str().unwrap_or("-"),
        "",
    );
    let device_pub = crate::device_commands::from_hex::<32>(&device_pub_hex).unwrap_or([0; 32]);
    let host_code = comparison_code(&host.public, &device_pub);
    s.check(
        "The 6-digit comparison code equals Studio's X25519/BLAKE2b result",
        res(&begin, "code").as_str() == Some(host_code.as_str()),
        format!("device={} studio={host_code}", res(&begin, "code")),
    );
    s.check(
        "pair_begin asks for Studio confirmation (no gesture)",
        res(&begin, "confirm").as_str() == Some("host"),
        res(&begin, "confirm").to_string(),
    );
    let st = link.command("status", None);
    s.check(
        "status shows the pairing pending",
        res(&st, "pairing_pending").as_bool() == Some(true),
        "",
    );
    let second = link.command("pair_begin", Some(&host.begin_args()));
    s.check(
        "A second pair_begin while one is pending is busy (-6)",
        is_err(&second, "busy", -6),
        format!("{:?}", err(&second)),
    );
    let cancel = link.command("pair_cancel", None);
    s.check(
        "pair_cancel clears the pending pairing",
        ok(&cancel)
            && res(&link.command("status", None), "pairing_pending").as_bool() == Some(false),
        "",
    );
    let begin = link.command("pair_begin", Some(&host.begin_args()));
    host.key = Some(random32().unwrap_or([3; 32]));
    let r = authed(
        link,
        &host,
        "pair_confirm",
        None,
        hex16(res(&begin, "pair_nonce")),
    );
    s.check(
        "pair_confirm with a wrong key is unauthorized and abandons the request",
        is_err(&r, "unauthorized", -9)
            && res(&link.command("status", None), "pairing_pending").as_bool() == Some(false),
        format!("{:?}", err(&r)),
    );
    s.end_group();

    s.group("Telemetry under command load");
    let mark = link.records.len();
    let bad_before = link.bad_lines.len();
    // Keep commands interleaving with telemetry for at least 2 s (and at least 40 commands),
    // so the stream is measured over a window long enough to show a real rate.
    let load_started = Instant::now();
    let mut sent = 0_u32;
    while sent < 40 || load_started.elapsed() < Duration::from_secs(2) {
        link.command("ping", None);
        sent += 1;
    }
    link.pump(Duration::from_millis(500));
    let stats = imu_stats(&link.records[mark..]);
    s.check(
        "No telemetry gaps and every line parses while commands interleave for 2 s",
        load_ok(&stats, link.bad_lines.len() - bad_before),
        format!(
            "{sent} commands; {} bad lines={}",
            stats_text(&stats),
            link.bad_lines.len() - bad_before
        ),
    );
    let info2 = link.command("info", None);
    s.check(
        "Device identity is unchanged and nothing was paired by the rejections",
        res(&info2, "device_pub") == res(&info, "device_pub")
            && res(&info2, "paired_hosts") == res(&info, "paired_hosts"),
        "",
    );
    let st = link.command("status", None);
    s.check(
        "Rejection counters advanced and the stream is still 20 Hz",
        res(&st, "commands_rejected").as_u64().unwrap_or(0) >= 12
            && res(&st, "stream").as_bool() == Some(true)
            && res(&st, "rate_hz").as_u64() == Some(20),
        st.get("result").map(Value::to_string).unwrap_or_default(),
    );
    s.end_group();
    Ok(info)
}

fn phase_pairing(s: &mut Suite, link: &mut BoardLink) -> Result<(), String> {
    s.group("Gesture-free pairing and authenticated commands");
    let before = res(&link.command("info", None), "paired_hosts")
        .as_u64()
        .unwrap_or(0);
    let mut host = Host::new()?;
    let pairing = pair_host_mode(link, &mut host)?;
    let confirm = &pairing["confirm"];
    if !s.check(
        "Pairing completes with Studio confirmation only (no gesture)",
        ok(confirm) && res(confirm, "paired").as_bool() == Some(true),
        format!("{:?}", err(confirm)),
    ) {
        s.end_group();
        return Err("pairing failed".into());
    }
    let info = link.command("info", None);
    s.check(
        "info reports one more paired host",
        res(&info, "paired_hosts").as_u64() == Some(before + 1),
        res(&info, "paired_hosts").to_string(),
    );
    let nonce = hex16(res(&link.command("challenge", None), "nonce"));
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":true,"rate_hz":10}"#),
        nonce,
    );
    s.check(
        "set_stream 10 Hz is accepted",
        ok(&r) && res(&r, "rate_hz").as_u64() == Some(10),
        format!("{:?}", err(&r)),
    );
    link.pump(Duration::from_millis(500));
    let mark = link.records.len();
    link.pump(Duration::from_secs(4));
    let stats = imu_stats(&link.records[mark..]);
    s.check(
        "Telemetry cadence follows 10 Hz",
        (8.0..=12.0).contains(&stats.hz) && stats.gaps == 0,
        stats_text(&stats),
    );
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":true,"rate_hz":10}"#),
        nonce,
    );
    s.check(
        "Replaying the same challenge is rejected (stale_challenge, -5)",
        is_err(&r, "stale_challenge", -5),
        format!("{:?}", err(&r)),
    );
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":true,"rate_hz":7}"#),
        None,
    );
    s.check(
        "An invalid rate is rejected (bad_args)",
        is_err(&r, "bad_args", -3),
        format!("{:?}", err(&r)),
    );
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":false,"rate_hz":10}"#),
        None,
    );
    s.check(
        "set_stream off is accepted",
        ok(&r),
        format!("{:?}", err(&r)),
    );
    link.pump(Duration::from_millis(500));
    let mark = link.records.len();
    link.pump(Duration::from_secs(2));
    let quiet = imu_stats(&link.records[mark..]).count == 0;
    s.check(
        "No IMU records while streaming is off; commands still answer",
        quiet && ok(&link.command("ping", None)),
        "",
    );
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":true,"rate_hz":20}"#),
        None,
    );
    s.check(
        "set_stream is restored to 20 Hz",
        ok(&r),
        format!("{:?}", err(&r)),
    );
    link.pump(Duration::from_millis(500));
    let mark = link.records.len();
    link.pump(Duration::from_secs(3));
    let stats = imu_stats(&link.records[mark..]);
    s.check(
        "Telemetry is back at about 20 Hz",
        (15.0..=25.0).contains(&stats.hz) && stats.gaps == 0,
        stats_text(&stats),
    );
    s.end_group();

    s.group("Strict mode (face-down confirmation) switch");
    let r = authed(
        link,
        &host,
        "set_confirm_mode",
        Some(r#"{"mode":"sideways"}"#),
        None,
    );
    s.check(
        "An unknown confirmation mode is rejected (bad_args)",
        is_err(&r, "bad_args", -3),
        format!("{:?}", err(&r)),
    );
    let r = authed(
        link,
        &host,
        "set_confirm_mode",
        Some(r#"{"mode":"face_down"}"#),
        None,
    );
    let strict_on = ok(&r) && res(&r, "confirm_mode").as_str() == Some("face_down");
    s.check(
        "A paired host can switch on strict mode, and the board stores it in flash",
        strict_on && res(&r, "persisted").as_bool() == Some(true),
        r.get("result")
            .map(Value::to_string)
            .unwrap_or_else(|| format!("{:?}", err(&r))),
    );
    let mut other = Host::new()?;
    let begin = link.command("pair_begin", Some(&other.begin_args()));
    s.check(
        "In strict mode pair_begin asks for the face-down hold",
        res(&begin, "confirm").as_str() == Some("face_down"),
        res(&begin, "confirm").to_string(),
    );
    if let Ok(device_pub) =
        crate::device_commands::from_hex::<32>(res(&begin, "device_pub").as_str().unwrap_or(""))
    {
        other.derive(&device_pub);
    }
    let r = authed(
        link,
        &other,
        "pair_confirm",
        None,
        hex16(res(&begin, "pair_nonce")),
    );
    s.check(
        "In strict mode Studio confirmation alone is refused (confirm_required)",
        is_err(&r, "confirm_required", -1),
        format!("{:?}", err(&r)),
    );
    link.command("pair_cancel", None);
    let reset = link.command("reset_pairings", None);
    let r = link.command(
        "reset_confirm",
        Some(&format!(
            r#"{{"reset_nonce":"{}"}}"#,
            res(&reset, "reset_nonce").as_str().unwrap_or("")
        )),
    );
    s.check(
        "In strict mode a reset needs the gesture (reset_confirm refused)",
        res(&reset, "confirm").as_str() == Some("face_down") && is_err(&r, "confirm_required", -1),
        format!("{:?}", err(&r)),
    );
    let cancel = link.command("pair_cancel", None);
    s.check(
        "pair_cancel also cancels a pending reset",
        ok(&cancel) && res(&link.command("status", None), "reset_pending").as_bool() == Some(false),
        "",
    );
    let r = authed(
        link,
        &host,
        "set_confirm_mode",
        Some(r#"{"mode":"host"}"#),
        None,
    );
    s.check(
        "Strict mode is switched off again (back to Studio confirmation)",
        ok(&r) && res(&r, "confirm_mode").as_str() == Some("host"),
        format!("{:?}", err(&r)),
    );
    s.end_group();

    s.group("Unpair");
    let r = authed(link, &host, "unpair", None, None);
    s.check(
        "unpair succeeds",
        ok(&r) && res(&r, "paired_hosts").as_u64() == Some(before),
        format!("{:?}", err(&r)),
    );
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":true,"rate_hz":20}"#),
        None,
    );
    s.check(
        "After unpair, set_stream is rejected again (not_paired)",
        is_err(&r, "not_paired", -1),
        format!("{:?}", err(&r)),
    );
    s.end_group();
    Ok(())
}

fn phase_reset(s: &mut Suite, link: &mut BoardLink) -> Result<Option<String>, String> {
    s.group("Reset all pairings (Studio-confirmed)");
    let before = res(&link.command("info", None), "device_pub")
        .as_str()
        .unwrap_or("")
        .to_owned();
    let mut host = Host::new()?;
    let paired = pair_host_mode(link, &mut host)
        .map(|p| ok(&p["confirm"]))
        .unwrap_or(false);
    s.check("A pairing exists before the reset", paired, "");
    let reset = link.command("reset_pairings", None);
    s.check(
        "reset_pairings asks for Studio confirmation and returns a request nonce",
        ok(&reset)
            && res(&reset, "confirm").as_str() == Some("host")
            && hex16(res(&reset, "reset_nonce")).is_some(),
        "",
    );
    let wrong = link.command(
        "reset_confirm",
        Some(r#"{"reset_nonce":"00000000000000000000000000000000"}"#),
    );
    s.check(
        "reset_confirm with the wrong nonce is rejected (no_pending_reset)",
        is_err(&wrong, "no_pending_reset", -4),
        format!("{:?}", err(&wrong)),
    );
    let id = link.next_id();
    let line = build_command(
        id,
        "reset_confirm",
        Some(&format!(
            r#"{{"reset_nonce":"{}"}}"#,
            res(&reset, "reset_nonce").as_str().unwrap_or("")
        )),
        None,
    );
    let start = link.records.len();
    let r = link.send_line(&line, id, Duration::from_secs(3));
    link.pump(Duration::from_millis(300));
    let event = link.records[start..]
        .iter()
        .any(|(_, rec)| rec.get("event").and_then(Value::as_str) == Some("pairings_reset"));
    s.check(
        "reset_confirm clears every pairing and emits pairings_reset",
        ok(&r) && res(&r, "reset").as_bool() == Some(true) && event,
        format!("{:?}", err(&r)),
    );
    let info = link.command("info", None);
    let after = res(&info, "device_pub").as_str().unwrap_or("").to_owned();
    s.check(
        "The device identity rotated and no pairings remain",
        after != before && !after.is_empty() && res(&info, "paired_hosts").as_u64() == Some(0),
        "",
    );
    let r = authed(
        link,
        &host,
        "set_stream",
        Some(r#"{"enabled":true,"rate_hz":20}"#),
        None,
    );
    s.check(
        "The old pairing key no longer works",
        is_err(&r, "not_paired", -1),
        format!("{:?}", err(&r)),
    );
    s.end_group();
    Ok(Some(before))
}

fn reboot_and_reopen(
    job: &JobHandle,
    picotool: &std::path::Path,
    port: &str,
    clear_settings: bool,
) -> Result<BoardLink, String> {
    board::touch_1200(port)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut in_boot = false;
    while Instant::now() < deadline {
        let out = board::quiet_command(picotool).arg("info").output();
        if out.is_ok_and(|o| {
            o.status.success() && !String::from_utf8_lossy(&o.stdout).contains("No accessible")
        }) {
            in_boot = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if !in_boot {
        return Err("The board did not enter its bootloader.".into());
    }
    if clear_settings {
        let blank = std::env::temp_dir().join("arp2040-validation-blank.bin");
        std::fs::write(&blank, vec![0xFF_u8; 4096]).map_err(|e| e.to_string())?;
        let offset = format!("0x{:08x}", crate::firmware::SETTINGS_SECTOR);
        board::run_streaming(
            job,
            picotool,
            &[
                "load",
                "-v",
                &blank.display().to_string(),
                "-t",
                "bin",
                "-o",
                &offset,
            ],
            Duration::from_secs(60),
        )?;
        let _ = std::fs::remove_file(&blank);
    }
    board::run_streaming(job, picotool, &["reboot"], Duration::from_secs(30))?;
    let port = board::wait_for_runtime_port(Duration::from_secs(30), None)
        .ok_or("The board did not come back after the reboot.")?;
    for _ in 0..10 {
        if let Ok(mut link) = BoardLink::open(&port) {
            link.pump(Duration::from_millis(800));
            return Ok(link);
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    Err(format!("Could not reopen {port} after the reboot."))
}

fn phase_persistence(
    app: &AppHandle,
    s: &mut Suite,
    link: BoardLink,
    port: &str,
) -> Result<BoardLink, String> {
    s.group("Strict mode persists across reboots; Studio can clear it");
    let picotool = tools::ensure_picotool(app, s.job)?;
    let mut link = link;
    let mut host = Host::new()?;
    let paired = pair_host_mode(&mut link, &mut host)
        .map(|p| ok(&p["confirm"]))
        .unwrap_or(false);
    let r = authed(
        &mut link,
        &host,
        "set_confirm_mode",
        Some(r#"{"mode":"face_down"}"#),
        None,
    );
    s.check(
        "Strict mode switched on and stored",
        paired && ok(&r) && res(&r, "persisted").as_bool() == Some(true),
        format!("{:?}", err(&r)),
    );
    drop(link);
    let mut link = reboot_and_reopen(s.job, &picotool, port, false)?;
    let info = link.command("info", None);
    s.check(
        "After a reboot the board is still in strict mode (pairings are gone, RAM-only)",
        res(&info, "confirm_mode").as_str() == Some("face_down")
            && res(&info, "paired_hosts").as_u64() == Some(0),
        format!(
            "confirm_mode={} paired_hosts={}",
            res(&info, "confirm_mode"),
            res(&info, "paired_hosts")
        ),
    );
    drop(link);
    let port_now = board::find_runtime_port().unwrap_or_else(|| port.to_owned());
    let mut link = reboot_and_reopen(s.job, &picotool, &port_now, true)?;
    let info = link.command("info", None);
    s.check(
        "Studio's \"clear device settings\" (bootloader write) returns the board to Studio confirmation",
        res(&info, "confirm_mode").as_str() == Some("host"),
        format!("confirm_mode={}", res(&info, "confirm_mode")),
    );
    s.end_group();
    Ok(link)
}

fn run_suite(
    app: &AppHandle,
    job: &JobHandle,
    options: ValidationOptions,
) -> Result<Value, String> {
    let expected = crate::firmware::bundled_manifest().version;
    job.step("Take over the USB port");
    let port = board::find_runtime_port().ok_or("No Nano RP2040 Connect is running on USB. Plug it in, or flash it from the Firmware panel.")?;
    let serial = app.state::<SerialConnection>();
    let lease = serial.lease("running hardware validation")?;
    job.step_done(
        "Take over the USB port",
        true,
        format!(
            "{port}{}",
            lease
                .previous_port()
                .map(|_| " (Studio's view paused)")
                .unwrap_or("")
        ),
    );
    let mut link = BoardLink::open(&port)?;
    let mut suite = Suite {
        job,
        group: String::new(),
        results: Vec::new(),
    };
    let started = jobs::now_ms();
    let info = phase_a(&mut suite, &mut link, &expected)?;
    let mut old_identity = None;
    let mut aborted = None;
    if options.pairing && !job.is_cancelled() {
        if let Err(error) = phase_pairing(&mut suite, &mut link) {
            aborted = Some(error);
        }
    }
    if options.reset && aborted.is_none() && !job.is_cancelled() {
        match phase_reset(&mut suite, &mut link) {
            Ok(old) => old_identity = old,
            Err(error) => aborted = Some(error),
        }
    }
    if options.persistence && aborted.is_none() && !job.is_cancelled() {
        match phase_persistence(app, &mut suite, link, &port) {
            Ok(new_link) => link = new_link,
            Err(error) => {
                suite.check("Persistence phase ran to the end", false, error.clone());
                suite.end_group();
                aborted = Some(error);
                link = BoardLink::open(&board::find_runtime_port().unwrap_or(port.clone()))?;
            }
        }
    }
    // Leave the board as found: nothing pending, streaming at 20 Hz.
    link.command("pair_cancel", None);
    drop(link);
    drop(lease);
    if let Some(old) = &old_identity {
        // The reset rotated the device identity, so Studio's stored pairing for it is void.
        let _ = crate::device_commands::forget_pairing(app, old);
    }
    let passed = suite.results.iter().filter(|r| r.pass).count();
    let failed = suite.results.len() - passed;
    let report = json!({
        "suite": "arp2040 command channel hardware validation",
        "runner": "WearableAI Studio",
        "startedAtMs": started,
        "finishedAtMs": jobs::now_ms(),
        "port": port,
        "firmware": res(&info, "firmware").clone(),
        "options": {"pairing": options.pairing, "reset": options.reset, "persistence": options.persistence},
        "passed": passed,
        "failed": failed,
        "aborted": aborted,
        "checks": suite.results,
    });
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("validation");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("validation-{started}.json"));
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Could not save the results: {e}"))?;
    let mut report = report;
    report["resultsFile"] = Value::from(path.display().to_string());
    if failed > 0 || job.is_cancelled() {
        return Err(format!(
            "{failed} of {} checks failed{}. Results: {}",
            passed + failed,
            aborted
                .map(|a| format!(" (stopped early: {a})"))
                .unwrap_or_default(),
            path.display()
        ));
    }
    job.log(format!(
        "{passed} of {passed} checks passed. Results saved to {}",
        path.display()
    ));
    Ok(report)
}

#[tauri::command]
pub fn validation_run(app: AppHandle, options: ValidationOptions) -> Result<u64, String> {
    let mut steps = vec![
        "Take over the USB port",
        "Telemetry and read-only commands",
        "Rejections without a pairing",
        "Malformed input",
        "Pairing request handling",
        "Telemetry under command load",
    ];
    if options.pairing {
        steps.extend([
            "Gesture-free pairing and authenticated commands",
            "Strict mode (face-down confirmation) switch",
            "Unpair",
        ]);
    }
    if options.reset {
        steps.push("Reset all pairings (Studio-confirmed)");
    }
    if options.persistence {
        steps.push("Strict mode persists across reboots; Studio can clear it");
    }
    jobs::start(
        &app,
        "validation",
        "Hardware validation",
        &steps,
        true,
        move |app, job| run_suite(app, job, options),
    )
}

#[tauri::command]
pub fn validation_results(app: AppHandle) -> Result<Vec<Value>, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("validation");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    files.reverse();
    Ok(files
        .into_iter()
        .take(20)
        .filter_map(|path| {
            let mut value: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            value["resultsFile"] = Value::from(path.display().to_string());
            Some(value)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imu_stats_count_rate_and_gaps() {
        let start = Instant::now();
        let records: Vec<(Instant, Value)> = (0..21)
            .map(|i| {
                let seq = if i == 10 { 99 } else { i };
                (
                    start + Duration::from_millis(50 * i),
                    json!({"type": "imu", "seq": seq}),
                )
            })
            .collect();
        let stats = imu_stats(&records);
        assert_eq!(stats.count, 21);
        assert_eq!(stats.gaps, 2);
        assert!((stats.hz - 20.0).abs() < 0.5);
    }

    #[test]
    fn load_check_needs_a_full_window_at_the_stream_rate() {
        let good = ImuStats {
            count: 50,
            gaps: 0,
            hz: 20.0,
        };
        assert!(load_ok(&good, 0));
        assert!(!load_ok(
            &ImuStats {
                count: 21,
                gaps: 0,
                hz: 20.1
            },
            0
        ));
        assert!(!load_ok(
            &ImuStats {
                count: 50,
                gaps: 1,
                hz: 20.0
            },
            0
        ));
        assert!(!load_ok(
            &ImuStats {
                count: 50,
                gaps: 0,
                hz: 10.0
            },
            0
        ));
        assert!(!load_ok(&good, 1));
    }

    #[test]
    fn error_matching() {
        let resp =
            json!({"type": "resp", "id": 1, "op": "x", "ok": false, "error": "busy", "code": -6});
        assert!(is_err(&resp, "busy", -6));
        assert!(!is_err(&resp, "busy", -1));
        assert!(!ok(&resp));
    }

    #[test]
    fn options_default_to_pairing_and_reset() {
        let options: ValidationOptions = serde_json::from_str("{}").unwrap();
        assert!(options.pairing && options.reset && !options.persistence);
    }
}
