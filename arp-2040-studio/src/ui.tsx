// Shared building blocks for Studio's panels: one look for buttons, cards, status pills,
// progress, logs and confirmation dialogs.
import { useEffect, useRef, type CSSProperties, type ReactNode } from 'react';

export const colors = {
  bg: '#0b1020',
  panel: '#111827',
  inset: '#0b1220',
  border: '#263244',
  text: '#e6edf6',
  muted: '#aab6c8',
  accent: '#1d4ed8',
  ok: '#22c55e',
  warn: '#f59e0b',
  fail: '#ef4444',
  info: '#60a5fa',
};

type Tone = 'primary' | 'default' | 'danger' | 'ghost';

export function Button({
  children,
  onClick,
  disabled,
  tone = 'default',
  title,
  type = 'button',
  style,
  ...rest
}: {
  children: ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  tone?: Tone;
  title?: string;
  type?: 'button' | 'submit';
  style?: CSSProperties;
  'aria-label'?: string;
  'data-testid'?: string;
}) {
  const background = { primary: colors.accent, default: '#1f2937', danger: '#7f1d1d', ghost: 'transparent' }[tone];
  return (
    <button
      type={type}
      onClick={onClick}
      disabled={disabled}
      title={title}
      style={{
        background,
        color: '#f8fafc',
        border: `1px solid ${tone === 'danger' ? '#b91c1c' : tone === 'primary' ? '#2563eb' : '#334155'}`,
        borderRadius: 6,
        padding: '7px 12px',
        cursor: disabled ? 'not-allowed' : 'pointer',
        opacity: disabled ? 0.5 : 1,
        fontSize: 13,
        ...style,
      }}
      {...rest}
    >
      {children}
    </button>
  );
}

export function Card({ title, actions, children, style }: { title?: ReactNode; actions?: ReactNode; children: ReactNode; style?: CSSProperties }) {
  return (
    <section
      aria-label={typeof title === 'string' ? title : undefined}
      style={{ background: colors.panel, border: `1px solid ${colors.border}`, borderRadius: 8, padding: 16, marginTop: 12, ...style }}
    >
      {(title || actions) && (
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, marginBottom: 10 }}>
          {title && <h4 style={{ margin: 0 }}>{title}</h4>}
          {actions && <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>{actions}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

export type PillTone = 'ok' | 'warn' | 'fail' | 'info' | 'muted';

export function Pill({ tone = 'muted', children }: { tone?: PillTone; children: ReactNode }) {
  const color = { ok: colors.ok, warn: colors.warn, fail: colors.fail, info: colors.info, muted: '#64748b' }[tone];
  return (
    <span
      style={{
        display: 'inline-block',
        padding: '1px 8px',
        borderRadius: 999,
        fontSize: 11,
        fontWeight: 600,
        border: `1px solid ${color}`,
        color,
        whiteSpace: 'nowrap',
      }}
    >
      {children}
    </span>
  );
}

export function ProgressBar({ percent, indeterminate }: { percent?: number | null; indeterminate?: boolean }) {
  const width = percent == null ? 100 : Math.max(0, Math.min(100, percent));
  return (
    <div role="progressbar" aria-valuenow={percent ?? undefined} aria-valuemin={0} aria-valuemax={100} style={{ height: 6, background: '#1f2937', borderRadius: 3, overflow: 'hidden' }}>
      <div
        style={{
          height: '100%',
          width: `${width}%`,
          background: colors.accent,
          opacity: indeterminate || percent == null ? 0.45 : 1,
          transition: 'width 0.2s',
        }}
      />
    </div>
  );
}

export function LogView({ lines, height = 220 }: { lines: string[]; height?: number }) {
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [lines.length]);
  return (
    <pre
      ref={ref}
      aria-label="Log"
      style={{ background: '#05080f', border: `1px solid ${colors.border}`, borderRadius: 6, padding: 8, height, overflow: 'auto', whiteSpace: 'pre-wrap', fontSize: 12, margin: 0 }}
    >
      {lines.join('\n') || 'No output yet.'}
    </pre>
  );
}

export function ConfirmDialog({
  open,
  title,
  children,
  confirmLabel = 'Confirm',
  tone = 'primary',
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  children: ReactNode;
  confirmLabel?: string;
  tone?: Tone;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onCancel();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onCancel]);
  if (!open) return null;
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={title}
      style={{ position: 'fixed', inset: 0, background: 'rgba(2,6,23,0.72)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 1000 }}
    >
      <div style={{ background: colors.panel, border: `1px solid ${colors.border}`, borderRadius: 10, padding: 20, width: 'min(560px, 92vw)', boxShadow: '0 20px 60px rgba(0,0,0,0.5)' }}>
        <h3 style={{ marginTop: 0 }}>{title}</h3>
        <div style={{ color: colors.text, fontSize: 14, lineHeight: 1.5 }}>{children}</div>
        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 18 }}>
          <Button onClick={onCancel}>Cancel</Button>
          <Button tone={tone} onClick={onConfirm} data-testid="confirm-dialog-confirm">
            {confirmLabel}
          </Button>
        </div>
      </div>
    </div>
  );
}

export function Notice({ tone = 'info', children }: { tone?: PillTone; children: ReactNode }) {
  const color = { ok: colors.ok, warn: colors.warn, fail: colors.fail, info: colors.info, muted: '#64748b' }[tone];
  return (
    <div role={tone === 'fail' ? 'alert' : 'status'} style={{ borderLeft: `3px solid ${color}`, background: colors.inset, padding: '8px 12px', borderRadius: 4, marginTop: 8, fontSize: 13, overflowWrap: 'anywhere' }}>
      {children}
    </div>
  );
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1048576) return `${(bytes / 1048576).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

export function formatTime(ms?: number | null): string {
  if (!ms) return '';
  return new Date(ms).toLocaleString();
}

export function PanelHeader({ title, subtitle, actions }: { title: string; subtitle?: ReactNode; actions?: ReactNode }) {
  return (
    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', gap: 12 }}>
      <div>
        <h3 style={{ margin: 0 }}>{title}</h3>
        {subtitle && <p style={{ color: colors.muted, margin: '6px 0 0', fontSize: 13, maxWidth: 820 }}>{subtitle}</p>}
      </div>
      {actions && <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>{actions}</div>}
    </div>
  );
}
