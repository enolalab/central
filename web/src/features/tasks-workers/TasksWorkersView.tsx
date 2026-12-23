import { useState } from 'react';
import { AlertTriangle, CheckCircle2, GitBranch, Layers, MessageSquare, UserCog, XCircle } from 'lucide-react';
import { Badge, Button, EmptyState, cn } from '../../components/ui';
import {
  autoRestartBanner,
  collectDriftIssues,
  leaderAttemptIds,
  shortPath,
  shortSha,
  statusLabel,
} from '../../domain/drift';
import { useCentral } from '../../state/store';

export function TasksWorkersView() {
  const {
    activeRun,
    profiles,
    inspector,
    openInspector,
    setActiveTab,
    client,
    syncRunHead,
    runAction,
    isPending,
    errors,
    refreshActive,
  } = useCentral();
  const [failTaskId, setFailTaskId] = useState<string | null>(null);
  const [failNote, setFailNote] = useState('');
  const state = activeRun?.state;

  if (!state || !state.tasks.length) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          icon={<Layers className="h-5 w-5" />}
          title="Chưa có task nào"
          description="Khi kế hoạch được duyệt, danh sách task và các lượt worker song song sẽ xuất hiện tại đây."
        />
      </div>
    );
  }

  const leaderIds = leaderAttemptIds(state);
  const driftIssues = collectDriftIssues(state);
  const blockedCount = state.tasks.filter((t) => t.drift_blocked).length;
  const queuedWorkers = state.attempts.filter((a) => !leaderIds.has(a.attempt_id) && a.status === 'Queued');
  const needsCommitSync =
    queuedWorkers.length > 0 &&
    state.control === 'Running' &&
    state.holds.length === 0 &&
    state.synced_commit === null;
  const needsWorkerProfile =
    queuedWorkers.length > 0 && !state.worker_profile && state.tasks.some((t) => !t.profile_id);
  const syncKey = `sync:${state.run_id}`;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto p-4 sm:p-5">
        <div className="mx-auto flex w-full max-w-4xl flex-col gap-3">
          {needsCommitSync && activeRun ? (
            <div className="flex flex-col gap-2 rounded-xl border border-[var(--amber-border)] bg-[var(--amber-soft)] px-4 py-3 text-xs text-[var(--amber-text)]">
              <div className="flex flex-wrap items-center justify-between gap-2.5">
                <div className="flex items-center gap-2 font-semibold">
                  <GitBranch className="h-4 w-4 shrink-0" />
                  <span>
                    Có {queuedWorkers.length} worker đang xếp hàng chờ đồng bộ commit nền
                    {state.world_state?.head_ref ? ` (HEAD ${shortSha(state.world_state.head_ref).slice(0, 7)})` : ''}{' '}
                    để tạo worktree.
                  </span>
                </div>
                <Button
                  size="sm"
                  variant="primary"
                  disabled={isPending(syncKey)}
                  onClick={() =>
                    void runAction(syncKey, async () => {
                      const ok = await syncRunHead(activeRun);
                      if (!ok) {
                        throw new Error('Không tìm thấy commit HEAD của repository để đồng bộ.');
                      }
                      await refreshActive();
                    })
                  }
                >
                  {isPending(syncKey) ? 'Đang đồng bộ...' : 'Đồng bộ HEAD & chạy ngay'}
                </Button>
              </div>
              {errors[syncKey] ? <p className="text-[var(--red-text)]">{errors[syncKey]}</p> : null}
            </div>
          ) : null}

          {needsWorkerProfile ? (
            <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl border border-[var(--amber-border)] bg-[var(--amber-soft)] px-4 py-3 text-xs text-[var(--amber-text)]">
              <div className="flex items-center gap-2 font-semibold">
                <UserCog className="h-4 w-4 shrink-0" />
                <span>Chưa chọn Worker mặc định cho repo — chọn Worker trong Mặc định Repository để bắt đầu chạy.</span>
              </div>
              <Button size="sm" variant="secondary" onClick={() => openInspector({ kind: 'repo-defaults' })}>
                Chọn Worker
              </Button>
            </div>
          ) : null}

          {driftIssues.length > 0 ? (
            <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl border border-[var(--red-border)] bg-[var(--red-soft)] px-4 py-3 text-xs text-[var(--red-text)]">
              <div className="flex items-center gap-2 font-semibold">
                <AlertTriangle className="h-4 w-4 shrink-0" />
                <span>
                  {blockedCount > 0
                    ? `${blockedCount} task bị chặn do Drift · ${driftIssues.length} mục cần kiểm tra`
                    : `Phát hiện ${driftIssues.length} mục Drift cần kiểm tra tính hợp lệ`}
                </span>
              </div>
              <Button size="sm" variant="danger" onClick={() => openInspector({ kind: 'drift-overview' })}>
                Xử lý Drift ngay
              </Button>
            </div>
          ) : null}

          {state.tasks.map((task) => {
            const attempts = state.attempts
              .filter((a) => a.task_id === task.task_id && !leaderIds.has(a.attempt_id))
              .sort((a, b) => b.created_at - a.created_at);
            const banner = autoRestartBanner(task, state.drift_policy);
            const taskIssue = driftIssues.find((i) => i.task?.task_id === task.task_id);
            const deps = [...(task.depends_on ?? []), ...(task.data_depends_on ?? [])];

            return (
              <div
                key={task.task_id}
                className={cn(
                  'rounded-xl border bg-[var(--surface)] p-4 transition',
                  task.drift_blocked || taskIssue ? 'border-[var(--red-border)]' : 'border-[var(--line)]',
                )}
              >
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="text-[13.5px] font-semibold tracking-tight text-[var(--ink)]">{task.objective}</div>
                    <div className="mt-1 flex flex-wrap items-center gap-2 text-[11px] text-[var(--muted)] tabular-nums">
                      <span className="font-mono-code">{task.kind}</span>
                      <span>·</span>
                      <span>
                        sửa lỗi {task.repair_rounds_used}/{task.max_repair_rounds}
                      </span>
                      {deps.length > 0 ? (
                        <>
                          <span>·</span>
                          <span className="font-mono-code">phụ thuộc: {deps.join(', ')}</span>
                        </>
                      ) : null}
                    </div>
                  </div>
                  <Badge
                    tone={
                      task.status === 'Succeeded'
                        ? 'teal'
                        : task.status === 'AwaitingVerification'
                          ? 'amber'
                          : task.drift_blocked
                            ? 'red'
                            : 'indigo'
                    }
                  >
                    {statusLabel(task.status)}
                  </Badge>
                </div>

                {task.status === 'AwaitingVerification' && task.sealed_candidate && activeRun ? (
                  <div className="mt-3 rounded-lg border border-[var(--amber-border)] bg-[var(--amber-soft)] p-3 text-xs">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="min-w-0 flex-1">
                        <div className="font-semibold text-[var(--amber-text)]">
                          Chờ xác minh kết quả (AwaitingVerification)
                        </div>
                        {task.verify?.criteria?.length ? (
                          <p className="mt-0.5 text-[11px] text-[var(--ink-secondary)]">
                            Tiêu chí: {task.verify.criteria.join(' · ')}
                          </p>
                        ) : null}
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Button
                          size="sm"
                          variant="primary"
                          disabled={isPending(`verdict:${task.task_id}`)}
                          onClick={() => {
                            const seal = task.sealed_candidate!;
                            void runAction(`verdict:${task.task_id}`, async () => {
                              await client.submitVerdict(activeRun.state.run_id, {
                                task: task.task_id,
                                attempt: seal.attempt_id,
                                verdict: {
                                  version: 1,
                                  subjectHash: seal.candidate_hash,
                                  criteriaHash: seal.criteria_hash,
                                  outcome: 'pass',
                                  evidenceIds: [seal.input_hash, seal.candidate_hash],
                                  findings: 'Đã nghiệm thu đạt tiêu chí xác minh.',
                                },
                                context: {
                                  verifierThread: 'user-web-review',
                                  environment: 'central-web',
                                  checkRefs: ['manual-review'],
                                  failedCriteria: [],
                                  verifierWroteTrackedSource: false,
                                  taintedEvidence: [],
                                  sameSessionOverride: false,
                                },
                              });
                              setFailTaskId(null);
                              setFailNote('');
                              await refreshActive();
                            });
                          }}
                        >
                          <CheckCircle2 className="h-3.5 w-3.5" /> Đạt (Pass)
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={isPending(`verdict:${task.task_id}`)}
                          onClick={() => {
                            setFailTaskId((prev) => (prev === task.task_id ? null : task.task_id));
                            setFailNote('');
                          }}
                        >
                          <XCircle className="h-3.5 w-3.5" /> Chưa đạt (Fail)
                        </Button>
                      </div>
                    </div>

                    {failTaskId === task.task_id ? (
                      <div className="mt-2.5 flex flex-wrap gap-2">
                        <input
                          value={failNote}
                          onChange={(e) => setFailNote(e.target.value)}
                          placeholder="Ghi lý do chưa đạt để worker sửa lại..."
                          className="min-w-0 flex-1 rounded-md border border-[var(--line-strong)] bg-[var(--bg-dim)] px-2.5 py-1.5 text-xs text-[var(--ink)] placeholder:text-[var(--muted)]"
                        />
                        <Button
                          size="sm"
                          variant="danger"
                          disabled={!failNote.trim() || isPending(`verdict:${task.task_id}`)}
                          onClick={() => {
                            const seal = task.sealed_candidate!;
                            const reason = failNote.trim();
                            void runAction(`verdict:${task.task_id}`, async () => {
                              await client.submitVerdict(activeRun.state.run_id, {
                                task: task.task_id,
                                attempt: seal.attempt_id,
                                verdict: {
                                  version: 1,
                                  subjectHash: seal.candidate_hash,
                                  criteriaHash: seal.criteria_hash,
                                  outcome: 'fail',
                                  evidenceIds: [seal.input_hash, seal.candidate_hash],
                                  findings: reason,
                                },
                                context: {
                                  verifierThread: 'user-web-review',
                                  environment: 'central-web',
                                  checkRefs: ['manual-review'],
                                  failedCriteria: [task.verify?.criteria?.[0] || 'Chưa đạt tiêu chí xác minh'],
                                  verifierWroteTrackedSource: false,
                                  taintedEvidence: [],
                                  sameSessionOverride: false,
                                },
                              });
                              setFailTaskId(null);
                              setFailNote('');
                              await refreshActive();
                            });
                          }}
                        >
                          Gửi kết luận chưa đạt
                        </Button>
                      </div>
                    ) : null}
                    {errors[`verdict:${task.task_id}`] ? (
                      <p className="mt-2 text-xs text-[var(--red-text)]">{errors[`verdict:${task.task_id}`]}</p>
                    ) : null}
                  </div>
                ) : null}

                {banner ? (
                  <div
                    className={cn(
                      'mt-3 rounded-lg border px-3 py-2 text-xs font-semibold tabular-nums',
                      banner.blocked
                        ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
                        : 'border-[var(--amber-border)] bg-[var(--amber-soft)] text-[var(--amber-text)]',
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
                            'flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 text-left text-xs transition duration-100 ease-out cursor-pointer',
                            selected
                              ? 'border-[var(--indigo)] bg-[var(--indigo-soft)]'
                              : 'border-[var(--line)] bg-[var(--bg-dim)] hover:border-[var(--line-strong)] hover:bg-[var(--elevated)]',
                          )}
                        >
                          <div className="flex min-w-0 items-center gap-2">
                            <span className="font-semibold tabular-nums text-[var(--ink)]">
                              Lượt {attempts.length - idx}
                              {prof ? ` · ${prof.name}` : ''}
                            </span>
                            <span className="hidden sm:inline font-mono-code text-[10.5px] text-[var(--muted)]">
                              {attempt.attempt_id.slice(0, 8)}
                            </span>
                          </div>
                          {/* Dual-axis status: Execution Status × Drift Validity */}
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge
                              tone={
                                attempt.status === 'Running'
                                  ? 'indigo'
                                  : attempt.status === 'Completed'
                                    ? 'teal'
                                    : attempt.status === 'Failed'
                                      ? 'red'
                                      : 'neutral'
                              }
                            >
                              {statusLabel(attempt.status)}
                            </Badge>
                            {attempt.validity === 'stale' ? (
                              <Badge tone="red" className="font-mono-code">
                                Lỗi thời{firstPath ? ` · ${firstPath}` : ''}
                              </Badge>
                            ) : attempt.validity === 'uncertain' ? (
                              <Badge tone="amber" className="font-mono-code">
                                Cần kiểm lại{firstPath ? ` · ${firstPath}` : ''}
                              </Badge>
                            ) : (
                              <Badge tone="teal">Hợp lệ</Badge>
                            )}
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
