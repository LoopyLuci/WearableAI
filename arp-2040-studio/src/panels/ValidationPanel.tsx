// Hardware validation: runs the full command-channel suite against the connected board,
// including gesture-free pairing, and keeps every result as JSON.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { JobView, useJob } from '../jobs';
import { Button, Card, Notice, PanelHeader, Pill, colors, formatTime } from '../ui';

interface Check {
  group: string;
  name: string;
  pass: boolean;
  detail: string;
}

interface Report {
  startedAtMs: number;
  finishedAtMs: number;
  port: string;
  firmware: string | null;
  passed: number;
  failed: number;
  aborted: string | null;
  options: { pairing: boolean; reset: boolean; persistence: boolean };
  checks: Check[];
  resultsFile: string;
}

export function ValidationPanel({ active }: { active: boolean }) {
  const [pairing, setPairing] = useState(true);
  const [reset, setReset] = useState(true);
  const [persistence, setPersistence] = useState(false);
  const [history, setHistory] = useState<Report[]>([]);
  const [selected, setSelected] = useState<Report | null>(null);
  const [error, setError] = useState('');

  const loadHistory = useCallback(async () => {
    try {
      const list = await invoke<Report[]>('validation_results');
      setHistory(list);
      setSelected((current) => current ?? list[0] ?? null);
      return list;
    } catch (err) {
      setError(String(err));
      return [];
    }
  }, []);

  const job = useJob(() => {
    void loadHistory().then((list) => setSelected(list[0] ?? null));
  });

  useEffect(() => {
    if (active) void loadHistory();
  }, [active, loadHistory]);

  const groups = selected ? Array.from(new Set(selected.checks.map((c) => c.group))) : [];

  return (
    <div>
      <PanelHeader
        title="Hardware validation"
        subtitle="Runs the complete command-channel suite on the connected board: telemetry, read-only commands, every rejection path, malformed input, pairing (confirmed by Studio, no gesture), authenticated streaming changes, replay protection, strict-mode switching, unpair and reset. Studio pauses its own serial view while the suite runs."
      />
      <Card title="Run">
        <div style={{ display: 'grid', gap: 6, fontSize: 14 }}>
          <label><input type="checkbox" checked disabled /> Telemetry, read-only commands, rejections and malformed input (always)</label>
          <label><input type="checkbox" checked={pairing} onChange={(e) => setPairing(e.target.checked)} /> Pairing, authenticated commands and strict-mode switch</label>
          <label><input type="checkbox" checked={reset} onChange={(e) => setReset(e.target.checked)} /> Reset all pairings (the board gets a new identity; Studio’s pairing with it is removed)</label>
          <label>
            <input type="checkbox" checked={persistence} onChange={(e) => setPersistence(e.target.checked)} /> Settings survive restarts (restarts the board twice through its bootloader, under a minute)
          </label>
        </div>
        <div style={{ marginTop: 12 }}>
          <Button tone="primary" disabled={job.running} onClick={() => void job.start('validation_run', { options: { pairing, reset, persistence } })} data-testid="validation-run">
            {job.running ? 'Running…' : 'Run validation'}
          </Button>
        </div>
      </Card>
      <JobView job={job.job} startError={job.startError} onClose={job.clear} />
      {error && <Notice tone="fail">{error}</Notice>}
      <Card
        title="Results"
        actions={
          history.length > 0 && (
            <select
              aria-label="Validation run"
              value={selected?.resultsFile ?? ''}
              onChange={(e) => setSelected(history.find((h) => h.resultsFile === e.target.value) ?? null)}
            >
              {history.map((h) => (
                <option key={h.resultsFile} value={h.resultsFile}>
                  {formatTime(h.startedAtMs)} — {h.failed === 0 ? 'passed' : `${h.failed} failed`} ({h.firmware ?? '?'})
                </option>
              ))}
            </select>
          )
        }
      >
        {!selected ? (
          <span style={{ color: colors.muted }}>No validation runs yet.</span>
        ) : (
          <div data-testid="validation-results">
            <p style={{ marginTop: 0 }}>
              <Pill tone={selected.failed === 0 ? 'ok' : 'fail'}>{selected.failed === 0 ? 'PASS' : 'FAIL'}</Pill>{' '}
              {selected.passed} of {selected.passed + selected.failed} checks passed on {selected.port}, firmware {selected.firmware ?? 'unknown'}.
              {selected.aborted && <> Stopped early: {selected.aborted}.</>}
            </p>
            {groups.map((group) => {
              const checks = selected.checks.filter((c) => c.group === group);
              const failed = checks.filter((c) => !c.pass).length;
              return (
                <details key={group} open={failed > 0} style={{ borderTop: `1px solid ${colors.border}`, padding: '6px 0' }}>
                  <summary style={{ cursor: 'pointer' }}>
                    <Pill tone={failed ? 'fail' : 'ok'}>{failed ? `${failed} failed` : 'pass'}</Pill> {group} ({checks.length})
                  </summary>
                  <ul style={{ listStyle: 'none', paddingLeft: 8, margin: '6px 0' }}>
                    {checks.map((c, i) => (
                      <li key={i} style={{ fontSize: 13, padding: '2px 0' }}>
                        <span style={{ color: c.pass ? colors.ok : colors.fail }}>{c.pass ? '✔' : '✖'}</span> {c.name}
                        {c.detail && <span style={{ color: colors.muted }}> — {c.detail}</span>}
                      </li>
                    ))}
                  </ul>
                </details>
              );
            })}
            <div style={{ color: colors.muted, fontSize: 11, marginTop: 8 }}>Saved: {selected.resultsFile}</div>
          </div>
        )}
      </Card>
    </div>
  );
}
