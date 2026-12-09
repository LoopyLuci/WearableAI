//! IMU calibration for the Nano RP2040 Connect (LSM6DSOX accelerometer + gyroscope only).
//!
//! The board applies the sensor calibration (accelerometer offset/scale, gyro bias, mounting,
//! low-pass filter, stream rate) to telemetry and stores it in flash (firmware 0.4.0, `cal_*`
//! commands). The host-applied members (angle zero, stride, user height, speed scale) are stored
//! on the board too so Studio and the Wearables app share one profile. This module holds the
//! wizard math, the `cal_set` encoding, and Studio's profile files. See docs/CALIBRATION.md.

use crate::device_commands::{send_authenticated, DeviceCommandState};
use crate::serial::SerialConnection;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, State};

pub const PROFILE_FORMAT: &str = "arp2040-calibration";
pub const PROFILE_VERSION: u32 = 1;
const STREAM_RATES: [u16; 4] = [5, 10, 20, 50];
/// Walking stride is about 0.414 x body height (a common anthropometric estimate).
pub const STRIDE_PER_HEIGHT: f64 = 0.414;
pub const G: f64 = 9.80665;

/// The calibration profile, with the board's wire names (`cal_get` / `cal_set`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Calibration {
    #[serde(rename = "ab", default = "zero3")]
    pub accel_bias: [f64; 3],
    #[serde(rename = "as", default = "one3")]
    pub accel_scale: [f64; 3],
    #[serde(rename = "gb", default = "zero3")]
    pub gyro_bias: [f64; 3],
    #[serde(default = "default_mount")]
    pub mount: String,
    #[serde(default)]
    pub lpf_hz: f64,
    #[serde(default = "default_rate")]
    pub rate_hz: u16,
    #[serde(default)]
    pub roll0: f64,
    #[serde(default)]
    pub pitch0: f64,
    #[serde(default)]
    pub stride_m: f64,
    #[serde(default)]
    pub height_cm: u16,
    #[serde(default = "one")]
    pub speed_scale: f64,
}

fn zero3() -> [f64; 3] {
    [0.0; 3]
}
fn one3() -> [f64; 3] {
    [1.0; 3]
}
fn one() -> f64 {
    1.0
}
fn default_mount() -> String {
    "+x+y+z".into()
}
fn default_rate() -> u16 {
    20
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            accel_bias: zero3(),
            accel_scale: one3(),
            gyro_bias: zero3(),
            mount: default_mount(),
            lpf_hz: 0.0,
            rate_hz: 20,
            roll0: 0.0,
            pitch0: 0.0,
            stride_m: 0.0,
            height_cm: 0,
            speed_scale: 1.0,
        }
    }
}

/// Fixed decimals without a negative zero ("-0.000" becomes "0.000").
fn fx(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.starts_with('-') && text[1..].chars().all(|c| c == '0' || c == '.') {
        text[1..].to_owned()
    } else {
        text
    }
}

fn in_range(value: f64, lo: f64, hi: f64) -> bool {
    value.is_finite() && value >= lo && value <= hi
}

impl Calibration {
    /// The same ranges the firmware enforces, with readable reasons.
    pub fn validate(&self) -> Result<(), String> {
        for axis in 0..3 {
            if !in_range(self.accel_bias[axis], -0.5, 0.5) {
                return Err("Accelerometer offset must be within ±0.5 g per axis.".into());
            }
            if !in_range(self.accel_scale[axis], 0.8, 1.25) {
                return Err("Accelerometer scale must be between 0.8 and 1.25.".into());
            }
            if !in_range(self.gyro_bias[axis], -50.0, 50.0) {
                return Err("Gyro bias must be within ±50 °/s per axis.".into());
            }
        }
        Mount::parse(&self.mount)?;
        if !in_range(self.lpf_hz, 0.0, 25.0) {
            return Err("Low-pass cutoff must be 0 (off) to 25 Hz.".into());
        }
        if !STREAM_RATES.contains(&self.rate_hz) {
            return Err("Sample rate must be 5, 10, 20 or 50 Hz.".into());
        }
        if !in_range(self.roll0, -180.0, 180.0) || !in_range(self.pitch0, -90.0, 90.0) {
            return Err("Angle zero must be roll ±180° and pitch ±90°.".into());
        }
        if !(self.stride_m == 0.0 || in_range(self.stride_m, 0.2, 2.5)) {
            return Err("Stride must be 0 (use height) or 0.2 to 2.5 m.".into());
        }
        if !(self.height_cm == 0 || (50..=250).contains(&self.height_cm)) {
            return Err("Height must be 0 (not set) or 50 to 250 cm.".into());
        }
        if !in_range(self.speed_scale, 0.5, 2.0) {
            return Err("Speed correction must be between 0.5 and 2.0.".into());
        }
        Ok(())
    }

