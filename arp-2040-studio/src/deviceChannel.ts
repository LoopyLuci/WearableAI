// The board's command channel as seen by the UI. Studio's serial poll hands every record to
// `dispatchDeviceRecords`; panels await replies by id and subscribe to device events. Key
// material never reaches the webview: the native side builds and signs every command.
import { invoke } from '@tauri-apps/api/core';

export interface RespRecord {
  type: 'resp';
  id: number;
  op: string;
  ok: boolean;
  result?: Record<string, unknown>;
  error?: string;
  code?: number;
}

export type DeviceEventName =
  | 'pair_confirmed'
  | 'pair_expired'
  | 'pair_cancelled'
  | 'pairings_reset'
  | 'reset_expired'
  | 'reset_cancelled';

export interface EventRecord {
  type: 'event';
  event: DeviceEventName;
}

export interface DevicePairing {
  devicePub: string;
  pairedAtUnix: number;
}

export interface TelemetrySample {
  seq: number;
  timestamp_ms: number;
  accel_g: [number, number, number];
  gyro_dps: [number, number, number];
}

export interface TelemetryCapabilities {
  sample_rate_hz: number;
  cal_rev?: number;
  calibrated?: boolean;
  commands?: number;
}

const RESPONSE_TIMEOUT_MS = 5000;
const waiters = new Map<number, (record: RespRecord) => void>();
const listeners = new Set<(event: EventRecord) => void>();
const telemetryListeners = new Set<(samples: TelemetrySample[], capabilities?: TelemetryCapabilities) => void>();

/** Live telemetry for panels that analyse it (Calibration). Called once per serial poll. */
export function onTelemetry(listener: (samples: TelemetrySample[], capabilities?: TelemetryCapabilities) => void) {
  telemetryListeners.add(listener);
  return () => {
    telemetryListeners.delete(listener);
  };
}

export function dispatchDeviceRecords(records: Array<{ type: string }>) {
  if (telemetryListeners.size > 0) {
    const samples = records.filter((r) => r.type === 'imu') as unknown as TelemetrySample[];
    const caps = records.filter((r) => r.type === 'capabilities') as unknown as TelemetryCapabilities[];
    const latest = caps[caps.length - 1];
    if (samples.length > 0 || latest) for (const listener of telemetryListeners) listener(samples, latest);
  }
  for (const record of records) {
    if (record.type === 'resp') {
      const resp = record as RespRecord;
      const waiter = waiters.get(resp.id);
      if (waiter) {
        waiters.delete(resp.id);
        waiter(resp);
      }
    } else if (record.type === 'event') {
      for (const listener of listeners) listener(record as EventRecord);
    }
  }
}

export function onDeviceEvent(listener: (event: EventRecord) => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function awaitResponse(id: number, timeoutMs = RESPONSE_TIMEOUT_MS) {
  return new Promise<RespRecord>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      waiters.delete(id);
      reject(new Error('The board did not reply within 5 s. Is it connected and running firmware with command support?'));
    }, timeoutMs);
    waiters.set(id, (record) => {
      window.clearTimeout(timer);
      resolve(record);
    });
  });
}

export function expectOk(record: RespRecord) {
  if (!record.ok) throw new Error(`The board refused ${record.op}: ${record.error} (${record.code})`);
  return record.result ?? {};
}

export async function send(command: string, args?: Record<string, unknown>) {
  return expectOk(await awaitResponse(await invoke<number>(command, args)));
}

export const deviceOp = (op: 'ping' | 'info' | 'status' | 'challenge' | 'pair_cancel' | 'reset_pairings' | 'cal_get') =>
  send('device_command', { op });

export async function challenge(): Promise<string> {
  const result = await deviceOp('challenge');
  if (typeof result.nonce !== 'string') throw new Error('The board returned no challenge.');
  return result.nonce;
}

export async function storedPairings() {
  return invoke<DevicePairing[]>('device_pairings');
}

export interface PairingStart {
  devicePub: string;
  code: string;
  confirm: 'host' | 'face_down';
  holdMs: number;
}

/** Starts pairing: the board answers with its key and code; Studio verifies the code. */
export async function beginPairing(): Promise<PairingStart> {
  const result = await send('device_pair_begin');
  const code = await invoke<string>('device_pair_prepare', {
    devicePub: result.device_pub,
    pairNonce: result.pair_nonce,
    code: result.code,
  });
  return {
    devicePub: String(result.device_pub),
    code,
    confirm: result.confirm === 'face_down' ? 'face_down' : 'host',
    holdMs: Number(result.hold_ms ?? 0),
  };
}

/** Completes pairing after the user confirmed in Studio (and, in strict mode, held the board). */
export async function finishPairing(devicePub: string) {
  await send('device_pair_confirm');
  await invoke('device_pair_commit', { devicePub });
}

export async function setConfirmMode(devicePub: string, mode: 'host' | 'face_down') {
  const nonce = await challenge();
  return send('device_set_confirm_mode', { devicePub, nonce, mode });
}
