import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

export interface ComputeFabricJobSummary {
  id: string;
  name: string;
  phase: string;
  taskCount: number;
}

interface PreparedAction {
  confirmationId: string;
  endpoint: string;
  summary: string;
  request: unknown;
  expiresInMs: number;
}

interface ActionResult {
  action: 'submitted' | 'cancelled';
  jobId: string;
}

type TaskKind = 'echo' | 'sleep';

const TERMINAL_PHASES = new Set(['succeeded', 'failed', 'cancelled']);

const panel = { background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12, marginTop: 12 };
const input = { display: 'block', width: '100%', marginBottom: 8, padding: 6, background: '#0f172a', color: '#e5e7eb', border: '1px solid #334155', borderRadius: 4 };

function optionalNumber(value: string): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) ? Math.trunc(parsed) : NaN;
}

export function ComputeFabricJobs({
  endpoint,
  jobs,
  enabled,
  onChanged,
}: {
  endpoint: string;
  jobs: ComputeFabricJobSummary[];
  enabled: boolean;
  onChanged: () => void;
}) {
  const [name, setName] = useState('studio-echo');
  const [kind, setKind] = useState<TaskKind>('echo');
  const [text, setText] = useState('hello from WearableAI Studio');
  const [sleepMs, setSleepMs] = useState('1000');
  const [priority, setPriority] = useState('0');
  const [timeoutMs, setTimeoutMs] = useState('60000');
  const [maxAttempts, setMaxAttempts] = useState('1');
  const [cancelId, setCancelId] = useState('');
  const [prepared, setPrepared] = useState<PreparedAction | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');

  const cancellable = jobs.filter((job) => !TERMINAL_PHASES.has(job.phase));

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError('');
    setMessage('');
    try {
      await action();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  };

  const discard = async () => {
    if (prepared) await invoke('compute_fabric_discard', { confirmationId: prepared.confirmationId }).catch(() => undefined);
    setPrepared(null);
  };

  const prepareSubmit = () =>
    run(async () => {
      await discard();
      const task = kind === 'echo' ? { kind: 'echo', text } : { kind: 'sleep', ms: optionalNumber(sleepMs) };
      const request = {
        name,
        priority: optionalNumber(priority) ?? 0,
        task,
        timeoutMs: optionalNumber(timeoutMs),
        maxAttempts: optionalNumber(maxAttempts),
      };
      setPrepared(await invoke<PreparedAction>('compute_fabric_prepare_submit', { baseUrl: endpoint, request }));
    });

  const prepareCancel = () =>
    run(async () => {
      await discard();
      setPrepared(await invoke<PreparedAction>('compute_fabric_prepare_cancel', { baseUrl: endpoint, jobId: cancelId }));
    });

  const confirm = () =>
    run(async () => {
      if (!prepared) return;
      const current = prepared;
      setPrepared(null);
      const result = await invoke<ActionResult>('compute_fabric_confirm', { confirmationId: current.confirmationId });
      setMessage(result.action === 'submitted' ? `Submitted job ${result.jobId}.` : `Cancelled job ${result.jobId}.`);
      onChanged();
    });

  return (
    <section aria-label="ComputeFabric job actions" style={panel}>
      <h5 style={{ marginTop: 0 }}>Job actions · confirmation required</h5>
      <p style={{ color: '#aab6c8', fontSize: 12 }}>
        Studio submits single-task jobs using only the built-in <code>echo</code> and <code>sleep</code> operations.
        Program (<code>exec</code>) and WebAssembly tasks are not offered. Every submit or cancel is prepared first,
        and runs only after you confirm it within two minutes.
      </p>
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(240px, 1fr))', gap: 12 }}>
        <div>
          <label htmlFor="cf-job-name">Job name</label>
          <input id="cf-job-name" style={input} value={name} maxLength={100} onChange={(e) => setName(e.target.value)} />
          <label htmlFor="cf-job-kind">Task</label>
          <select id="cf-job-kind" style={input} value={kind} onChange={(e) => setKind(e.target.value as TaskKind)}>
            <option value="echo">echo (returns text)</option>
            <option value="sleep">sleep (waits)</option>
          </select>
          {kind === 'echo' ? (
            <>
              <label htmlFor="cf-job-text">Text (up to 4096 bytes)</label>
              <textarea id="cf-job-text" style={{ ...input, minHeight: 60 }} value={text} onChange={(e) => setText(e.target.value)} />
            </>
          ) : (
            <>
              <label htmlFor="cf-job-sleep">Duration ms (1 to 600000)</label>
              <input id="cf-job-sleep" style={input} inputMode="numeric" value={sleepMs} onChange={(e) => setSleepMs(e.target.value)} />
            </>
          )}
        </div>
        <div>
          <label htmlFor="cf-job-priority">Priority (−100 to 100)</label>
          <input id="cf-job-priority" style={input} inputMode="numeric" value={priority} onChange={(e) => setPriority(e.target.value)} />
          <label htmlFor="cf-job-timeout">Timeout ms (optional, up to 3600000)</label>
          <input id="cf-job-timeout" style={input} inputMode="numeric" value={timeoutMs} onChange={(e) => setTimeoutMs(e.target.value)} />
          <label htmlFor="cf-job-attempts">Max attempts (optional, 1 to 5)</label>
          <input id="cf-job-attempts" style={input} inputMode="numeric" value={maxAttempts} onChange={(e) => setMaxAttempts(e.target.value)} />
          <button type="button" disabled={!enabled || busy} onClick={() => void prepareSubmit()}>
            Review submit…
          </button>
        </div>
        <div>
          <label htmlFor="cf-cancel-job">Cancel an owned job</label>
          <select id="cf-cancel-job" style={input} value={cancelId} onChange={(e) => setCancelId(e.target.value)}>
            <option value="">{cancellable.length ? 'Choose a queued or running job' : 'No queued or running jobs'}</option>
            {cancellable.map((job) => (
              <option key={job.id} value={job.id}>
                {(job.name || 'Unnamed job') + ' · ' + job.phase + ' · ' + job.id}
              </option>
            ))}
          </select>
          <button type="button" disabled={!enabled || busy || !cancelId} onClick={() => void prepareCancel()}>
            Review cancel…
          </button>
        </div>
      </div>
      {prepared && (
        <div role="alertdialog" aria-label="Confirm ComputeFabric action" style={{ ...panel, borderColor: '#b45309' }}>
          <p style={{ marginTop: 0 }}><strong>{prepared.summary}</strong></p>
          <pre style={{ fontSize: 11, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', maxHeight: 200, overflow: 'auto' }}>
            {JSON.stringify(prepared.request, null, 2)}
          </pre>
          <button type="button" disabled={busy} onClick={() => void confirm()}>Confirm and send</button>{' '}
          <button type="button" disabled={busy} onClick={() => void discard()}>Discard</button>
        </div>
      )}
      {message && <p role="status" style={{ color: '#86efac' }}>{message}</p>}
      {error && <p role="alert" style={{ color: '#fca5a5' }}>{error}</p>}
    </section>
  );
}