    /// Compact `cal_set` arguments with the board's precision. Fits one 512-byte command line.
    pub fn to_args_json(&self, persist: bool) -> String {
        let triple =
            |v: &[f64; 3], d: usize| format!("[{},{},{}]", fx(v[0], d), fx(v[1], d), fx(v[2], d));
        let mount = Mount::parse(&self.mount)
            .map(|m| m.to_string())
            .unwrap_or_else(|_| self.mount.clone());
        format!(
            r#"{{"ab":{},"as":{},"gb":{},"mount":"{}","lpf_hz":{},"rate_hz":{},"roll0":{},"pitch0":{},"stride_m":{},"height_cm":{},"speed_scale":{},"persist":{}}}"#,
            triple(&self.accel_bias, 5),
            triple(&self.accel_scale, 5),
            triple(&self.gyro_bias, 4),
            mount,
            fx(self.lpf_hz, 2),
            self.rate_hz,
            fx(self.roll0, 2),
            fx(self.pitch0, 2),
            fx(self.stride_m, 3),
            self.height_cm,
            fx(self.speed_scale, 3),
            persist
        )
    }

    /// Stride used for speed: the walked value, else estimated from height, else none.
    pub fn effective_stride(&self) -> Option<(f64, &'static str)> {
        if self.stride_m > 0.0 {
            Some((self.stride_m, "calibrated"))
        } else if self.height_cm > 0 {
            Some((stride_from_height(self.height_cm), "estimated from height"))
        } else {
            None
        }
    }
}

/// A signed axis permutation: body axis i = sign * board axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mount(pub [i8; 3]);

impl Mount {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bytes = text.as_bytes();
        let bad = || "Mounting must look like +x+y+z (a rotation, not a mirror image).".to_owned();
        if bytes.len() != 6 {
            return Err(bad());
        }
        let mut out = [0_i8; 3];
        for i in 0..3 {
            let sign = match bytes[i * 2] {
                b'+' => 1,
                b'-' => -1,
                _ => return Err(bad()),
            };
            let axis = match bytes[i * 2 + 1].to_ascii_lowercase() {
                b'x' => 1,
                b'y' => 2,
                b'z' => 3,
                _ => return Err(bad()),
            };
            out[i] = sign * axis;
        }
        let mount = Mount(out);
        if mount.is_rotation() {
            Ok(mount)
        } else {
            Err(bad())
        }
    }

    pub fn is_rotation(&self) -> bool {
        let axes: Vec<usize> = self.0.iter().map(|v| v.unsigned_abs() as usize).collect();
        let mut sorted = axes.clone();
        sorted.sort_unstable();
        if sorted != [1, 2, 3] {
            return false;
        }
        let inversions = (0..3)
            .flat_map(|i| (i + 1..3).map(move |j| (i, j)))
            .filter(|&(i, j)| axes[i] > axes[j])
            .count();
        let parity = if inversions % 2 == 0 { 1 } else { -1 };
        let signs: i32 = self.0.iter().map(|v| if *v < 0 { -1 } else { 1 }).product();
        parity * signs == 1
    }

    /// Board frame to body frame.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn apply(&self, board: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        for (i, value) in self.0.iter().enumerate() {
            out[i] = value.signum() as f64 * board[value.unsigned_abs() as usize - 1];
        }
        out
    }

    /// Body frame back to board frame.
    pub fn invert(&self, body: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        for (i, value) in self.0.iter().enumerate() {
            out[value.unsigned_abs() as usize - 1] = value.signum() as f64 * body[i];
        }
        out
    }

    /// Mount from the board face that points up and the one that points forward when worn.
    /// Body frame: x forward, y left, z up (right-handed).
    pub fn from_up_forward(up: Face, forward: Face) -> Result<Self, String> {
        if up.axis() == forward.axis() {
            return Err("Up and forward must be different board axes.".into());
        }
        let x = forward.vector();
        let z = up.vector();
        let y = [
            z[1] * x[2] - z[2] * x[1],
            z[2] * x[0] - z[0] * x[2],
            z[0] * x[1] - z[1] * x[0],
        ];
        let to_axis = |v: [f64; 3]| -> i8 {
            let index = v.iter().position(|c| c.abs() > 0.5).unwrap_or(0);
            (index as i8 + 1) * if v[index] < 0.0 { -1 } else { 1 }
        };
        let mount = Mount([to_axis(x), to_axis(y), to_axis(z)]);
        debug_assert!(mount.is_rotation());
        Ok(mount)
    }
}

impl std::fmt::Display for Mount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for value in self.0 {
            let sign = if value < 0 { '-' } else { '+' };
            let axis = ['x', 'y', 'z'][value.unsigned_abs() as usize - 1];
            write!(f, "{sign}{axis}")?;
        }
        Ok(())
    }
}

/// One of the six board faces / axis directions.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    #[serde(rename = "+x")]
    PosX,
    #[serde(rename = "-x")]
    NegX,
    #[serde(rename = "+y")]
    PosY,
    #[serde(rename = "-y")]
    NegY,
    #[serde(rename = "+z")]
    PosZ,
    #[serde(rename = "-z")]
    NegZ,
}

