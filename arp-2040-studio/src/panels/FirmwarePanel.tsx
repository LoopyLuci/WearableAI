// Firmware: detect the board, back it up, flash or restore with verification and automatic
// rollback, and manage the tools this needs. Everything runs as a background job.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { JobView, useJob } from '../jobs';
import { Button, Card, ConfirmDialog, Notice, PanelHeader, Pill, colors, formatBytes, formatTime } from '../ui';

interface ToolInfo {
  name: string;
  path: string | null;
  source: string | null;
  installable: boolean;
  detail: string;
}

interface FirmwareImage {
  id: string;
  kind: 'bundled' | 'build' | 'backup' | 'imported';
  label: string;
  path: string;
  version: string | null;
  sha256: string;
  size: number;
  createdAtMs: number;
  note: string | null;
  backupKind: string | null;
  sourcePort: string | null;
}

interface Overview {
  images: FirmwareImage[];
  bundled: { version: string; sha256: string; size: number; sourceCommit: string; board: string };
  picotool: ToolInfo;
  pio: ToolInfo;
  runtimePort: string | null;
  bootloader: boolean;
  project: string | null;
  backupsDir: string;
  busyJob: number | null;
}

interface BoardInfo {
  port?: string;
  firmware?: string | null;
  commandChannel?: boolean;
  confirm_mode?: string;
  paired_hosts?: number;
  radios?: string;
  device?: string;
}

interface Prepared {
  token: string;
  image: FirmwareImage;
  summary: string;
}

const kindTone = { bundled: 'info', build: 'ok', backup: 'muted', imported: 'warn' } as const;

