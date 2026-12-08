import { useEffect, useState, useRef, useCallback } from 'react';
import { invoke as tauriInvoke, isTauri } from '@tauri-apps/api/core';
import { getCurrent, onOpenUrl } from '@tauri-apps/plugin-deep-link';
import { ComputeFabricJobs } from './ComputeFabricJobs';
import { ComputeFabricWearables } from './ComputeFabricWearables';
import { TransferDaemonPanel } from './TransferDaemonPanel';
import { DeviceCommands, type EventRecord, type RespRecord } from './DeviceCommands';
import { dispatchDeviceRecords } from './deviceChannel';
import { FirmwarePanel } from './panels/FirmwarePanel';
import { ValidationPanel } from './panels/ValidationPanel';
import { ServicesPanel } from './panels/ServicesPanel';
import { MobilePanel } from './panels/MobilePanel';
import { DoctorPanel } from './panels/DoctorPanel';
import { PairingSecurity } from './panels/PairingSecurity';
import { CalibrationPanel } from './panels/CalibrationPanel';

type Tab =
  | 'devices'
  | 'firmware'
  | 'validation'
  | 'calibration'
  | 'telemetry'
  | 'models'
  | 'integrations'
  | 'services'
  | 'mobile'
  | 'build'
  | 'cli'
  | 'protocols'
  | 'doctor'
  | 'settings';

const TABS: Array<[Tab, string]> = [
  ['devices', 'Devices'],
  ['firmware', 'Firmware'],
  ['validation', 'Validation'],
  ['calibration', 'Calibration'],
  ['telemetry', 'Telemetry'],
  ['models', 'Models'],
  ['integrations', 'Integrations'],
  ['services', 'Services'],
  ['mobile', 'Mobile'],
  ['build', 'Build'],
  ['cli', 'CLI'],
  ['protocols', 'Protocols'],
  ['doctor', 'Doctor'],
  ['settings', 'Settings'],
];
/** The screen named by a wearableai://open/<screen> link; unknown screens fall back to the home tab. */
function tabFromDeepLink(url: string): Tab | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== 'wearableai:' || parsed.hostname.toLowerCase() !== 'open') return null;
  const screen = parsed.pathname.replace(/^\/+|\/+$/g, '').split('/')[0]?.toLowerCase() ?? '';
  // "kindle" is the old name of the Mobile screen; links using it keep working.
  const name = screen === 'kindle' ? 'mobile' : screen;
  return TABS.find(([tab]) => tab === name)?.[0] ?? 'devices';
}

const JOB_TABS: Tab[] = ['firmware', 'validation', 'calibration', 'services', 'mobile', 'doctor'];

interface Device {
  id: string;
  port: string;
  mode: 'runtime' | 'bootloader';
}

interface SerialPortOption {
  name: string;
  description: string;
  usbVendorId: number | null;
  usbProductId: number | null;
}

interface DeviceCapabilities {
  type: 'capabilities';
  protocol: string;
  version: number;
  device: string;
  imu: boolean;
  sample_rate_hz: number;
  sensor_rate_hz: number;
  accel_unit: string;
  gyro_unit: string;
  audio: boolean;
  init_error: number | null;
  commands?: number;
}

interface ImuRecord {
  type: 'imu';
  seq: number;
  timestamp_ms: number;
  accel_g: [number, number, number];
  gyro_dps: [number, number, number];
}

interface DeviceError {
  type: 'error';
  operation: string;
  code: number;
}

type DeviceRecord = DeviceCapabilities | ImuRecord | DeviceError | RespRecord | EventRecord;

interface SerialReadBatch {
  records: DeviceRecord[];
  malformedRecords: number;
  bytesRead: number;
  bytesAvailable: number;
  suspended?: string;
}

interface SerialStatus {
  connected: boolean;
  port: string | null;
  baudRate: number | null;
  busyReason: string | null;
}

interface CliResult {
  ok: boolean;
  output: string;
  error: string | null;
}

interface AndroidDevice {
  serial: string;
  state: string;
  model: string | null;
  androidRelease: string | null;
}

interface DeviceInventory {
  arduinoCli: CliResult;
  adb: CliResult;
  androidDevices: AndroidDevice[];
}

interface ProtocolDescriptor {
  id: string;
  name: string;
  summary: string;
  endpoint?: string;
  card?: string;
  command?: string;
}

interface ProtocolStatus {
  base: string;
  protocols: ProtocolDescriptor[];
}

interface ProtocolCheck {
  protocol: string;
  ok: boolean;
  detail: string;
}

interface ProtocolCheckResponse {
  ok: boolean;
  protocols: ProtocolCheck[];
}

interface ComputeFabricStatus {
  endpoint: string;
  nodeName: string;
  nodeId: string;
  peerCount: number;
  linkedPeerCount: number;
  peers: ComputeFabricPeer[];
  linkCount: number;
  uptimeMs: number;
  transferdName: string | null;
  transferdVersion: string | null;
  transferdConnectionCount: number | null;
  transferdRelayCount: number | null;
  resources: ComputeFabricResources;
  jobs: ComputeFabricJob[];
}

interface ComputeFabricResources {
  hardwareCpuThreads: number;
  hardwareMemoryMb: number;
  hardwareGpuCount: number;
  freeCpuThreads: number;
  freeMemoryMb: number;
  freeGpuCount: number;
  freeSlots: number;
  offeredCpuThreads: number;
  offeredMemoryMb: number;
  offeredSlots: number;
  offerMode: string;
  offerPaused: boolean;
  cpuUsedPct: number | null;
  memoryAvailableMb: number | null;
}

interface ComputeFabricJob {
  id: string;
  name: string;
  phase: string;
  taskCount: number;
}

interface ComputeFabricOperation {
  name: string;
  summary: string;
  mutates: boolean;
}

interface TransferdStatusSummary {
  identityReady: boolean;
  nodeName: string;
  nodeId: string;
  listenerActive: boolean;
  listenerPort: number | null;
  relayConfigured: boolean;
  relayState: string;
  sessionCount: number;
  readyPeerCount: number;
  routeCount: number;
  routesUp: number;
  peers: TransferdPeer[];
}

interface TransferdPeer {
  nodeId: string;
  name: string;
  state: string;
  services: string[];
  routeCount: number;
  routesUp: number;
  routes: TransferdRoute[];
}

interface TransferdRoute {
  kind: string;
  up: boolean;
  rttMs: number | null;
  loss: number | null;
  mbps: number | null;
  sentBytes: number;
  receivedBytes: number;
}

interface ComputeFabricPeer {
  name: string;
  nodeId: string;
  linked: boolean;
  alive: boolean;
  rttMs: number | null;
}

interface ModelInventoryEntry {
  id: string;
  ownedBy: string;
  loaded: boolean | null;
  inputModalities: string[] | null;
}

interface ModelInventory {
  base: string;
  totalCount: number;
  loadedCount: number;
  unloadedCount: number;
  unreportedStateCount: number;
  models: ModelInventoryEntry[];
}

interface ModelLoadResult {
  modelId: string;
  contextLength: number;
  loadMs: number;
}

interface ModelInferenceResult {
  modelId: string;
  text: string;
  completionTokens: number | null;
  durationMs: number | null;
  tokensPerSecond: number | null;
}

const LS_KEY = 'arp2040-layout';
const TELEMETRY_HISTORY_OPTIONS = [300, 600, 1200, 2400, 6000];
const CHART_WIDTH = 800;
const CHART_HEIGHT = 180;

type PaneSizes = {
  left: number;
  right: number;
};

function chartPoints(
  samples: ImuRecord[],
  field: 'accel_g' | 'gyro_dps',
  axis: number,
  range: number,
): string {
  const recent = samples.slice(-240);
  if (recent.length < 2) return '';

  return recent.map((sample, index) => {
    const value = Math.max(-range, Math.min(range, sample[field][axis]));
    const x = (index / (recent.length - 1)) * CHART_WIDTH;
    const y = CHART_HEIGHT / 2 - (value / range) * (CHART_HEIGHT / 2);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  }).join(' ');
}

function countSequenceGaps(samples: ImuRecord[]): number {
  let gapEvents = 0;
  for (let index = 1; index < samples.length; index += 1) {
    const expected = (samples[index - 1].seq + 1) % 0x100000000;
    if (samples[index].seq !== expected) gapEvents += 1;
  }
  return gapEvents;
}

function formatUptime(milliseconds: number): string {
  let seconds = Math.floor(milliseconds / 1000);
  const days = Math.floor(seconds / 86_400);
  seconds %= 86_400;
  const hours = Math.floor(seconds / 3_600);
  seconds %= 3_600;
  const minutes = Math.floor(seconds / 60);
  seconds %= 60;
  return [
    days > 0 ? `${days}d` : '',
    hours > 0 ? `${hours}h` : '',
    minutes > 0 ? `${minutes}m` : '',
    `${seconds}s`,
  ].filter(Boolean).join(' ');
}

