import { useCallback, useEffect, useRef, useState, type MutableRefObject } from 'react';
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

export interface EventRecord {
  type: 'event';
  event: 'pair_confirmed' | 'pair_expired' | 'pairings_reset' | 'reset_expired';
}

export type CommandRecordSink = MutableRefObject<((records: Array<{ type: string }>) => void) | null>;

interface DevicePairing {
  devicePub: string;
  pairedAtUnix: number;
}

interface PairingInProgress {
  devicePub: string;
  code: string;
  holdMs: number;
  confirmed: boolean;
}

const RESPONSE_TIMEOUT_MS = 5000;
const STREAM_RATES = [5, 10, 20, 50];

const panel = { background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 };

export function DeviceCommands({ sink, connected }: { sink: CommandRecordSink; connected: boolean }) {
  const waiters = useRef(new Map<number, (record: RespRecord) => void>());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');
  const [lastResult, setLastResult] = useState('');
  const [devicePub, setDevicePub] = useState('');
  const [pairings, setPairings] = useState<DevicePairing[]>([]);
  const [pairing, setPairing] = useState<PairingInProgress | null>(null);
  const [streamEnabled, setStreamEnabled] = useState(true);
  const [streamRate, setStreamRate] = useState(20);
  const resetFor = useRef('');

  const refreshPairings = useCallback(async () => {
    try {
      setPairings(await invoke<DevicePairing[]>('device_pairings'));
    } catch (err) {
      setError(String(err));
    }
  }, []);

  useEffect(() => {
    void refreshPairings();
  }, [refreshPairings]);

  useEffect(() => {
    sink.current = (records) => {
      for (const record of records) {
        if (record.type === 'resp') {
          const resp = record as RespRecord;
          const waiter = waiters.current.get(resp.id);
          if (waiter) {
            waiters.current.delete(resp.id);
            waiter(resp);
          }
        } else if (record.type === 'event') {
          const event = (record as EventRecord).event;
          if (event === 'pair_confirmed') {
            setPairing((current) => (current ? { ...current, confirmed: true } : current));
            setStatus('Physical confirmation received. Select “Finish pairing”.');
          } else if (event === 'pair_expired') {
            setPairing(null);
            setError('The pairing request expired on the device. Start again.');
          } else if (event === 'pairings_reset') {
            const forget = resetFor.current;
            resetFor.current = '';
            setStatus('The device cleared all pairings and generated a new identity.');
            setDevicePub('');
            if (forget) void invoke('device_forget_pairing', { devicePub: forget }).then(refreshPairings);
          } else if (event === 'reset_expired') {
            setError('The reset request expired without the physical confirmation.');
          }
        }
      }
    };
    return () => {
      sink.current = null;
    };
  }, [refreshPairings, sink]);

  const awaitResponse = (id: number) =>
    new Promise<RespRecord>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        waiters.current.delete(id);
        reject(new Error('The device did not reply within 5 s. Is it running firmware with command support?'));
      }, RESPONSE_TIMEOUT_MS);
      waiters.current.set(id, (record) => {
        window.clearTimeout(timer);
        resolve(record);
      });
    });

  const expectOk = (record: RespRecord) => {
    if (!record.ok) throw new Error(`Device refused ${record.op}: ${record.error} (${record.code})`);
    return record.result ?? {};
  };

  const run = async (label: string, action: () => Promise<void>) => {
    setBusy(true);
    setError('');
    setStatus(label);
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setStatus('');
    } finally {
      setBusy(false);
    }
  };

  const simple = (op: 'ping' | 'info' | 'status') =>
    run(`Sending ${op}…`, async () => {
      const result = expectOk(await awaitResponse(await invoke<number>('device_command', { op })));
      if (op === 'info' && typeof result.device_pub === 'string') setDevicePub(result.device_pub);
      setLastResult(JSON.stringify(result, null, 2));
      setStatus(`${op} succeeded.`);
    });

  const challenge = async () => {
    const result = expectOk(await awaitResponse(await invoke<number>('device_command', { op: 'challenge' })));
    if (typeof result.nonce !== 'string') throw new Error('The device returned no challenge.');
    return result.nonce;
  };

  const currentDevicePub = async () => {
    if (devicePub) return devicePub;
    const result = expectOk(await awaitResponse(await invoke<number>('device_command', { op: 'info' })));
    if (typeof result.device_pub !== 'string') throw new Error('The device did not report its identity.');
    setDevicePub(result.device_pub);
    return result.device_pub;
  };

  const beginPairing = () =>
    run('Requesting pairing…', async () => {
      const result = expectOk(await awaitResponse(await invoke<number>('device_pair_begin')));
      const code = await invoke<string>('device_pair_prepare', {
        devicePub: result.device_pub,
        pairNonce: result.pair_nonce,
        code: result.code,
      });
      setDevicePub(String(result.device_pub));
      setPairing({ devicePub: String(result.device_pub), code, holdMs: Number(result.hold_ms), confirmed: false });
      setStatus('Place the board face down and hold it still to confirm you are physically present.');
    });

  const finishPairing = () =>
    run('Finishing pairing…', async () => {
      if (!pairing) return;
      expectOk(await awaitResponse(await invoke<number>('device_pair_confirm')));
      await invoke('device_pair_commit', { devicePub: pairing.devicePub });
      setPairing(null);
      await refreshPairings();
      setStatus('Paired. Studio can now send authenticated commands to this device.');
    });

  const cancelPairing = () =>
    run('Cancelling pairing…', async () => {
      expectOk(await awaitResponse(await invoke<number>('device_command', { op: 'pair_cancel' })));
      setPairing(null);
      setStatus('Pairing cancelled.');
    });

  const applyStream = () => {
    if (!window.confirm(`Set device streaming to ${streamEnabled ? `${streamRate} Hz` : 'off'}? This lasts until the board resets.`)) return;
    void run('Applying stream settings…', async () => {
      const pub = await currentDevicePub();
      const nonce = await challenge();
      const result = expectOk(
        await awaitResponse(
          await invoke<number>('device_set_stream', { devicePub: pub, nonce, enabled: streamEnabled, rateHz: streamRate }),
        ),
      );
      setLastResult(JSON.stringify(result, null, 2));
      setStatus('Stream settings applied (volatile).');
    });
  };

  const unpair = () => {
    if (!window.confirm('Remove this Studio pairing from the device?')) return;
    void run('Unpairing…', async () => {
      const pub = await currentDevicePub();
      const nonce = await challenge();
      expectOk(await awaitResponse(await invoke<number>('device_unpair', { devicePub: pub, nonce })));
      await invoke('device_forget_pairing', { devicePub: pub });
      await refreshPairings();
      setStatus('Unpaired on the device and removed from Studio.');
    });
  };

  const resetPairings = () => {
    if (!window.confirm('Clear ALL pairings on the device? You must then hold the board face down for 5 seconds.')) return;
    void run('Requesting pairing reset…', async () => {
      resetFor.current = devicePub;
      expectOk(await awaitResponse(await invoke<number>('device_command', { op: 'reset_pairings' })));
      setStatus('Hold the board face down for 5 seconds to confirm the reset (60 s window).');
    });
  };

  const paired = pairings.some((entry) => entry.devicePub === devicePub);
  const disabled = !connected || busy;

  return (
    <section aria-label="Device commands" style={panel}>
      <h4 style={{ marginTop: 0 }}>Device commands</h4>
      <p style={{ color: '#aab6c8', fontSize: 13 }}>
        Commands share the USB link with telemetry using the versioned command channel. Read-only commands need no
        pairing; changing device settings requires a Studio pairing confirmed by placing the board face down.
        Bluetooth and Wi-Fi stay off.
      </p>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <button type="button" disabled={disabled} onClick={() => void simple('ping')}>Ping</button>
        <button type="button" disabled={disabled} onClick={() => void simple('info')}>Device info</button>
        <button type="button" disabled={disabled} onClick={() => void simple('status')}>Device status</button>
      </div>
      <h5>Pairing</h5>
      <p style={{ fontSize: 13 }}>
        {devicePub ? (
          <>Device <code>{devicePub.slice(0, 16)}…</code> is {paired ? 'paired with Studio' : 'not paired with Studio'}.</>
        ) : (
          'Read device info to identify the connected board.'
        )}{' '}
        Studio has {pairings.length} stored pairing{pairings.length === 1 ? '' : 's'}.
      </p>
      {pairing ? (
        <div style={{ background: '#0b1220', borderRadius: 6, padding: 12 }}>
          <p>
            Comparison code <strong style={{ fontSize: 20, letterSpacing: 2 }}>{pairing.code}</strong> (verified by Studio).
            {pairing.confirmed
              ? ' Physical confirmation received.'
              : ` Place the board face down for ${(pairing.holdMs / 1000).toFixed(1)} s.`}
          </p>
          <button type="button" disabled={disabled || !pairing.confirmed} onClick={() => void finishPairing()}>Finish pairing</button>{' '}
          <button type="button" disabled={disabled} onClick={() => void cancelPairing()}>Cancel</button>
        </div>
      ) : (
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
          <button type="button" disabled={disabled} onClick={() => void beginPairing()}>Pair this device</button>
          <button type="button" disabled={disabled || !paired} onClick={unpair}>Unpair</button>
          <button type="button" disabled={disabled} onClick={resetPairings}>Reset all device pairings…</button>
        </div>
      )}
      <h5>Streaming (requires pairing)</h5>
      <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap' }}>
        <label>
          <input type="checkbox" checked={streamEnabled} onChange={(event) => setStreamEnabled(event.target.checked)} /> Stream IMU
        </label>
        <label>
          Rate{' '}
          <select value={streamRate} onChange={(event) => setStreamRate(Number(event.target.value))}>
            {STREAM_RATES.map((rate) => (
              <option key={rate} value={rate}>{rate} Hz</option>
            ))}
          </select>
        </label>
        <button type="button" disabled={disabled || !paired} onClick={applyStream}>Apply…</button>
      </div>
      {status && <p role="status">{status}</p>}
      {error && <p role="alert" style={{ color: '#ff8b8b', overflowWrap: 'anywhere' }}>{error}</p>}
      {lastResult && <pre style={{ background: '#0b1220', padding: 8, whiteSpace: 'pre-wrap' }}>{lastResult}</pre>}
    </section>
  );
}