impl Face {
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [Face; 6] = [
        Face::PosZ,
        Face::NegZ,
        Face::PosX,
        Face::NegX,
        Face::PosY,
        Face::NegY,
    ];
    pub fn axis(self) -> usize {
        match self {
            Face::PosX | Face::NegX => 0,
            Face::PosY | Face::NegY => 1,
            Face::PosZ | Face::NegZ => 2,
        }
    }
    pub fn positive(self) -> bool {
        matches!(self, Face::PosX | Face::PosY | Face::PosZ)
    }
    pub fn vector(self) -> [f64; 3] {
        let mut v = [0.0; 3];
        v[self.axis()] = if self.positive() { 1.0 } else { -1.0 };
        v
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_value(serde_json::Value::String(text.to_ascii_lowercase()))
            .map_err(|_| format!("Unknown board direction {text}."))
    }
    /// Which face points up for a still accelerometer reading (about +1 g on one axis).
    pub fn from_gravity(accel: [f64; 3]) -> Option<Self> {
        let (axis, value) = accel
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(i, v)| (i, *v))?;
        let others_small = accel
            .iter()
            .enumerate()
            .all(|(i, v)| i == axis || v.abs() < 0.35);
        if value.abs() < 0.8 || value.abs() > 1.25 || !others_small {
            return None;
        }
        Some(match (axis, value > 0.0) {
            (0, true) => Face::PosX,
            (0, false) => Face::NegX,
            (1, true) => Face::PosY,
            (1, false) => Face::NegY,
            (2, true) => Face::PosZ,
            _ => Face::NegZ,
        })
    }
}

/// Undo the board's calibration: telemetry (body frame) back to raw sensor readings.
pub fn accel_to_raw(cal: &Calibration, body: [f64; 3]) -> Result<[f64; 3], String> {
    let board = Mount::parse(&cal.mount)?.invert(body);
    Ok([0, 1, 2].map(|i| board[i] / cal.accel_scale[i] + cal.accel_bias[i]))
}

