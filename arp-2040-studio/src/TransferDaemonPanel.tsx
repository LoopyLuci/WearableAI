import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

interface Contact {
  id: string;
  name: string;
  online: boolean;
  blocked: boolean;
  lastSeenTs: number;
  hasAddress: boolean;
}

interface Transfer {
  id: string;
  contactName: string;
  fileName: string;
  sizeBytes: number;
  transferredBytes: number;
  outbound: boolean;
  lanesActive: number;
  bps: number;
}

interface Overview {
  endpoint: string;
  publicKeyHex: string;
  contacts: Contact[];
  transfers: Transfer[];
}

interface Prepared {
  confirmationId: string;
  operation: string;
  summary: string;
  expiresInMs: number;
}

type Action =
  | { kind: 'addContact'; publicKey: string; name: string; address: string }
  | { kind: 'removeContact'; contactId: string }
  | { kind: 'sendFile'; contactId: string; filePath: string }
  | { kind: 'cancelTransfer'; transferId: string }
  | { kind: 'createInvite'; ttlS: number }
  | { kind: 'acceptInvite'; invite: string; name: string };

interface Confirmed {
  operation: string;
  invite?: string;
  nodeId?: string;
  name?: string;
}

const card = { background: '#0b1020', border: '1px solid #263244', borderRadius: 8, padding: 12, marginTop: 12 };
const field = { display: 'block', width: '100%', marginBottom: 8, padding: 6, background: '#0f172a', color: '#e5e7eb', border: '1px solid #334155', borderRadius: 4 };

function percent(transfer: Transfer): string {
  if (!transfer.sizeBytes) return '—';
  return `${Math.min(100, (100 * transfer.transferredBytes) / transfer.sizeBytes).toFixed(0)}%`;
}

