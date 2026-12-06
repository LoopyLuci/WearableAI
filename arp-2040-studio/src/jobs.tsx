// Background jobs (flash, backup, validation, installs…) run in Studio's native side; the UI
// polls their snapshot and renders steps, progress and the live log.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Button, Card, LogView, Notice, Pill, ProgressBar, colors, type PillTone } from './ui';

export interface JobStep {
  name: string;
  state: 'pending' | 'running' | 'ok' | 'failed' | 'skipped';
  detail: string;
}

export interface JobSnapshot {
  id: number;
  kind: string;
  title: string;
  state: 'running' | 'waiting' | 'succeeded' | 'failed' | 'cancelled';
  steps: JobStep[];
  percent: number | null;
  log: string[];
  result: unknown;
  error: string | null;
  startedAtMs: number;
  finishedAtMs: number | null;
  logFile: string | null;
  cancellable: boolean;
}

export const jobDone = (job: JobSnapshot | null) => !!job && ['succeeded', 'failed', 'cancelled'].includes(job.state);

export function useJob(onFinish?: (job: JobSnapshot) => void) {
  const [jobId, setJobId] = useState<number | null>(null);
  const [job, setJob] = useState<JobSnapshot | null>(null);
  const [startError, setStartError] = useState('');

  useEffect(() => {
    if (jobId == null) return;
    let active = true;
    let timer = 0;
    const poll = async () => {
      try {
        const snapshot = await invoke<JobSnapshot>('job_get', { id: jobId });
        if (!active) return;
        setJob(snapshot);
        if (jobDone(snapshot)) {
          onFinish?.(snapshot);
          return;
        }
      } catch (error) {
        if (active) setStartError(String(error));
        return;
      }
      timer = window.setTimeout(poll, 300);
    };
    void poll();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [jobId]);

  const start = useCallback(async (command: string, args?: Record<string, unknown>) => {
    setStartError('');
    setJob(null);
    try {
      const id = await invoke<number>(command, args);
      setJobId(id);
      return id;
    } catch (error) {
      setStartError(String(error));
      return null;
    }
  }, []);

  const running = !!job && !jobDone(job);
  const clear = useCallback(() => {
    setJobId(null);
    setJob(null);
    setStartError('');
  }, []);
  return { job, start, running, startError, clear };
}

const stepIcon: Record<JobStep['state'], string> = { pending: '○', running: '◐', ok: '✔', failed: '✖', skipped: '–' };
const stepColor: Record<JobStep['state'], string> = { pending: '#64748b', running: colors.info, ok: colors.ok, failed: colors.fail, skipped: '#64748b' };

export function jobTone(state: JobSnapshot['state']): PillTone {
  return state === 'succeeded' ? 'ok' : state === 'failed' ? 'fail' : state === 'cancelled' ? 'warn' : 'info';
}

export function JobView({ job, startError, onClose, children }: { job: JobSnapshot | null; startError?: string; onClose?: () => void; children?: React.ReactNode }) {
  const [showLog, setShowLog] = useState(true);
  if (!job) return startError ? <Notice tone="fail">{startError}</Notice> : null;
  const done = jobDone(job);
  const elapsed = Math.round(((job.finishedAtMs ?? Date.now()) - job.startedAtMs) / 1000);
  return (
    <Card
      title={
        <span style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          {job.title} <Pill tone={jobTone(job.state)}>{job.state}</Pill>
          <span style={{ color: colors.muted, fontSize: 12, fontWeight: 400 }}>{elapsed}s</span>
        </span>
      }
      actions={
        <>
          <Button tone="ghost" onClick={() => setShowLog((v) => !v)}>{showLog ? 'Hide log' : 'Show log'}</Button>
          {!done && (
            <Button
              disabled={!job.cancellable}
              title={job.cancellable ? undefined : 'This step cannot be interrupted safely (the board is being written).'}
              onClick={() => void invoke('job_cancel', { id: job.id }).catch(() => undefined)}
            >
              Cancel
            </Button>
          )}
          {done && onClose && <Button onClick={onClose}>Dismiss</Button>}
        </>
      }
    >
      <div data-testid={`job-${job.kind}`} data-state={job.state}>
        <ol style={{ listStyle: 'none', padding: 0, margin: '0 0 10px', display: 'grid', gap: 4 }}>
          {job.steps.map((step) => (
            <li key={step.name} style={{ display: 'flex', gap: 8, fontSize: 13 }}>
              <span style={{ color: stepColor[step.state], width: 14 }}>{stepIcon[step.state]}</span>
              <span style={{ color: step.state === 'pending' ? colors.muted : colors.text }}>{step.name}</span>
              {step.detail && <span style={{ color: colors.muted, overflowWrap: 'anywhere' }}>— {step.detail}</span>}
            </li>
          ))}
        </ol>
        {!done && <ProgressBar percent={job.percent} indeterminate={job.percent == null} />}
        {job.error && <Notice tone={job.state === 'cancelled' ? 'warn' : 'fail'}>{job.error}</Notice>}
        {children}
        {showLog && (
          <div style={{ marginTop: 10 }}>
            <LogView lines={job.log} />
            {job.logFile && <div style={{ color: colors.muted, fontSize: 11, marginTop: 4 }}>Saved log: {job.logFile}</div>}
          </div>
        )}
      </div>
    </Card>
  );
}
