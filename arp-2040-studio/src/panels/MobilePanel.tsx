// Mobile: phones, tablets and e-readers (Kindle is one device kind). Readiness for the USB-host (OTG) test, building and installing the Wearables app
// (wearables-android, com.luci.wearables), wireless ADB and the post-test report, all over ADB.
// Only the cable moves are left to you. MobileAgents is not the wearable host (ADR 0003).
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { JobView, useJob } from '../jobs';
import { Button, Card, ConfirmDialog, Notice, PanelHeader, Pill, colors, formatBytes, formatTime } from '../ui';

interface DeviceReport {
  serial: string;
  model: string;
  api: string;
  androidRelease: string;
  usbHost: boolean;
  wearables: string;
  wearablesVersion: string | null;
  portModes: string;
  wifiIp: string | null;
  ready: boolean;
}

interface MobileStatus {
  adb: string;
  devices: { serial: string; state: string; model: string | null; wireless: boolean }[];
  reports: DeviceReport[];
}

interface Apk {
  path: string;
  size: number;
  modifiedMs: number;
  label: string;
}

export function MobilePanel({ active, wearablesPath }: { active: boolean; wearablesPath: string }) {
  const [status, setStatus] = useState<MobileStatus | null>(null);
  const [apks, setApks] = useState<Apk[]>([]);
  const [apksLoaded, setApksLoaded] = useState(false);
  const [apk, setApk] = useState('');
  const [serial, setSerial] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [confirmInstall, setConfirmInstall] = useState(false);
  const [confirmWireless, setConfirmWireless] = useState(false);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const next = await invoke<MobileStatus>('kindle_status');
      setStatus(next);
      setSerial((current) => (next.reports.some((r) => r.serial === current) ? current : next.reports[0]?.serial ?? ''));
      const found = await invoke<Apk[]>('kindle_find_apks', { projectPath: wearablesPath.trim() || null });
      setApks(found);
      setApksLoaded(true);
      setApk((current) => (found.some((a) => a.path === current) ? current : found[0]?.path ?? ''));
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [wearablesPath]);

  const job = useJob(() => void refresh());

  useEffect(() => {
    if (active) void refresh();
  }, [active, refresh]);

  const report = status?.reports.find((r) => r.serial === serial) ?? null;
  const chosenApk = apks.find((a) => a.path === apk);

  return (
    <div>
      <PanelHeader
        title="Mobile"
        subtitle="Checks a phone, tablet or e-reader (for example a Kindle Fire) for the USB-host (OTG) test with the board, builds and installs the Wearables app, switches ADB to Wi-Fi so the device’s USB port is free for the OTG adapter, and collects the test report."
        actions={<Button disabled={loading} onClick={() => void refresh()}>{loading ? 'Checking…' : 'Check again'}</Button>}
      />
      {error && <Notice tone="fail">{error}</Notice>}
      <Card title="Device">
        {!status ? (
          <span style={{ color: colors.muted }}>Checking…</span>
        ) : status.reports.length === 0 ? (
          <Notice tone="muted">
            No Android device is connected over ADB. Connect the phone, tablet or e-reader to this PC by USB with USB debugging enabled
            (Settings → Device Options → Developer Options).
          </Notice>
        ) : (
          <>
            {status.reports.length > 1 && (
              <select aria-label="Android device" value={serial} onChange={(e) => setSerial(e.target.value)} style={{ marginBottom: 8 }}>
                {status.reports.map((r) => (
                  <option key={r.serial} value={r.serial}>{r.model} ({r.serial})</option>
                ))}
              </select>
            )}
            {report && (
              <div style={{ display: 'grid', gridTemplateColumns: 'max-content 1fr', gap: '4px 16px', fontSize: 14 }} data-testid="mobile-report">
                <span style={{ color: colors.muted }}>Device</span>
                <span>{report.model} · Android {report.androidRelease} (API {report.api}) · {report.serial}</span>
                <span style={{ color: colors.muted }}>USB host (OTG)</span>
                <span><Pill tone={report.usbHost ? 'ok' : 'fail'}>{report.usbHost ? 'supported' : 'not reported'}</Pill></span>
                <span style={{ color: colors.muted }}>Wearables app</span>
                <span>
                  <Pill tone={report.wearables === 'installed' ? 'ok' : 'warn'}>{report.wearables}</Pill> {report.wearablesVersion ?? ''}
                </span>
                <span style={{ color: colors.muted }}>Wi-Fi</span>
                <span>{report.wifiIp ?? 'not connected'}</span>
                <span style={{ color: colors.muted }}>Port modes</span>
                <span style={{ fontSize: 12 }}>{report.portModes || '—'}</span>
                <span style={{ color: colors.muted }}>Ready for the OTG test</span>
                <span><Pill tone={report.ready ? 'ok' : 'warn'}>{report.ready ? 'yes' : 'not yet'}</Pill></span>
              </div>
            )}
          </>
        )}
      </Card>
      <JobView job={job.job} startError={job.startError} onClose={job.clear} />
      <Card title="Wearables app">
        <div style={{ marginBottom: 8 }}>
          <Button disabled={job.running} onClick={() => void job.start('kindle_build_wearables', { projectPath: wearablesPath.trim() || null })}>
            {apks.length === 0 ? 'Build the Wearables app' : 'Rebuild'}
          </Button>{' '}
          <span style={{ color: colors.muted, fontSize: 12 }}>Runs the project’s Gradle build (assembleDebug) in wearables-android.</span>
        </div>
        {!apksLoaded ? (
          <span style={{ color: colors.muted }}>Looking for a local Wearables build…</span>
        ) : apks.length === 0 ? (
          <Notice tone="muted">No Wearables debug APK was found yet. Build it with the button above.</Notice>
        ) : (
          <>
            <select aria-label="APK" value={apk} onChange={(e) => setApk(e.target.value)} style={{ width: '100%', marginBottom: 8 }}>
              {apks.map((a) => (
                <option key={a.path} value={a.path}>
                  {a.label} — {formatBytes(a.size)}, {formatTime(a.modifiedMs)}
                </option>
              ))}
            </select>
            <Button tone="primary" disabled={job.running || !report || !apk} onClick={() => setConfirmInstall(true)}>
              {report?.wearables === 'installed' ? 'Update and open Wearables…' : 'Install and open Wearables…'}
            </Button>
          </>
        )}
      </Card>
      <Card title="OTG test">
        <ol style={{ fontSize: 14, lineHeight: 1.7, marginTop: 0 }}>
          <li>
            Optional, to watch the device from Studio while the OTG adapter holds its only USB port: <Button disabled={job.running || !report?.wifiIp} onClick={() => setConfirmWireless(true)}>Switch ADB to Wi-Fi…</Button>{' '}
            {!report?.wifiIp && <span style={{ color: colors.muted, fontSize: 12 }}>(the device needs to be on Wi-Fi)</span>}
          </li>
          <li><strong>You:</strong> unplug the device from the PC (ADB over USB drops here), plug the OTG adapter into the device and the board into the adapter.</li>
          <li><strong>You:</strong> when the device asks, allow Wearables to use the board (tick “Always”). Wearables opens and starts streaming by itself.</li>
          <li>
            After moving the board and the device back to the PC, collect the result: <Button disabled={job.running || !report} onClick={() => void job.start('kindle_collect_report', { serial })}>Collect report</Button>
          </li>
        </ol>
        <div style={{ color: colors.muted, fontSize: 12 }}>The cable moves and the Android permission prompt are the only steps Studio cannot do for you.</div>
      </Card>
      <ConfirmDialog open={confirmInstall} title="Install Wearables on this device?" confirmLabel="Install" onCancel={() => setConfirmInstall(false)} onConfirm={() => {
        setConfirmInstall(false);
        void job.start('kindle_install', { serial, apkPath: apk });
      }}>
        Installs {chosenApk?.label} ({chosenApk ? formatBytes(chosenApk.size) : ''}) on {report?.model} over ADB, replacing any installed build and keeping its data, then opens it.
      </ConfirmDialog>
      <ConfirmDialog open={confirmWireless} title="Switch ADB to Wi-Fi?" confirmLabel="Switch" onCancel={() => setConfirmWireless(false)} onConfirm={() => {
        setConfirmWireless(false);
        void job.start('kindle_wireless_adb', { serial });
      }}>
        The device starts accepting ADB on port 5555 of its Wi-Fi address ({report?.wifiIp}) until it restarts, so Studio can still reach it while its USB port holds the OTG adapter.
      </ConfirmDialog>
    </div>
  );
}