function exportImuSamplesCsv(samples: ImuRecord[]): void {
  const rows = [
    'sequence,uptime_ms,accel_x_g,accel_y_g,accel_z_g,gyro_x_dps,gyro_y_dps,gyro_z_dps',
    ...samples.map((sample) => [
      sample.seq,
      sample.timestamp_ms,
      ...sample.accel_g,
      ...sample.gyro_dps,
    ].join(',')),
  ];
  const url = URL.createObjectURL(new Blob([rows.join('\r\n')], { type: 'text/csv;charset=utf-8' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = `arp2040-imu-${new Date().toISOString().replace(/[:.]/g, '-')}.csv`;
  document.body.appendChild(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 0);
}

function loadSizes(): PaneSizes {
  const saved = localStorage.getItem(LS_KEY);
  if (saved) {
    try {
      const parsed = JSON.parse(saved) as PaneSizes;
      if (typeof parsed.left === 'number' && typeof parsed.right === 'number') {
        return parsed;
      }
    } catch {}
  }
  return { left: 240, right: 300 };
}

function loadTelemetryHistory(): number {
  const saved = Number(localStorage.getItem('arp2040-telemetry-history'));
  return TELEMETRY_HISTORY_OPTIONS.includes(saved) ? saved : 600;
}

export default function App() {
  const [tab, setTab] = useState<Tab>('devices');
  const [devices, setDevices] = useState<Device[]>([]);
  const [log, setLog] = useState('WearableAI Studio ready');
  const [selected, setSelected] = useState<string | null>(null);
  const logRef = useRef<HTMLDivElement>(null);
  const [sizes, setSizes] = useState<PaneSizes>(loadSizes);
  const [tauriReady] = useState(isTauri);
  const [resizing, setResizing] = useState<null | 'left' | 'right'>(null);
  const [serialPorts, setSerialPorts] = useState<SerialPortOption[]>([]);
  const [serialPort, setSerialPort] = useState(
    () => localStorage.getItem('arp2040-serial-port') ?? '',
  );
  const [baudRate, setBaudRate] = useState(
    () => localStorage.getItem('arp2040-baud-rate') ?? '921600',
  );
  const [telemetryHistory, setTelemetryHistory] = useState(loadTelemetryHistory);
  const [serialConnected, setSerialConnected] = useState(false);
  const [serialSuspended, setSerialSuspended] = useState('');
  const [autoConnect, setAutoConnect] = useState(() => localStorage.getItem('arp2040-auto-connect') !== 'false');
  const [visited, setVisited] = useState<Set<Tab>>(() => new Set<Tab>(['devices']));

  useEffect(() => {
    if (!isTauri()) return;
    const open = (urls: string[] | null | undefined) => {
      for (const url of urls ?? []) {
        const next = tabFromDeepLink(url);
        if (next) {
          setTab(next);
          return;
        }
      }
    };
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void getCurrent().then(open).catch(() => undefined);
    void onOpenUrl(open)
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);
  const [serialError, setSerialError] = useState('');
  const [serialOutput, setSerialOutput] = useState('');
  const [serialReadPolls, setSerialReadPolls] = useState(0);
  const [serialBytesRead, setSerialBytesRead] = useState(0);
  const [serialBytesAvailable, setSerialBytesAvailable] = useState(0);
  const [imuSamples, setImuSamples] = useState<ImuRecord[]>([]);
  const [deviceCapabilities, setDeviceCapabilities] = useState<DeviceCapabilities | null>(null);
  const [firmwareSourcePath, setFirmwareSourcePath] = useState(
    () => localStorage.getItem('arp2040-firmware-source') ?? '',
  );
  const [firmwareBuilding, setFirmwareBuilding] = useState(false);
  const [wearablesPath, setWearablesPath] = useState(() => localStorage.getItem('arp2040-wearables-path') ?? '');
  const [mobileAgentsPath, setMobileAgentsPath] = useState(
    () => localStorage.getItem('arp2040-mobileagents-path') ?? '',
  );
  const [deviceInventory, setDeviceInventory] = useState<DeviceInventory | null>(null);
  const [inventoryLoading, setInventoryLoading] = useState(false);
  const [selectedAndroidSerial, setSelectedAndroidSerial] = useState('');
  const [instrumentationRunning, setInstrumentationRunning] = useState(false);
  const [instrumentationOutput, setInstrumentationOutput] = useState('');
  const [protocolStatus, setProtocolStatus] = useState<ProtocolStatus | null>(null);
  const [protocolChecks, setProtocolChecks] = useState<ProtocolCheckResponse | null>(null);
  const [protocolLoading, setProtocolLoading] = useState(false);
  const [protocolError, setProtocolError] = useState('');
  const protocolStatusRequested = useRef(false);
  const [modelInventory, setModelInventory] = useState<ModelInventory | null>(null);
  const [modelInventoryLoading, setModelInventoryLoading] = useState(false);
  const [modelInventoryError, setModelInventoryError] = useState('');
  const modelInventoryRequested = useRef(false);
  const modelInventoryRequestSeq = useRef(0);
  const [modelInventoryUpdatedAt, setModelInventoryUpdatedAt] = useState<Date | null>(null);
  const [modelInventoryElapsedS, setModelInventoryElapsedS] = useState(0);
  const [selectedModelId, setSelectedModelId] = useState('');
  const [modelContextLength, setModelContextLength] = useState(2048);
  const [modelPrompt, setModelPrompt] = useState('');
  const [modelAction, setModelAction] = useState<null | 'load' | 'unload' | 'infer'>(null);
  const [modelActionError, setModelActionError] = useState('');
  const [modelActionStatus, setModelActionStatus] = useState('');
  const [modelInference, setModelInference] = useState<ModelInferenceResult | null>(null);
  const [computeFabricUrl, setComputeFabricUrl] = useState(
    () => localStorage.getItem('arp2040-computefabric-url') ?? 'http://127.0.0.1:7878',
  );
  const [computeFabricStatus, setComputeFabricStatus] = useState<ComputeFabricStatus | null>(null);
  const [computeFabricLoading, setComputeFabricLoading] = useState(false);
  const [computeFabricError, setComputeFabricError] = useState('');
  const [computeFabricOperations, setComputeFabricOperations] = useState<ComputeFabricOperation[] | null>(null);
  const [computeFabricOperationsLoading, setComputeFabricOperationsLoading] = useState(false);
  const [computeFabricOperationsError, setComputeFabricOperationsError] = useState('');
  const [computeFabricOperationSearch, setComputeFabricOperationSearch] = useState('');
  const [transferdControlPath, setTransferdControlPath] = useState(
    () => localStorage.getItem('arp2040-transferd-control-path') ?? '',
  );
  const [transferdStatus, setTransferdStatus] = useState<TransferdStatusSummary | null>(null);
  const [transferdLoading, setTransferdLoading] = useState(false);
  const [transferdError, setTransferdError] = useState('');
  const latestSample = imuSamples[imuSamples.length - 1];
  const textModels = modelInventory?.models.filter((model) => model.inputModalities?.includes('text')) ?? [];
  const selectedModel = textModels.find((model) => model.id === selectedModelId) ?? null;
  const sizesRef = useRef(sizes);
  sizesRef.current = sizes;

  useEffect(() => {
    const savedLog = localStorage.getItem('arp2040-log');
    if (savedLog) setLog(savedLog);
  }, [tauriReady]);

  useEffect(() => {
    if (logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight;
    }
    localStorage.setItem('arp2040-log', log);
  }, [log]);

  useEffect(() => {
    localStorage.setItem(LS_KEY, JSON.stringify(sizes));
  }, [sizes]);

  useEffect(() => {
    localStorage.setItem('arp2040-serial-port', serialPort);
  }, [serialPort]);

  useEffect(() => {
    localStorage.setItem('arp2040-baud-rate', baudRate);
  }, [baudRate]);

  useEffect(() => {
    localStorage.setItem('arp2040-telemetry-history', String(telemetryHistory));
    setImuSamples((current) => current.slice(-telemetryHistory));
  }, [telemetryHistory]);

  useEffect(() => {
    localStorage.setItem('arp2040-firmware-source', firmwareSourcePath);
  }, [firmwareSourcePath]);

  useEffect(() => {
    localStorage.setItem('arp2040-mobileagents-path', mobileAgentsPath);
  }, [mobileAgentsPath]);
  useEffect(() => {
    localStorage.setItem('arp2040-wearables-path', wearablesPath);
  }, [wearablesPath]);

  useEffect(() => {
    localStorage.setItem('arp2040-computefabric-url', computeFabricUrl);
  }, [computeFabricUrl]);

  useEffect(() => {
    localStorage.setItem('arp2040-transferd-control-path', transferdControlPath);
  }, [transferdControlPath]);

  const append = useCallback((text: string) => {
    setLog((l) => l + '\n' + text);
  }, []);

  const refreshSerialPorts = useCallback(async () => {
    setSerialError('');
    if (!tauriReady) {
      setSerialError('Serial access is unavailable in the browser because no web device service is configured.');
      return [];
    }
    try {
      const ports = await tauriInvoke<SerialPortOption[]>('serial_list_ports');
      setSerialPorts(ports);
      setSerialPort((current) => {
        if (ports.some((port) => port.name === current)) return current;
        const saved = localStorage.getItem('arp2040-serial-port') ?? '';
        if (saved && !ports.some((port) => port.name === saved)) return saved;
        return ports.find((port) => port.usbVendorId === 0x2341 && port.usbProductId === 0x005e)?.name
          ?? ports[0]?.name
          ?? '';
      });
      return ports;
    } catch (error) {
      setSerialError(String(error));
      return [];
    }
  }, [tauriReady]);

  useEffect(() => {
    if (tauriReady) void refreshSerialPorts();
  }, [refreshSerialPorts, tauriReady]);

  const connectSerial = useCallback(async () => {
    if (!serialPort) {
      setSerialError('Select a serial port first.');
      return;
    }
    const baud = Number(baudRate);
    if (!Number.isInteger(baud) || baud < 1 || baud > 4000000) {
      setSerialError('Enter a baud rate from 1 to 4,000,000.');
      return;
    }

    setSerialError('');
    try {
      await tauriInvoke('serial_open', { portName: serialPort, baudRate: baud });
      setSerialOutput('');
      setSerialReadPolls(0);
      setSerialBytesRead(0);
      setSerialBytesAvailable(0);
      setImuSamples([]);
      setDeviceCapabilities(null);
      setSerialConnected(true);
      append(`USB serial opened: ${serialPort} at ${baud} baud. Read-only diagnostics; no command sent.`);
    } catch (error) {
      setSerialError(String(error));
    }
  }, [append, baudRate, serialPort]);

  const disconnectSerial = useCallback(async () => {
    try {
      await tauriInvoke('serial_close');
      setSerialConnected(false);
      setSerialError('');
      append(`USB serial closed: ${serialPort}`);
    } catch (error) {
      setSerialError(String(error));
    }
  }, [append, serialPort]);

  const inspectHostDevices = useCallback(async () => {
    if (!tauriReady) return;
    setInventoryLoading(true);
    try {
      const inventory = await tauriInvoke<DeviceInventory>('inspect_connected_devices');
      setDeviceInventory(inventory);
      setSelectedAndroidSerial((current) => (
        inventory.androidDevices.some((device) => device.serial === current && device.state === 'device')
          ? current
          : (inventory.androidDevices.find((device) => device.state === 'device')?.serial ?? '')
      ));
    } catch (error) {
      append(`Device inspection failed: ${error}`);
    } finally {
      setInventoryLoading(false);
    }
  }, [append, tauriReady]);

  const refreshProtocolStatus = useCallback(async () => {
    protocolStatusRequested.current = true;
    if (!tauriReady) {
      setProtocolError('Protocol integrations require the native desktop app.');
      return;
    }
    setProtocolLoading(true);
    setProtocolError('');
    try {
      const status = await tauriInvoke<ProtocolStatus>('model_mistress_protocol_status');
      setProtocolStatus(status);
    } catch (error) {
      setProtocolError(String(error));
    } finally {
      setProtocolLoading(false);
    }
  }, [tauriReady]);

  const runProtocolChecks = useCallback(async () => {
    if (!tauriReady) {
      setProtocolError('Protocol checks require the native desktop app.');
      return;
    }
    setProtocolLoading(true);
    setProtocolError('');
    try {
      const result = await tauriInvoke<ProtocolCheckResponse>('model_mistress_protocol_check');
      setProtocolChecks(result);
      if (result.protocols.some((protocol) => !protocol.ok)) {
        setProtocolError('One or more protocol checks failed. See each result below.');
      }
    } catch (error) {
      setProtocolError(String(error));
    } finally {
      setProtocolLoading(false);
    }
  }, [tauriReady]);

  const refreshModelInventory = useCallback(async () => {
    modelInventoryRequested.current = true;
    if (!tauriReady) {
      setModelInventoryError('Model inventory requires the native desktop app.');
      return;
    }
    // Only the newest request may update state, so a slow earlier response cannot overwrite a newer catalog.
    const requestId = ++modelInventoryRequestSeq.current;
    setModelInventoryLoading(true);
    setModelInventoryError('');
    try {
      const inventory = await tauriInvoke<ModelInventory>('model_mistress_models');
      if (requestId !== modelInventoryRequestSeq.current) return;
      setModelInventory(inventory);
      setModelInventoryUpdatedAt(new Date());
    } catch (error) {
      if (requestId !== modelInventoryRequestSeq.current) return;
      // Keep the last good catalog visible (marked with its age); the backend re-checks state before every action.
      setModelInventoryError(String(error));
    } finally {
      if (requestId === modelInventoryRequestSeq.current) setModelInventoryLoading(false);
    }
  }, [tauriReady]);

  useEffect(() => {
    if (!modelInventoryLoading) return;
    const startedAt = Date.now();
    setModelInventoryElapsedS(0);
    const timer = window.setInterval(() => setModelInventoryElapsedS(Math.floor((Date.now() - startedAt) / 1000)), 1000);
    return () => window.clearInterval(timer);
  }, [modelInventoryLoading]);

  useEffect(() => {
    if (!modelInventory) return;
    const textModels = modelInventory.models.filter((model) => model.inputModalities?.includes('text'));
    if (!textModels.some((model) => model.id === selectedModelId)) {
      setSelectedModelId(textModels[0]?.id ?? '');
    }
  }, [modelInventory, selectedModelId]);

  const loadSelectedModel = useCallback(async () => {
    if (!selectedModelId) return;
    setModelAction('load');
    setModelActionError('');
    setModelActionStatus('');
    try {
      const result = await tauriInvoke<ModelLoadResult>('model_mistress_load', {
        modelId: selectedModelId,
        contextLength: modelContextLength,
      });
      setModelActionStatus(
        `Loaded ${result.modelId} with ${result.contextLength} context tokens in ${(result.loadMs / 1000).toFixed(1)} s.`,
      );
      await refreshModelInventory();
    } catch (error) {
      setModelActionError(String(error));
      void refreshModelInventory();
    } finally {
      setModelAction(null);
    }
  }, [modelContextLength, refreshModelInventory, selectedModelId]);

  const unloadSelectedModel = useCallback(async () => {
    if (!selectedModelId || !window.confirm(`Unload ${selectedModelId} from ModelMistress?`)) return;
    setModelAction('unload');
    setModelActionError('');
    setModelActionStatus('');
    try {
      await tauriInvoke<void>('model_mistress_unload', { modelId: selectedModelId });
      setModelActionStatus(`Unloaded ${selectedModelId}.`);
      await refreshModelInventory();
    } catch (error) {
      setModelActionError(String(error));
      void refreshModelInventory();
    } finally {
      setModelAction(null);
    }
  }, [refreshModelInventory, selectedModelId]);

  const runModelInference = useCallback(async () => {
    if (!selectedModelId || !modelPrompt.trim()) return;
    setModelAction('infer');
    setModelActionError('');
    setModelActionStatus('');
    setModelInference(null);
    try {
      const result = await tauriInvoke<ModelInferenceResult>('model_mistress_infer', {
        modelId: selectedModelId,
        prompt: modelPrompt,
      });
      setModelInference(result);
    } catch (error) {
      setModelActionError(String(error));
      void refreshModelInventory();
    } finally {
      setModelAction(null);
    }
  }, [modelPrompt, refreshModelInventory, selectedModelId]);

  const refreshComputeFabricStatus = useCallback(async () => {
    if (!tauriReady) {
      setComputeFabricError('ComputeFabric integration requires the native desktop app.');
      return;
    }
    setComputeFabricLoading(true);
    setComputeFabricError('');
    try {
      const status = await tauriInvoke<ComputeFabricStatus>('compute_fabric_status', {
        baseUrl: computeFabricUrl.trim(),
      });
      setComputeFabricStatus(status);
    } catch (error) {
      setComputeFabricStatus(null);
      setComputeFabricError(String(error));
    } finally {
      setComputeFabricLoading(false);
    }
  }, [computeFabricUrl, tauriReady]);

  const refreshComputeFabricOperations = useCallback(async () => {
    if (!tauriReady) {
      setComputeFabricOperationsError('ComputeFabric API capabilities require the native desktop app.');
      return;
    }
    setComputeFabricOperationsLoading(true);
    setComputeFabricOperationsError('');
    try {
      const operations = await tauriInvoke<ComputeFabricOperation[]>('compute_fabric_operations', {
        baseUrl: computeFabricUrl.trim(),
      });
      setComputeFabricOperations(operations);
    } catch (error) {
      setComputeFabricOperations(null);
      setComputeFabricOperationsError(String(error));
    } finally {
      setComputeFabricOperationsLoading(false);
    }
  }, [computeFabricUrl, tauriReady]);

  const refreshTransferdStatus = useCallback(async () => {
    if (!tauriReady) {
      setTransferdError('Transferd integration requires the native desktop app.');
      return;
    }
    setTransferdLoading(true);
    setTransferdError('');
    try {
      const status = await tauriInvoke<TransferdStatusSummary>('transferd_status', {
        controlFilePath: transferdControlPath.trim(),
      });
      setTransferdStatus(status);
    } catch (error) {
      setTransferdStatus(null);
      setTransferdError(String(error));
    } finally {
      setTransferdLoading(false);
    }
  }, [tauriReady, transferdControlPath]);

  const runMobileAgentsTests = useCallback(async () => {
    if (!tauriReady || !mobileAgentsPath.trim() || !selectedAndroidSerial) return;
    setInstrumentationRunning(true);
    setInstrumentationOutput('Running the isolated MobileAgents instrumentation suite on the selected Android device...');
    try {
      const output = await tauriInvoke<string>('run_mobileagents_instrumentation', {
        mobileAgentsPath: mobileAgentsPath.trim(),
        deviceSerial: selectedAndroidSerial,
      });
      setInstrumentationOutput(output);
    } catch (error) {
      setInstrumentationOutput(String(error));
    } finally {
      setInstrumentationRunning(false);
    }
  }, [mobileAgentsPath, selectedAndroidSerial, tauriReady]);

  useEffect(() => {
    if (tab === 'protocols' && tauriReady && !protocolStatusRequested.current) {
      void refreshProtocolStatus();
    }
  }, [refreshProtocolStatus, tab, tauriReady]);

  useEffect(() => {
    if (tab === 'models' && tauriReady && !modelInventoryRequested.current) {
      void refreshModelInventory();
    }
  }, [modelInventoryRequested, refreshModelInventory, tab, tauriReady]);

  useEffect(() => {
    if (!serialConnected) return;

    let active = true;
    let timer = 0;
    const readNext = async () => {
      try {
        const batch = await tauriInvoke<SerialReadBatch>('serial_read');
        if (active) setSerialSuspended(batch.suspended ?? '');
        if (active && batch.suspended) {
          timer = window.setTimeout(readNext, 250);
          return;
        }
        if (active) setSerialReadPolls((current) => current + 1);
        if (active) setSerialBytesAvailable(batch.bytesAvailable);
        if (active && batch.bytesRead > 0) {
          setSerialBytesRead((current) => current + batch.bytesRead);
        }
        if (active && batch.records.length > 0) {
          dispatchDeviceRecords(batch.records);
          const samples = batch.records.filter((record): record is ImuRecord => record.type === 'imu');
          const capabilityRecords = batch.records.filter(
            (record): record is DeviceCapabilities => record.type === 'capabilities',
          );
          const capabilities = capabilityRecords[capabilityRecords.length - 1];
          const errors = batch.records.filter((record): record is DeviceError => record.type === 'error');
          if (samples.length > 0) {
            setImuSamples((current) => [...current, ...samples].slice(-telemetryHistory));
          }
          if (capabilities) setDeviceCapabilities(capabilities);
          if (errors.length > 0) {
            append(errors.map((record) => `Device error (${record.operation}): ${record.code}`).join('\n'));
          }
          const formatted = batch.records.map((record) => JSON.stringify(record)).join('\n');
          setSerialOutput((current) => (current + formatted + '\n').slice(-200000));
        }
        if (active && batch.malformedRecords > 0) {
          setSerialError(`Ignored ${batch.malformedRecords} malformed or unsupported device record(s).`);
        }
      } catch (error) {
        if (active) {
          setSerialError(String(error));
          setSerialConnected(false);
          append(`USB serial read failed: ${error}`);
        }
        return;
      }
      if (active) timer = window.setTimeout(readNext, 50);
    };

    void readNext();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [append, serialConnected]);

  useEffect(() => {
    localStorage.setItem('arp2040-auto-connect', String(autoConnect));
  }, [autoConnect]);

  useEffect(() => {
    setVisited((current) => (current.has(tab) ? current : new Set(current).add(tab)));
  }, [tab]);

  // Connect to the board automatically whenever it is plugged in and Studio is not using the
  // port for a background job.
  useEffect(() => {
    if (!tauriReady || !autoConnect || serialConnected) return;
    let active = true;
    let timer = 0;
    const attempt = async () => {
      try {
        const status = await tauriInvoke<SerialStatus>('serial_status');
        if (!active) return;
        if (status.connected) {
          setSerialConnected(true);
          return;
        }
        if (!status.busyReason) {
          const ports = await tauriInvoke<SerialPortOption[]>('serial_list_ports');
          const board = ports.find((port) => port.usbVendorId === 0x2341 && port.usbProductId === 0x005e);
          if (active && board) {
            await tauriInvoke('serial_open', { portName: board.name, baudRate: 921600 });
            if (!active) return;
            setSerialPorts(ports);
            setSerialPort(board.name);
            setBaudRate('921600');
            setSerialError('');
            setImuSamples([]);
            setDeviceCapabilities(null);
            setSerialConnected(true);
            append(`Connected to the board on ${board.name} automatically.`);
            return;
          }
        }
      } catch (error) {
        // The port may be held (usually by a ComputeFabric node); say so once and try again shortly.
        if (active && String(error).includes('held by ComputeFabric')) setSerialError(String(error));
      }
      if (active) timer = window.setTimeout(attempt, 2500);
    };
    void attempt();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [append, autoConnect, serialConnected, tauriReady]);

  const startResize = (side: 'left' | 'right') => (e: React.MouseEvent) => {
    e.preventDefault();
    setResizing(side);
  };

  useEffect(() => {
    if (!resizing) return;
    const onMove = (e: MouseEvent) => {
      const parent = document.querySelector('[data-resizable="true"]') as HTMLElement | null;
      if (!parent) return;
      const rect = parent.getBoundingClientRect();
      const x = e.clientX - rect.left;
      if (resizing === 'left') {
        const newLeft = Math.max(180, Math.min(x, 480));
        setSizes((s) => ({ ...s, left: newLeft }));
      } else {
        const newRight = Math.max(220, Math.min(rect.width - x, 520));
        setSizes((s) => ({ ...s, right: newRight }));
      }
    };
    const onUp = () => setResizing(null);
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, [resizing]);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100vh', background: '#0b1020', color: '#e6edf6' }}>
      <header style={{ padding: '10px 14px', background: '#111827', color: '#f3f6fb', display: 'flex', alignItems: 'center', justifyContent: 'space-between', borderBottom: '1px solid #263244' }}>
        <div style={{ fontWeight: 600 }}>WearableAI Studio</div>
        <nav aria-label="Main navigation" style={{ display: 'flex', gap: 6, flexWrap: 'wrap', justifyContent: 'flex-end' }}>
          {TABS.map(([t, label]) => (
            <button key={t} data-tab={t} aria-current={tab === t ? 'page' : undefined} onClick={() => setTab(t)} style={{ background: tab === t ? '#1d4ed8' : '#1f2937', color: '#f8fafc', border: '1px solid #334155', borderRadius: 6, padding: '7px 11px', cursor: 'pointer' }}>
              {label}
            </button>
          ))}
        </nav>
      </header>

      <div
        data-resizable="true"
        style={{ display: 'flex', flex: 1, minHeight: 0, position: 'relative' }}
      >
        <aside style={{ width: sizes.left, background: '#111827', color: '#e6edf6', padding: 12, borderRight: '1px solid #263244', minWidth: 180, maxWidth: 480, overflow: 'auto' }}>
          {tab === 'devices' && (
            <>
              <h4 style={{ marginTop: 0 }}>Devices</h4>
              <button
                disabled={!tauriReady}
                title={!tauriReady ? 'Device discovery is unavailable in the browser.' : undefined}
                onClick={async () => {
                  const ports = await refreshSerialPorts();
                  const boards = ports
                    .filter((port) => port.usbVendorId === 0x2341 && port.usbProductId === 0x005e)
                    .map((port) => ({
                      id: `Arduino Nano RP2040 Connect (${port.name})`,
                      port: port.name,
                      mode: 'runtime' as const,
                    }));
                  setDevices(boards);
                  append(`Arduino USB scan finished: ${boards.length} matching board(s).`);
                }}
                style={{ width: '100%', marginBottom: 8 }}
              >
                Scan
              </button>
              <ul style={{ paddingLeft: 16, fontSize: 12, lineHeight: 1.6 }}>
                {devices.map((d) => (
                  <li key={d.id} style={{ cursor: 'pointer', color: selected === d.id ? '#0f0' : '#fff' }} onClick={() => { setSelected(d.id); append('Selected ' + d.id + ' on ' + d.port); }}>
                    {d.id} <span style={{ color: '#aaa' }}>({d.mode})</span>
                  </li>
                ))}
              </ul>
              <h4>USB diagnostics</h4>
              <section
                aria-label="Transport availability"
                style={{
                  marginBottom: 8,
                  padding: 8,
                  border: '1px solid #444',
                  borderRadius: 4,
                  fontSize: 12,
                  lineHeight: 1.5,
                }}
              >
                <strong>Connection availability</strong>
                <div>USB CDC: read-only JSONL telemetry hardware-verified on Nano RP2040 Connect.</div>
                <div>Bluetooth LE: unavailable; an encrypted, authenticated GATT service is not implemented or device-verified.</div>
                <div>Wi-Fi: unavailable; WiFiNINA TLS server support and authenticated device identity are not implemented.</div>
              </section>
              <button
                onClick={refreshSerialPorts}
                disabled={!tauriReady}
                title={!tauriReady ? 'Serial access is unavailable in the browser.' : undefined}
                style={{ width: '100%', marginBottom: 8 }}
              >
                Refresh serial ports
              </button>
              <select
                aria-label="USB serial port"
                value={serialPort}
                onChange={(event) => setSerialPort(event.target.value)}
                disabled={serialConnected}
                style={{ width: '100%', marginBottom: 8 }}
              >
                <option value="">Select a serial port</option>
                {serialPort && !serialPorts.some((port) => port.name === serialPort) && (
                  <option value={serialPort}>{serialPort} — saved, not currently detected</option>
                )}
                {serialPorts.map((port) => (
                  <option key={port.name} value={port.name}>
                    {port.name} — {port.description}
                    {port.usbVendorId !== null && port.usbProductId !== null
                      ? ` (${port.usbVendorId.toString(16).padStart(4, '0')}:${port.usbProductId.toString(16).padStart(4, '0')})`
                      : ''}
                  </option>
                ))}
              </select>
              <input
                aria-label="Baud rate"
                inputMode="numeric"
                value={baudRate}
                onChange={(event) => setBaudRate(event.target.value)}
                disabled={serialConnected}
                style={{ width: '100%', boxSizing: 'border-box', marginBottom: 8 }}
              />
              {serialConnected ? (
                <button onClick={disconnectSerial} style={{ width: '100%' }}>Disconnect USB</button>
              ) : (
                <button onClick={connectSerial} disabled={!tauriReady || !serialPort} style={{ width: '100%' }}>
                  Connect read-only
                </button>
              )}
              {serialError && <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>{serialError}</p>}
              <p style={{ color: '#aaa', fontSize: 11 }}>
                USB serial is exclusive. Connecting enables DTR, which may reset some boards; it sends no command and does not flash firmware.
              </p>
            </>
          )}
          {tab === 'protocols' && (
            <>
              <h4 style={{ marginTop: 0 }}>Agent protocols</h4>
              <p style={{ color: '#aab6c8', fontSize: 12 }}>
                Protocol status and conformance smoke checks are backed by the local ModelMistress hub.
              </p>
            </>
          )}
          {tab === 'integrations' && (
            <>
              <h4 style={{ marginTop: 0 }}>Integrations</h4>
              <p style={{ color: '#aab6c8', fontSize: 12 }}>
                Review verified connector scope and test the local ComputeFabric API.
              </p>
            </>
          )}
          {tab === 'models' && (
            <>
              <h4 style={{ marginTop: 0 }}>Models</h4>
              <p style={{ color: '#aab6c8', fontSize: 12 }}>
                Local ModelMistress catalog with plan-gated load, confirmed unload, and bounded text inference. Host-side only; this is not on-device Arduino inference.
              </p>
            </>
          )}
          {tab === 'build' && (
            <>
              <h4 style={{ marginTop: 0 }}>Firmware</h4>
              <label htmlFor="firmware-source-path" style={{ display: 'block', fontSize: 12, marginBottom: 4 }}>
                PlatformIO project path
              </label>
              <input
                id="firmware-source-path"
                aria-label="PlatformIO project path"
                value={firmwareSourcePath}
                onChange={(event) => setFirmwareSourcePath(event.target.value)}
                placeholder="Path to directory containing platformio.ini"
                style={{ width: '100%', boxSizing: 'border-box', marginBottom: 8 }}
              />
              <button
                disabled={!tauriReady || !firmwareSourcePath.trim() || firmwareBuilding}
                onClick={async () => {
                  setFirmwareBuilding(true);
                  append(`Compiling firmware at ${firmwareSourcePath.trim()}...`);
                  try {
                    const output = await tauriInvoke<string>('compile_firmware', {
                      projectPath: firmwareSourcePath.trim(),
                    });
                    append(output);
                  } catch (e) {
                    append('Compile failed: ' + e);
                  } finally {
                    setFirmwareBuilding(false);
                  }
                }}
                style={{ width: '100%', marginBottom: 8 }}
              >
                {firmwareBuilding ? 'Building firmware…' : 'Compile firmware (does not flash)'}
              </button>
              <div style={{ fontSize: 12, color: '#aaa' }}>
                Builds the configured PlatformIO project only. Flashing is not performed.
              </div>
            </>
          )}
          {JOB_TABS.includes(tab) && (
            <>
              <h4 style={{ marginTop: 0 }}>{TABS.find(([t]) => t === tab)?.[1]}</h4>
              <p style={{ color: '#aab6c8', fontSize: 12 }}>
                {{
                  firmware: 'Back up, update and restore the board. Every write is verified and rolled back automatically if the board does not come back.',
                  validation: 'Run the full hardware suite on the connected board, pairing included, and keep the results.',
                  calibration: 'Calibrate the accelerometer, gyro, mounting, angle zero and stride with guided steps. Stored on the board and shared with the Wearables app.',
                  services: 'Start, stop and check ComputeFabric, TransferDaemon and ModelMistress; pair ComputeFabric nodes.',
                  mobile: 'Prepare a phone, tablet or e-reader for the OTG test, build and install the Wearables app and collect the report over ADB.',
                  doctor: 'One click to check tools, the board, services and models, and repair what Studio can.',
                }[tab as 'firmware']}
              </p>
              <p style={{ color: '#aab6c8', fontSize: 12 }}>
                Board: {serialSuspended ? `in use by Studio (${serialSuspended})` : serialConnected ? `connected on ${serialPort}` : 'not connected'}
              </p>
            </>
          )}
          {tab === 'settings' && (
            <>
              <h4 style={{ marginTop: 0 }}>Settings</h4>
              <p style={{ color: '#aab6c8', fontSize: 12 }}>
                Configure desktop defaults in the Settings page. Values are saved locally for this app profile.
              </p>
            </>
          )}
        </aside>

        <div
          onMouseDown={startResize('left')}
          style={{ width: 6, cursor: 'col-resize', background: '#1f2937', borderLeft: '1px solid #263244', borderRight: '1px solid #263244' }}
        />

        <main style={{ flex: 1, background: '#0b1020', color: '#e6edf6', padding: 16, overflow: 'auto', minWidth: 120 }}>
          {serialSuspended && (
            <div role="status" data-testid="serial-suspended" style={{ background: '#1e293b', border: '1px solid #f59e0b', borderRadius: 6, padding: '8px 12px', marginBottom: 12, fontSize: 13 }}>
              Studio is using the board’s USB port for {serialSuspended}. Live telemetry resumes automatically when it finishes.
            </div>
          )}
          {visited.has('firmware') && (
            <div style={{ display: tab === 'firmware' ? 'block' : 'none' }}>
              <FirmwarePanel projectPath={firmwareSourcePath} active={tab === 'firmware'} />
            </div>
          )}
          {visited.has('validation') && (
            <div style={{ display: tab === 'validation' ? 'block' : 'none' }}>
              <ValidationPanel active={tab === 'validation'} />
            </div>
          )}
          {visited.has('services') && (
            <div style={{ display: tab === 'services' ? 'block' : 'none' }}>
              <ServicesPanel active={tab === 'services'} computeFabricUrl={computeFabricUrl.trim()} />
            </div>
          )}
          {visited.has('mobile') && (
            <div style={{ display: tab === 'mobile' ? 'block' : 'none' }}>
              <MobilePanel active={tab === 'mobile'} wearablesPath={wearablesPath} />
            </div>
          )}
          {visited.has('calibration') && (
            <div style={{ display: tab === 'calibration' ? 'block' : 'none' }}>
              <CalibrationPanel connected={serialConnected && !serialSuspended} active={tab === 'calibration'} onOpenFirmware={() => setTab('firmware')} />
            </div>
          )}
          {visited.has('doctor') && (
            <div style={{ display: tab === 'doctor' ? 'block' : 'none' }}>
              <DoctorPanel onNavigate={(t) => setTab(t as Tab)} />
            </div>
          )}
          {tab === 'devices' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Device Manager</h3>
              <div style={{ color: '#aaa' }}>
                {serialConnected
                  ? `Connected to ${serialPort} at ${baudRate} baud. ${serialReadPolls} reads, ${serialBytesRead} bytes received, ${serialBytesAvailable} currently buffered; validated device records are displayed as telemetry.`
                  : serialSuspended
                    ? 'Studio is using the board for a background job; the live view resumes automatically.'
                    : 'Plug in the Nano RP2040 Connect; Studio connects to it automatically (or choose a port on the left). Bluetooth LE and Wi-Fi stay off.'}
              </div>
              {deviceCapabilities && (
                <section aria-label="Device capabilities" style={{ marginTop: 16 }}>
                  <h4>Capabilities</h4>
                  <p>
                    {deviceCapabilities.device}: IMU {deviceCapabilities.imu ? 'available' : 'unavailable'},
                    {' '}{deviceCapabilities.sample_rate_hz} samples/s at {deviceCapabilities.sensor_rate_hz} Hz.
                    {' '}Accelerometer: {deviceCapabilities.accel_unit}; gyroscope: {deviceCapabilities.gyro_unit};
                    {' '}audio: {deviceCapabilities.audio ? 'available' : 'unavailable'}.
                  </p>
                  {deviceCapabilities.init_error !== null && (
                    <p role="alert" style={{ color: '#ff8b8b' }}>
                      IMU initialization error code: {deviceCapabilities.init_error}
                    </p>
                  )}
                </section>
              )}
              {serialConnected && deviceCapabilities?.commands === 1 && (
                <DeviceCommands connected={serialConnected && !serialSuspended} />
              )}
              {serialConnected && deviceCapabilities && deviceCapabilities.commands === undefined && (
                <p style={{ color: '#aab6c8' }}>This firmware does not advertise the command channel; device commands are unavailable.</p>
              )}
              {serialConnected && (
                <section aria-label="USB serial output" style={{ marginTop: 16 }}>
                  <h4>Serial output</h4>
                  <pre style={{ background: '#111', padding: 12, height: 360, overflow: 'auto', whiteSpace: 'pre-wrap' }}>
                    {serialOutput || 'Port is open; waiting for validated device records. No telemetry values are being synthesized.'}
                  </pre>
                </section>
              )}
              {selected && <div style={{ marginTop: 12 }}>Selected: <strong>{selected}</strong></div>}
            </div>
          )}
          {tab === 'telemetry' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Telemetry</h3>
              {imuSamples.length === 0 ? (
                <div style={{ color: '#aaa' }}>
                  No IMU samples received. Connect a device that advertises the supported
                  <code> arp2040-jsonl </code> profile; no sample data is synthesized.
                </div>
              ) : (
                <>
                  <p style={{ color: '#aaa' }}>
                    {imuSamples.length} recent samples · latest sequence {latestSample?.seq} ·
                    {' '}last {Math.min(imuSamples.length, 240)} plotted ·
                    {' '}sequence gap events {countSequenceGaps(imuSamples)}
                  </p>
                  <button
                    type="button"
                    onClick={() => exportImuSamplesCsv(imuSamples)}
                    aria-label={`Export ${imuSamples.length} retained IMU samples as CSV`}
                  >
                    Export {imuSamples.length} retained samples as CSV
                  </button>
                  <ImuChart title="Acceleration" unit="g" samples={imuSamples} field="accel_g" range={4} />
                  <ImuChart title="Angular velocity" unit="°/s" samples={imuSamples} field="gyro_dps" range={2000} />
                  <section aria-label="Latest IMU sample" style={{ background: '#111', padding: 12, marginTop: 12 }}>
                    <h4>Latest sample</h4>
                    <div>
                      t={latestSample?.timestamp_ms} ms · acceleration [
                      {latestSample?.accel_g.map((value) => value.toFixed(3)).join(', ')}] g · angular
                      velocity [{latestSample?.gyro_dps.map((value) => value.toFixed(2)).join(', ')}] °/s
                    </div>
                  </section>
                </>
              )}
            </div>
          )}
          {tab === 'models' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Model Studio</h3>
              <p style={{ color: '#aab6c8', maxWidth: 850 }}>
                Use the authenticated local ModelMistress hub to inspect models, plan and explicitly load a model,
                run bounded text inference, or unload it. Prompts go to the local hub and are not saved by Studio.
              </p>
              <button
                type="button"
                disabled={!tauriReady || modelInventoryLoading}
                onClick={() => void refreshModelInventory()}
              >
                {modelInventoryLoading
                  ? `Refreshing model catalog… ${modelInventoryElapsedS} s`
                  : 'Refresh model catalog'}
              </button>
              {modelInventoryUpdatedAt && (
                <span style={{ color: '#aab6c8', fontSize: 12, marginLeft: 12 }}>
                  Catalog as of {modelInventoryUpdatedAt.toLocaleTimeString()}. The hub may unload idle models; refresh before acting.
                </span>
              )}
              {modelInventoryError && <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>{modelInventoryError}</p>}
              {modelInventory && (
                <section aria-label="ModelMistress inventory" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 }}>
                  <p>Hub: <code>{modelInventory.base}</code></p>
                  <p>
                    {modelInventory.totalCount} catalog entries · {modelInventory.loadedCount} loaded ·
                    {' '}{modelInventory.unloadedCount} not loaded ·
                    {' '}{modelInventory.unreportedStateCount} state not reported
                  </p>
                  {modelInventory.models.length === 0 ? (
                    <p>No models are listed by the hub.</p>
                  ) : (
                    <div style={{ overflowX: 'auto' }}>
                      <table aria-label="ModelMistress model catalog" style={{ width: '100%', borderCollapse: 'collapse', textAlign: 'left' }}>
                        <thead>
                          <tr>
                            <th scope="col" style={{ padding: 8 }}>Model</th>
                            <th scope="col" style={{ padding: 8 }}>Source</th>
                            <th scope="col" style={{ padding: 8 }}>State</th>
                            <th scope="col" style={{ padding: 8 }}>Inputs</th>
                          </tr>
                        </thead>
                        <tbody>
                          {modelInventory.models.map((model) => (
                            <tr key={model.id}>
                              <td style={{ padding: 8, overflowWrap: 'anywhere' }}><code>{model.id}</code></td>
                              <td style={{ padding: 8 }}>{model.ownedBy}</td>
                              <td style={{ padding: 8 }}>
                                {model.loaded === null ? 'not reported' : model.loaded ? 'loaded' : 'not loaded'}
                              </td>
                              <td style={{ padding: 8 }}>
                                {model.inputModalities === null
                                  ? 'not reported'
                                  : model.inputModalities.length === 0
                                    ? 'none'
                                    : model.inputModalities.join(', ')}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  )}
                </section>
              )}
              {modelInventory && (
                <section aria-label="Local model controls" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 }}>
                  <h4 style={{ marginTop: 0 }}>Load and run a text model</h4>
                  {textModels.length === 0 ? (
                    <p>No text-capable models are reported by ModelMistress.</p>
                  ) : (
                    <>
                      <label style={{ display: 'block', marginBottom: 10 }}>
                        Model
                        <select
                          value={selectedModelId}
                          onChange={(event) => {
                            setSelectedModelId(event.target.value);
                            setModelInference(null);
                            setModelActionError('');
                            setModelActionStatus('');
                          }}
                          style={{ display: 'block', minWidth: 280, maxWidth: '100%', marginTop: 4 }}
                        >
                          {textModels.map((model) => (
                            <option key={model.id} value={model.id}>
                              {model.id} · {model.loaded === true ? 'loaded' : model.loaded === false ? 'not loaded' : 'state unknown'}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label style={{ display: 'block', marginBottom: 10 }}>
                        Context tokens
                        <input
                          type="number"
                          min={512}
                          max={8192}
                          step={512}
                          value={modelContextLength}
                          onChange={(event) => setModelContextLength(Number(event.target.value))}
                          style={{ display: 'block', width: 120, marginTop: 4 }}
                        />
                      </label>
                      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                        <button
                          type="button"
                          disabled={!tauriReady || !selectedModel || selectedModel.loaded !== false || modelAction !== null || modelInventoryLoading}
                          onClick={() => void loadSelectedModel()}
                        >
                          {modelAction === 'load' ? 'Planning and loading…' : 'Plan and load model'}
                        </button>
                        <button
                          type="button"
                          disabled={!tauriReady || selectedModel?.loaded !== true || modelAction !== null || modelInventoryLoading}
                          onClick={() => void unloadSelectedModel()}
                        >
                          {modelAction === 'unload' ? 'Unloading…' : 'Unload model'}
                        </button>
                      </div>
                      <p style={{ color: '#aab6c8' }}>
                        Loading is allowed only when ModelMistress confirms the selected context fits without unloading
                        another model. Generation is capped at 256 tokens; prompts are limited to 32,000 bytes.
                      </p>
                      <label style={{ display: 'block', marginTop: 16 }}>
                        Prompt
                        <textarea
                          value={modelPrompt}
                          onChange={(event) => setModelPrompt(event.target.value)}
                          maxLength={32000}
                          rows={5}
                          placeholder="Enter a prompt for the selected local model"
                          style={{ display: 'block', width: '100%', maxWidth: 760, marginTop: 4 }}
                        />
                      </label>
                      <button
                        type="button"
                        disabled={!tauriReady || selectedModel?.loaded !== true || !modelPrompt.trim() || modelAction !== null}
                        onClick={() => void runModelInference()}
                        style={{ marginTop: 8 }}
                      >
                        {modelAction === 'infer' ? 'Generating…' : 'Run local inference'}
                      </button>
                      {modelActionError && (
                        <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>{modelActionError}</p>
                      )}
                      {modelActionStatus && <p role="status">{modelActionStatus}</p>}
                      {modelInference && (
                        <section aria-label="Model inference result" style={{ background: '#0b1220', borderRadius: 6, padding: 12, marginTop: 12 }}>
                          <p>
                            {modelInference.modelId}
                            {modelInference.completionTokens !== null && ` · ${modelInference.completionTokens} tokens`}
                            {modelInference.durationMs !== null && ` · ${(modelInference.durationMs / 1000).toFixed(2)} s`}
                            {modelInference.tokensPerSecond !== null && ` · ${modelInference.tokensPerSecond.toFixed(1)} tokens/s`}
                          </p>
                          <pre style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{modelInference.text}</pre>
                        </section>
                      )}
                    </>
                  )}
                </section>
              )}
              {!tauriReady && (
                <p role="status" style={{ color: '#aab6c8' }}>
                  Browser preview cannot access the native ModelMistress credentials or connector.
                </p>
              )}
            </div>
          )}
          {tab === 'build' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Build Log</h3>
              <pre style={{ background: '#111', padding: 8, height: 300, overflow: 'auto' }}>{log}</pre>
            </div>
          )}
          {tab === 'cli' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Hardware &amp; CLI validation</h3>
              <p style={{ color: '#aab6c8' }}>
                Runs fixed, read-only Arduino CLI and ADB discovery commands. MobileAgents' own instrumentation
                suite runs through its isolated Gradle gate; no free-form shell command is executed. The wearable's
                Android app is Wearables (Mobile tab), not MobileAgents.
              </p>
              <button type="button" disabled={!tauriReady || inventoryLoading} onClick={inspectHostDevices}>
                {inventoryLoading ? 'Inspecting devices…' : 'Inspect Arduino and Android devices'}
              </button>
              {deviceInventory && (
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(280px, 1fr))', gap: 12, marginTop: 16 }}>
                  <section aria-label="Arduino CLI result" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                    <h4 style={{ marginTop: 0 }}>Arduino CLI · {deviceInventory.arduinoCli.ok ? 'available' : 'error'}</h4>
                    <pre style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
                      {deviceInventory.arduinoCli.error || deviceInventory.arduinoCli.output || 'No board output.'}
                    </pre>
                  </section>
                  <section aria-label="ADB result" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                    <h4 style={{ marginTop: 0 }}>ADB · {deviceInventory.adb.ok ? 'available' : 'error'}</h4>
                    <pre style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
                      {deviceInventory.adb.error || deviceInventory.adb.output || 'No Android device output.'}
                    </pre>
                    {deviceInventory.androidDevices.map((device) => (
                      <p key={device.serial}>
                        {device.model ?? 'Android device'} · Android {device.androidRelease ?? 'unknown'} · {device.serial} · {device.state}
                      </p>
                    ))}
                  </section>
                </div>
              )}
              <section aria-label="MobileAgents instrumentation test" style={{ marginTop: 20, background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 840 }}>
                <h4 style={{ marginTop: 0 }}>Run MobileAgents instrumentation tests</h4>
                <label htmlFor="mobileagents-project-path" style={{ display: 'block', marginBottom: 4 }}>
                  MobileAgents project folder
                </label>
                <input
                  id="mobileagents-project-path"
                  aria-label="MobileAgents project folder"
                  value={mobileAgentsPath}
                  onChange={(event) => setMobileAgentsPath(event.target.value)}
                  placeholder="Folder containing gradlew.bat and .build/local-ci-isolation.gradle"
                  style={{ width: '100%', marginBottom: 8 }}
                />
                <label htmlFor="android-device-serial" style={{ display: 'block', marginBottom: 4 }}>
                  Android device
                </label>
                <select
                  id="android-device-serial"
                  aria-label="Android device serial"
                  value={selectedAndroidSerial}
                  onChange={(event) => setSelectedAndroidSerial(event.target.value)}
                  style={{ width: '100%', marginBottom: 8 }}
                >
                  <option value="">Inspect devices and select a connected device</option>
                  {deviceInventory?.androidDevices
                    .filter((device) => device.state === 'device')
                    .map((device) => (
                      <option key={device.serial} value={device.serial}>
                        {device.model ?? 'Android device'} — {device.serial}
                      </option>
                    ))}
                </select>
                <button
                  type="button"
                  disabled={!tauriReady || instrumentationRunning || !mobileAgentsPath.trim() || !selectedAndroidSerial}
                  onClick={runMobileAgentsTests}
                >
                  {instrumentationRunning ? 'Running device tests…' : 'Run connected-device test suite'}
                </button>
                {instrumentationOutput && (
                  <pre role="status" style={{ marginTop: 12, maxHeight: 420, overflow: 'auto', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
                    {instrumentationOutput}
                  </pre>
                )}
              </section>
            </div>
          )}
          {tab === 'protocols' && (
            <div>
              <h3 style={{ marginTop: 0 }}>MCP, CLI, API, ACP &amp; A2A</h3>
              <p style={{ color: '#aab6c8', maxWidth: 800 }}>
                Uses the running ModelMistress hub’s authenticated loopback protocol API. The API token stays in the
                native backend and is never exposed to the webview. Checks exercise the hub’s real protocol handlers,
                not simulated device results.
              </p>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button type="button" disabled={!tauriReady || protocolLoading} onClick={refreshProtocolStatus}>
                  Refresh protocol endpoints
                </button>
                <button type="button" disabled={!tauriReady || protocolLoading} onClick={runProtocolChecks}>
                  {protocolLoading ? 'Checking protocols…' : 'Run five protocol checks'}
                </button>
              </div>
              {protocolError && <p role="alert" style={{ color: '#ff8b8b' }}>{protocolError}</p>}
              {protocolStatus && (
                <section aria-label="Protocol endpoints" style={{ marginTop: 16 }}>
                  <p>Connected hub: <code>{protocolStatus.base}</code></p>
                  <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(250px, 1fr))', gap: 12 }}>
                    {protocolStatus.protocols.map((protocol) => {
                      const result = protocolChecks?.protocols.find((check) => check.protocol === protocol.id);
                      const address = protocol.endpoint ?? protocol.card ?? protocol.command;
                      return (
                        <article key={protocol.id} style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                          <h4 style={{ marginTop: 0, display: 'flex', justifyContent: 'space-between', gap: 8 }}>
                            <span>{protocol.name}</span>
                            <span aria-label={result ? (result.ok ? 'Check passed' : 'Check failed') : 'Not checked'}>
                              {result ? (result.ok ? 'PASS' : 'FAIL') : 'NOT CHECKED'}
                            </span>
                          </h4>
                          <p>{protocol.summary}</p>
                          {address && <code style={{ overflowWrap: 'anywhere' }}>{address}</code>}
                          {result && <p role={result.ok ? 'status' : 'alert'}>{result.detail}</p>}
                        </article>
                      );
                    })}
                  </div>
                </section>
              )}
              {protocolChecks && (
                <p role="status" style={{ marginTop: 16 }}>
                  {protocolChecks.ok
                    ? 'All five ModelMistress protocol smoke checks passed.'
                    : 'At least one protocol smoke check failed; review the per-protocol results above.'}
                </p>
              )}
            </div>
          )}
          {tab === 'integrations' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Ecosystem integrations</h3>
              <p style={{ color: '#aab6c8', maxWidth: 850 }}>
                These are independent connectors, not a claim of full feature parity. Device telemetry works without
                any of them. The ComputeFabric overview below is read-only and accepts loopback HTTP endpoints only.
              </p>
              <section aria-label="ComputeFabric status" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900 }}>
                <h4 style={{ marginTop: 0 }}>ComputeFabric · read-only overview</h4>
                <label htmlFor="computefabric-endpoint" style={{ display: 'block', marginBottom: 4 }}>
                  Local API endpoint
                </label>
                <input
                  id="computefabric-endpoint"
                  aria-label="ComputeFabric API endpoint"
                  value={computeFabricUrl}
                  onChange={(event) => setComputeFabricUrl(event.target.value)}
                  placeholder="http://127.0.0.1:7878"
                  style={{ width: '100%', boxSizing: 'border-box', marginBottom: 8 }}
                />
                <button
                  type="button"
                  disabled={!tauriReady || computeFabricLoading || !computeFabricUrl.trim()}
                  onClick={refreshComputeFabricStatus}
                >
                  {computeFabricLoading ? 'Loading local overview…' : 'Refresh ComputeFabric overview'}
                </button>
                {computeFabricError && <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>{computeFabricError}</p>}
                {computeFabricStatus && (
                  <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(240px, 1fr))', gap: 12, marginTop: 12 }}>
                    <article style={{ background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                      <h5 style={{ marginTop: 0 }}>ComputeFabric node · reachable</h5>
                      <p>{computeFabricStatus.nodeName}</p>
                      <p style={{ overflowWrap: 'anywhere' }}>Node ID: <code>{computeFabricStatus.nodeId}</code></p>
                      <p>{computeFabricStatus.peerCount} peers · {computeFabricStatus.linkedPeerCount} linked · {computeFabricStatus.linkCount} active links</p>
                      <p>Uptime: {formatUptime(computeFabricStatus.uptimeMs)}</p>
                      {computeFabricStatus.peers.length === 0 ? (
                        <p>No paired peers reported.</p>
                      ) : (
                        <div style={{ overflowX: 'auto' }}>
                          <table aria-label="ComputeFabric peer connections" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 12 }}>
                            <thead>
                              <tr>
                                <th scope="col" style={{ textAlign: 'left', padding: 6 }}>Peer</th>
                                <th scope="col" style={{ textAlign: 'left', padding: 6 }}>State</th>
                                <th scope="col" style={{ textAlign: 'right', padding: 6 }}>RTT</th>
                              </tr>
                            </thead>
                            <tbody>
                              {computeFabricStatus.peers.map((peer) => (
                                <tr key={peer.nodeId}>
                                  <td style={{ padding: 6, overflowWrap: 'anywhere' }}>
                                    {peer.name || 'Unnamed peer'}<br />
                                    <code>{peer.nodeId}</code>
                                  </td>
                                  <td style={{ padding: 6 }}>{peer.linked ? 'Linked' : 'Not linked'} · {peer.alive ? 'alive' : 'not live'}</td>
                                  <td style={{ padding: 6, textAlign: 'right' }}>{peer.rttMs === null ? 'not reported' : `${peer.rttMs.toFixed(2)} ms`}</td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                        </div>
                      )}
                    </article>
                    <article style={{ background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                      <h5 style={{ marginTop: 0 }}>Transferd overlay · via ComputeFabric</h5>
                      {computeFabricStatus.transferdName && <p>Overlay node: {computeFabricStatus.transferdName}</p>}
                      <p>Protocol version: {computeFabricStatus.transferdVersion ?? 'not reported'}</p>
                      <p>
                        Connections: {computeFabricStatus.transferdConnectionCount ?? 'not reported'} ·
                        {' '}relays: {computeFabricStatus.transferdRelayCount ?? 'not reported'}
                      </p>
                    </article>
                    <article style={{ background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                      <h5 style={{ marginTop: 0 }}>Resources · local node</h5>
                      <p>
                        Hardware: {computeFabricStatus.resources.hardwareCpuThreads} CPU threads ·{' '}
                        {computeFabricStatus.resources.hardwareMemoryMb.toLocaleString()} MB RAM ·{' '}
                        {computeFabricStatus.resources.hardwareGpuCount} GPUs
                      </p>
                      <p>
                        Offered: {computeFabricStatus.resources.offeredCpuThreads} CPU threads ·{' '}
                        {computeFabricStatus.resources.offeredMemoryMb.toLocaleString()} MB RAM ·{' '}
                        {computeFabricStatus.resources.offeredSlots} slots
                      </p>
                      <p>
                        Free: {computeFabricStatus.resources.freeCpuThreads} CPU threads ·{' '}
                        {computeFabricStatus.resources.freeMemoryMb.toLocaleString()} MB RAM ·{' '}
                        {computeFabricStatus.resources.freeGpuCount} GPUs · {computeFabricStatus.resources.freeSlots} slots
                      </p>
                      <p>
                        Mode: {computeFabricStatus.resources.offerMode}
                        {computeFabricStatus.resources.offerPaused ? ' · paused' : ''}
                      </p>
                      <p>
                        Live CPU: {computeFabricStatus.resources.cpuUsedPct === null
                          ? 'not reported'
                          : `${computeFabricStatus.resources.cpuUsedPct.toFixed(1)}%`}
                        {' · '}available RAM: {computeFabricStatus.resources.memoryAvailableMb === null
                          ? 'not reported'
                          : `${computeFabricStatus.resources.memoryAvailableMb.toLocaleString()} MB`}
                      </p>
                    </article>
                    <article style={{ background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                      <h5 style={{ marginTop: 0 }}>Owned jobs · {computeFabricStatus.jobs.length}</h5>
                      {computeFabricStatus.jobs.length === 0 ? (
                        <p>No owned jobs reported.</p>
                      ) : (
                        <div style={{ overflowX: 'auto' }}>
                          <table aria-label="ComputeFabric owned jobs" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 12 }}>
                            <thead>
                              <tr>
                                <th scope="col" style={{ textAlign: 'left', padding: 6 }}>Job</th>
                                <th scope="col" style={{ textAlign: 'left', padding: 6 }}>Phase</th>
                                <th scope="col" style={{ textAlign: 'right', padding: 6 }}>Tasks</th>
                              </tr>
                            </thead>
                            <tbody>
                              {computeFabricStatus.jobs.map((job) => (
                                <tr key={job.id}>
                                  <td style={{ padding: 6, overflowWrap: 'anywhere' }}>
                                    {job.name || 'Unnamed job'}<br />
                                    <code>{job.id}</code>
                                  </td>
                                  <td style={{ padding: 6 }}>{job.phase}</td>
                                  <td style={{ padding: 6, textAlign: 'right' }}>{job.taskCount}</td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                        </div>
                      )}
                    </article>
                  </div>
                )}
                {computeFabricStatus && (
                  <ComputeFabricJobs
                    endpoint={computeFabricUrl.trim()}
                    jobs={computeFabricStatus.jobs}
                    enabled={tauriReady && !computeFabricLoading}
                    onChanged={() => void refreshComputeFabricStatus()}
                  />
                )}
                {computeFabricStatus && (
                  <ComputeFabricWearables endpoint={computeFabricUrl.trim()} enabled={tauriReady && !computeFabricLoading} />
                )}
                <p style={{ color: '#aab6c8', fontSize: 12, marginBottom: 0 }}>
                  Status uses the read-only status, resources, and job-list operations. Job submit and cancel are typed,
                  limited to built-in echo and sleep tasks, and run only after an explicit confirmation. Settings,
                  pairing, artifact workflows, and standalone Transferd control are not exposed. An optional <code>CF_TOKEN</code> is read only by the native backend and is never
                  returned to the webview. Remote endpoints and redirects are refused.
                </p>
              </section>
              <section aria-label="ComputeFabric API capabilities" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 }}>
                <h4 style={{ marginTop: 0 }}>ComputeFabric API capabilities · catalog only</h4>
                <p style={{ color: '#aab6c8', fontSize: 12 }}>
                  Load the server’s advertised operations to see which are read-only and which change state. This is
                  discovery only: the listed operations cannot be invoked from this screen.
                </p>
                <button
                  type="button"
                  disabled={!tauriReady || computeFabricOperationsLoading || !computeFabricUrl.trim()}
                  onClick={refreshComputeFabricOperations}
                >
                  {computeFabricOperationsLoading ? 'Loading API catalog…' : 'Load API capabilities'}
                </button>
                {computeFabricOperationsError && (
                  <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>
                    {computeFabricOperationsError}
                  </p>
                )}
                {computeFabricOperations && (
                  <>
                    <p role="status">
                      {computeFabricOperations.length} advertised operations ·{' '}
                      {computeFabricOperations.filter((operation) => !operation.mutates).length} read-only ·{' '}
                      {computeFabricOperations.filter((operation) => operation.mutates).length} state-changing
                    </p>
                    <label htmlFor="computefabric-operation-search" style={{ display: 'block', marginBottom: 4 }}>
                      Filter operations
                    </label>
                    <input
                      id="computefabric-operation-search"
                      type="search"
                      value={computeFabricOperationSearch}
                      onChange={(event) => setComputeFabricOperationSearch(event.target.value)}
                      placeholder="Search operation names and descriptions"
                      style={{ width: '100%', boxSizing: 'border-box', marginBottom: 8 }}
                    />
                    <div style={{ overflow: 'auto', maxHeight: 420 }}>
                      <table aria-label="ComputeFabric advertised operations" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 12 }}>
                        <thead>
                          <tr>
                            <th scope="col" style={{ position: 'sticky', top: 0, textAlign: 'left', padding: 6, background: '#111827' }}>Operation</th>
                            <th scope="col" style={{ position: 'sticky', top: 0, textAlign: 'left', padding: 6, background: '#111827' }}>Access</th>
                            <th scope="col" style={{ position: 'sticky', top: 0, textAlign: 'left', padding: 6, background: '#111827' }}>Description</th>
                          </tr>
                        </thead>
                        <tbody>
                          {computeFabricOperations
                            .filter((operation) => {
                              const query = computeFabricOperationSearch.trim().toLowerCase();
                              return !query
                                || operation.name.toLowerCase().includes(query)
                                || operation.summary.toLowerCase().includes(query);
                            })
                            .map((operation) => (
                              <tr key={operation.name}>
                                <td style={{ padding: 6, verticalAlign: 'top' }}><code>{operation.name}</code></td>
                                <td style={{ padding: 6, verticalAlign: 'top', whiteSpace: 'nowrap' }}>
                                  {operation.mutates ? 'State-changing' : 'Read-only'}
                                </td>
                                <td style={{ padding: 6 }}>{operation.summary}</td>
                              </tr>
                            ))}
                        </tbody>
                      </table>
                    </div>
                  </>
                )}
              </section>
              <section aria-label="Transferd status" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 }}>
                <h4 style={{ marginTop: 0 }}>Transferd desktop · authenticated, read-only status</h4>
                <p style={{ color: '#aab6c8', fontSize: 12 }}>
                  Enable “Allow WearableAI Studio to read this node’s status” in Transferd Settings. Studio reads the
                  bridge control file in the native backend; its bearer token is not shown or saved in Studio. The
                  bridge listens on loopback and cannot perform pairing, transfers, or settings changes.
                </p>
                <label htmlFor="transferd-control-file" style={{ display: 'block', marginBottom: 4 }}>
                  Transferd bridge control file
                </label>
                <input
                  id="transferd-control-file"
                  value={transferdControlPath}
                  onChange={(event) => setTransferdControlPath(event.target.value)}
                  placeholder="Leave blank to use the default Transferd app-data location"
                  style={{ width: '100%', boxSizing: 'border-box', marginBottom: 8 }}
                />
                <button
                  type="button"
                  disabled={!tauriReady || transferdLoading}
                  onClick={refreshTransferdStatus}
                >
                  {transferdLoading ? 'Reading Transferd status…' : 'Connect to Transferd status'}
                </button>
                {transferdError && (
                  <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>
                    {transferdError}
                  </p>
                )}
                {transferdStatus && (
                  <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(240px, 1fr))', gap: 12, marginTop: 12 }}>
                    <article style={{ background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                      <h5 style={{ marginTop: 0 }}>Node · {transferdStatus.identityReady ? 'ready' : 'identity unavailable'}</h5>
                      <p>{transferdStatus.nodeName || 'Unnamed node'}</p>
                      <p style={{ overflowWrap: 'anywhere' }}>Node ID: <code>{transferdStatus.nodeId || 'not available'}</code></p>
                      <p>
                        Listener: {transferdStatus.listenerActive
                          ? `active on ${transferdStatus.listenerPort}`
                          : 'inactive'}
                      </p>
                      <p>Relay: {transferdStatus.relayConfigured ? transferdStatus.relayState : 'not configured'}</p>
                      <p>
                        {transferdStatus.sessionCount} sessions · {transferdStatus.readyPeerCount} ready peers ·{' '}
                        {transferdStatus.routesUp}/{transferdStatus.routeCount} routes up
                      </p>
                    </article>
                    <article style={{ background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                      <h5 style={{ marginTop: 0 }}>Peers and route telemetry</h5>
                      {transferdStatus.peers.length === 0 ? (
                        <p>No Transferd peers are currently connected.</p>
                      ) : (
                        <div style={{ overflowX: 'auto' }}>
                          <table aria-label="Transferd connected peers" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 12 }}>
                            <thead>
                              <tr>
                                <th scope="col" style={{ textAlign: 'left', padding: 6 }}>Peer</th>
                                <th scope="col" style={{ textAlign: 'left', padding: 6 }}>State / routes</th>
                              </tr>
                            </thead>
                            <tbody>
                              {transferdStatus.peers.map((peer) => (
                                <tr key={peer.nodeId}>
                                  <td style={{ padding: 6, verticalAlign: 'top', overflowWrap: 'anywhere' }}>
                                    {peer.name || 'Unnamed peer'}<br />
                                    <code>{peer.nodeId}</code>
                                  </td>
                                  <td style={{ padding: 6 }}>
                                    <div>{peer.state} · {peer.routesUp}/{peer.routeCount} routes up</div>
                                    {peer.routes.map((route, index) => (
                                      <div key={`${peer.nodeId}-${route.kind}-${index}`} style={{ color: '#aab6c8', marginTop: 4 }}>
                                        {route.kind}: {route.up ? 'up' : 'down'}
                                        {' · RTT '}
                                        {route.rttMs === null ? 'not measured' : `${route.rttMs.toFixed(2)} ms`}
                                        {' · loss '}
                                        {route.loss === null ? 'not measured' : `${(route.loss * 100).toFixed(1)}%`}
                                        {' · '}
                                        {route.mbps === null ? 'throughput not measured' : `${route.mbps.toFixed(2)} Mbps`}
                                      </div>
                                    ))}
                                  </td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                        </div>
                      )}
                    </article>
                  </div>
                )}
              </section>
              <TransferDaemonPanel enabled={tauriReady} />
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(250px, 1fr))', gap: 12, maxWidth: 900, marginTop: 12 }}>
                <article style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                  <h4 style={{ marginTop: 0 }}>ModelMistress</h4>
                  <p>Authenticated protocol discovery and MCP, CLI, API, ACP, and A2A smoke checks are in Protocols.</p>
                </article>
                <article style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                  <h4 style={{ marginTop: 0 }}>MobileAgents</h4>
                  <p>The CLI screen runs MobileAgents' fixed, offline connected-device instrumentation workflow on a selected ADB device. MobileAgents is a router the Wearables app can use, not the wearable host.</p>
                </article>
                <article style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 12 }}>
                  <h4 style={{ marginTop: 0 }}>Wearables (Android)</h4>
                  <p>The wearable's own Android app (com.luci.wearables, wearables-android). The Mobile tab builds, installs and opens it, and collects its OTG report.</p>
                </article>
              </div>
            </div>
          )}
          {tab === 'settings' && (
            <div>
              <h3 style={{ marginTop: 0 }}>Settings</h3>
              <p style={{ color: '#aab6c8', maxWidth: 850 }}>
                These preferences are stored locally in the Studio webview profile. Serial preferences are reused by
                Devices; project paths and the ComputeFabric endpoint are reused by their respective workflows. API
                tokens are intentionally not stored here.
              </p>
              <section aria-label="Connection" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginBottom: 12 }}>
                <h4 style={{ marginTop: 0 }}>Connection</h4>
                <label style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                  <input type="checkbox" checked={autoConnect} onChange={(event) => setAutoConnect(event.target.checked)} />
                  Connect to the board automatically when it is plugged in
                </label>
              </section>
              <div style={{ maxWidth: 900, marginBottom: 12 }}>
                <PairingSecurity connected={serialConnected && !serialSuspended} onOpenFirmware={() => setTab('firmware')} />
              </div>
              <section aria-label="Device preferences" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900 }}>
                <h4 style={{ marginTop: 0 }}>USB device and telemetry</h4>
                <label htmlFor="settings-serial-port" style={{ display: 'block', marginBottom: 4 }}>Preferred serial port</label>
                <select
                  id="settings-serial-port"
                  value={serialPort}
                  onChange={(event) => setSerialPort(event.target.value)}
                  disabled={serialConnected}
                  style={{ width: '100%', marginBottom: 10 }}
                >
                  <option value="">Choose when connecting</option>
                  {serialPort && !serialPorts.some((port) => port.name === serialPort) && (
                    <option value={serialPort}>{serialPort} — saved, not currently detected</option>
                  )}
                  {serialPorts.map((port) => (
                    <option key={port.name} value={port.name}>{port.name} — {port.description}</option>
                  ))}
                </select>
                <label htmlFor="settings-baud-rate" style={{ display: 'block', marginBottom: 4 }}>Default baud rate</label>
                <input
                  id="settings-baud-rate"
                  inputMode="numeric"
                  value={baudRate}
                  onChange={(event) => setBaudRate(event.target.value)}
                  disabled={serialConnected}
                  style={{ width: '100%', boxSizing: 'border-box', marginBottom: 10 }}
                />
                <label htmlFor="settings-telemetry-history" style={{ display: 'block', marginBottom: 4 }}>
                  Maximum retained IMU samples
                </label>
                <select
                  id="settings-telemetry-history"
                  value={telemetryHistory}
                  onChange={(event) => setTelemetryHistory(Number(event.target.value))}
                  style={{ width: '100%', marginBottom: 4 }}
                >
                  {TELEMETRY_HISTORY_OPTIONS.map((count) => (
                    <option key={count} value={count}>{count.toLocaleString()} samples</option>
                  ))}
                </select>
                <p style={{ color: '#aab6c8', fontSize: 12, marginBottom: 0 }}>
                  Retention is bounded to 300–6,000 samples in memory; CSV export uses the retained sample window.
                </p>
              </section>
              <section aria-label="Integration and build paths" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 }}>
                <h4 style={{ marginTop: 0 }}>Integration and build paths</h4>
                <label htmlFor="settings-firmware-path" style={{ display: 'block', marginBottom: 4 }}>PlatformIO project folder</label>
                <input
                  id="settings-firmware-path"
                  value={firmwareSourcePath}
                  onChange={(event) => setFirmwareSourcePath(event.target.value)}
                  placeholder="Path to arp-2040\\firmware"
                  style={{ width: '100%', boxSizing: 'border-box', marginBottom: 10 }}
                />
                <label htmlFor="settings-wearables-path" style={{ display: 'block', marginBottom: 4 }}>Wearables app project folder</label>
                <input
                  id="settings-wearables-path"
                  value={wearablesPath}
                  onChange={(event) => setWearablesPath(event.target.value)}
                  placeholder="Found automatically (WearableAI\wearables-android)"
                  style={{ width: '100%', boxSizing: 'border-box', marginBottom: 10 }}
                />
                <label htmlFor="settings-mobileagents-path" style={{ display: 'block', marginBottom: 4 }}>MobileAgents project folder (instrumentation tests)</label>
                <input
                  id="settings-mobileagents-path"
                  value={mobileAgentsPath}
                  onChange={(event) => setMobileAgentsPath(event.target.value)}
                  placeholder="Path containing gradlew.bat"
                  style={{ width: '100%', boxSizing: 'border-box', marginBottom: 10 }}
                />
                <label htmlFor="settings-computefabric-url" style={{ display: 'block', marginBottom: 4 }}>ComputeFabric local API endpoint</label>
                <input
                  id="settings-computefabric-url"
                  value={computeFabricUrl}
                  onChange={(event) => setComputeFabricUrl(event.target.value)}
                  placeholder="http://127.0.0.1:7878"
                  style={{ width: '100%', boxSizing: 'border-box' }}
                />
                <label htmlFor="settings-transferd-control-file" style={{ display: 'block', margin: '10px 0 4px' }}>
                  Transferd bridge control file
                </label>
                <input
                  id="settings-transferd-control-file"
                  value={transferdControlPath}
                  onChange={(event) => setTransferdControlPath(event.target.value)}
                  placeholder="Leave blank to use the default app-data location"
                  style={{ width: '100%', boxSizing: 'border-box' }}
                />
              </section>
              <button
                type="button"
                disabled={serialConnected}
                onClick={() => {
                  setSerialPort('');
                  setBaudRate('921600');
                  setTelemetryHistory(600);
                  setFirmwareSourcePath('');
                  setMobileAgentsPath('');
                  setWearablesPath('');
                  setComputeFabricUrl('http://127.0.0.1:7878');
                  setTransferdControlPath('');
                  setSizes({ left: 240, right: 300 });
                }}
                style={{ marginTop: 12 }}
              >
                Reset preferences to defaults
              </button>
              {serialConnected && (
                <p role="status" style={{ color: '#aab6c8', fontSize: 12 }}>
                  Disconnect the serial device before resetting preferences.
                </p>
              )}
            </div>
          )}
        </main>

        <div
          onMouseDown={startResize('right')}
          style={{ width: 6, cursor: 'col-resize', background: '#1f2937', borderLeft: '1px solid #263244', borderRight: '1px solid #263244' }}
        />

        <aside aria-label="Diagnostics log" style={{ width: sizes.right, background: '#111827', color: '#e6edf6', display: 'flex', flexDirection: 'column', borderLeft: '1px solid #263244', minWidth: 220, maxWidth: 520, overflow: 'hidden' }}>
          <div style={{ padding: 10, background: '#172033', fontWeight: 600 }}>Diagnostics log</div>
          <div ref={logRef} style={{ flex: 1, padding: 8, fontFamily: 'monospace', fontSize: 12, overflow: 'auto', whiteSpace: 'pre-wrap' }}>{log}</div>
          <div role="status" style={{ padding: 10, borderTop: '1px solid #263244', color: '#aab6c8', fontSize: 12 }}>
            {serialSuspended
              ? `Board port in use by Studio: ${serialSuspended}.`
              : serialConnected
                ? `Board connected on ${serialPort}${deviceCapabilities?.commands === 1 ? '; command channel available (pairing is confirmed in Studio over USB).' : '.'}`
                : autoConnect
                  ? 'Waiting for the board; Studio connects automatically when it is plugged in.'
                  : 'Board not connected.'}
          </div>
        </aside>
      </div>
    </div>
  );
}