export function TransferDaemonPanel({ enabled }: { enabled: boolean }) {
  const [overview, setOverview] = useState<Overview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');
  const [prepared, setPrepared] = useState<Prepared | null>(null);
  const [safety, setSafety] = useState<Record<string, string>>({});
  const [newKey, setNewKey] = useState('');
  const [newName, setNewName] = useState('');
  const [newAddress, setNewAddress] = useState('');
  const [sendTo, setSendTo] = useState('');
  const [sendPath, setSendPath] = useState('');
  const [inviteTtl, setInviteTtl] = useState(600);
  const [createdInvite, setCreatedInvite] = useState('');
  const [acceptText, setAcceptText] = useState('');
  const [acceptName, setAcceptName] = useState('');

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError('');
    setMessage('');
    try {
      await work();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  };

  const refresh = () => run(async () => setOverview(await invoke<Overview>('transferdaemon_overview')));

  const prepare = (action: Action) =>
    run(async () => {
      if (prepared) await invoke('transferdaemon_discard', { confirmationId: prepared.confirmationId }).catch(() => undefined);
      setPrepared(await invoke<Prepared>('transferdaemon_prepare', { action }));
    });

  const confirm = () =>
    run(async () => {
      if (!prepared) return;
      const current = prepared;
      setPrepared(null);
      const result = await invoke<Confirmed>('transferdaemon_confirm', { confirmationId: current.confirmationId });
      if (result.invite) setCreatedInvite(result.invite);
      setMessage(result.nodeId ? `Paired with ${result.name || result.nodeId}.` : `Done: ${current.summary}`);
      setOverview(await invoke<Overview>('transferdaemon_overview'));
    });

  const discard = () => {
    if (prepared) void invoke('transferdaemon_discard', { confirmationId: prepared.confirmationId }).catch(() => undefined);
    setPrepared(null);
  };

  const loadSafety = (contactId: string) =>
    run(async () => {
      const result = await invoke<{ safetyNumber: string; verified: boolean }>('transferdaemon_safety_number', { contactId });
      setSafety((current) => ({
        ...current,
        [contactId]: result.safetyNumber ? `${result.safetyNumber}${result.verified ? ' (verified)' : ' (not verified)'}` : 'Not available until a session is established',
      }));
    });

  return (
    <section aria-label="TransferDaemon contacts and transfers" style={{ background: '#111827', border: '1px solid #263244', borderRadius: 8, padding: 16, maxWidth: 900, marginTop: 12 }}>
      <h4 style={{ marginTop: 0 }}>TransferDaemon · contacts and transfers</h4>
      <p style={{ color: '#aab6c8', fontSize: 12 }}>
        Uses the TransferDaemon control hub on this computer (from its <code>control.json</code>; the token stays in the
        native backend). Pairing means adding a contact by their public key and then comparing the safety number with
        them out of band. Adding or removing contacts, sending files and cancelling transfers each need a confirmation.
      </p>
      <button type="button" disabled={!enabled || busy} onClick={() => void refresh()}>
        {busy ? 'Working…' : overview ? 'Refresh' : 'Connect to TransferDaemon'}
      </button>
      {error && <p role="alert" style={{ color: '#fca5a5' }}>{error}</p>}
      {message && <p role="status" style={{ color: '#86efac' }}>{message}</p>}
      {prepared && (
        <div role="alertdialog" aria-label="Confirm TransferDaemon action" style={{ ...card, borderColor: '#b45309' }}>
          <p style={{ marginTop: 0 }}><strong>{prepared.summary}</strong></p>
          <p style={{ fontSize: 12, color: '#aab6c8' }}>Operation <code>{prepared.operation}</code>. Expires in {Math.round(prepared.expiresInMs / 1000)} s.</p>
          <button type="button" disabled={busy} onClick={() => void confirm()}>Confirm</button>{' '}
          <button type="button" disabled={busy} onClick={discard}>Discard</button>
        </div>
      )}
      {overview && (
        <>
          <div style={card}>
            <h5 style={{ marginTop: 0 }}>This identity</h5>
            <p style={{ fontSize: 12, overflowWrap: 'anywhere' }}>
              Public key (share with contacts): <code>{overview.publicKeyHex || 'none — create an identity in TransferDaemon first'}</code>
            </p>
          </div>
          <div style={card}>
            <h5 style={{ marginTop: 0 }}>Contacts · {overview.contacts.length}</h5>
            {overview.contacts.length === 0 && <p>No contacts yet.</p>}
            {overview.contacts.map((contact) => (
              <div key={contact.id} style={{ borderTop: '1px solid #1f2937', padding: '6px 0', fontSize: 13 }}>
                <strong>{contact.name || contact.id}</strong> · {contact.online ? 'online' : 'offline'}
                {contact.blocked ? ' · blocked' : ''}
                {contact.hasAddress ? ' · direct address set' : ''}
                <div style={{ fontSize: 12, color: '#aab6c8' }}>
                  {safety[contact.id] ? <>Safety number: <code>{safety[contact.id]}</code></> : null}
                </div>
                <button type="button" disabled={busy} onClick={() => void loadSafety(contact.id)}>Safety number</button>{' '}
                <button type="button" disabled={busy} onClick={() => void prepare({ kind: 'removeContact', contactId: contact.id })}>Remove…</button>
              </div>
            ))}
            <h5>Add a contact</h5>
            <label htmlFor="td-key">Their public key (hex)</label>
            <input id="td-key" style={field} value={newKey} onChange={(e) => setNewKey(e.target.value)} />
            <label htmlFor="td-name">Name</label>
            <input id="td-name" style={field} maxLength={64} value={newName} onChange={(e) => setNewName(e.target.value)} />
            <label htmlFor="td-address">Direct address (optional, host:port)</label>
            <input id="td-address" style={field} value={newAddress} onChange={(e) => setNewAddress(e.target.value)} />
            <button
              type="button"
              disabled={busy || !newKey.trim() || !newName.trim()}
              onClick={() => void prepare({ kind: 'addContact', publicKey: newKey, name: newName, address: newAddress })}
            >
              Review add contact…
            </button>
          </div>
          <div style={card}>
            <h5 style={{ marginTop: 0 }}>Overlay pairing (invites)</h5>
            <p style={{ fontSize: 12, color: '#aab6c8' }}>
              A <code>tdov2:</code> invite is a signed, one-time pairing secret. Share it only over a channel you trust, and
              let it expire if unused.
            </p>
            <label htmlFor="td-invite-ttl">Invite lifetime</label>
            <select id="td-invite-ttl" style={field} value={inviteTtl} onChange={(e) => setInviteTtl(Number(e.target.value))}>
              <option value={300}>5 minutes</option>
              <option value={600}>10 minutes</option>
              <option value={3600}>1 hour</option>
            </select>
            <button type="button" disabled={busy} onClick={() => void prepare({ kind: 'createInvite', ttlS: inviteTtl })}>Review create invite…</button>
            {createdInvite && (
              <p style={{ fontSize: 12, overflowWrap: 'anywhere' }}>
                Invite: <code>{createdInvite}</code>{' '}
                <button type="button" onClick={() => void navigator.clipboard?.writeText(createdInvite)}>Copy</button>{' '}
                <button type="button" onClick={() => setCreatedInvite('')}>Hide</button>
              </p>
            )}
            <label htmlFor="td-accept">Accept an invite</label>
            <input id="td-accept" style={field} placeholder="tdov2:…" value={acceptText} onChange={(e) => setAcceptText(e.target.value)} />
            <label htmlFor="td-accept-name">Name for the peer (optional)</label>
            <input id="td-accept-name" style={field} maxLength={64} value={acceptName} onChange={(e) => setAcceptName(e.target.value)} />
            <button type="button" disabled={busy || !acceptText.trim()} onClick={() => void prepare({ kind: 'acceptInvite', invite: acceptText, name: acceptName })}>
              Review accept invite…
            </button>
          </div>
          <div style={card}>
            <h5 style={{ marginTop: 0 }}>Transfers · {overview.transfers.length}</h5>
            {overview.transfers.map((transfer) => (
              <div key={transfer.id} style={{ borderTop: '1px solid #1f2937', padding: '6px 0', fontSize: 13 }}>
                {transfer.outbound ? '↑' : '↓'} {transfer.fileName} · {transfer.contactName} · {percent(transfer)} ·{' '}
                {(transfer.bps / 1e6).toFixed(2)} MB/s · lanes {transfer.lanesActive}{' '}
                <button type="button" disabled={busy} onClick={() => void prepare({ kind: 'cancelTransfer', transferId: transfer.id })}>Cancel…</button>
              </div>
            ))}
            <h5>Send a file</h5>
            <label htmlFor="td-send-to">Contact</label>
            <select id="td-send-to" style={field} value={sendTo} onChange={(e) => setSendTo(e.target.value)}>
              <option value="">Choose a contact</option>
              {overview.contacts.filter((c) => !c.blocked).map((contact) => (
                <option key={contact.id} value={contact.id}>{contact.name || contact.id}</option>
              ))}
            </select>
            <label htmlFor="td-send-path">File (full path)</label>
            <input id="td-send-path" style={field} value={sendPath} onChange={(e) => setSendPath(e.target.value)} />
            <button type="button" disabled={busy || !sendTo || !sendPath.trim()} onClick={() => void prepare({ kind: 'sendFile', contactId: sendTo, filePath: sendPath })}>
              Review send…
            </button>
          </div>
        </>
      )}
    </section>
  );
}
