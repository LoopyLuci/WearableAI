// Calibration: guided wizards and settings for the board's LSM6DSOX accelerometer and gyroscope.
// The board applies and stores the calibration (firmware 0.4.0, `cal_*` commands), so Studio and
// the Wearables app share it. Wizard math runs natively (calibration.rs); this panel collects
// telemetry, shows progress and sends the result. See docs/CALIBRATION.md.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import {
  beginPairing,
  challenge,
  deviceOp,
  finishPairing,
  onDeviceEvent,
  onTelemetry,
  send,
  storedPairings,
  type TelemetrySample,
} from '../deviceChannel';
import { Button, Card, ConfirmDialog, Notice, PanelHeader, Pill, ProgressBar, colors } from '../ui';

export interface Calibration {
  ab: [number, number, number];
  as: [number, number, number];
  gb: [number, number, number];
  mount: string;
  lpf_hz: number;
  rate_hz: number;
  roll0: number;
  pitch0: number;
  stride_m: number;
  height_cm: number;
  speed_scale: number;
}

interface BoardCalibration extends Calibration {
  rev: number;
  default: boolean;
  persisted: boolean;
}

type Face = '+x' | '-x' | '+y' | '-y' | '+z' | '-z';

interface LiveAnalysis {
  count: number;
  still: boolean;
  accelMean: [number, number, number];
  gyroMean: [number, number, number];
  accelStdG: number;
  gyroStdDps: number;
  rawAccelMean: [number, number, number];
  rawGyroMean: [number, number, number];
  faceUp: Face | null;
  rollDeg: number;
  pitchDeg: number;
  accelMagnitudeG: number;
  linearAccelG: number;
  linearAccelMs2: number;
  steps: number;
  durationS: number;
  cadenceSpm: number;
  strideM: number | null;
  strideSource: string | null;
  speedMps: number | null;
}

interface SixResult {
  accelBias: [number, number, number];
  accelScale: [number, number, number];
  maxErrorBeforeG: number;
  maxErrorAfterG: number;
}

interface Profile {
  name: string;
  savedUnix: number;
  source: string;
  notes: string;
  calibration: Calibration;
}

const FACES: Array<[Face, string]> = [
  ['+z', 'Flat, components facing up'],
  ['-z', 'Flat, components facing down'],
  ['+x', 'On its edge, USB end pointing up'],
  ['-x', 'On its edge, USB end pointing down'],
  ['+y', 'On its long side, left edge up (USB facing you)'],
  ['-y', 'On its long side, right edge up (USB facing you)'],
];
const FACE_LABEL: Record<Face, string> = {
  '+x': 'USB end (+X)',
  '-x': 'Far end (−X)',
  '+y': 'Left edge (+Y)',
  '-y': 'Right edge (−Y)',
  '+z': 'Top / components (+Z)',
  '-z': 'Bottom (−Z)',
};
const RATES = [5, 10, 20, 50];
const LIVE_WINDOW_S = 10;
const CAPTURE_S = 1.5;
const GYRO_S = 3;

type Wizard = 'gyro' | 'accel' | 'mount' | 'zero' | 'stride';

// Values that round to zero print as 0, never -0.
const fmt = (v: number | null | undefined, d = 3) => (v === null || v === undefined || !Number.isFinite(v) ? '—' : v.toFixed(d).replace(/^-(?=0(\.0*)?$)/, ''));
const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));
const toCalibration = (b: BoardCalibration | Calibration): Calibration => ({
  ab: b.ab, as: b.as, gb: b.gb, mount: b.mount, lpf_hz: b.lpf_hz, rate_hz: b.rate_hz,
  roll0: b.roll0, pitch0: b.pitch0, stride_m: b.stride_m, height_cm: b.height_cm, speed_scale: b.speed_scale,
});

function Triple({ label, v, unit, d = 3 }: { label: string; v?: number[]; unit: string; d?: number }) {
  return (
    <div style={{ display: 'grid', gridTemplateColumns: '150px repeat(3, 90px) 50px', gap: 6, fontVariantNumeric: 'tabular-nums', fontSize: 13 }}>
      <span style={{ color: colors.muted }}>{label}</span>
      {[0, 1, 2].map((i) => (
        <span key={i}>{['x', 'y', 'z'][i]} {fmt(v?.[i], d)}</span>
      ))}
      <span style={{ color: colors.muted }}>{unit}</span>
    </div>
  );
}

function Row({ label, children, testId }: { label: string; children: React.ReactNode; testId?: string }) {
  return (
    <div style={{ display: 'grid', gridTemplateColumns: '150px 1fr', gap: 6, fontSize: 13, alignItems: 'center' }} data-testid={testId}>
      <span style={{ color: colors.muted }}>{label}</span>
      <span style={{ fontVariantNumeric: 'tabular-nums' }}>{children}</span>
    </div>
  );
}

