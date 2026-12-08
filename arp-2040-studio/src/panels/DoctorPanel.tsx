// Doctor: one click checks tools, board, port, services, models and a mobile device, and repairs
// what Studio can repair by itself.
import { useState } from 'react';
import { JobView, useJob, type JobSnapshot } from '../jobs';
import { Button, Card, PanelHeader, Pill, colors, type PillTone } from '../ui';

interface Finding {
  id: string;
  area: string;
  title: string;
  status: 'ok' | 'warn' | 'fail' | 'info';
  detail: string;
  fix: { action: string; label: string; automatic: boolean } | null;
}

interface DoctorResult {
  findings: Finding[];
  ok: number;
  warn: number;
  fail: number;
  info: number;
  repaired?: string[];
  repairFailures?: string[];
}

const tone: Record<Finding['status'], PillTone> = { ok: 'ok', warn: 'warn', fail: 'fail', info: 'info' };

export function DoctorPanel({ onNavigate }: { onNavigate: (tab: string) => void }) {
  const [result, setResult] = useState<DoctorResult | null>(null);
  const job = useJob((snapshot: JobSnapshot) => {
    if (snapshot.result && typeof snapshot.result === 'object' && 'findings' in (snapshot.result as object)) {
      setResult(snapshot.result as DoctorResult);
    }
  });
  const fixJob = useJob(() => void job.start('doctor_run', { repair: false }));

  const areas = result ? Array.from(new Set(result.findings.map((f) => f.area))) : [];

  return (
    <div>
      <PanelHeader
        title="Doctor"
        subtitle="Checks everything Studio relies on and fixes what it can: installs missing tools into Studio’s own folder and starts stopped services."
        actions={
          <>
            <Button disabled={job.running} onClick={() => void job.start('doctor_run', { repair: false })} data-testid="doctor-check">Check</Button>
            <Button tone="primary" disabled={job.running} onClick={() => void job.start('doctor_run', { repair: true })} data-testid="doctor-repair">Check and repair</Button>
          </>
        }
      />
      <JobView job={job.job} startError={job.startError} onClose={job.clear} />
      <JobView job={fixJob.job} startError={fixJob.startError} onClose={fixJob.clear} />
      {result && (
        <Card
          title={
            <span style={{ display: 'flex', gap: 8 }} data-testid="doctor-summary">
              Findings <Pill tone="ok">{result.ok} ok</Pill>
              {result.warn > 0 && <Pill tone="warn">{result.warn} warning{result.warn === 1 ? '' : 's'}</Pill>}
              {result.fail > 0 && <Pill tone="fail">{result.fail} problem{result.fail === 1 ? '' : 's'}</Pill>}
            </span>
          }
        >
          {result.repaired && result.repaired.length > 0 && <div style={{ fontSize: 13, color: colors.ok }}>Repaired: {result.repaired.join(', ')}</div>}
          {result.repairFailures && result.repairFailures.length > 0 && <div style={{ fontSize: 13, color: colors.fail }}>Could not repair: {result.repairFailures.join('; ')}</div>}
          {areas.map((area) => (
            <div key={area} style={{ marginTop: 10 }}>
              <h5 style={{ margin: '0 0 4px', color: colors.muted }}>{area}</h5>
              {result.findings.filter((f) => f.area === area).map((f) => (
                <div key={f.id} style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 12, padding: '5px 0', borderTop: `1px solid ${colors.border}` }}>
                  <div style={{ fontSize: 13 }}>
                    <Pill tone={tone[f.status]}>{f.status}</Pill> <strong>{f.title}</strong> <span style={{ color: colors.muted, overflowWrap: 'anywhere' }}>{f.detail}</span>
                  </div>
                  {f.fix && (
                    <Button
                      disabled={job.running || fixJob.running}
                      onClick={() => {
                        if (f.fix!.action.startsWith('open:')) onNavigate(f.fix!.action.slice(5));
                        else void fixJob.start('doctor_fix', { action: f.fix!.action });
                      }}
                    >
                      {f.fix.label}
                    </Button>
                  )}
                </div>
              ))}
            </div>
          ))}
        </Card>
      )}
    </div>
  );
}