export function FirmwarePanel({ projectPath, active }: { projectPath: string; active: boolean }) {
  const [overview, setOverview] = useState<Overview | null>(null);
  const [board, setBoard] = useState<BoardInfo | null>(null);
  const [boardError, setBoardError] = useState('');
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const [prepared, setPrepared] = useState<Prepared | null>(null);
  const [clearSettings, setClearSettings] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);

  const refresh = useCallback(async (probe = true) => {
    setLoading(true);
    setError('');
    try {
      const next = await invoke<Overview>('firmware_overview', { projectPath: projectPath.trim() || null });
      setOverview(next);
      if (probe && next.runtimePort && next.busyJob == null) {
        setBoardError('');
        try {
          setBoard(await invoke<BoardInfo>('firmware_board_probe'));
        } catch (err) {
          setBoard(null);
          setBoardError(String(err));
        }
      } else if (!next.runtimePort) {
        setBoard(null);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [projectPath]);

  const job = useJob(() => {
    void refresh(true);
  });

  useEffect(() => {
    if (active) void refresh(true);
  }, [active, refresh]);

  const prepare = async (image: FirmwareImage) => {
    setError('');
    try {
      setPrepared(
        await invoke<Prepared>('firmware_prepare_flash', {
          imageId: image.id,
          projectPath: projectPath.trim() || null,
          options: { clearSettings, computefabricUrl: localStorage.getItem('arp2040-computefabric-url') || null },
        }),
      );
    } catch (err) {
      setError(String(err));
    }
  };

  const confirmFlash = async () => {
    if (!prepared) return;
    const token = prepared.token;
    setPrepared(null);
    await job.start('firmware_start_flash', { token });
  };

  const discard = () => {
    if (prepared) void invoke('firmware_discard_flash', { token: prepared.token });
    setPrepared(null);
  };

  const importImage = async () => {
    setError('');
    try {
      const picked = await openDialog({ multiple: false, directory: false, filters: [{ name: 'Firmware image', extensions: ['bin'] }] });
      if (typeof picked !== 'string') return;
      await invoke('firmware_import', { path: picked });
      await refresh(false);
    } catch (err) {
      setError(String(err));
    }
  };

  const busy = job.running || (overview?.busyJob != null && !job.job);
  const bundled = overview?.bundled.version;
  const boardVersion = board?.firmware ?? null;
  const upToDate = !!boardVersion && boardVersion === bundled;
  const programs = overview?.images.filter((i) => i.kind !== 'backup') ?? [];
  const backups = overview?.images.filter((i) => i.kind === 'backup') ?? [];

  return (
    <div>
      <PanelHeader
        title="Firmware"
        subtitle="Back up, update and restore the Nano RP2040 Connect. Studio takes over the USB port while it works, always saves a backup before writing, verifies every write, and restores the backup automatically if the board does not come back."
        actions={<Button disabled={loading || busy} onClick={() => void refresh(true)}>{loading ? 'Checking…' : 'Detect board'}</Button>}
      />
      {error && <Notice tone="fail">{error}</Notice>}

      <Card title="Board">
        {!overview ? (
          <span style={{ color: colors.muted }}>Checking…</span>
        ) : overview.runtimePort ? (
          <div style={{ display: 'grid', gridTemplateColumns: 'max-content 1fr', gap: '4px 16px', fontSize: 14 }} data-testid="board-info">
            <span style={{ color: colors.muted }}>Port</span>
            <span>{overview.runtimePort}</span>
            <span style={{ color: colors.muted }}>Firmware</span>
            <span>
              {boardVersion ?? (boardError ? 'unknown' : '…')}{' '}
              {boardVersion && (upToDate ? <Pill tone="ok">up to date</Pill> : <Pill tone="warn">Studio bundles {bundled}</Pill>)}
            </span>
            {board?.confirm_mode && (
              <>
                <span style={{ color: colors.muted }}>Pairing confirmation</span>
                <span>{board.confirm_mode === 'host' ? 'Studio confirmation (default)' : 'Strict: face-down hold'}</span>
              </>
            )}
            {board?.radios && (
              <>
                <span style={{ color: colors.muted }}>Radios</span>
                <span>{board.radios}</span>
              </>
            )}
          </div>
        ) : overview.bootloader ? (
          <div>
            <Notice tone="warn">The board is waiting in its bootloader (no firmware running).</Notice>
            <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
              <Button disabled={busy} onClick={() => void job.start('firmware_reboot_to_application')}>Restart the firmware</Button>
            </div>
          </div>
        ) : (
          <Notice tone="muted">No board found. Plug the Nano RP2040 Connect into this PC with a USB data cable.</Notice>
        )}
        {boardError && <Notice tone="warn">{boardError}</Notice>}
        {overview && (
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 12 }}>
            <Button
              tone="primary"
              disabled={busy || (!overview.runtimePort && !overview.bootloader) || upToDate}
              onClick={() => {
                const image = overview.images.find((i) => i.kind === 'bundled');
                if (image) void prepare(image);
              }}
              data-testid="flash-bundled"
            >
              {upToDate ? `Firmware ${bundled} installed` : `Install firmware ${bundled}…`}
            </Button>
            <Button disabled={busy || !overview.runtimePort} onClick={() => void job.start('firmware_backup', { full: false })} data-testid="backup-now">
              Back up now
            </Button>
            <Button disabled={busy || !overview.runtimePort} onClick={() => void job.start('firmware_backup', { full: true })} title="Reads the whole 16 MB flash (takes about a minute)">
              Full flash backup
            </Button>
            <Button disabled={busy || (!overview.runtimePort && !overview.bootloader)} onClick={() => setConfirmClear(true)}>
              Clear device settings…
            </Button>
          </div>
        )}
      </Card>

      <JobView job={job.job} startError={job.startError} onClose={job.clear} />

      <Card
        title="Firmware images"
        actions={
          <>
            <Button disabled={busy} onClick={() => void importImage()}>Import .bin…</Button>
            {overview?.project && (
              <Button disabled={busy} onClick={() => void job.start('firmware_build', { projectPath: projectPath.trim() || null })} title={overview.project}>
                Build from source
              </Button>
            )}
          </>
        }
      >
        <label style={{ display: 'flex', gap: 6, alignItems: 'center', fontSize: 13, marginBottom: 10 }}>
          <input type="checkbox" checked={clearSettings} onChange={(e) => setClearSettings(e.target.checked)} />
          Also clear device settings when flashing (pairing confirmation returns to the default and the calibration is erased)
        </label>
        <ImageTable images={programs} busy={busy} action="Flash…" onAction={prepare} />
      </Card>

      <Card title={`Backups (${backups.length})`}>
        {backups.length === 0 ? (
          <span style={{ color: colors.muted, fontSize: 13 }}>No backups yet. Studio makes one automatically before every flash.</span>
        ) : (
          <ImageTable images={backups} busy={busy} action="Restore…" onAction={prepare} />
        )}
        {overview && <div style={{ color: colors.muted, fontSize: 11, marginTop: 8 }}>Stored in {overview.backupsDir}</div>}
      </Card>

      <ToolsCard picotool={overview?.picotool} pio={overview?.pio} busy={busy} onInstall={(name) => void job.start('tools_install', { name })} />

      <ConfirmDialog
        open={!!prepared}
        title={prepared?.image.kind === 'backup' ? 'Restore this backup?' : 'Flash this firmware?'}
        confirmLabel={prepared?.image.kind === 'backup' ? 'Restore' : 'Flash'}
        tone="danger"
        onCancel={discard}
        onConfirm={() => void confirmFlash()}
      >
        <p style={{ marginTop: 0 }}>{prepared?.summary}</p>
        <p style={{ color: colors.muted, fontSize: 12 }}>Keep the board plugged in until Studio reports the result.</p>
      </ConfirmDialog>
      <ConfirmDialog
        open={confirmClear}
        title="Clear device settings?"
        confirmLabel="Clear settings"
        onCancel={() => setConfirmClear(false)}
        onConfirm={() => {
          setConfirmClear(false);
          void job.start('firmware_clear_settings');
        }}
      >
        Studio restarts the board into its bootloader, erases the small settings area (the pairing confirmation mode and,
        from firmware 0.4.0, the calibration) and restarts the firmware. Save a calibration profile first if you want it back. The firmware itself and its backups are not touched. Use this to leave strict mode
        without holding the board face down.
      </ConfirmDialog>
    </div>
  );
}

