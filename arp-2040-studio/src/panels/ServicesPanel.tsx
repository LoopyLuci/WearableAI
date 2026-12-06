// Services: status, start, stop and restart for the local services, plus ComputeFabric pairing.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { JobView, useJob } from '../jobs';
import { Button, Card, ConfirmDialog, Notice, PanelHeader, Pill, colors, type PillTone } from '../ui';

interface ServiceStatus {
  id: string;
  name: string;
  description: string;
  taskName: string | null;
  task: { found: boolean; state: string | null; execute: string | null; arguments: string | null; runLevel: string | null; lastRun: string | null } | null;
  ports: { port: number; label: string; open: boolean }[];
  overall: 'running' | 'stopped' | 'partial' | 'missing' | 'unknown';
  needsElevation: boolean;
  executableExists: boolean | null;
  notes: string[];
  canStart: boolean;
  canStop: boolean;
}

interface Prepared {
  confirmationId: string;
  endpoint: string;
  summary: string;
}

const overallTone: Record<ServiceStatus['overall'], PillTone> = { running: 'ok', partial: 'warn', stopped: 'fail', missing: 'muted', unknown: 'muted' };

export function ServicesPanel({ active, computeFabricUrl }: { active: boolean; computeFabricUrl: string }) {
  const [services, setServices] = useState<ServiceStatus[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [pendingStop, setPendingStop] = useState<{ service: ServiceStatus; action: 'stop' | 'restart' } | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setServices(await invoke<ServiceStatus[]>('services_status'));
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  const job = useJob(() => void refresh());

  useEffect(() => {
    if (active) void refresh();
  }, [active, refresh]);

  const control = (service: ServiceStatus, action: 'start' | 'stop' | 'restart') => void job.start('services_control', { id: service.id, action });

  return (
    <div>
      <PanelHeader
        title="Services"
        subtitle="The local services WearableAI works with, found automatically through their Windows scheduled tasks and ports. Starting or stopping a task that runs with administrator rights asks Windows for approval."
        actions={<Button disabled={loading} onClick={() => void refresh()}>{loading ? 'Checking…' : 'Refresh'}</Button>}
      />
      {error && <Notice tone="fail">{error}</Notice>}
      <JobView job={job.job} startError={job.startError} onClose={job.clear} />
      {(services ?? []).map((service) => (
        <Card
          key={service.id}
          title={
            <span style={{ display: 'flex', gap: 8, alignItems: 'center' }} data-testid={`service-${service.id}`}>
              {service.name} <Pill tone={overallTone[service.overall]}>{service.overall}</Pill>
              {service.needsElevation && <Pill tone="muted">admin</Pill>}
            </span>
          }
          actions={
            service.taskName && service.task?.found ? (
              <>
                <Button disabled={job.running || !service.canStart} onClick={() => control(service, 'start')}>Start</Button>
                <Button disabled={job.running || !service.canStop} onClick={() => setPendingStop({ service, action: 'restart' })}>Restart</Button>
                <Button disabled={job.running || !service.canStop} onClick={() => setPendingStop({ service, action: 'stop' })}>Stop</Button>
              </>
            ) : undefined
          }
        >
          <div style={{ color: colors.muted, fontSize: 13 }}>{service.description}</div>
          <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', marginTop: 8, fontSize: 13 }}>
            {service.taskName && (
              <span>
                Task <code>{service.taskName}</code>: {service.task?.found ? service.task.state ?? 'unknown' : 'not installed'}
              </span>
            )}
            {service.ports.map((p) => (
              <span key={p.port}>
                {p.label} :{p.port} <Pill tone={p.open ? 'ok' : 'muted'}>{p.open ? 'listening' : 'closed'}</Pill>
              </span>
            ))}
          </div>
          {service.task?.execute && (
            <div style={{ color: colors.muted, fontSize: 11, marginTop: 6, overflowWrap: 'anywhere' }}>
              {service.task.execute} {service.task.arguments ?? ''}
            </div>
          )}
          {service.notes.map((note, i) => (
            <Notice key={i} tone="muted">{note}</Notice>
          ))}
        </Card>
      ))}
      <ComputeFabricPairing baseUrl={computeFabricUrl} active={active} />
      <ConfirmDialog
        open={!!pendingStop}
        title={`${pendingStop?.action === 'restart' ? 'Restart' : 'Stop'} ${pendingStop?.service.name}?`}
        confirmLabel={pendingStop?.action === 'restart' ? 'Restart' : 'Stop'}
        tone="danger"
        onCancel={() => setPendingStop(null)}
        onConfirm={() => {
          const p = pendingStop;
          setPendingStop(null);
          if (p) control(p.service, p.action);
        }}
      >
        Anything using {pendingStop?.service.name} is interrupted until it runs again.
        {pendingStop?.service.needsElevation && ' If Windows refuses without administrator rights, it asks for approval.'}
      </ConfirmDialog>
    </div>
  );
}

function ComputeFabricPairing({ baseUrl, active }: { baseUrl: string; active: boolean }) {
  const [overview, setOverview] = useState<{ pairing: unknown; nodes: unknown } | null>(null);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');
  const [prepared, setPrepared] = useState<Prepared | null>(null);
  const [invite, setInvite] = useState('');
  const [name, setName] = useState('WearableAI Studio');
  const [ttlMinutes, setTtlMinutes] = useState(15);
  const [created, setCreated] = useState<unknown>(null);

  const refresh = useCallback(async () => {
    setError('');
    try {
      setOverview(await invoke('compute_fabric_pairing_overview', { baseUrl }));
    } catch (err) {
      setOverview(null);
      setError(String(err));
    }
  }, [baseUrl]);

  useEffect(() => {
    if (active) void refresh();
  }, [active, refresh]);

  const prepareInvite = async () => {
    setError('');
    try {
      setPrepared(await invoke<Prepared>('compute_fabric_prepare_pairing_invite', { baseUrl, ttlS: ttlMinutes * 60 }));
    } catch (err) {
      setError(String(err));
    }
  };

  const prepareAccept = async () => {
    setError('');
    try {
      setPrepared(await invoke<Prepared>('compute_fabric_prepare_pairing_accept', { baseUrl, invite, name }));
    } catch (err) {
      setError(String(err));
    }
  };

  const confirm = async () => {
    const p = prepared;
    setPrepared(null);
    if (!p) return;
    try {
      const result = await invoke<{ action: string; detail?: unknown }>('compute_fabric_confirm', { confirmationId: p.confirmationId });
      if (result.action === 'invited') {
        setCreated(result.detail ?? null);
        setMessage('Invite created. Share it with the node that should join; it expires automatically.');
      } else {
        setInvite('');
        setMessage('Joined the fabric.');
      }
      await refresh();
    } catch (err) {
      setError(String(err));
    }
  };

  const nodes = Array.isArray((overview?.nodes as { nodes?: unknown[] })?.nodes)
    ? ((overview?.nodes as { nodes: unknown[] }).nodes)
    : Array.isArray(overview?.nodes) ? (overview?.nodes as unknown[]) : [];

  return (
    <Card title="ComputeFabric pairing" actions={<Button onClick={() => void refresh()}>Refresh</Button>}>
      {error && <Notice tone="fail">{error}</Notice>}
      {overview && (
        <>
          <div style={{ fontSize: 13 }}>Known nodes: {nodes.length}</div>
          <pre style={{ background: colors.inset, padding: 8, fontSize: 12, maxHeight: 160, overflow: 'auto', whiteSpace: 'pre-wrap' }}>
            {JSON.stringify(overview.pairing, null, 2)}
          </pre>
        </>
      )}
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 16, marginTop: 8 }}>
        <div>
          <h5 style={{ margin: '0 0 6px' }}>Invite another node</h5>
          <label style={{ fontSize: 13 }}>
            Valid for{' '}
            <select value={ttlMinutes} onChange={(e) => setTtlMinutes(Number(e.target.value))}>
              {[5, 15, 60, 240].map((m) => (
                <option key={m} value={m}>{m} minutes</option>
              ))}
            </select>
          </label>{' '}
          <Button onClick={() => void prepareInvite()}>Create invite…</Button>
          {created != null && (
            <pre style={{ background: colors.inset, padding: 8, fontSize: 12, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{JSON.stringify(created, null, 2)}</pre>
          )}
        </div>
        <div>
          <h5 style={{ margin: '0 0 6px' }}>Join with an invite</h5>
          <textarea aria-label="ComputeFabric invite" value={invite} onChange={(e) => setInvite(e.target.value)} placeholder="Paste the invite" rows={3} style={{ width: '100%', boxSizing: 'border-box' }} />
          <input aria-label="Node name" value={name} onChange={(e) => setName(e.target.value)} style={{ width: '100%', boxSizing: 'border-box', margin: '6px 0' }} />
          <Button disabled={!invite.trim()} onClick={() => void prepareAccept()}>Join…</Button>
        </div>
      </div>
      {message && <Notice tone="ok">{message}</Notice>}
      <ConfirmDialog open={!!prepared} title="Confirm ComputeFabric pairing" onCancel={() => {
        if (prepared) void invoke('compute_fabric_discard', { confirmationId: prepared.confirmationId });
        setPrepared(null);
      }} onConfirm={() => void confirm()}>
        {prepared?.summary}
      </ConfirmDialog>
    </Card>
  );
}
