use serde::{Deserialize, Serialize};

const MAX_LINE_BYTES: usize = 1024;
const PROTOCOL_NAME: &str = "arp2040-jsonl";
const PROTOCOL_VERSION: u8 = 1;

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceRecord {
    Capabilities {
        protocol: String,
        version: u8,
        device: String,
        imu: bool,
        sample_rate_hz: u16,
        sensor_rate_hz: u16,
        accel_unit: String,
        gyro_unit: String,
        audio: bool,
        init_error: Option<i32>,
        /// Command channel version advertised by firmware that accepts host commands.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commands: Option<u8>,
        /// Calibration revision (firmware 0.4.0+); changes whenever any host changes it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cal_rev: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        calibrated: Option<bool>,
    },
    Imu {
        seq: u32,
        timestamp_ms: u32,
        accel_g: [f32; 3],
        gyro_dps: [f32; 3],
    },
    Error {
        operation: String,
        code: i32,
    },
    /// Reply to a host command (command channel v1); never interleaved inside other records.
    Resp {
        id: u32,
        op: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
    },
    /// Asynchronous device notification (for example a physical pairing confirmation).
    Event {
        event: String,
    },
}

const DEVICE_EVENTS: [&str; 6] = [
    "pair_confirmed",
    "pair_expired",
    "pair_cancelled",
    "pairings_reset",
    "reset_expired",
    "reset_cancelled",
];

impl DeviceRecord {
    fn is_valid(&self) -> bool {
        match self {
            Self::Capabilities {
                protocol,
                version,
                device,
                accel_unit,
                gyro_unit,
                sample_rate_hz,
                sensor_rate_hz,
                ..
            } => {
                !device.trim().is_empty()
                    && protocol == PROTOCOL_NAME
                    && *version == PROTOCOL_VERSION
                    && accel_unit == "g"
                    && gyro_unit == "dps"
                    && *sample_rate_hz <= 1000
                    && *sensor_rate_hz <= 1000
            }
            Self::Imu {
                accel_g, gyro_dps, ..
            } => {
                accel_g
                    .iter()
                    .all(|value| value.is_finite() && value.abs() <= 4.0)
                    && gyro_dps
                        .iter()
                        .all(|value| value.is_finite() && value.abs() <= 2000.0)
            }
            Self::Error { operation, .. } => !operation.trim().is_empty(),
            Self::Resp {
                ok, result, error, ..
            } => {
                if *ok {
                    result.as_ref().is_some_and(serde_json::Value::is_object) && error.is_none()
                } else {
                    error.as_ref().is_some_and(|value| !value.trim().is_empty()) && result.is_none()
                }
            }
            Self::Event { event } => DEVICE_EVENTS.contains(&event.as_str()),
        }
    }
}

#[derive(Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SerialReadBatch {
    pub records: Vec<DeviceRecord>,
    pub malformed_records: usize,
    pub bytes_read: usize,
    pub bytes_available: usize,
    /// Set while a Studio job (flash, validation) is using the port; no records are read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspended: Option<String>,
}

#[derive(Default)]
pub struct JsonlDecoder {
    line: Vec<u8>,
    discarding_oversized_line: bool,
}

impl JsonlDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> SerialReadBatch {
        let mut batch = SerialReadBatch::default();

        for &byte in bytes {
            if byte == b'\n' {
                if self.discarding_oversized_line {
                    batch.malformed_records += 1;
                    self.discarding_oversized_line = false;
                    self.line.clear();
                    continue;
                }

                if !self.line.is_empty() {
                    if self.line.last() == Some(&b'\r') {
                        self.line.pop();
                    }
                    match serde_json::from_slice::<DeviceRecord>(&self.line) {
                        Ok(record) if record.is_valid() => batch.records.push(record),
                        _ => batch.malformed_records += 1,
                    }
                }
                self.line.clear();
            } else if !self.discarding_oversized_line {
                if self.line.len() == MAX_LINE_BYTES {
                    self.line.clear();
                    self.discarding_oversized_line = true;
                } else {
                    self.line.push(byte);
                }
            }
        }