const inputStyle = { background: colors.inset, color: colors.text, border: `1px solid ${colors.border}`, borderRadius: 4, padding: '4px 6px', width: 90 } as const;

export function CalibrationPanel({ connected, active, onOpenFirmware }: { connected: boolean; active: boolean; onOpenFirmware: () => void }) {
  const [board, setBoard] = useState<BoardCalibration | null>(null);
  const [unsupported, setUnsupported] = useState(false);
  const [firmware, setFirmware] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const [live, setLive] = useState<LiveAnalysis | null>(null);
  const [rateHz, setRateHz] = useState(20);
  const [wizard, setWizard] = useState<Wizard>('gyro');
  const [confirmReset, setConfirmReset] = useState(false);
  const [draft, setDraft] = useState<Calibration | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [profileName, setProfileName] = useState('');
  const [pendingLoad, setPendingLoad] = useState<Profile | null>(null);

  const samples = useRef<TelemetrySample[]>([]);
  const seenRev = useRef<number | null>(null);
  const boardRef = useRef<BoardCalibration | null>(null);
  boardRef.current = board;

  // Wizard state
  const [gyroRun, setGyroRun] = useState<{ start: number; result?: [number, number, number]; error?: string } | null>(null);
  const [captures, setCaptures] = useState<Partial<Record<Face, [number, number, number]>>>({});
  const [capturing, setCapturing] = useState<{ face: Face; since: number } | null>(null);
  const [sixResult, setSixResult] = useState<SixResult | null>(null);
  const [upFace, setUpFace] = useState<Face | null>(null);
  const [forward, setForward] = useState<Face | ''>('');
  const [walk, setWalk] = useState<{ start: number; startIndex: number; steps?: number; durationS?: number } | null>(null);
  const [distance, setDistance] = useState('');
  const [treadmill, setTreadmill] = useState('');
  const [strideResult, setStrideResult] = useState<number | null>(null);
  const allSamples = useRef<TelemetrySample[]>([]);

  const refresh = useCallback(async () => {
    setError('');
    try {
      const info = await deviceOp('info');
      setFirmware(String(info.firmware ?? ''));
      const ops = Array.isArray(info.ops) ? (info.ops as string[]) : [];
      if (!ops.includes('cal_get')) {
        setUnsupported(true);
        setBoard(null);
        return;
      }
      setUnsupported(false);
      const result = (await deviceOp('cal_get')) as unknown as BoardCalibration;
      setBoard(result);
      setDraft(toCalibration(result));
      seenRev.current = result.rev;
      void invoke('calibration_remember', { device: String(info.device_pub ?? ''), calibration: toCalibration(result) }).catch(() => undefined);
    } catch (err) {
      setError(errorText(err));
    }
  }, []);

  const refreshProfiles = useCallback(async () => {
    try {
      setProfiles(await invoke<Profile[]>('calibration_profiles'));
    } catch (err) {
      setError(errorText(err));
    }
  }, []);

  useEffect(() => {
    if (connected && active) {
      void refresh();
      void refreshProfiles();
    }
  }, [connected, active, refresh, refreshProfiles]);

  // Telemetry feed: keep the last LIVE_WINDOW_S seconds, plus everything during a walk.
  useEffect(() => {
    if (!active) return;
    return onTelemetry((batch, caps) => {
      if (caps?.sample_rate_hz) setRateHz(caps.sample_rate_hz);
      if (caps?.cal_rev !== undefined && seenRev.current !== null && caps.cal_rev !== seenRev.current) {
        seenRev.current = caps.cal_rev;
        void refresh(); // another host (e.g. the Wearables app) changed the calibration
      }
      if (batch.length === 0) return;
      samples.current = [...samples.current, ...batch].slice(-Math.max(50, rateHz * LIVE_WINDOW_S));
      allSamples.current = [...allSamples.current, ...batch].slice(-rateHz * 600);
    });
  }, [active, rateHz, refresh]);

  const analyze = useCallback(
    async (list: TelemetrySample[]) => {
      const cal = boardRef.current;
      if (!cal || list.length === 0) return null;
      return invoke<LiveAnalysis>('calibration_analyze', {
        request: {
          samples: list.map((s) => [...s.accel_g, ...s.gyro_dps]),
          rateHz,
          calibration: toCalibration(cal),
        },
      });
    },
    [rateHz],
  );

  const recent = (seconds: number) => samples.current.slice(-Math.max(5, Math.round(rateHz * seconds)));

  // Live readout + wizard steps, 4 times a second.
  useEffect(() => {
    if (!active || !board) return;
    let stopped = false;
    const tick = async () => {
      try {
        const full = await analyze(samples.current);
        if (stopped || !full) return;
        const short = await analyze(recent(1));
        if (stopped || !short) return;
        setLive({ ...short, steps: full.steps, cadenceSpm: full.cadenceSpm, speedMps: full.speedMps, durationS: full.durationS, strideM: full.strideM, strideSource: full.strideSource });
        const now = Date.now();
        // Gyro bias: needs GYRO_S seconds of stillness.
        if (gyroRun && !gyroRun.result && !gyroRun.error && now - gyroRun.start >= GYRO_S * 1000) {
          const window = await analyze(recent(GYRO_S));
          if (window && window.still) setGyroRun({ ...gyroRun, result: window.rawGyroMean });
          else setGyroRun({ ...gyroRun, error: 'The board moved. Leave it untouched on a firm surface and try again.' });
        }
        // Six-position: auto-capture each face after CAPTURE_S seconds still.
        if (wizard === 'accel' && !sixResult) {
          if (short.still && short.faceUp && !captures[short.faceUp]) {
            if (!capturing || capturing.face !== short.faceUp) setCapturing({ face: short.faceUp, since: now });
            else if (now - capturing.since >= CAPTURE_S * 1000) {
              const window = await analyze(recent(CAPTURE_S));
              if (window && window.still && window.faceUp === capturing.face) {
                setCaptures((c) => ({ ...c, [capturing.face]: window.rawAccelMean }));
              }
              setCapturing(null);
            }
          } else if (capturing && (!short.still || short.faceUp !== capturing.face)) {
            setCapturing(null);
          }
        }
        if (wizard === 'mount' && short.still && short.faceUp) setUpFace(short.faceUp);
      } catch (err) {
        if (!stopped) setError(errorText(err));
      }
    };
    const timer = window.setInterval(() => void tick(), 250);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, board, analyze, gyroRun, wizard, captures, capturing, sixResult]);

  /** Pairs with the board when Studio has no key for its current identity (no gesture by default). */
  const ensurePaired = async (): Promise<string> => {
    const info = await deviceOp('info');
    const pub = String(info.device_pub ?? '');
    if ((await storedPairings()).some((p) => p.devicePub === pub)) return pub;
    setMessage('Pairing Studio with the board so it can change settings…');
    const started = await beginPairing();
    if (started.confirm === 'face_down') {
      setMessage('Strict mode is on: hold the board flat and face down for a moment to approve Studio.');
      await new Promise<void>((resolve, reject) => {
        const timer = window.setTimeout(() => { off(); reject(new Error('The face-down hold was not detected in time.')); }, 60000);
        const off = onDeviceEvent((e) => {
          if (e.event === 'pair_confirmed') { window.clearTimeout(timer); off(); resolve(); }
          if (e.event === 'pair_expired' || e.event === 'pair_cancelled') { window.clearTimeout(timer); off(); reject(new Error('Pairing was cancelled.')); }
        });
      });
    }
    await finishPairing(started.devicePub);
    return started.devicePub;
  };

  const sendCalibration = async (next: Calibration, persist: boolean, label: string) => {
    setBusy(true);
    setError('');
    setMessage('');
    try {
      let pub = await ensurePaired();
      let result: Record<string, unknown>;
      try {
        result = await send('calibration_send', { devicePub: pub, nonce: await challenge(), calibration: next, persist });
      } catch (err) {
        if (!String(err).includes('not_paired')) throw err;
        await invoke('device_forget_pairing', { devicePub: pub });
        pub = await ensurePaired();
        result = await send('calibration_send', { devicePub: pub, nonce: await challenge(), calibration: next, persist });
      }
      const updated = result as unknown as BoardCalibration;
      setBoard(updated);
      setDraft(toCalibration(updated));
      seenRev.current = updated.rev;
      samples.current = [];
      void invoke('calibration_remember', { device: pub, calibration: toCalibration(updated) }).catch(() => undefined);
      setMessage(
        `${label} ${updated.persisted ? 'saved on the board (kept after restarts).' : persist ? 'applied, but the board could not store it; it lasts until the board restarts.' : 'applied for this session only (not stored).'}`,
      );
      return true;
    } catch (err) {
      setError(errorText(err));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const resetBoard = async () => {
    setBusy(true);
    setError('');
    try {
      const pub = await ensurePaired();
      const updated = (await send('calibration_reset', { devicePub: pub, nonce: await challenge() })) as unknown as BoardCalibration;
      setBoard(updated);
      setDraft(toCalibration(updated));
      seenRev.current = updated.rev;
      samples.current = [];
      setCaptures({});
      setSixResult(null);
      setMessage('Calibration reset to factory defaults on the board.');
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const patch = (p: Partial<Calibration>) => (board ? { ...toCalibration(board), ...p } : null);

  const solveSix = async () => {
    setError('');
    try {
      const list = (Object.entries(captures) as Array<[Face, [number, number, number]]>).map(([face, accel]) => ({ face, accel }));
      setSixResult(await invoke<SixResult>('calibration_solve_six', { captures: list }));
    } catch (err) {
      setError(errorText(err));
    }
  };

  const mountPreview = useMemo(() => ({ up: upFace, forward }), [upFace, forward]);
  const [computedMount, setComputedMount] = useState('');
  useEffect(() => {
    if (!mountPreview.up || !mountPreview.forward) { setComputedMount(''); return; }
    invoke<string>('calibration_mount', { up: mountPreview.up, forward: mountPreview.forward })
      .then(setComputedMount)
      .catch((err) => { setComputedMount(''); setError(errorText(err)); });
  }, [mountPreview]);

  const finishWalk = async () => {
    if (!walk) return;
    const list = allSamples.current.slice(walk.startIndex);
    const result = await analyze(list);
    const durationS = (Date.now() - walk.start) / 1000;
    setWalk({ ...walk, steps: result?.steps ?? 0, durationS });
    try {
      const stride = await invoke<number>('calibration_stride', {
        steps: result?.steps ?? 0,
        distanceM: distance ? Number(distance) : null,
        durationS,
        speedMps: treadmill ? Number(treadmill) / 3.6 : null,
      });
      setStrideResult(stride);
    } catch (err) {
      setStrideResult(null);
      setError(errorText(err));
    }
  };

  const exportProfile = async (name: string) => {
    try {
      const path = await saveDialog({ defaultPath: `${name}.arpcal.json`, filters: [{ name: 'Calibration profile', extensions: ['json'] }] });
      if (!path) return;
      const written = await invoke<string>('calibration_profile_export', { name, path });
      setMessage(`Exported “${name}” to ${written}.`);
    } catch (err) {
      setError(errorText(err));
    }
  };

  const importProfile = async () => {
    try {
      const path = await openDialog({ multiple: false, filters: [{ name: 'Calibration profile', extensions: ['json'] }] });
      if (!path || Array.isArray(path)) return;
      const profile = await invoke<Profile>('calibration_profile_import', { path });
      await refreshProfiles();
      setMessage(`Imported “${profile.name}”. Use Load to put it on the board.`);
    } catch (err) {
      setError(errorText(err));
    }
  };

  const capturedCount = Object.keys(captures).length;
  const walkLive = walk && walk.steps === undefined;

  return (
    <div style={{ display: 'grid', gap: 12 }} data-testid="calibration-panel">
      <PanelHeader
        title="Calibration"
        subtitle={
          <>
            The board’s motion sensor is an <strong>LSM6DSOX</strong>: a 3-axis accelerometer (±4 g) and 3-axis gyroscope (±2000 °/s). It has
            <strong> no barometer and no magnetometer</strong>, so altitude/elevation and compass heading can’t be measured. Speed is
            <strong> estimated</strong> from steps × stride. Sensor calibration is applied and stored <strong>on the board</strong>, so the Wearables
            app sees the same corrected data; Studio keeps a copy and named profiles.
          </>
        }
        actions={<Button disabled={!connected || busy} onClick={() => { setMessage(''); void refresh(); }} data-testid="cal-refresh">Read from board</Button>}
      />

      {!connected && <Notice tone="muted">Connect the board (Studio connects automatically when it’s plugged in).</Notice>}
      {connected && unsupported && (
        <Notice tone="warn">
          This board runs firmware {firmware || '(unknown)'}, which has no calibration commands. Install firmware 0.4.0 or newer from the{' '}
          <a href="#" onClick={(e) => { e.preventDefault(); onOpenFirmware(); }} style={{ color: colors.info }}>Firmware tab</a> (one click; Studio backs up first).
        </Notice>
      )}
      {message && <Notice tone="ok">{message}</Notice>}
      {error && <Notice tone="fail">{error}</Notice>}

      {board && (
        <>
          <Card title="On the board" actions={<Button tone="danger" disabled={busy} onClick={() => setConfirmReset(true)} data-testid="cal-reset">Reset to defaults</Button>}>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginBottom: 8 }}>
              <Pill tone={board.default ? 'muted' : 'ok'}>{board.default ? 'Not calibrated (defaults)' : 'Calibrated'}</Pill>
              <Pill tone={board.persisted ? 'info' : 'warn'}>{board.persisted ? 'Stored in board flash' : 'Not stored'}</Pill>
              <Pill tone="muted">Revision {board.rev}</Pill>
              <Pill tone="muted">Firmware {firmware}</Pill>
            </div>
            <Triple label="Accel offset" v={board.ab} unit="g" d={4} />
            <Triple label="Accel scale" v={board.as} unit="×" d={4} />
            <Triple label="Gyro bias" v={board.gb} unit="°/s" d={3} />
            <Row label="Mounting">{board.mount} (body x forward, y left, z up)</Row>
            <Row label="Angle zero">roll {fmt(board.roll0, 1)}°, pitch {fmt(board.pitch0, 1)}°</Row>
            <Row label="Sample rate / filter">{board.rate_hz} Hz, low-pass {board.lpf_hz > 0 ? `${fmt(board.lpf_hz, 1)} Hz` : 'off'}</Row>
            <Row label="Stride / height">{board.stride_m > 0 ? `${fmt(board.stride_m, 2)} m (walked)` : 'not walked'} · {board.height_cm > 0 ? `${board.height_cm} cm` : 'height not set'} · speed ×{fmt(board.speed_scale, 2)}</Row>
          </Card>

          <Card title="Live (calibrated telemetry)">
            {!live ? (
              <Notice tone="muted">Waiting for telemetry…</Notice>
            ) : (
              <div style={{ display: 'grid', gap: 4 }} data-testid="cal-live">
                <div style={{ display: 'flex', gap: 8, marginBottom: 4 }}>
                  <Pill tone={live.still ? 'ok' : 'warn'}>{live.still ? 'Still' : 'Moving'}</Pill>
                  {live.faceUp && <Pill tone="info">Up: {FACE_LABEL[live.faceUp]}</Pill>}
                  <Pill tone="muted">{rateHz} Hz</Pill>
                </div>
                <Triple label="Acceleration" v={live.accelMean} unit="g" />
                <Triple label="Rotation rate" v={live.gyroMean} unit="°/s" d={2} />
                <Row label="|a| / motion accel" testId="cal-live-accel">{fmt(live.accelMagnitudeG)} g · {fmt(live.linearAccelG)} g ({fmt(live.linearAccelMs2, 2)} m/s², gravity removed)</Row>
                <Row label="Angle (vs zero)" testId="cal-live-angle">roll {fmt(live.rollDeg, 1)}° · pitch {fmt(live.pitchDeg, 1)}° <span style={{ color: colors.muted }}>(heading needs a magnetometer: not available)</span></Row>
                <Row label={`Steps (last ${LIVE_WINDOW_S} s)`}>{live.steps} · {fmt(live.cadenceSpm, 0)} steps/min</Row>
                <Row label="Speed (estimated)" testId="cal-live-speed">
                  {live.speedMps === null ? 'Set your height or walk the stride calibration' : `${fmt(live.speedMps, 2)} m/s (${fmt((live.speedMps ?? 0) * 3.6, 1)} km/h), stride ${fmt(live.strideM, 2)} m ${live.strideSource}`}
                </Row>
                <Row label="Elevation">Not measurable: no barometer on this board</Row>
              </div>
            )}
          </Card>

          <Card title="Wizards">
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginBottom: 10 }}>
              {([
                ['gyro', '1. Gyro bias'],
                ['accel', '2. Accelerometer (6 positions)'],
                ['mount', '3. Mounting'],
                ['zero', '4. Angle zero'],
                ['stride', '5. Stride & speed'],
              ] as Array<[Wizard, string]>).map(([id, label]) => (
                <Button key={id} tone={wizard === id ? 'primary' : 'default'} onClick={() => setWizard(id)} data-testid={`cal-wizard-${id}`}>{label}</Button>
              ))}
            </div>

            {wizard === 'gyro' && (
              <div data-testid="cal-gyro">
                <p style={{ fontSize: 13, marginTop: 0 }}>Put the board on a firm surface and don’t touch it. Studio measures the gyroscope for {GYRO_S} seconds; any rotation it reports while still is bias.</p>
                {!gyroRun && <Button tone="primary" disabled={busy} onClick={() => setGyroRun({ start: Date.now() })} data-testid="cal-gyro-start">Start ({GYRO_S} s)</Button>}
                {gyroRun && !gyroRun.result && !gyroRun.error && (
                  <>
                    <ProgressBar percent={Math.min(100, ((Date.now() - gyroRun.start) / (GYRO_S * 1000)) * 100)} />
                    <p style={{ fontSize: 13 }}>Measuring… {live?.still ? 'board is still' : 'keep the board still'}</p>
                  </>
                )}
                {gyroRun?.error && (<><Notice tone="warn">{gyroRun.error}</Notice><Button onClick={() => setGyroRun({ start: Date.now() })}>Try again</Button></>)}
                {gyroRun?.result && (
                  <>
                    <Triple label="Measured bias" v={gyroRun.result} unit="°/s" />
                    <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
                      <Button tone="primary" disabled={busy} data-testid="cal-gyro-apply" onClick={() => { const n = patch({ gb: gyroRun.result! }); if (n) void sendCalibration(n, true, 'Gyro bias').then((ok) => ok && setGyroRun(null)); }}>Save to board</Button>
                      <Button onClick={() => setGyroRun(null)}>Discard</Button>
                    </div>
                  </>
                )}
              </div>
            )}

            {wizard === 'accel' && (
              <div data-testid="cal-accel">
                <p style={{ fontSize: 13, marginTop: 0 }}>
                  Rest the board still in each of the six positions below, in any order. Studio recognises the position and captures it after {CAPTURE_S} s of
                  stillness: no clicks needed. Use a box or a book edge to keep it steady.
                </p>
                <ProgressBar percent={(capturedCount / 6) * 100} />
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(240px, 1fr))', gap: 6, marginTop: 8 }}>
                  {FACES.map(([face, hint]) => {
                    const done = Boolean(captures[face]);
                    const now = capturing?.face === face;
                    return (
                      <div key={face} data-testid={`cal-face-${face}`} style={{ border: `1px solid ${done ? colors.ok : now ? colors.info : colors.border}`, borderRadius: 6, padding: 8, fontSize: 13 }}>
                        <div style={{ display: 'flex', justifyContent: 'space-between' }}>
                          <strong>{FACE_LABEL[face]} up</strong>
                          <Pill tone={done ? 'ok' : now ? 'info' : 'muted'}>{done ? 'Captured' : now ? 'Hold…' : 'Waiting'}</Pill>
                        </div>
                        <div style={{ color: colors.muted }}>{hint}</div>
                      </div>
                    );
                  })}
                </div>
                <div style={{ display: 'flex', gap: 8, marginTop: 10 }}>
                  <Button tone="primary" disabled={capturedCount < 6 || busy} onClick={() => void solveSix()} data-testid="cal-accel-solve">Calculate</Button>
                  <Button onClick={() => { setCaptures({}); setSixResult(null); }}>Start over</Button>
                </div>
                {sixResult && (
                  <div style={{ marginTop: 8 }}>
                    <Triple label="Offset" v={sixResult.accelBias} unit="g" d={4} />
                    <Triple label="Scale" v={sixResult.accelScale} unit="×" d={4} />
                    <Row label="Gravity error">{fmt(sixResult.maxErrorBeforeG * 1000, 1)} mg before → {fmt(sixResult.maxErrorAfterG * 1000, 1)} mg after</Row>
                    <Button tone="primary" disabled={busy} data-testid="cal-accel-apply" onClick={() => { const n = patch({ ab: sixResult.accelBias, as: sixResult.accelScale }); if (n) void sendCalibration(n, true, 'Accelerometer calibration').then((ok) => { if (ok) { setCaptures({}); setSixResult(null); } }); }}>Save to board</Button>
                  </div>
                )}
              </div>
            )}

            {wizard === 'mount' && (
              <div data-testid="cal-mount">
                <p style={{ fontSize: 13, marginTop: 0 }}>Tell Studio how the board sits in the wearable, so “forward” and “up” mean the wearer’s directions. Hold the wearable still the way it’s normally worn, standing upright.</p>
                <Row label="Board face pointing up">{upFace ? FACE_LABEL[upFace] : 'hold still…'}</Row>
                <Row label="Board face pointing forward">
                  <select value={forward} onChange={(e) => setForward(e.target.value as Face)} style={{ ...inputStyle, width: 220 }} data-testid="cal-mount-forward">
                    <option value="">Choose…</option>
                    {(Object.keys(FACE_LABEL) as Face[]).filter((f) => !upFace || f[1] !== upFace[1]).map((f) => <option key={f} value={f}>{FACE_LABEL[f]}</option>)}
                  </select>
                </Row>
                <Row label="Result">{computedMount || '—'} <span style={{ color: colors.muted }}>(current {board.mount})</span></Row>
                <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
                  <Button tone="primary" disabled={!computedMount || busy} data-testid="cal-mount-apply" onClick={() => { const n = patch({ mount: computedMount, roll0: 0, pitch0: 0 }); if (n) void sendCalibration(n, true, `Mounting ${computedMount}`); }}>Save to board</Button>
                  <Button disabled={busy || board.mount === '+x+y+z'} onClick={() => { const n = patch({ mount: '+x+y+z', roll0: 0, pitch0: 0 }); if (n) void sendCalibration(n, true, 'Mounting reset'); }}>Use board axes</Button>
                </div>
                <p style={{ fontSize: 12, color: colors.muted }}>Changing the mounting clears the angle zero; set it again in step 4.</p>
              </div>
            )}

            {wizard === 'zero' && (
              <div data-testid="cal-zero">
                <p style={{ fontSize: 13, marginTop: 0 }}>Hold the wearable still in the position that should read 0° (for example, arm relaxed at your side) and click Set zero. Roll and pitch then read relative to it. Heading (yaw) can’t be zeroed: there is no magnetometer.</p>
                <Row label="Now (vs current zero)">roll {fmt(live?.rollDeg, 1)}° · pitch {fmt(live?.pitchDeg, 1)}° {live?.still ? '' : '(keep still)'}</Row>
                <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
                  <Button tone="primary" disabled={busy || !live?.still} data-testid="cal-zero-apply" onClick={() => {
                    if (!live) return;
                    const roll = Math.max(-180, Math.min(180, board.roll0 + live.rollDeg));
                    const pitch = Math.max(-90, Math.min(90, board.pitch0 + live.pitchDeg));
                    const n = patch({ roll0: Math.round(roll * 100) / 100, pitch0: Math.round(pitch * 100) / 100 });
                    if (n) void sendCalibration(n, true, 'Angle zero');
                  }}>Set zero here</Button>
                  <Button disabled={busy} onClick={() => { const n = patch({ roll0: 0, pitch0: 0 }); if (n) void sendCalibration(n, true, 'Angle zero cleared:'); }}>Clear zero</Button>
                </div>
              </div>
            )}

            {wizard === 'stride' && (
              <div data-testid="cal-stride">
                <p style={{ fontSize: 13, marginTop: 0 }}>
                  Speed is estimated as steps × stride. Without a walk, stride is estimated from your height (about 0.414 × height). For a better value, walk a
                  measured distance (or a treadmill at a known speed) at your normal pace.
                </p>
                <Row label="Your height">
                  <input type="number" min={50} max={250} style={inputStyle} value={draft?.height_cm || ''} placeholder="cm" data-testid="cal-height"
                    onChange={(e) => draft && setDraft({ ...draft, height_cm: Number(e.target.value) || 0 })} /> cm{' '}
                  <Button disabled={busy || !draft} onClick={() => draft && void sendCalibration({ ...toCalibration(board), height_cm: draft.height_cm }, true, 'Height')} data-testid="cal-height-apply">Save</Button>
                </Row>
                <Row label="Known distance"><input type="number" min={1} style={inputStyle} value={distance} onChange={(e) => setDistance(e.target.value)} placeholder="metres" data-testid="cal-distance" /> m, or</Row>
                <Row label="Treadmill speed"><input type="number" min={0.5} step={0.1} style={inputStyle} value={treadmill} onChange={(e) => setTreadmill(e.target.value)} placeholder="km/h" /> km/h</Row>
                <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
                  {!walkLive ? (
                    <Button tone="primary" disabled={!distance && !treadmill} data-testid="cal-walk-start" onClick={() => { setStrideResult(null); setWalk({ start: Date.now(), startIndex: allSamples.current.length }); }}>Start walk</Button>
                  ) : (
                    <Button tone="primary" data-testid="cal-walk-stop" onClick={() => void finishWalk()}>Stop: I’ve arrived</Button>
                  )}
                </div>
                {walkLive && <p style={{ fontSize: 13 }}>Walking… {((Date.now() - walk!.start) / 1000).toFixed(0)} s. Carry or wear the board normally; click Stop at the end.</p>}
                {walk?.steps !== undefined && <Row label="Walk">{walk.steps} steps in {fmt(walk.durationS, 1)} s</Row>}
                {strideResult !== null && (
                  <div style={{ marginTop: 6 }}>
                    <Row label="Stride">{fmt(strideResult, 3)} m per step</Row>
                    <Button tone="primary" disabled={busy} data-testid="cal-stride-apply" onClick={() => { const n = patch({ stride_m: Math.round(strideResult * 1000) / 1000 }); if (n) void sendCalibration(n, true, 'Stride'); }}>Save to board</Button>
                  </div>
                )}
                <Row label="Speed correction">
                  <input type="number" min={0.5} max={2} step={0.01} style={inputStyle} value={draft?.speed_scale ?? 1} onChange={(e) => draft && setDraft({ ...draft, speed_scale: Number(e.target.value) || 1 })} /> ×{' '}
                  <Button disabled={busy || !draft} onClick={() => draft && void sendCalibration({ ...toCalibration(board), speed_scale: draft.speed_scale }, true, 'Speed correction')}>Save</Button>
                </Row>
              </div>
            )}
          </Card>

          <Card title="Sample rate and filter">
            {draft && (
              <div style={{ display: 'grid', gap: 6 }}>
                <Row label="Sample rate">
                  <select value={draft.rate_hz} onChange={(e) => setDraft({ ...draft, rate_hz: Number(e.target.value) })} style={inputStyle} data-testid="cal-rate">
                    {RATES.map((r) => <option key={r} value={r}>{r} Hz</option>)}
                  </select>{' '}
                  <span style={{ color: colors.muted }}>stored on the board and used after every restart</span>
                </Row>
                <Row label="Low-pass filter">
                  <input type="number" min={0} max={25} step={0.5} style={inputStyle} value={draft.lpf_hz} onChange={(e) => setDraft({ ...draft, lpf_hz: Number(e.target.value) || 0 })} data-testid="cal-lpf" /> Hz{' '}
                  <span style={{ color: colors.muted }}>0 = off. Lower = smoother but slower to react. Applied on the board.</span>
                </Row>
                <details>
                  <summary style={{ cursor: 'pointer', fontSize: 13, color: colors.muted }}>Edit all values by hand</summary>
                  <div style={{ display: 'grid', gap: 4, marginTop: 6 }}>
                    {(['ab', 'as', 'gb'] as const).map((k) => (
                      <Row key={k} label={{ ab: 'Accel offset (g)', as: 'Accel scale', gb: 'Gyro bias (°/s)' }[k]}>
                        {[0, 1, 2].map((i) => (
                          <input key={i} type="number" step={0.0001} style={{ ...inputStyle, marginRight: 4 }} value={draft[k][i]}
                            onChange={(e) => { const v = [...draft[k]] as [number, number, number]; v[i] = Number(e.target.value); setDraft({ ...draft, [k]: v }); }} />
                        ))}
                      </Row>
                    ))}
                    <Row label="Mounting"><input style={inputStyle} value={draft.mount} onChange={(e) => setDraft({ ...draft, mount: e.target.value })} /></Row>
                    <Row label="Angle zero (°)">
                      <input type="number" style={{ ...inputStyle, marginRight: 4 }} value={draft.roll0} onChange={(e) => setDraft({ ...draft, roll0: Number(e.target.value) })} />
                      <input type="number" style={inputStyle} value={draft.pitch0} onChange={(e) => setDraft({ ...draft, pitch0: Number(e.target.value) })} />
                    </Row>
                    <Row label="Stride (m)"><input type="number" step={0.01} style={inputStyle} value={draft.stride_m} onChange={(e) => setDraft({ ...draft, stride_m: Number(e.target.value) })} /></Row>
                  </div>
                </details>
                <div style={{ display: 'flex', gap: 8 }}>
                  <Button tone="primary" disabled={busy} onClick={() => void sendCalibration(draft, true, 'Settings')} data-testid="cal-settings-save">Save to board</Button>
                  <Button disabled={busy} onClick={() => void sendCalibration(draft, false, 'Settings')} title="Applies now; the board reverts at its next restart">Try without storing</Button>
                  <Button tone="ghost" onClick={() => setDraft(toCalibration(board))}>Undo edits</Button>
                </div>
              </div>
            )}
          </Card>

          <Card title="Profiles" actions={<Button onClick={() => void importProfile()} data-testid="cal-import">Import…</Button>}>
            <p style={{ fontSize: 13, marginTop: 0, color: colors.muted }}>Profiles are saved in Studio’s data folder. Export makes a file you can import into Studio on another PC or into the Wearables app.</p>
            <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
              <input style={{ ...inputStyle, width: 220 }} placeholder="Profile name (e.g. Left wrist)" value={profileName} onChange={(e) => setProfileName(e.target.value)} data-testid="cal-profile-name" />
              <Button disabled={!profileName.trim()} data-testid="cal-profile-save" onClick={async () => {
                try {
                  await invoke('calibration_profile_save', { name: profileName, calibration: toCalibration(board), notes: `Board revision ${board.rev}` });
                  setMessage(`Saved the board’s calibration as “${profileName.trim()}”.`);
                  setProfileName('');
                  await refreshProfiles();
                } catch (err) {
                  setError(errorText(err));
                }
              }}>Save current as profile</Button>
            </div>
            <div style={{ display: 'grid', gap: 4, marginTop: 8 }} data-testid="cal-profiles">
              {profiles.length === 0 && <span style={{ fontSize: 13, color: colors.muted }}>No profiles yet.</span>}
              {profiles.map((p) => (
                <div key={p.name} style={{ display: 'flex', gap: 8, alignItems: 'center', fontSize: 13 }}>
                  <strong style={{ minWidth: 160 }}>{p.name}</strong>
                  <span style={{ color: colors.muted, minWidth: 160 }}>{p.savedUnix ? new Date(p.savedUnix * 1000).toLocaleString() : ''} · {p.source}</span>
                  <Button disabled={busy} onClick={() => setPendingLoad(p)}>Load to board</Button>
                  <Button onClick={() => void exportProfile(p.name)}>Export…</Button>
                  <Button tone="ghost" onClick={async () => { try { await invoke('calibration_profile_delete', { name: p.name }); await refreshProfiles(); } catch (err) { setError(errorText(err)); } }}>Delete</Button>
                </div>
              ))}
            </div>
          </Card>
        </>
      )}

      <ConfirmDialog open={confirmReset} title="Reset calibration?" confirmLabel="Reset" tone="danger" onCancel={() => setConfirmReset(false)} onConfirm={() => { setConfirmReset(false); void resetBoard(); }}>
        The board goes back to uncalibrated values (no offsets, identity mounting, 20 Hz, filter off, no stride or height). Save a profile first if you may want it back.
      </ConfirmDialog>
      <ConfirmDialog open={pendingLoad !== null} title={`Load “${pendingLoad?.name ?? ''}”?`} confirmLabel="Load to board" onCancel={() => setPendingLoad(null)} onConfirm={() => { const p = pendingLoad; setPendingLoad(null); if (p) void sendCalibration(p.calibration, true, `Profile “${p.name}”`); }}>
        This replaces the board’s current calibration with the profile’s values and stores it on the board.
      </ConfirmDialog>
    </div>
  );
}
