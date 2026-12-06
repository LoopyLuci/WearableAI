// Settings → Board pairing security: choose how the board confirms pairing and reset.
import { useCallback, useEffect, useState } from 'react';
import { beginPairing, deviceOp, finishPairing, setConfirmMode, storedPairings } from '../deviceChannel';
import { Button, Card, ConfirmDialog, Notice, Pill, colors } from '../ui';

type Mode = 'host' | 'face_down';

export function PairingSecurity({ connected, onOpenFirmware }: { connected: boolean; onOpenFirmware: () => void }) {
  const [mode, setMode] = useState<Mode | ''>('');
  const [devicePub, setDevicePub] = useState('');
  const [paired, setPaired] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const [pending, setPending] = useState<Mode | null>(null);

  const refresh = useCallback(async () => {
    setError('');
    try {
      const info = await deviceOp('info');
      const pub = String(info.device_pub ?? '');
      setDevicePub(pub);
      setMode(info.confirm_mode === 'face_down' ? 'face_down' : 'host');
      setPaired((await storedPairings()).some((p) => p.devicePub === pub));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    if (connected) void refresh();
  }, [connected, refresh]);

  const apply = async (target: Mode) => {
    setBusy(true);
    setError('');
    setMessage('');
    try {
      let pub = devicePub;
      if (!paired) {
        setMessage('Pairing Studio with the board (confirmed by this dialog)…');
        const started = await beginPairing();
        if (started.confirm !== 'host') {
          await deviceOp('pair_cancel');
          throw new Error(
            'Strict mode is on and Studio is not paired, so turning it off needs the face-down hold. Without the hold, use Firmware → Clear device settings, which resets it from the bootloader.',
          );
        }
        await finishPairing(started.devicePub);
        pub = started.devicePub;
        setPaired(true);
      }
      const result = await setConfirmMode(pub, target);
      setMode(result.confirm_mode === 'face_down' ? 'face_down' : 'host');
      setMessage(
        `${target === 'face_down' ? 'Strict mode is on' : 'Studio confirmation is back on'}${result.persisted ? ' and saved on the board (survives restarts).' : ', but the board could not save it; it lasts until the board restarts.'}`,
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title="Board pairing security">
      <p style={{ color: colors.muted, fontSize: 13, marginTop: 0 }}>
        By default you confirm pairing and “reset all pairings” here in Studio while the board is connected by USB. The
        board only accepts this confirmation over USB, for the USB connection it was requested on, never over a radio.
        Strict mode also requires holding the board face down.
      </p>
      {!connected ? (
        <Notice tone="muted">Connect the board (Studio does this automatically when it is plugged in) to change this setting.</Notice>
      ) : (
        <>
          <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap' }}>
            <span>
              Current:{' '}
              {mode ? <Pill tone={mode === 'host' ? 'info' : 'warn'}>{mode === 'host' ? 'Studio confirmation (default)' : 'Strict: face-down hold'}</Pill> : '…'}
            </span>
            <label style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <input
                type="checkbox"
                aria-label="Strict mode"
                data-testid="strict-mode-toggle"
                checked={mode === 'face_down'}
                disabled={busy || !mode}
                onChange={(event) => setPending(event.target.checked ? 'face_down' : 'host')}
              />
              Strict mode (also require holding the board face down)
            </label>
            <Button tone="ghost" disabled={busy} onClick={() => void refresh()}>Refresh</Button>
          </div>
          {mode === 'face_down' && (
            <p style={{ fontSize: 12, color: colors.muted }}>
              Can’t hold the board face down? <a href="#" onClick={(e) => { e.preventDefault(); onOpenFirmware(); }} style={{ color: colors.info }}>Firmware → Clear device settings</a> returns it to Studio confirmation from the bootloader.
            </p>
          )}
        </>
      )}
      {message && <Notice tone="ok">{message}</Notice>}
      {error && <Notice tone="fail">{error}</Notice>}
      <ConfirmDialog
        open={pending !== null}
        title={pending === 'face_down' ? 'Turn on strict mode?' : 'Turn off strict mode?'}
        confirmLabel={pending === 'face_down' ? 'Turn on' : 'Turn off'}
        onCancel={() => setPending(null)}
        onConfirm={() => {
          const target = pending;
          setPending(null);
          if (target) void apply(target);
        }}
      >
        {pending === 'face_down'
          ? 'New pairings and “reset all pairings” will also need the board held face down (about 2 seconds to pair, 5 seconds to reset). The setting is stored on the board.'
          : 'Pairing and reset will again be confirmed here in Studio over USB, without a gesture.'}
        {!paired && ' Studio will first pair with the board; confirming here approves that pairing.'}
      </ConfirmDialog>
    </Card>
  );
}