        batch
    }

    pub fn reset(&mut self) {
        self.line.clear();
        self.discarding_oversized_line = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceRecord, JsonlDecoder};

    #[test]
    fn demultiplexes_command_responses_and_events_between_telemetry_records() {
        let mut decoder = JsonlDecoder::default();
        let stream = concat!(
            r#"{"type":"imu","seq":1,"timestamp_ms":10,"accel_g":[0,0,1],"gyro_dps":[0,0,0]}"#,
            "\n",
            r#"{"type":"resp","id":4,"op":"ping","ok":true,"result":{"uptime_ms":10}}"#,
            "\r\n",
            r#"{"type":"event","event":"pair_confirmed"}"#,
            "\n",
            r#"{"type":"resp","id":5,"op":"set_stream","ok":false,"error":"not_paired","code":-1}"#,
            "\n",
            r#"{"type":"resp","id":6,"op":"ping","ok":true}"#,
            "\n",
            r#"{"type":"event","event":"format_everything"}"#,
            "\n",
            r#"{"type":"capabilities","protocol":"arp2040-jsonl","version":1,"device":"nano","imu":true,"sample_rate_hz":20,"sensor_rate_hz":104,"accel_unit":"g","gyro_unit":"dps","audio":false,"init_error":null,"commands":1}"#,
            "\n",
        );
        let batch = decoder.push(stream.as_bytes());
        assert_eq!(batch.malformed_records, 2);
        assert_eq!(batch.records.len(), 5);
        assert!(matches!(
            batch.records[1],
            DeviceRecord::Resp {
                id: 4,
                ok: true,
                ..
            }
        ));
        assert!(
            matches!(&batch.records[2], DeviceRecord::Event { event } if event == "pair_confirmed")
        );
        assert!(matches!(
            &batch.records[3],
            DeviceRecord::Resp {
                ok: false,
                code: Some(-1),
                ..
            }
        ));
        assert!(matches!(
            batch.records[4],
            DeviceRecord::Capabilities {
                commands: Some(1),
                ..
            }
        ));
    }

    const CAPABILITIES: &str = r#"{"type":"capabilities","protocol":"arp2040-jsonl","version":1,"device":"nano-rp2040-connect","imu":true,"sample_rate_hz":20,"sensor_rate_hz":104,"accel_unit":"g","gyro_unit":"dps","audio":false,"init_error":null}"#;
    const IMU_SAMPLE: &str = r#"{"type":"imu","seq":7,"timestamp_ms":350,"accel_g":[0.0,0.0,1.0],"gyro_dps":[0.1,-0.2,0.3]}"#;

    #[test]
    fn decodes_fragmented_and_concatenated_records() {
        let mut decoder = JsonlDecoder::default();
        let first = decoder.push(&CAPABILITIES.as_bytes()[..47]);
        assert!(first.records.is_empty());

        let remainder = format!("{}\n{}\r\n", &CAPABILITIES[47..], IMU_SAMPLE);
        let batch = decoder.push(remainder.as_bytes());
        assert_eq!(batch.malformed_records, 0);
        assert_eq!(batch.records.len(), 2);
        assert!(matches!(
            &batch.records[0],
            DeviceRecord::Capabilities { .. }
        ));
        assert!(matches!(
            &batch.records[1],
            DeviceRecord::Imu {
                seq: 7,
                timestamp_ms: 350,
                ..
            }
        ));
    }

    #[test]
    fn rejects_invalid_schema_and_recovers_at_next_line() {
        let mut decoder = JsonlDecoder::default();
        let input = format!(
            "{{\"type\":\"capabilities\",\"protocol\":\"wrong\",\"version\":1,\"device\":\"x\",\"imu\":false,\"sample_rate_hz\":0,\"sensor_rate_hz\":0,\"accel_unit\":\"g\",\"gyro_unit\":\"dps\",\"audio\":false,\"init_error\":null}}\n{}\n",
            IMU_SAMPLE
        );
        let batch = decoder.push(input.as_bytes());
        assert_eq!(batch.malformed_records, 1);
        assert_eq!(batch.records.len(), 1);
    }

    #[test]
    fn bounds_lines_and_recovers_after_oversized_record() {
        let mut decoder = JsonlDecoder::default();
        let mut input = vec![b'x'; 1025];
        input.push(b'\n');
        input.extend_from_slice(IMU_SAMPLE.as_bytes());
        input.push(b'\n');

        let batch = decoder.push(&input);
        assert_eq!(batch.malformed_records, 1);
        assert_eq!(batch.records.len(), 1);
    }

    #[test]
    fn rejects_out_of_range_samples_and_accepts_sensor_limits() {
        let mut decoder = JsonlDecoder::default();
        let out_of_range = r#"{"type":"imu","seq":8,"timestamp_ms":400,"accel_g":[4.01,0.0,0.0],"gyro_dps":[0.0,0.0,0.0]}"#;
        let at_limits = r#"{"type":"imu","seq":9,"timestamp_ms":450,"accel_g":[-4.0,4.0,0.0],"gyro_dps":[-2000.0,2000.0,0.0]}"#;
        let batch = decoder.push(format!("{out_of_range}\n{at_limits}\n").as_bytes());

        assert_eq!(batch.malformed_records, 1);
        assert_eq!(batch.records.len(), 1);
        assert!(matches!(
            &batch.records[0],
            DeviceRecord::Imu { seq: 9, .. }
        ));
    }

    #[test]
    fn rejects_coerced_json_types() {
        let mut decoder = JsonlDecoder::default();
        let string_axis = r#"{"type":"imu","seq":1,"timestamp_ms":50,"accel_g":[0.0,"0.0",1.0],"gyro_dps":[0.0,0.0,0.0]}"#;
        let fractional_sequence = r#"{"type":"imu","seq":1.5,"timestamp_ms":50,"accel_g":[0.0,0.0,1.0],"gyro_dps":[0.0,0.0,0.0]}"#;
        let batch = decoder.push(format!("{string_axis}\n{fractional_sequence}\n").as_bytes());

        assert_eq!(batch.malformed_records, 2);
        assert!(batch.records.is_empty());
    }

    #[test]
    fn rejects_invalid_utf8_and_recovers_at_next_line() {
        let mut decoder = JsonlDecoder::default();
        let mut invalid_utf8 = br#"{"type":"imu","seq":1,"timestamp_ms":50,"accel_g":[0,0,1],"gyro_dps":[0,0,0],"extra":"x"}"#.to_vec();
        let invalid_byte = invalid_utf8.iter().rposition(|byte| *byte == b'x').unwrap();
        invalid_utf8[invalid_byte] = 0xff;
        invalid_utf8.push(b'\n');
        invalid_utf8.extend_from_slice(IMU_SAMPLE.as_bytes());
        invalid_utf8.push(b'\n');

        let batch = decoder.push(&invalid_utf8);

        assert_eq!(batch.malformed_records, 1);
        assert_eq!(batch.records.len(), 1);
        assert!(matches!(
            &batch.records[0],
            DeviceRecord::Imu { seq: 7, .. }
        ));
    }

    #[test]
    fn rejects_blank_required_text_fields_and_recovers() {
        let mut decoder = JsonlDecoder::default();
        let blank_device = CAPABILITIES.replace("nano-rp2040-connect", " ");
        let blank_operation = r#"{"type":"error","operation":" ","code":1}"#;
        let batch =
            decoder.push(format!("{blank_device}\n{blank_operation}\n{IMU_SAMPLE}\n").as_bytes());

        assert_eq!(batch.malformed_records, 2);
        assert_eq!(batch.records.len(), 1);
        assert!(matches!(
            &batch.records[0],
            DeviceRecord::Imu { seq: 7, .. }
        ));
    }

    #[test]
    fn decodes_calibration_revision_from_capabilities() {
        let mut decoder = JsonlDecoder::default();
        let line = format!(
            "{}\n",
            CAPABILITIES.replace(
                "\"init_error\":null",
                "\"init_error\":null,\"commands\":1,\"cal_rev\":4,\"calibrated\":true"
            )
        );
        let batch = decoder.push(line.as_bytes());
        assert_eq!(batch.malformed_records, 0);
        assert!(matches!(
            batch.records[0],
            DeviceRecord::Capabilities {
                cal_rev: Some(4),
                calibrated: Some(true),
                ..
            }
        ));
    }

    #[test]
    fn reset_discards_partial_record() {
        let mut decoder = JsonlDecoder::default();
        decoder.push(&IMU_SAMPLE.as_bytes()[..20]);
        decoder.reset();
        let batch = decoder.push(format!("{IMU_SAMPLE}\n").as_bytes());
        assert_eq!(batch.records.len(), 1);
        assert_eq!(batch.malformed_records, 0);
    }
}