function ImuChart({
  title,
  unit,
  samples,
  field,
  range,
}: {
  title: string;
  unit: string;
  samples: ImuRecord[];
  field: 'accel_g' | 'gyro_dps';
  range: number;
}) {
  const colors = ['#62b0ff', '#f7b955', '#78d69b'];

  return (
    <section aria-label={`${title} chart`} style={{ background: '#111', padding: 12, marginTop: 12 }}>
      <h4 style={{ marginTop: 0 }}>{title} ({unit})</h4>
      <svg
        role="img"
        aria-label={`${title} X, Y, and Z over recent samples; chart range minus ${range} to plus ${range} ${unit}`}
        viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
        style={{ width: '100%', height: 180, display: 'block' }}
      >
        {[0, 0.25, 0.5, 0.75, 1].map((fraction) => {
          const y = fraction * CHART_HEIGHT;
          return <line key={fraction} x1="0" x2={CHART_WIDTH} y1={y} y2={y} stroke="#333" strokeWidth="1" />;
        })}
        {colors.map((color, axis) => (
          <polyline
            key={axis}
            fill="none"
            stroke={color}
            strokeWidth="2"
            points={chartPoints(samples, field, axis, range)}
          />
        ))}
      </svg>
      <div style={{ display: 'flex', gap: 16, color: '#aaa', fontSize: 12 }}>
        {['X', 'Y', 'Z'].map((axis, index) => (
          <span key={axis} style={{ color: colors[index] }}>{axis}</span>
        ))}
        <span>±{range} {unit}</span>
      </div>
    </section>
  );
}