pub fn gyro_to_raw(cal: &Calibration, body: [f64; 3]) -> Result<[f64; 3], String> {
    let board = Mount::parse(&cal.mount)?.invert(body);
    Ok([0, 1, 2].map(|i| board[i] + cal.gyro_bias[i]))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FaceCapture {
    pub face: Face,
    /// Mean raw accelerometer reading (board frame, g) while still in that position.
    pub accel: [f64; 3],
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SixPositionResult {
    pub accel_bias: [f64; 3],
    pub accel_scale: [f64; 3],
    /// Largest |1 g - |calibrated|| over the six captures, before and after (g).
    pub max_error_before_g: f64,
    pub max_error_after_g: f64,
}

fn norm(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// Six-position accelerometer calibration: each axis pointed up (+1 g) and down (-1 g).
/// offset = (up + down) / 2, scale = 2 / (up - down), so the corrected value is ±1 g.
pub fn solve_six_position(captures: &[FaceCapture]) -> Result<SixPositionResult, String> {
    let find = |face: Face| {
        captures
            .iter()
            .rev()
            .find(|c| c.face == face)
            .map(|c| c.accel)
            .ok_or_else(|| {
                format!(
                    "Position {} has not been captured yet.",
                    serde_json::to_value(face).unwrap().as_str().unwrap_or("?")
                )
            })
    };
    let mut bias = [0.0; 3];
    let mut scale = [1.0; 3];
    for axis in 0..3 {
        let (up, down) = match axis {
            0 => (find(Face::PosX)?, find(Face::NegX)?),
            1 => (find(Face::PosY)?, find(Face::NegY)?),
            _ => (find(Face::PosZ)?, find(Face::NegZ)?),
        };
        let span = up[axis] - down[axis];
        if !(1.6..=2.5).contains(&span) {
            return Err(format!(
                "The {} axis readings are inconsistent (span {span:.2} g, expected about 2 g). Hold the board still on each face and capture again.",
                ["X", "Y", "Z"][axis]
            ));
        }
        bias[axis] = (up[axis] + down[axis]) / 2.0;
        scale[axis] = 2.0 / span;
    }
    let corrected = |raw: [f64; 3]| [0, 1, 2].map(|i| (raw[i] - bias[i]) * scale[i]);
    let max_before = captures
        .iter()
        .map(|c| (norm(c.accel) - 1.0).abs())
        .fold(0.0, f64::max);
    let max_after = captures
        .iter()
        .map(|c| (norm(corrected(c.accel)) - 1.0).abs())
        .fold(0.0, f64::max);
    let result = SixPositionResult {
        accel_bias: bias,
        accel_scale: scale,
        max_error_before_g: max_before,
        max_error_after_g: max_after,
    };
    Calibration {
        accel_bias: bias,
        accel_scale: scale,
        ..Calibration::default()
    }
    .validate()
    .map_err(|e| format!("The result is outside the sensor's plausible range: {e}"))?;
    Ok(result)
}

/// Roll and pitch (degrees) from a still body-frame accelerometer reading, minus the zero.
pub fn tilt_angles(accel: [f64; 3], roll0: f64, pitch0: f64) -> (f64, f64) {
    let roll = accel[1].atan2(accel[2]).to_degrees();
    let pitch = (-accel[0])
        .atan2((accel[1] * accel[1] + accel[2] * accel[2]).sqrt())
        .to_degrees();
    let mut r = roll - roll0;
    while r > 180.0 {
        r -= 360.0;
    }
    while r < -180.0 {
        r += 360.0;
    }
    (r, (pitch - pitch0).clamp(-90.0, 90.0))
}

pub fn stride_from_height(height_cm: u16) -> f64 {
    STRIDE_PER_HEIGHT * height_cm as f64 / 100.0
}

/// Counts steps from accelerometer magnitude: remove the ~1 s moving mean, then count peaks
/// above `threshold_g` that are at least 0.3 s apart (at most ~3.3 steps per second).
pub fn count_steps(accel: &[[f64; 3]], rate_hz: f64, threshold_g: f64) -> usize {
    if accel.len() < 3 || rate_hz <= 0.0 {
        return 0;
    }
    let mags: Vec<f64> = accel.iter().map(|a| norm(*a)).collect();
    let window = (rate_hz.round() as usize).max(3);
    let min_gap = ((0.3 * rate_hz).ceil() as usize).max(1);
    let mut steps = 0;
    let mut last_peak: Option<usize> = None;
    let mut armed = true;
    let mut sum: f64 = 0.0;
    let mut detrended = Vec::with_capacity(mags.len());
    for (i, m) in mags.iter().enumerate() {
        sum += m;
        if i >= window {
            sum -= mags[i - window];
        }
        let count = (i + 1).min(window) as f64;
        detrended.push(m - sum / count);
    }
    for i in 1..detrended.len().saturating_sub(1) {
        let v = detrended[i];
        if v < threshold_g * 0.3 {
            armed = true;
        }
        let is_peak = v >= threshold_g && v >= detrended[i - 1] && v > detrended[i + 1];
        if is_peak && armed && last_peak.map_or(true, |p| i - p >= min_gap) {
            steps += 1;
            last_peak = Some(i);
            armed = false;
        }
    }
    steps
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LiveRequest {
    /// Telemetry samples as [ax, ay, az, gx, gy, gz] (body frame, calibrated by the board).
    pub samples: Vec<[f64; 6]>,
    pub rate_hz: f64,
    pub calibration: Calibration,
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct LiveAnalysis {
    pub count: usize,
    pub still: bool,
    pub accel_mean: [f64; 3],
    pub gyro_mean: [f64; 3],
    pub accel_std_g: f64,
    pub gyro_std_dps: f64,
    pub raw_accel_mean: [f64; 3],
    pub raw_gyro_mean: [f64; 3],
    /// Board face pointing up (from the raw board-frame reading), when still and clear.
    pub face_up: Option<Face>,
    pub roll_deg: f64,
    pub pitch_deg: f64,
    pub accel_magnitude_g: f64,
    /// |measured| - 1 g: motion acceleration with gravity removed, magnitude only.
    pub linear_accel_g: f64,
    pub linear_accel_ms2: f64,
    pub steps: usize,
    pub duration_s: f64,
    pub cadence_spm: f64,
    pub stride_m: Option<f64>,
    pub stride_source: Option<String>,
    pub speed_mps: Option<f64>,
}

pub const STILL_ACCEL_STD_G: f64 = 0.015;
pub const STILL_GYRO_STD_DPS: f64 = 1.0;
pub const STEP_THRESHOLD_G: f64 = 0.12;

fn mean_std(values: impl Iterator<Item = [f64; 3]> + Clone, n: usize) -> ([f64; 3], f64) {
    let mut mean = [0.0; 3];
    for v in values.clone() {
        for i in 0..3 {
            mean[i] += v[i] / n as f64;
        }
    }
    let var = values
        .map(|v| (0..3).map(|i| (v[i] - mean[i]).powi(2)).sum::<f64>())
        .sum::<f64>()
        / n as f64;
    (mean, var.sqrt())
}

pub fn analyze(request: &LiveRequest) -> Result<LiveAnalysis, String> {
    let n = request.samples.len();
    if n == 0 {
        return Ok(LiveAnalysis::default());
    }
    let cal = &request.calibration;
    let accel = request.samples.iter().map(|s| [s[0], s[1], s[2]]);
    let gyro = request.samples.iter().map(|s| [s[3], s[4], s[5]]);
    let (accel_mean, accel_std) = mean_std(accel.clone(), n);
    let (gyro_mean, gyro_std) = mean_std(gyro, n);
    let still = n >= 5 && accel_std < STILL_ACCEL_STD_G && gyro_std < STILL_GYRO_STD_DPS;
    let raw_accel_mean = accel_to_raw(cal, accel_mean)?;
    let raw_gyro_mean = gyro_to_raw(cal, gyro_mean)?;
    let face_up = if still {
        Face::from_gravity(raw_accel_mean)
    } else {
        None
    };
    let latest = *request.samples.last().unwrap();
    let recent = &request.samples[n.saturating_sub(5)..];
    let (smooth, _) = mean_std(recent.iter().map(|s| [s[0], s[1], s[2]]), recent.len());
    let (roll, pitch) = tilt_angles(smooth, cal.roll0, cal.pitch0);
    let magnitude = norm([latest[0], latest[1], latest[2]]);
    let accel_vec: Vec<[f64; 3]> = accel.collect();
    let rate = if request.rate_hz > 0.0 {
        request.rate_hz
    } else {
        cal.rate_hz as f64
    };
    let steps = count_steps(&accel_vec, rate, STEP_THRESHOLD_G);
    let duration = n as f64 / rate;
    let cadence = if duration > 0.0 {
        steps as f64 / duration * 60.0
    } else {
        0.0
    };
    let stride = cal.effective_stride();
    let speed = stride.map(|(s, _)| steps as f64 * s / duration.max(1e-6) * cal.speed_scale);
    Ok(LiveAnalysis {
        count: n,
        still,
        accel_mean,
        gyro_mean,
        accel_std_g: accel_std,
        gyro_std_dps: gyro_std,
        raw_accel_mean,
        raw_gyro_mean,
        face_up,
        roll_deg: roll,
        pitch_deg: pitch,
        accel_magnitude_g: magnitude,
        linear_accel_g: magnitude - 1.0,
        linear_accel_ms2: (magnitude - 1.0) * G,
        steps,
        duration_s: duration,
        cadence_spm: cadence,
        stride_m: stride.map(|(s, _)| s),
        stride_source: stride.map(|(_, label)| label.to_owned()),
        speed_mps: speed,
    })
}

/// Stride from a calibration walk: a known distance, or a known time at a known speed.
pub fn stride_from_walk(
    steps: usize,
    distance_m: Option<f64>,
    duration_s: f64,
    speed_mps: Option<f64>,
) -> Result<f64, String> {
    if steps < 10 {
        return Err("Walk at least 10 steps so the stride is meaningful.".into());
    }
    let distance = match (distance_m, speed_mps) {
        (Some(d), _) if d > 0.0 => d,
        (_, Some(v)) if v > 0.0 && duration_s > 0.0 => v * duration_s,
        _ => return Err("Enter the distance walked, or the treadmill speed.".into()),
    };
    let stride = distance / steps as f64;
    if !in_range(stride, 0.2, 2.5) {
        return Err(format!("That gives {stride:.2} m per step, which is outside 0.2-2.5 m. Check the distance and walk again."));
    }
    Ok(stride)
}

// ---- Profiles (host-side copies) -------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationProfile {
    pub format: String,
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub saved_unix: u64,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub notes: String,
    pub calibration: Calibration,
}

impl CalibrationProfile {
    pub fn new(name: &str, calibration: Calibration, notes: &str) -> Self {
        Self {
            format: PROFILE_FORMAT.into(),
            version: PROFILE_VERSION,
            name: name.trim().to_owned(),
            saved_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            source: "WearableAI Studio".into(),
            notes: notes.to_owned(),
            calibration,
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let profile: CalibrationProfile =
            serde_json::from_str(text).map_err(|e| format!("Not a calibration profile: {e}"))?;
        if profile.format != PROFILE_FORMAT || profile.version != PROFILE_VERSION {
            return Err("This file is not an ARP-2040 calibration profile (version 1).".into());
        }
        if profile.name.trim().is_empty() {
            return Err("The profile has no name.".into());
        }
        profile.calibration.validate()?;
        Ok(profile)
    }
}

pub fn safe_file_name(name: &str) -> Result<String, String> {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().to_owned();
    if cleaned.is_empty() || cleaned.len() > 64 {
        return Err("Profile names need 1-64 letters, digits, spaces, - or _.".into());
    }
    Ok(cleaned)
}

fn profiles_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not locate the Studio data folder: {e}"))?
        .join("calibration")
        .join("profiles");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn write_profile(path: &Path, profile: &CalibrationProfile) -> Result<(), String> {
    let text = serde_json::to_string_pretty(profile).map_err(|e| e.to_string())?;
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, text).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("Could not save {}: {e}", path.display()))
}

pub fn list_profiles_in(dir: &Path) -> Vec<CalibrationProfile> {
    let mut out: Vec<CalibrationProfile> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| CalibrationProfile::parse(&t).ok())
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

// ---- Tauri commands ----------------------------------------------------------------------

#[tauri::command]
pub fn calibration_send(
    app: AppHandle,
    serial: State<'_, SerialConnection>,
    commands: State<'_, DeviceCommandState>,
    device_pub: String,
    nonce: String,
    calibration: Calibration,
    persist: bool,
) -> Result<u32, String> {
    calibration.validate()?;
    let args = calibration.to_args_json(persist);
    send_authenticated(
        &app,
        &serial,
        &commands,
        &device_pub,
        &nonce,
        "cal_set",
        Some(&args),
    )
}

#[tauri::command]
pub fn calibration_reset(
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
        "cal_reset",
        None,
    )
}

#[tauri::command]
pub fn calibration_analyze(request: LiveRequest) -> Result<LiveAnalysis, String> {
    analyze(&request)
}

#[tauri::command]
pub fn calibration_solve_six(captures: Vec<FaceCapture>) -> Result<SixPositionResult, String> {
    solve_six_position(&captures)
}

#[tauri::command]
pub fn calibration_mount(up: String, forward: String) -> Result<String, String> {
    Ok(Mount::from_up_forward(Face::parse(&up)?, Face::parse(&forward)?)?.to_string())
}

#[tauri::command]
pub fn calibration_stride(
    steps: usize,
    distance_m: Option<f64>,
    duration_s: f64,
    speed_mps: Option<f64>,
) -> Result<f64, String> {
    stride_from_walk(steps, distance_m, duration_s, speed_mps)
}

#[tauri::command]
pub fn calibration_profiles(app: AppHandle) -> Result<Vec<CalibrationProfile>, String> {
    Ok(list_profiles_in(&profiles_dir(&app)?))
}

#[tauri::command]
pub fn calibration_profile_save(
    app: AppHandle,
    name: String,
    calibration: Calibration,
    notes: Option<String>,
) -> Result<CalibrationProfile, String> {
    calibration.validate()?;
    let file = safe_file_name(&name)?;
    let profile = CalibrationProfile::new(&name, calibration, notes.as_deref().unwrap_or(""));
    write_profile(&profiles_dir(&app)?.join(format!("{file}.json")), &profile)?;
    Ok(profile)
}

#[tauri::command]
pub fn calibration_profile_delete(app: AppHandle, name: String) -> Result<(), String> {
    let path = profiles_dir(&app)?.join(format!("{}.json", safe_file_name(&name)?));
    std::fs::remove_file(&path).map_err(|e| format!("Could not delete {}: {e}", path.display()))
}

#[tauri::command]
pub fn calibration_profile_export(
    app: AppHandle,
    name: String,
    path: String,
) -> Result<String, String> {
    let source = profiles_dir(&app)?.join(format!("{}.json", safe_file_name(&name)?));
    let profile = CalibrationProfile::parse(
        &std::fs::read_to_string(&source)
            .map_err(|e| format!("Could not read the profile: {e}"))?,
    )?;
    let mut target = PathBuf::from(path);
    if target.extension().is_none() {
        target.set_extension("json");
    }
    write_profile(&target, &profile)?;
    Ok(target.display().to_string())
}

#[tauri::command]
pub fn calibration_profile_import(
    app: AppHandle,
    path: String,
) -> Result<CalibrationProfile, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Could not read {path}: {e}"))?;
    let profile = CalibrationProfile::parse(&text)?;
    let file = safe_file_name(&profile.name)?;
    write_profile(&profiles_dir(&app)?.join(format!("{file}.json")), &profile)?;
    Ok(profile)
}

/// Keeps Studio's copy of the board's current calibration (`calibration/board-<id>.json`).
#[tauri::command]
pub fn calibration_remember(
    app: AppHandle,
    device: String,
    calibration: Calibration,
) -> Result<(), String> {
    calibration.validate()?;
    let dir = profiles_dir(&app)?
        .parent()
        .map(Path::to_path_buf)
        .ok_or("No calibration folder")?;
    // The board's identity key changes at every boot, so one rolling copy is kept rather than one file per key.
    let id: String = device
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect();
    let note = if id.is_empty() {
        "Last calibration read from the board".to_string()
    } else {
        format!("Last calibration read from the board (identity {id}…)")
    };
    let profile = CalibrationProfile::new("Last board calibration", calibration, &note);
    write_profile(&dir.join("board-last.json"), &profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn mount_parsing_and_rotation_check() {
        assert_eq!(Mount::parse("+x+y+z").unwrap(), Mount([1, 2, 3]));
        assert_eq!(Mount::parse("-Y+X+z").unwrap().to_string(), "-y+x+z");
        assert!(Mount::parse("+x-y-z").is_ok());
        assert!(Mount::parse("+y+x+z").is_err(), "mirror image");
        assert!(Mount::parse("+x+x+z").is_err());
        assert!(Mount::parse("x+y+z").is_err());
        let m = Mount::parse("-y+x+z").unwrap();
        let v = [0.1, 0.2, 0.3];
        assert_eq!(m.apply(v), [-0.2, 0.1, 0.3]);
        assert_eq!(m.invert(m.apply(v)), v);
    }

    #[test]
    fn every_up_forward_pair_gives_a_rotation() {
        for up in Face::ALL {
            for forward in Face::ALL {
                let result = Mount::from_up_forward(up, forward);
                if up.axis() == forward.axis() {
                    assert!(result.is_err());
                    continue;
                }
                let mount = result.unwrap();
                assert!(mount.is_rotation(), "{up:?} {forward:?}");
                assert_eq!(mount.apply(up.vector()), [0.0, 0.0, 1.0]);
                assert_eq!(mount.apply(forward.vector()), [1.0, 0.0, 0.0]);
            }
        }
        // Flat on a table, USB toward the front: identity.
        assert_eq!(
            Mount::from_up_forward(Face::PosZ, Face::PosX)
                .unwrap()
                .to_string(),
            "+x+y+z"
        );
    }

    /// Simulated sensor with a known offset and scale error.
    fn raw_reading(truth: [f64; 3], bias: [f64; 3], gain: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|i| truth[i] * gain[i] + bias[i])
    }

    #[test]
    fn six_position_recovers_offset_and_scale() {
        let bias = [0.031, -0.018, 0.052];
        let gain = [1.012, 0.987, 1.024];
        let captures: Vec<FaceCapture> = Face::ALL
            .iter()
            .map(|&face| FaceCapture {
                face,
                accel: raw_reading(face.vector(), bias, gain),
            })
            .collect();
        let result = solve_six_position(&captures).unwrap();
        for i in 0..3 {
            assert!(close(result.accel_bias[i], bias[i], 1e-9));
            assert!(close(result.accel_scale[i], 1.0 / gain[i], 1e-9));
        }
        assert!(result.max_error_before_g > 0.02);
        assert!(result.max_error_after_g < 1e-9);
    }

    #[test]
    fn six_position_rejects_missing_or_bad_captures() {
        let mut captures: Vec<FaceCapture> = Face::ALL
            .iter()
            .map(|&face| FaceCapture {
                face,
                accel: face.vector(),
            })
            .collect();
        captures.pop();
        assert!(solve_six_position(&captures)
            .unwrap_err()
            .contains("not been captured"));
        let mut wrong: Vec<FaceCapture> = Face::ALL
            .iter()
            .map(|&face| FaceCapture {
                face,
                accel: face.vector(),
            })
            .collect();
        wrong[1].accel = [0.0, 0.0, 0.9]; // "-z" captured while still face up
        assert!(solve_six_position(&wrong)
            .unwrap_err()
            .contains("inconsistent"));
    }

    #[test]
    fn telemetry_inverts_to_raw_readings() {
        let cal = Calibration {
            accel_bias: [0.02, -0.01, 0.03],
            accel_scale: [1.01, 0.99, 1.02],
            gyro_bias: [0.5, -1.0, 0.25],
            mount: "-y+x+z".into(),
            ..Calibration::default()
        };
        let raw = [0.3, -0.4, 0.9];
        let board = [0, 1, 2].map(|i| (raw[i] - cal.accel_bias[i]) * cal.accel_scale[i]);
        let body = Mount::parse(&cal.mount).unwrap().apply(board);
        let back = accel_to_raw(&cal, body).unwrap();
        for i in 0..3 {
            assert!(close(back[i], raw[i], 1e-12));
        }
        let g_raw = [10.0, -5.0, 2.0];
        let g_body = Mount::parse(&cal.mount)
            .unwrap()
            .apply([0, 1, 2].map(|i| g_raw[i] - cal.gyro_bias[i]));
        assert_eq!(gyro_to_raw(&cal, g_body).unwrap(), g_raw);
    }

    #[test]
    fn faces_from_gravity() {
        assert_eq!(Face::from_gravity([0.01, -0.02, 0.99]), Some(Face::PosZ));
        assert_eq!(Face::from_gravity([-1.02, 0.05, 0.0]), Some(Face::NegX));
        assert_eq!(Face::from_gravity([0.7, 0.7, 0.0]), None);
        assert_eq!(Face::from_gravity([0.0, 0.0, 0.5]), None);
    }

    #[test]
    fn tilt_angles_and_zero() {
        let (r, p) = tilt_angles([0.0, 0.0, 1.0], 0.0, 0.0);
        assert!(close(r, 0.0, 1e-9) && close(p, 0.0, 1e-9));
        let s = 30_f64.to_radians();
        let (r, p) = tilt_angles([0.0, s.sin(), s.cos()], 0.0, 0.0);
        assert!(close(r, 30.0, 1e-9) && close(p, 0.0, 1e-9));
        let (_, p) = tilt_angles([-s.sin(), 0.0, s.cos()], 0.0, 0.0);
        assert!(close(p, 30.0, 1e-9));
        let (r, _) = tilt_angles([0.0, s.sin(), s.cos()], 30.0, 0.0);
        assert!(close(r, 0.0, 1e-9));
        let (r, _) = tilt_angles([0.0, -0.01, -1.0], -170.0, 0.0);
        assert!((-180.0..=180.0).contains(&r));
    }

    fn walking(rate: f64, seconds: f64, steps_per_s: f64) -> Vec<[f64; 3]> {
        let n = (rate * seconds) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                [
                    0.02,
                    0.0,
                    1.0 + 0.3 * (2.0 * std::f64::consts::PI * steps_per_s * t).sin(),
                ]
            })
            .collect()
    }

    #[test]
    fn step_counting_on_synthetic_walk() {
        for rate in [20.0, 50.0] {
            let samples = walking(rate, 20.0, 1.8);
            let steps = count_steps(&samples, rate, STEP_THRESHOLD_G);
            assert!((34..=37).contains(&steps), "rate {rate}: {steps} steps");
        }
        let still: Vec<[f64; 3]> = (0..400).map(|_| [0.0, 0.0, 1.0]).collect();
        assert_eq!(count_steps(&still, 20.0, STEP_THRESHOLD_G), 0);
    }

    #[test]
    fn stride_and_speed() {
        assert!(close(stride_from_height(180), 0.7452, 1e-9));
        assert!(close(
            stride_from_walk(40, Some(30.0), 25.0, None).unwrap(),
            0.75,
            1e-12
        ));
        assert!(close(
            stride_from_walk(50, None, 30.0, Some(1.25)).unwrap(),
            0.75,
            1e-12
        ));
        assert!(stride_from_walk(5, Some(3.0), 3.0, None).is_err());
        assert!(stride_from_walk(40, Some(300.0), 25.0, None).is_err());
        let mut cal = Calibration::default();
        assert!(cal.effective_stride().is_none());
        cal.height_cm = 170;
        assert_eq!(cal.effective_stride().unwrap().1, "estimated from height");
        cal.stride_m = 0.8;
        assert_eq!(cal.effective_stride().unwrap(), (0.8, "calibrated"));
        let samples: Vec<[f64; 6]> = walking(20.0, 20.0, 2.0)
            .into_iter()
            .map(|a| [a[0], a[1], a[2], 0.0, 0.0, 0.0])
            .collect();
        let live = analyze(&LiveRequest {
            samples,
            rate_hz: 20.0,
            calibration: cal,
        })
        .unwrap();
        assert!(!live.still);
        assert!((38..=41).contains(&live.steps));
        let speed = live.speed_mps.unwrap();
        assert!((1.5..=1.65).contains(&speed), "{speed}");
    }

    #[test]
    fn analysis_detects_stillness_and_face() {
        let cal = Calibration {
            mount: "-y+x+z".into(),
            ..Calibration::default()
        };
        // Board lying on its +X face up: raw (1,0,0); body = mount(board) = (0, 1, 0).
        let samples: Vec<[f64; 6]> = (0..40)
            .map(|i| {
                [
                    0.0,
                    1.0 + 0.001 * ((i % 3) as f64 - 1.0),
                    0.0,
                    0.1,
                    -0.1,
                    0.05,
                ]
            })
            .collect();
        let live = analyze(&LiveRequest {
            samples,
            rate_hz: 20.0,
            calibration: cal,
        })
        .unwrap();
        assert!(live.still);
        assert_eq!(live.face_up, Some(Face::PosX));
        assert!(close(live.raw_accel_mean[0], 1.0, 1e-3));
    }

    #[test]
    fn validation_and_wire_encoding() {
        let mut cal = Calibration::default();
        assert!(cal.validate().is_ok());
        cal.accel_scale[0] = 1.3;
        assert!(cal.validate().is_err());
        let mut cal = Calibration {
            accel_bias: [0.012345, -0.000001, 0.03],
            gyro_bias: [0.12345, -0.456, 0.789],
            mount: "-Y+x+z".into(),
            lpf_hz: 5.0,
            rate_hz: 10,
            roll0: -12.5,
            pitch0: 3.25,
            stride_m: 0.762,
            height_cm: 180,
            speed_scale: 1.05,
            ..Calibration::default()
        };
        let args = cal.to_args_json(true);
        assert_eq!(
            args,
            r#"{"ab":[0.01235,0.00000,0.03000],"as":[1.00000,1.00000,1.00000],"gb":[0.1235,-0.4560,0.7890],"mount":"-y+x+z","lpf_hz":5.00,"rate_hz":10,"roll0":-12.50,"pitch0":3.25,"stride_m":0.762,"height_cm":180,"speed_scale":1.050,"persist":true}"#
        );
        // Whole signed command line stays inside the board's 512-byte limit.
        let line = crate::device_commands::build_command(
            2_147_483_647,
            "cal_set",
            Some(&args),
            Some((&[7; 32], &[9; 32], &[1; 16])),
        );
        assert!(
            line.len() <= crate::device_commands::MAX_COMMAND_LINE,
            "{}",
            line.len()
        );
        // The board's cal_get reply parses straight into the struct.
        let reply = r#"{"rev":3,"ab":[0.01,0,0],"as":[1,1,1],"gb":[0,0,0],"mount":"+x+y+z","lpf_hz":0.00,"rate_hz":20,"roll0":0.00,"pitch0":0.00,"stride_m":0.000,"height_cm":0,"speed_scale":1.000,"default":false,"persisted":true}"#;
        let parsed: Calibration = serde_json::from_str(reply).unwrap();
        assert_eq!(parsed.accel_bias[0], 0.01);
        cal.mount = "+y+x+z".into();
        assert!(cal.validate().is_err());
    }

    #[test]
    fn profiles_round_trip_and_reject_foreign_files() {
        let profile = CalibrationProfile::new(
            "Wrist, left",
            Calibration {
                height_cm: 175,
                ..Calibration::default()
            },
            "",
        );
        let text = serde_json::to_string(&profile).unwrap();
        assert_eq!(CalibrationProfile::parse(&text).unwrap(), profile);
        assert!(CalibrationProfile::parse(
            r#"{"format":"other","version":1,"name":"x","calibration":{}}"#
        )
        .is_err());
        let bad = text.replace("\"height_cm\":175", "\"height_cm\":20");
        assert!(CalibrationProfile::parse(&bad).is_err());
        assert_eq!(safe_file_name(" Wrist, left ").unwrap(), "Wrist_ left");
        assert!(safe_file_name("   ").is_err());
        let dir = std::env::temp_dir().join(format!("arp-cal-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_profile(&dir.join("a.json"), &profile).unwrap();
        std::fs::write(dir.join("junk.json"), "{}").unwrap();
        let listed = list_profiles_in(&dir);
        assert_eq!(listed.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
