import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

interface WearableDevice {
  id?: string;
  name?: string;
  entity_id?: string;
  entities?: Array<string | { entity_id?: string }>;
}

interface EntityState {
  entity_id: string;
  state: string;
  attributes?: Record<string, unknown>;
}

interface WearablesOverview {
  endpoint: string;
  devices: WearableDevice[];
  states: EntityState[];
}

interface PreparedAction {
  confirmationId: string;
  endpoint: string;
  summary: string;
  request: unknown;
  expiresInMs: number;
}

interface ActionResult {
  action: string;
  detail?: { artifact_hash?: string; sha256?: string; size?: number; version?: string };
}

const panel = { background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12, marginTop: 12 };

/** The wearable devices a fabric holds, with their entity states, and publishing the bundled firmware as an artifact. */
export function ComputeFabricWearables({ endpoint, enabled }: { endpoint: string; enabled: boolean }) {
  const [overview, setOverview] = useState<WearablesOverview | null>(null);
  const [prepared, setPrepared] = useState<PreparedAction | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');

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

  const refresh = () =>
    run(async () => {
      setOverview(await invoke<WearablesOverview>('compute_fabric_wearables', { baseUrl: endpoint }));
    });

  const prepare = () =>
    run(async () => {
      await discard();
      setPrepared(await invoke<PreparedAction>('compute_fabric_prepare_publish_firmware', { baseUrl: endpoint }));
    });

  const confirm = () =>
    run(async () => {
      if (!prepared) return;
      const current = prepared;
      setPrepared(null);
      const result = await invoke<ActionResult>('compute_fabric_confirm', { confirmationId: current.confirmationId });
      const d = result.detail;
      setMessage(`Published firmware ${d?.version ?? ''} (${d?.size ?? '?'} bytes) as artifact ${d?.artifact_hash ?? ''}. Nothing was flashed.`);
    });

  const stateById = new Map((overview?.states ?? []).map((s) => [s.entity_id, s]));
  const entityIds = (device: WearableDevice): string[] => {
    const ids = (device.entities ?? []).map((e) => (typeof e === 'string' ? e : e.entity_id ?? '')).filter(Boolean);
    if (device.entity_id) ids.push(device.entity_id);
    return Array.from(new Set(ids));
  };

  return (
    <section aria-label="ComputeFabric wearables" style={panel}>
      <h5 style={{ marginTop: 0 }}>Wearables · firmware artifact</h5>
      <p style={{ color: '#aab6c8', fontSize: 12 }}>
        Lists the <code>wearable</code> devices this fabric holds and the states of their entities (read-only).
        Publishing stores the bundled firmware image on the fabric as an artifact after a confirmation; flashing
        stays in the Firmware tab.
      </p>
      <button type="button" disabled={!enabled || busy} onClick={() => void refresh()}>
        {busy ? 'Working…' : 'Refresh wearables'}
      </button>{' '}
      <button type="button" disabled={!enabled || busy} onClick={() => void prepare()}>
        Review firmware publish…
      </button>
      {overview && (
        overview.devices.length === 0 ? (
          <p>No wearable devices on this fabric. A node needs a board on USB and the wearable platform.</p>
        ) : (
          overview.devices.map((device, index) => (
            <article key={device.id ?? index} style={{ ...panel, marginTop: 8 }}>
              <h5 style={{ marginTop: 0 }}>{device.name ?? device.id ?? 'Wearable'}</h5>
              <table>
                <tbody>
                  {entityIds(device).map((id) => (
                    <tr key={id}>
                      <td><code>{id}</code></td>
                      <td>{stateById.get(id)?.state ?? 'unknown'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </article>
          ))
        )
      )}
      {prepared && (
        <div role="alertdialog" aria-label="Confirm ComputeFabric action" style={{ ...panel, borderColor: '#b45309' }}>
          <p style={{ marginTop: 0 }}><strong>{prepared.summary}</strong></p>
          <pre style={{ fontSize: 11, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{JSON.stringify(prepared.request, null, 2)}</pre>
          <button type="button" disabled={busy} onClick={() => void confirm()}>Confirm and send</button>{' '}
          <button type="button" disabled={busy} onClick={() => void discard()}>Discard</button>
        </div>
      )}
      {message && <p role="status" style={{ color: '#86efac', overflowWrap: 'anywhere' }}>{message}</p>}
      {error && <p role="alert" style={{ color: '#fca5a5' }}>{error}</p>}
    </section>
  );
}
