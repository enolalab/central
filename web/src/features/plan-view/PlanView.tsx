import { useEffect, useState } from 'react';
import { GitCompare } from 'lucide-react';
import { Badge, Button, EmptyState } from '../../components/ui';
import { shortSha } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function PlanView() {
  const { activeRun, client } = useCentral();
  const [diffText, setDiffText] = useState<string>('');
  const [diffError, setDiffError] = useState<string>('');
  const [diffLoading, setDiffLoading] = useState<boolean>(false);
  const state = activeRun?.state;

  const targetHash = state?.pending_plan ?? state?.active_plan;
  const plan = state?.plans.find((p) => p.hash === targetHash) ?? state?.plans.at(-1);

  useEffect(() => {
    setDiffText('');
    setDiffError('');
  }, [state?.run_id, plan?.hash]);

  if (!state || !plan) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          title="Chưa có kế hoạch"
          description="Thảo luận với Leader và bấm Lập kế hoạch để tạo bản nháp kế hoạch có cấu trúc."
        />
      </div>
    );
  }

  const canDiff = state.plans.length >= 2;
  const prevPlan = [...state.plans].reverse().find((p) => p.hash !== plan.hash);

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-semibold">{plan.document.goal}</h2>
            <Badge tone={plan.hash === state.pending_plan ? 'amber' : 'teal'}>
              {plan.hash === state.pending_plan ? 'Chờ duyệt' : plan.status}
            </Badge>
          </div>
          <div className="font-mono-code mt-1 text-[11px] text-[var(--muted)]">hash: {shortSha(plan.hash)}</div>
        </div>
        {canDiff && prevPlan ? (
          <Button
            size="sm"
            variant="secondary"
            disabled={diffLoading}
            onClick={() => {
              setDiffError('');
              setDiffLoading(true);
              void client
                .diffPlans(state.run_id, prevPlan.hash, plan.hash)
                .then((res) => {
                  setDiffText(JSON.stringify(res, null, 2));
                })
                .catch((err: unknown) => {
                  setDiffText('');
                  setDiffError(err instanceof Error ? err.message : 'Không thể so sánh kế hoạch.');
                })
                .finally(() => {
                  setDiffLoading(false);
                });
            }}
          >
            <GitCompare className="h-3.5 w-3.5" /> {diffLoading ? 'Đang so sánh...' : 'So sánh với bản trước'}
          </Button>
        ) : null}
      </div>

      {diffError ? (
        <div className="rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red-text)]">
          {diffError}
        </div>
      ) : null}

      {diffText ? (
        <pre className="font-mono-code max-h-60 overflow-auto rounded-xl border border-[var(--line)] bg-[var(--bg)] p-3 text-[11px] text-[var(--ink)]">
          {diffText}
        </pre>
      ) : null}

      {plan.document.tasks.map((t, i) => (
        <div key={t.id} className="rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4">
          <div className="flex items-center justify-between gap-2">
            <div className="text-[13px] font-semibold">
              {i + 1}. {t.objective}
            </div>
            <Badge tone="neutral">{t.kind}</Badge>
          </div>
          {t.scope?.length ? (
            <div className="mt-2 flex flex-wrap gap-1.5">
              {t.scope.map((s) => (
                <code key={s} className="font-mono-code rounded bg-[var(--elevated)] px-1.5 py-0.5 text-[11px]">
                  {s}
                </code>
              ))}
            </div>
          ) : null}
          {t.verify?.criteria?.length ? (
            <p className="mt-2 text-xs text-[var(--muted)]">
              Tiêu chí xác minh: {t.verify.criteria.join(' · ')}
            </p>
          ) : null}
        </div>
      ))}
    </div>
  );
}
