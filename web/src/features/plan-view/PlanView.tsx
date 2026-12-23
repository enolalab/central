import { useEffect, useRef, useState } from 'react';
import { FileText, GitCompare, ShieldOff } from 'lucide-react';
import { Badge, Button, EmptyState } from '../../components/ui';
import { shortSha, statusLabel } from '../../domain/drift';
import { useCentral } from '../../state/store';

function planStatusLabel(status: string): string {
  switch (status) {
    case 'Approved':
      return 'Đã duyệt';
    case 'Superseded':
      return 'Đã thay thế';
    case 'Pending':
    case 'Proposed':
      return 'Chờ duyệt';
    case 'Rejected':
      return 'Đã từ chối';
    default:
      return statusLabel(status);
  }
}

export function PlanView() {
  const { activeRun, client, runAction, isPending, errors, refreshActive, setActiveTab, syncRunHead } = useCentral();
  const [diffText, setDiffText] = useState<string>('');
  const [diffError, setDiffError] = useState<string>('');
  const [diffLoading, setDiffLoading] = useState<boolean>(false);
  const diffSeqRef = useRef(0);
  const state = activeRun?.state;

  const targetHash = state?.pending_plan ?? state?.active_plan;
  const plan = state?.plans.find((p) => p.hash === targetHash) ?? state?.plans.at(-1);

  useEffect(() => {
    diffSeqRef.current += 1;
    setDiffText('');
    setDiffError('');
    setDiffLoading(false);
  }, [state?.run_id, plan?.hash]);

  if (!state || !plan) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          icon={<FileText className="h-5 w-5" />}
          title="Chưa có kế hoạch"
          description="Thảo luận với Leader và bấm Lập kế hoạch để tạo bản nháp kế hoạch có cấu trúc."
        />
      </div>
    );
  }

  const isPendingPlan = plan.hash === state.pending_plan;
  const approveKey = `approve:${plan.hash}`;
  const canDiff = state.plans.length >= 2;
  const chronologicalPlans = state.plans
    .map((p, idx) => ({ plan: p, idx }))
    .sort((a, b) => {
      const aHasTime = typeof a.plan.proposed_at === 'number' && Number.isFinite(a.plan.proposed_at);
      const bHasTime = typeof b.plan.proposed_at === 'number' && Number.isFinite(b.plan.proposed_at);
      if (aHasTime && bHasTime && a.plan.proposed_at !== b.plan.proposed_at) {
        return a.plan.proposed_at - b.plan.proposed_at;
      }
      return a.idx - b.idx;
    })
    .map((entry) => entry.plan);
  const currentIdx = chronologicalPlans.findIndex((p) => p.hash === plan.hash);
  const prevPlan =
    (currentIdx > 0 ? chronologicalPlans[currentIdx - 1] : undefined) ??
    [...chronologicalPlans].reverse().find((p) => p.hash !== plan.hash);

  return (
    <div className="min-h-0 flex-1 overflow-y-auto p-4 sm:p-5">
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[15px] font-semibold tracking-tight text-[var(--ink)]">{plan.document.goal}</h2>
              <Badge tone={isPendingPlan ? 'amber' : 'teal'}>
                {isPendingPlan ? 'Chờ duyệt' : planStatusLabel(plan.status)}
              </Badge>
            </div>
            <div className="font-mono-code mt-1 text-[11px] text-[var(--muted)] tabular-nums">
              hash: {shortSha(plan.hash)} · {plan.document.tasks.length} tasks
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {canDiff && prevPlan ? (
              <Button
                size="sm"
                variant="secondary"
                disabled={diffLoading}
                onClick={() => {
                  const seq = ++diffSeqRef.current;
                  setDiffError('');
                  setDiffLoading(true);
                  void client
                    .diffPlans(state.run_id, prevPlan.hash, plan.hash)
                    .then((res) => {
                      if (seq !== diffSeqRef.current) return;
                      setDiffText(JSON.stringify(res, null, 2));
                    })
                    .catch((err: unknown) => {
                      if (seq !== diffSeqRef.current) return;
                      setDiffText('');
                      setDiffError(err instanceof Error ? err.message : 'Không thể so sánh kế hoạch.');
                    })
                    .finally(() => {
                      if (seq !== diffSeqRef.current) return;
                      setDiffLoading(false);
                    });
                }}
              >
                <GitCompare className="h-3.5 w-3.5" /> {diffLoading ? 'Đang so sánh...' : 'So sánh với bản trước'}
              </Button>
            ) : null}

            {isPendingPlan && activeRun ? (
              <Button
                size="sm"
                variant="primary"
                disabled={isPending(approveKey)}
                onClick={() =>
                  void runAction(approveKey, async () => {
                    await client.sendCommand({ ApprovePlan: { plan_hash: plan.hash } }, activeRun);
                    if (!activeRun.state.synced_commit) {
                      try {
                        await syncRunHead(activeRun);
                      } catch {
                        // Non-fatal: user can retry from Tasks & Workers banner.
                      }
                    }
                    await refreshActive();
                    setActiveTab('workers');
                  })
                }
              >
                Duyệt và chạy
              </Button>
            ) : null}
          </div>
        </div>

        {errors[approveKey] ? (
          <div className="rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red-text)]">
            {errors[approveKey]}
          </div>
        ) : null}

        {diffError ? (
          <div className="rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red-text)]">
            {diffError}
          </div>
        ) : null}

        {diffText ? (
          <div className="rounded-xl border border-[var(--line)] bg-[var(--bg-dim)] p-3">
            <div className="mb-2 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
              So sánh kế hoạch (Diff)
            </div>
            <pre className="font-mono-code max-h-72 overflow-auto text-[11px] leading-relaxed text-[var(--ink)]">
              {diffText}
            </pre>
          </div>
        ) : null}

        {plan.document.tasks.map((t, i) => (
          <div key={t.id} className="rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="text-[13.5px] font-semibold tracking-tight text-[var(--ink)]">
                <span className="font-mono-code mr-1.5 text-[var(--muted)] tabular-nums">{i + 1}.</span>
                {t.objective}
              </div>
              <Badge tone="neutral" className="font-mono-code">
                {t.kind}
              </Badge>
            </div>

            {t.scope?.length ? (
              <div className="mt-2.5 flex flex-wrap gap-1.5">
                {t.scope.map((s) => (
                  <code
                    key={s}
                    className="font-mono-code rounded border border-[var(--teal-border)] bg-[var(--teal-soft)] px-1.5 py-0.5 text-[11px] text-[var(--teal-text)]"
                  >
                    {s}
                  </code>
                ))}
              </div>
            ) : null}

            {t.outOfScope?.length ? (
              <div className="mt-2 flex flex-wrap items-center gap-1.5">
                <span className="inline-flex items-center gap-1 text-[10.5px] font-medium text-[var(--muted)]">
                  <ShieldOff className="h-3 w-3" /> Ngoài phạm vi:
                </span>
                {t.outOfScope.map((s) => (
                  <code
                    key={s}
                    className="font-mono-code rounded border border-[var(--line)] bg-[var(--bg-dim)] px-1.5 py-0.5 text-[11px] text-[var(--muted)]"
                  >
                    {s}
                  </code>
                ))}
              </div>
            ) : null}

            {t.dependsOn?.length ? (
              <p className="font-mono-code mt-2 text-[11px] text-[var(--muted)]">
                Phụ thuộc: {t.dependsOn.join(', ')}
              </p>
            ) : null}

            {t.verify?.criteria?.length ? (
              <p className="mt-2 text-xs text-[var(--ink-secondary)]">
                Tiêu chí xác minh: {t.verify.criteria.join(' · ')}
              </p>
            ) : null}
          </div>
        ))}
      </div>
    </div>
  );
}
