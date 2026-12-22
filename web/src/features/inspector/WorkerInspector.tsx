import { AlertTriangle, MessageSquare } from 'lucide-react';
import { Badge, Button } from '../../components/ui';
import { collectDriftIssues, statusLabel } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function WorkerInspector({ attemptId }: { attemptId: string }) {
  const { activeRun, logs, artifacts, openInspector, client, runAction, isPending, errors, refreshActive } =
    useCentral();
  const state = activeRun?.state;
  const attempt = state?.attempts.find((a) => a.attempt_id === attemptId);
  const task = state?.tasks.find((t) => t.task_id === attempt?.task_id);

  if (!state || !attempt) {
    return <p className="text-xs text-[var(--muted)]">Không tìm thấy lượt làm việc.</p>;
  }

  const issue = collectDriftIssues(state).find(
    (i) => i.attempt?.attempt_id === attemptId || i.candidate?.attempt_id === attemptId,
  );
  const scopedArtifacts = artifacts.filter(
    (a) => a.attempt_id === attemptId || (!a.attempt_id && a.task_id === attempt.task_id),
  );
  const reviewKey = task ? `review:${task.task_id}` : '';

  return (
    <div className="flex flex-col gap-3 text-xs">
      <div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge tone="indigo">{statusLabel(attempt.status)}</Badge>
          {attempt.validity === 'stale' ? <Badge tone="red">Lỗi thời</Badge> : null}
          {attempt.validity === 'uncertain' ? <Badge tone="amber">Cần kiểm lại</Badge> : null}
        </div>
        {task ? <h3 className="mt-2 text-sm font-semibold">{task.objective}</h3> : null}
        <p className="font-mono-code mt-0.5 text-[10.5px] text-[var(--muted)]">{attempt.attempt_id}</p>
      </div>

      {issue ? (
        <Button variant="danger" size="sm" onClick={() => openInspector({ kind: 'drift', issue })}>
          <AlertTriangle className="h-3.5 w-3.5" /> Mở xử lý Drift
        </Button>
      ) : null}

      <div>
        <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
          Nhật ký ({logs.length})
        </div>
        <div className="font-mono-code flex max-h-64 flex-col gap-1 overflow-y-auto rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5 text-[11px] text-[var(--muted)]">
          {logs.length ? (
            logs.map((entry, idx) => (
              <div key={entry.seq ?? idx} className="break-words">
                {entry.detail || entry.kind || (entry.outcome ? statusLabel(entry.outcome) : '') || '(không có chi tiết)'}
              </div>
            ))
          ) : (
            <span>Chưa có nhật ký được ghi nhận.</span>
          )}
        </div>
      </div>

      {scopedArtifacts.length > 0 ? (
        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Kết quả / Artifacts ({scopedArtifacts.length})
          </div>
          <div className="flex flex-col gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5">
            {scopedArtifacts.map((a) => (
              <div key={a.id} className="flex items-center justify-between gap-2 text-[11px]">
                <span className="font-mono-code min-w-0 truncate">{a.path || a.kind}</span>
                <div className="flex shrink-0 items-center gap-1.5">
                  {a.path ? <Badge tone="neutral">{a.kind}</Badge> : null}
                  <span className="font-mono-code text-[var(--muted)]">{a.hash.slice(0, 10)}</span>
                </div>
              </div>
            ))}
          </div>
        </div>
      ) : null}

      {task && state.active_plan && state.leader_profile && state.control === 'Running' ? (
        <Button
          size="sm"
          disabled={isPending(reviewKey)}
          onClick={() =>
            void runAction(reviewKey, async () => {
              await client.requestLeaderReview(state.run_id, task.task_id, 'Rà soát tiến độ và tính hợp lệ');
              await refreshActive();
            })
          }
        >
          <MessageSquare className="h-3.5 w-3.5" /> Yêu cầu Leader xem lại
        </Button>
      ) : null}
      {reviewKey && errors[reviewKey] ? <p className="text-xs text-[var(--red-text)]">{errors[reviewKey]}</p> : null}
    </div>
  );
}
