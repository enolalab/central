import { MessageSquare } from 'lucide-react';
import { Badge, Button, EmptyState, cn } from '../../components/ui';
import { autoRestartBanner, collectDriftIssues, leaderAttemptIds, shortPath, statusLabel } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function TasksWorkersView() {
  const { activeRun, profiles, inspector, openInspector, setActiveTab } = useCentral();
  const state = activeRun?.state;

  if (!state || !state.tasks.length) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          title="Chưa có task nào"
          description="Khi kế hoạch được duyệt, danh sách task và các lượt worker song song sẽ xuất hiện tại đây."
        />
      </div>
    );
  }

  const leaderIds = leaderAttemptIds(state);
  const driftIssues = collectDriftIssues(state);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
        {state.tasks.map((task) => {
          const attempts = state.attempts
            .filter((a) => a.task_id === task.task_id && !leaderIds.has(a.attempt_id))
            .sort((a, b) => b.created_at - a.created_at);
          const banner = autoRestartBanner(task, state.drift_policy);
          const taskIssue = driftIssues.find((i) => i.task?.task_id === task.task_id);

          return (
            <div
              key={task.task_id}
              className={cn(
                'rounded-xl border bg-[var(--surface)] p-4',
                task.drift_blocked || taskIssue ? 'border-[var(--red-border)]' : 'border-[var(--line)]',
              )}
            >
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="min-w-0 flex-1">
                  <div className="text-[13.5px] font-semibold text-[var(--ink)]">{task.objective}</div>
                  <div className="mt-0.5 text-[11px] text-[var(--muted)]">
                    {task.kind} · sửa lỗi {task.repair_rounds_used}/{task.max_repair_rounds}
                  </div>
                </div>
                <Badge tone={task.status === 'Succeeded' ? 'teal' : task.drift_blocked ? 'red' : 'indigo'}>
                  {statusLabel(task.status)}
                </Badge>
              </div>

              {banner ? (
                <div
                  className={cn(
                    'mt-2.5 rounded-lg border px-2.5 py-1.5 text-xs font-semibold',
                    banner.blocked
                      ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
                      : 'border-[var(--amber)] bg-[var(--amber-soft)] text-[var(--amber-text)]',
                  )}
                >
                  {banner.text}
                </div>
              ) : null}

              {attempts.length > 0 ? (
                <div className="mt-3 flex flex-col gap-1.5">
                  {attempts.map((attempt, idx) => {
                    const prof = profiles.find((p) => p.profile_id === (attempt.profile_id ?? state.worker_profile));
                    const selected = inspector.kind === 'worker' && inspector.attemptId === attempt.attempt_id;
                    const firstPath = attempt.drifted_paths?.[0] ? shortPath(attempt.drifted_paths[0]) : '';
                    return (
                      <button
                        key={attempt.attempt_id}
                        type="button"
                        onClick={() => openInspector({ kind: 'worker', attemptId: attempt.attempt_id })}
                        className={cn(
                          'flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 text-left text-xs transition cursor-pointer',
                          selected
                            ? 'border-[var(--indigo)] bg-[var(--indigo-soft)]'
                            : 'border-[var(--line)] bg-[var(--bg)] hover:bg-[var(--elevated)]',
                        )}
                      >
                        <span className="font-semibold text-[var(--ink)]">
                          Lượt {attempts.length - idx}
                          {prof ? ` · ${prof.name}` : ''}
                        </span>
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Badge tone={attempt.status === 'Running' ? 'indigo' : attempt.status === 'Completed' ? 'teal' : 'neutral'}>
                            {statusLabel(attempt.status)}
                          </Badge>
                          {attempt.validity === 'stale' ? (
                            <Badge tone="red">Lỗi thời{firstPath ? ` · ${firstPath}` : ''}</Badge>
                          ) : attempt.validity === 'uncertain' ? (
                            <Badge tone="amber">Cần kiểm lại{firstPath ? ` · ${firstPath}` : ''}</Badge>
                          ) : null}
                        </div>
                      </button>
                    );
                  })}
                </div>
              ) : null}
            </div>
          );
        })}
      </div>

      <div className="flex items-center justify-between border-t border-[var(--line)] bg-[var(--surface)] px-5 py-2.5">
        <span className="text-xs text-[var(--muted)]">Cần trao đổi hướng xử lý với Leader của repo này?</span>
        <Button size="sm" variant="primary" onClick={() => setActiveTab('leader')}>
          <MessageSquare className="h-3.5 w-3.5" /> Mở Leader
        </Button>
      </div>
    </div>
  );
}
