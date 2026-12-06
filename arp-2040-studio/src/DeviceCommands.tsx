import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  beginPairing,
  challenge,
  deviceOp,
  finishPairing,
  onDeviceEvent,
  send,
  storedPairings,
  type DevicePairing,
  type PairingStart,
} from './deviceChannel';
import { Button, Card, ConfirmDialog, Notice, Pill, colors } from './ui';

export type { EventRecord, RespRecord } from './deviceChannel';

const STREAM_RATES = [5, 10, 20, 50];

interface PairingInProgress extends PairingStart {
  confirmed: boolean;
}

interface ResetInProgress {
  confirm: 'host' | 'face_down';
  devicePub: string;
}

type Dialog = null | 'reset' | 'unpair' | 'stream';

export function DeviceCommands({ connected }: { connected: boolean }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');
  const [lastResult, setLastResult] = useState('');
  const [devicePub, setDevicePub] = useState('');
  const [confirmMode, setConfirmModeState] = useState<'host' | 'face_down' | ''>('');
  const [pairings, setPairings] = useState<DevicePairing[]>([]);
  const [pairing, setPairing] = useState<PairingInProgress | null>(null);
  const [reset, setReset] = useState<ResetInProgress | null>(null);
  const [streamEnabled, setStreamEnabled] = useState(true);
  const [streamRate, setStreamRate] = useState(20);
  const [dialog, setDialog] = useState<Dialog>(null);

  const refreshPairings = useCallback(async () => {
    try {
      setPairings(await storedPairings());
    } catch (err) {
      setError(String(err));
    }
  }, []);

  const run = useCallback(async (label: string, action: () => Promise<void>) => {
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
  }, []);

  const readInfo = useCallback(async () => {
    const result = await deviceOp('info');
    if (typeof result.device_pub === 'string') setDevicePub(result.device_pub);
    if (result.confirm_mode === 'host' || result.confirm_mode === 'face_down') setConfirmModeState(result.confirm_mode);
    return result;
  }, []);

  useEffect(() => {
    void refreshPairings();
  }, [refreshPairings]);

  // Identify the board as soon as the command channel is available.
  useEffect(() => {
    if (!connected) return;
    const timer = window.setTimeout(() => {
      readInfo().catch(() => undefined);
    }, 400);
    return () => window.clearTimeout(timer);
  }, [connected, readInfo]);

  useEffect(
    () =>
      onDeviceEvent(({ event }) => {
        if (event === 'pair_confirmed') {
          setPairing((current) => (current ? { ...current, confirmed: true } : current));
          setStatus('The board confirmed the hold. Select “Finish pairing”.');
        } else if (event === 'pair_expired') {
          setPairing(null);
          setError('The pairing request expired on the board. Start again.');
        } else if (event === 'pair_cancelled') {
          setPairing(null);
          setReset(null);
          setError('The USB session changed, so the board cancelled the pending request. Start again.');
        } else if (event === 'pairings_reset') {
          setReset((current) => {
            if (current?.devicePub) void invoke('device_forget_pairing', { devicePub: current.devicePub }).then(refreshPairings);
            return null;
          });
          setStatus('The board cleared all pairings and generated a new identity.');
          setDevicePub('');
          window.setTimeout(() => {
            readInfo().catch(() => undefined);
          }, 300);
        } else if (event === 'reset_expired') {
          setReset(null);
          setError('The reset request expired without confirmation.');
        } else if (event === 'reset_cancelled') {
          setReset(null);
          setError('The USB session changed, so the board cancelled the reset request.');
        }
      }),
    [readInfo, refreshPairings],
  );

  const simple = (op: 'ping' | 'info' | 'status') =>
    run(`Sending ${op}…`, async () => {
      const result = op === 'info' ? await readInfo() : await deviceOp(op);
      setLastResult(JSON.stringify(result, null, 2));
      setStatus(`${op} succeeded.`);
    });

  const currentDevicePub = async () => {
    if (devicePub) return devicePub;
    const result = await readInfo();
    if (typeof result.device_pub !== 'string') throw new Error('The board did not report its identity.');
    return result.device_pub;
  };

  const startPairing = () =>
    run('Requesting pairing…', async () => {
      const started = await beginPairing();
      setDevicePub(started.devicePub);
      setConfirmModeState(started.confirm);
      setPairing({ ...started, confirmed: started.confirm === 'host' });
      setStatus(
        started.confirm === 'host'
          ? 'Check the code, then confirm pairing here in Studio.'
          : 'Strict mode: place the board face down and hold it still, then finish pairing.',
      );
    });

  const completePairing = () =>
    run('Finishing pairing…', async () => {
      if (!pairing) return;
      await finishPairing(pairing.devicePub);
      setPairing(null);
      await refreshPairings();
      setStatus('Paired. Studio can now send authenticated commands to this board.');
    });

  const cancelPairing = () =>
    run('Cancelling…', async () => {
      await deviceOp('pair_cancel');
      setPairing(null);
      setReset(null);
      setStatus('Cancelled.');
    });

  const applyStream = () =>
    run('Applying stream settings…', async () => {
      const pub = await currentDevicePub();
      const nonce = await challenge();
      const result = await send('device_set_stream', { devicePub: pub, nonce, enabled: streamEnabled, rateHz: streamRate });
      setLastResult(JSON.stringify(result, null, 2));
      setStatus('Stream settings applied (until the board restarts).');
    });

  const unpair = () =>
    run('Unpairing…', async () => {
      const pub = await currentDevicePub();
      const nonce = await challenge();
      await send('device_unpair', { devicePub: pub, nonce });
      await invoke('device_forget_pairing', { devicePub: pub });
      await refreshPairings();
      setStatus('Unpaired on the board and removed from Studio.');
    });

  const resetPairings = () =>
    run('Resetting all pairings…', async () => {
      const pub = await currentDevicePub().catch(() => '');
      const result = await deviceOp('reset_pairings');
      const mode = result.confirm === 'face_down' ? 'face_down' : 'host';
      setReset({ confirm: mode, devicePub: pub });
      if (mode === 'host') {
        // The dialog the user just confirmed is the Studio confirmation; the nonce ties it to
        // this USB session's request.
        await send('device_reset_confirm', { resetNonce: result.reset_nonce });
        setStatus('Reset confirmed. The board is clearing its pairings…');
      } else {
        setStatus('Strict mode: hold the board face down for 5 seconds to confirm the reset (60 s window).');
      }
    });

  const paired = pairings.some((entry) => entry.devicePub === devicePub);
  const disabled = !connected || busy;

  return (
    <Card title="Device commands">
      <p style={{ color: colors.muted, fontSize: 13, marginTop: 0 }}>
        Commands share the USB link with telemetry. Read-only commands need no pairing. Changing settings needs a
        Studio pairing, which you confirm here in Studio while the board is connected by USB
        {confirmMode === 'face_down' ? ' and, because strict mode is on, by holding the board face down' : ''}. Pairing is
        refused over Bluetooth and Wi-Fi, which stay off.
      </p>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <Button disabled={disabled} onClick={() => void simple('ping')}>Ping</Button>
        <Button disabled={disabled} onClick={() => void simple('info')}>Device info</Button>
        <Button disabled={disabled} onClick={() => void simple('status')}>Device status</Button>
      </div>
      <h5 style={{ marginBottom: 6 }}>
        Pairing{' '}
        {confirmMode && (
          <Pill tone={confirmMode === 'host' ? 'info' : 'warn'}>
            {confirmMode === 'host' ? 'Studio confirmation' : 'strict: face-down hold'}
          </Pill>
        )}
      </h5>
      <p style={{ fontSize: 13, marginTop: 0 }}>
        {devicePub ? (
          <>Board <code>{devicePub.slice(0, 16)}…</code> is {paired ? <strong>paired with Studio</strong> : 'not paired with Studio'}.</>
        ) : (
          'Reading the board identity…'
        )}{' '}
        Studio has {pairings.length} stored pairing{pairings.length === 1 ? '' : 's'}.
      </p>
      {pairing ? (
        <div style={{ background: colors.inset, borderRadius: 6, padding: 12 }} data-testid="pairing-in-progress">
          <p style={{ marginTop: 0 }}>
            Comparison code <strong style={{ fontSize: 20, letterSpacing: 2 }}>{pairing.code}</strong>{' '}
            <span style={{ color: colors.muted }}>(Studio checked it against the board)</span>
          </p>
          <p>
            {pairing.confirm === 'host'
              ? 'Confirm to pair this board with Studio. The confirmation only counts on this USB connection.'
              : pairing.confirmed
                ? 'Hold confirmed by the board.'
                : `Place the board face down for ${(pairing.holdMs / 1000).toFixed(1)} s.`}
          </p>
          <Button tone="primary" disabled={disabled || !pairing.confirmed} onClick={() => void completePairing()} data-testid="pairing-confirm">
            {pairing.confirm === 'host' ? 'Confirm pairing' : 'Finish pairing'}
          </Button>{' '}
          <Button disabled={disabled} onClick={() => void cancelPairing()}>Cancel</Button>
        </div>
      ) : reset && reset.confirm === 'face_down' ? (
        <div style={{ background: colors.inset, borderRadius: 6, padding: 12 }}>
          <p style={{ marginTop: 0 }}>Strict mode is on: hold the board face down for 5 seconds to confirm the reset.</p>
          <Button disabled={disabled} onClick={() => void cancelPairing()}>Cancel reset</Button>
        </div>
      ) : (
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
          <Button tone="primary" disabled={disabled || paired} onClick={() => void startPairing()} data-testid="pair-start">
            {paired ? 'Paired' : 'Pair this board'}
          </Button>
          <Button disabled={disabled || !paired} onClick={() => setDialog('unpair')}>Unpair…</Button>
          <Button tone="danger" disabled={disabled} onClick={() => setDialog('reset')} data-testid="reset-pairings">Reset all board pairings…</Button>
        </div>
      )}
      <h5 style={{ marginBottom: 6 }}>Streaming (requires pairing)</h5>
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
        <Button disabled={disabled || !paired} onClick={() => setDialog('stream')}>Apply…</Button>
      </div>
      {status && <Notice tone="info">{status}</Notice>}
      {error && <Notice tone="fail">{error}</Notice>}
      {lastResult && <pre style={{ background: colors.inset, padding: 8, whiteSpace: 'pre-wrap', marginTop: 8 }}>{lastResult}</pre>}
      <ConfirmDialog
        open={dialog === 'reset'}
        title="Reset all board pairings?"
        tone="danger"
        confirmLabel="Reset pairings"
        onCancel={() => setDialog(null)}
        onConfirm={() => {
          setDialog(null);
          void resetPairings();
        }}
      >
        Every host paired with this board (including Studio) loses access and the board creates a new identity. This
        confirmation counts only on this USB connection.
        {confirmMode === 'face_down' && ' Strict mode is on, so you will also need to hold the board face down.'}
      </ConfirmDialog>
      <ConfirmDialog
        open={dialog === 'unpair'}
        title="Unpair Studio from this board?"
        confirmLabel="Unpair"
        onCancel={() => setDialog(null)}
        onConfirm={() => {
          setDialog(null);
          void unpair();
        }}
      >
        Studio removes its pairing from the board and forgets the key. You can pair again at any time.
      </ConfirmDialog>
      <ConfirmDialog
        open={dialog === 'stream'}
        title="Change streaming?"
        confirmLabel="Apply"
        onCancel={() => setDialog(null)}
        onConfirm={() => {
          setDialog(null);
          void applyStream();
        }}
      >
        Set board streaming to {streamEnabled ? `${streamRate} Hz` : 'off'}. This lasts until the board restarts.
      </ConfirmDialog>
    </Card>
  );
}
