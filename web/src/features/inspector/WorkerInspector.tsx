import { useEffect, useState } from 'react';
import { AlertTriangle, FileText, MessageSquare, X } from 'lucide-react';
import { Badge, Button, cn } from '../../components/ui';
import { collectDriftIssues, statusLabel } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function WorkerInspector({ attemptId }: { attemptId: string }) {
  const { activeRun, logs, artifacts, openInspector, client, runAction, isPending, errors, refreshActive } =
    useCentral();
  const [selectedArtifactId, setSelectedArtifactId] = useState<string | null>(null);
  const [artifactContent, setArtifactContent] = useState('');
  const [artifactLoading, setArtifactLoading] = useState(false);
  const [artifactErr, setArtifactErr] = useState('');

  const state = activeRun?.state;
  const runId = state?.run_id ?? '';
  const attempt = state?.attempts.find((a) => a.attempt_id === attemptId);
  const task = state?.tasks.find((t) => t.task_id === attempt?.task_id);

  useEffect(() => {
    setSelectedArtifactId(null);
    setArtifactContent('');
    setArtifactErr('');
    setArtifactLoading(false);
  }, [runId, attemptId]);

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

  const openArtifact = (artifactId: string) => {
    if (selectedArtifactId === artifactId) {
      setSelectedArtifactId(null);
      setArtifactContent('');
      setArtifactErr('');
      return;
    }
    setSelectedArtifactId(artifactId);
    setArtifactContent('');
    setArtifactErr('');
    setArtifactLoading(true);
    void client
      .getArtifactContent(state.run_id, artifactId, { offset: 0, limit: 32768 })
      .then((res) => {
        const raw =
          typeof res.content_text === 'string'
            ? res.content_text
            : res.content_hex
              ? `[binary hex]\n${res.content_hex}`
              : '';
        setArtifactContent(raw);
      })
      .catch((err: unknown) => {
        setArtifactErr(err instanceof Error ? err.message : 'Không thể đọc nội dung artifact.');
      })
      .finally(() => {
        setArtifactLoading(false);
      });
  };

  return (
    <div className="flex flex-col gap-3.5 text-xs">
      <div className="rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-3">
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge tone={attempt.status === 'Running' ? 'indigo' : attempt.status === 'Completed' ? 'teal' : 'neutral'}>
            {statusLabel(attempt.status)}
          </Badge>
          {attempt.validity === 'stale' ? <Badge tone="red">Lỗi thời</Badge> : null}
          {attempt.validity === 'uncertain' ? <Badge tone="amber">Cần kiểm lại</Badge> : null}
          {attempt.validity === 'valid' ? <Badge tone="teal">Hợp lệ</Badge> : null}
        </div>
        {task ? <h3 className="mt-2 text-[13.5px] font-semibold leading-snug text-[var(--ink)]">{task.objective}</h3> : null}
        <p className="font-mono-code mt-1 text-[10.5px] text-[var(--muted)] tabular-nums">{attempt.attempt_id}</p>
      </div>

      {issue ? (
        <Button variant="danger" size="sm" onClick={() => openInspector({ kind: 'drift', issue })}>
          <AlertTriangle className="h-3.5 w-3.5" /> Mở xử lý Drift
        </Button>
      ) : null}

      <div>
        <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)] tabular-nums">
          Nhật ký ({logs.length})
        </div>
        <div className="font-mono-code flex max-h-64 flex-col gap-1 overflow-y-auto rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-2.5 text-[11px] leading-relaxed text-[var(--ink-secondary)]">
          {logs.length ? (
            logs.map((entry, idx) => (
              <div key={entry.seq ?? idx} className="break-words">
                {entry.detail || entry.kind || (entry.outcome ? statusLabel(entry.outcome) : '') || '(không có chi tiết)'}
              </div>
            ))
          ) : (
            <span className="text-[var(--muted)]">Chưa có nhật ký được ghi nhận.</span>
          )}
        </div>
      </div>

      {scopedArtifacts.length > 0 ? (
        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)] tabular-nums">
            Kết quả / Artifacts ({scopedArtifacts.length})
          </div>
          <div className="flex flex-col gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-2">
            {scopedArtifacts.map((a) => {
              const active = selectedArtifactId === a.id;
              return (
                <button
                  key={a.id}
                  type="button"
                  onClick={() => openArtifact(a.id)}
                  className={cn(
                    'flex w-full items-center justify-between gap-2 rounded-md border px-2.5 py-1.5 text-left text-[11px] transition cursor-pointer',
                    active
                      ? 'border-[var(--indigo-border)] bg-[var(--indigo-soft)] text-[var(--ink)]'
                      : 'border-transparent hover:bg-[var(--elevated)] text-[var(--ink-secondary)]',
                  )}
                >
                  <span className="font-mono-code flex min-w-0 items-center gap-1.5 truncate">
                    <FileText className="h-3 w-3 shrink-0 text-[var(--muted)]" />
                    <span className="truncate">{a.path || a.kind}</span>
                  </span>
                  <div className="flex shrink-0 items-center gap-1.5">
                    {a.path ? <Badge tone="neutral">{a.kind}</Badge> : null}
                    <span className="font-mono-code text-[var(--muted)] tabular-nums">{a.hash.slice(0, 10)}</span>
                  </div>
                </button>
              );
            })}
          </div>

          {selectedArtifactId ? (
            <div className="mt-2 rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)]">
              <div className="flex items-center justify-between border-b border-[var(--line)] px-2.5 py-1.5">
                <span className="font-mono-code text-[10.5px] font-semibold text-[var(--ink-secondary)]">
                  Nội dung artifact
                </span>
                <button
                  type="button"
                  aria-label="Đóng nội dung artifact"
                  onClick={() => {
                    setSelectedArtifactId(null);
                    setArtifactContent('');
                    setArtifactErr('');
                  }}
                  className="rounded p-0.5 text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)] cursor-pointer"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
              {artifactLoading ? (
                <p className="p-2.5 text-[11px] text-[var(--muted)]">Đang tải nội dung...</p>
              ) : artifactErr ? (
                <p className="p-2.5 text-[11px] text-[var(--red-text)]">{artifactErr}</p>
              ) : (
                <pre className="font-mono-code max-h-60 overflow-auto p-2.5 text-[11px] leading-relaxed text-[var(--ink)] whitespace-pre-wrap break-words">
                  {artifactContent || '(trống)'}
                </pre>
              )}
            </div>
          ) : null}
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