function ImageTable({ images, busy, action, onAction }: { images: FirmwareImage[]; busy: boolean; action: string; onAction: (image: FirmwareImage) => void }) {
  return (
    <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: 13 }}>
      <thead>
        <tr style={{ color: colors.muted, textAlign: 'left' }}>
          <th style={{ padding: 4 }}>Image</th>
          <th style={{ padding: 4 }}>Version</th>
          <th style={{ padding: 4 }}>Size</th>
          <th style={{ padding: 4 }}>SHA-256</th>
          <th style={{ padding: 4 }}>Date</th>
          <th />
        </tr>
      </thead>
      <tbody>
        {images.map((image) => (
          <tr key={image.id} style={{ borderTop: `1px solid ${colors.border}` }}>
            <td style={{ padding: 4 }}>
              <Pill tone={kindTone[image.kind]}>{image.backupKind === 'full' ? 'full flash' : image.kind}</Pill> {image.label}
              {image.note && <div style={{ color: colors.muted, fontSize: 11 }}>{image.note}</div>}
            </td>
            <td style={{ padding: 4 }}>{image.version ?? '—'}</td>
            <td style={{ padding: 4 }}>{formatBytes(image.size)}</td>
            <td style={{ padding: 4, fontFamily: 'monospace' }} title={image.sha256}>{image.sha256.slice(0, 12)}…</td>
            <td style={{ padding: 4 }}>{formatTime(image.createdAtMs)}</td>
            <td style={{ padding: 4, textAlign: 'right' }}>
              <Button disabled={busy} onClick={() => onAction(image)}>{action}</Button>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function ToolsCard({ picotool, pio, busy, onInstall }: { picotool?: ToolInfo; pio?: ToolInfo; busy: boolean; onInstall: (name: string) => void }) {
  return (
    <Card title="Tools">
      {[picotool, pio].filter((t): t is ToolInfo => !!t).map((tool) => (
        <div key={tool.name} style={{ display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'center', padding: '6px 0', borderTop: `1px solid ${colors.border}` }}>
          <div>
            <strong>{tool.name}</strong> {tool.path ? <Pill tone="ok">{tool.source}</Pill> : <Pill tone="warn">not installed</Pill>}
            <div style={{ color: colors.muted, fontSize: 12 }}>{tool.path ?? tool.detail}</div>
          </div>
          {!tool.path && tool.installable && (
            <Button disabled={busy} onClick={() => onInstall(tool.name)}>Install</Button>
          )}
        </div>
      ))}
    </Card>
  );
}
