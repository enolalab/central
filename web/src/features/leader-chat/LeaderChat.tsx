import { useEffect, useState } from 'react';
import { Brain, ChevronDown, ChevronRight, FileCheck2, MessageSquare, Send, Sparkles } from 'lucide-react';
import type { LeaderActivityView } from '../../api/types';
import { Badge, Button, EmptyState, StatusDot, cn } from '../../components/ui';
import { ACTIVE_ATTEMPT_STATUSES, shortSha } from '../../domain/drift';
import { renderSafeMarkdown } from '../../domain/markdown';
import { useCentral } from '../../state/store';

function ThinkingBlock({
  thinking,
  activities,
  streaming,
}: {
  thinking: string;
  activities: LeaderActivityView[];
  streaming: boolean;
}) {
  const [open, setOpen] = useState(false);
  const hasThinking = thinking.trim().length > 0;
  const hasActivities = activities.length > 0;
  if (!hasThinking && !hasActivities) return null;

  const label = streaming ? 'Đang suy luận...' : 'Suy luận (Thinking)';
  const countSuffix = hasActivities ? ` · ${activities.length} bước` : '';

  return (
    <div className="mb-2.5">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex items-center gap-1.5 rounded-md border border-[var(--line)] bg-[var(--bg-dim)] px-2 py-1 text-[11px] font-medium text-[var(--muted)] transition hover:border-[var(--line-strong)] hover:text-[var(--ink)] cursor-pointer"
      >
        {open ? <ChevronDown className="h-3 w-3 shrink-0" /> : <ChevronRight className="h-3 w-3 shrink-0" />}
        <Brain className="h-3 w-3 shrink-0" />
        <span>
          {label}
          {countSuffix}
        </span>
        {streaming ? <StatusDot tone="indigo" pulse /> : null}
      </button>

      {open ? (
        <div className="mt-2 flex flex-col gap-2">
          {hasActivities ? (
            <div className="flex flex-col gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-2">
              {activities.map((act) => {
                const dotTone =
                  act.status === 'completed' ? 'teal' : act.status === 'failed' ? 'red' : 'indigo';
                return (
                  <div key={act.id} className="flex items-center gap-2 text-[11px]">
                    <StatusDot tone={dotTone} pulse={dotTone === 'indigo'} />
                    <span className="font-mono-code min-w-0 flex-1 truncate text-[var(--ink-secondary)]">
                      {act.title || act.kind || act.id}
                    </span>
                    <span className="shrink-0 text-[10px] text-[var(--muted)]">{act.status}</span>
                  </div>
                );
              })}
            </div>
          ) : null}

          {hasThinking ? (
            <div className="max-h-72 overflow-y-auto rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-3 text-xs leading-relaxed text-[var(--ink-secondary)] whitespace-pre-wrap break-words">
              {thinking}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function LeaderChat() {
  const {
    selectedRepo,
    activeRun,
    repos,
    prefs,
    previewState,
    errors,
    client,
    setRepoDraft,
    setRepoMode,
    setActiveTab,
    runAction,
    isPending,
    refreshActive,
    refreshAllRuns,
    selectRun,
    startNewDraft,
    syncRunHead,
    setModal,
    token,
  } = useCentral();

  const [reviseOpen, setReviseOpen] = useState(false);
  const [reviseNote, setReviseNote] = useState('');

  useEffect(() => {
    setReviseOpen(false);
    setReviseNote('');
  }, [activeRun?.state.run_id]);

  const repoPref = selectedRepo ? prefs.repos[selectedRepo] : undefined;
  const draft = repoPref?.draft ?? '';
  const mode = repoPref?.mode ?? 'plan';
  const turns = activeRun?.state.leader_discussion ?? [];
  const latestTurn = turns.at(-1);
  const waitingLeader = Boolean(
    activeRun?.state.control === 'Running' && latestTurn?.status && ACTIVE_ATTEMPT_STATUSES.has(latestTurn.status),
  );
  const planning = Boolean(
    latestTurn &&
      (latestTurn.intent === 'plan' || latestTurn.intent === 'revise') &&
      !activeRun?.state.pending_plan &&
      !latestTurn.proposal,
  );
  const inRun = Boolean(activeRun?.state.active_plan || activeRun?.state.pending_plan || turns.length > 0);
  const isNewDraft = Boolean(selectedRepo && repos[selectedRepo]?.newDraft);
  const runControl = !isNewDraft ? activeRun?.state.control : undefined;
  const needsResume = runControl === 'Paused' || runControl === 'AwaitingResume';
  const isStopped = runControl === 'Stopped' || runControl === 'Completed';
  const activeHolds = !isNewDraft ? (activeRun?.state.holds ?? []) : [];
  const actionKey = `chat:${selectedRepo || 'none'}`;
  const pendingPlanHash = activeRun?.state.pending_plan ?? null;
  const approveKey = pendingPlanHash ? `approve:${pendingPlanHash}` : null;
  const approveError = approveKey ? errors[approveKey] : undefined;

  const submit = async (intent: 'discuss' | 'plan' | 'revise', bodyText: string, assume = false) => {
    if (waitingLeader || isPending(actionKey)) return;
    if (!token) {
      setModal('connect');
      return;
    }
    if (!selectedRepo) {
      setModal('add-repo');
      return;
    }
    const text = bodyText.trim();
    if (!text) return;

    await runAction(actionKey, async () => {
      let runId = activeRun?.state.run_id ?? '';
      if (!runId || repos[selectedRepo]?.newDraft) {
        const created = await client.sendCommand({
          CreateRun: { goal: text, repository: selectedRepo },
        });
        const nextRunId = typeof created?.run_id === 'string' ? created.run_id.trim() : '';
        if (!nextRunId) {
          throw new Error('Không nhận được mã run mới từ máy chủ.');
        }
        runId = nextRunId;
        const leaderId = repoPref?.defaultLeaderProfileId;
        const workerId = repoPref?.defaultWorkerProfileId;
        if (leaderId) await client.setRunProfile(runId, 'leader', leaderId);
        if (workerId) await client.setRunProfile(runId, 'worker', workerId);
        await refreshAllRuns();
        selectRun(selectedRepo, runId);
      }
      await client.postLeaderChat(runId, { body: text, intent, assume });
      setRepoDraft(selectedRepo, '');
      setReviseOpen(false);
      setReviseNote('');
      await refreshActive();
    });
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 sm:px-6">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-4">
          {!turns.length ? (
            <div className="py-12">
              <EmptyState
                icon={<MessageSquare className="h-5 w-5" />}
                title="Trao đổi với Leader của repo này"
                description="Thảo luận ý tưởng, yêu cầu lập kế hoạch, hoặc chuyển sang Chạy ngay khi đã rõ mục tiêu."
              />
            </div>
          ) : null}

          {turns.map((turn) => (
            <div key={turn.attempt_id} className="flex flex-col gap-2.5">
              <div className="max-w-[82%] self-end rounded-xl rounded-tr-sm border border-[var(--indigo-border)] bg-[var(--indigo-soft)] px-3.5 py-2.5 text-[13.5px] leading-relaxed whitespace-pre-wrap break-words text-[var(--ink)]">
                {turn.user}
              </div>
              {turn.reply || turn.thinking || (turn.activities && turn.activities.length > 0) ? (
                <div className="max-w-[96%] self-start rounded-xl rounded-tl-sm border border-[var(--line)] bg-[var(--surface)] px-4 py-3.5">
                  <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
                    Leader
                  </div>
                  <ThinkingBlock
                    thinking={turn.thinking ?? ''}
                    activities={turn.activities ?? []}
                    streaming={false}
                  />
                  {turn.reply ? (
                    <div
                      className="md-body"
                      dangerouslySetInnerHTML={{ __html: renderSafeMarkdown(turn.reply) }}
                    />
                  ) : null}
                </div>
              ) : null}
              {turn.error ? (
                <div className="rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red-text)]">
                  {turn.error}
                </div>
              ) : null}
            </div>
          ))}

          {waitingLeader ||
          previewState.text ||
          previewState.thinking ||
          previewState.activities.length > 0 ? (
            <div className="max-w-[96%] self-start rounded-xl border border-dashed border-[var(--indigo-border)] bg-[var(--surface)] px-4 py-3.5">
              <div className="mb-1.5 flex items-center gap-2 text-[10px] font-bold uppercase tracking-wider text-[var(--indigo-text)]">
                <StatusDot tone="indigo" pulse />
                <span>Leader đang soạn...</span>
              </div>
              <ThinkingBlock
                thinking={previewState.thinking}
                activities={previewState.activities}
                streaming
              />
              {previewState.text ? (
                <div className="md-body" dangerouslySetInnerHTML={{ __html: renderSafeMarkdown(previewState.text) }} />
              ) : null}
            </div>
          ) : null}

          {activeRun && pendingPlanHash ? (
            <div className="rounded-xl border border-[var(--amber-border)] bg-[var(--amber-soft)] p-4">
              <div className="flex flex-wrap items-center justify-between gap-2.5">
                <div className="flex flex-wrap items-center gap-2">
                  <FileCheck2 className="h-4 w-4 text-[var(--amber-text)]" />
                  <span className="text-[13px] font-semibold text-[var(--amber-text)]">Có kế hoạch chờ duyệt</span>
                  <code className="font-mono-code rounded border border-[var(--amber-border)] bg-[var(--bg-dim)] px-1.5 py-0.5 text-[10.5px] text-[var(--ink-secondary)]">
                    {shortSha(pendingPlanHash)}
                  </code>
                </div>
                <div className="flex flex-wrap gap-2">
                  <Button size="sm" variant="secondary" onClick={() => setActiveTab('plan')}>
                    Xem chi tiết
                  </Button>
                  <Button size="sm" variant="secondary" onClick={() => setReviseOpen((v) => !v)}>
                    Yêu cầu sửa
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={waitingLeader || isPending(`approve:${pendingPlanHash}`)}
                    onClick={() =>
                      void runAction(`approve:${pendingPlanHash}`, async () => {
                        await client.sendCommand({ ApprovePlan: { plan_hash: pendingPlanHash } }, activeRun);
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
                </div>
              </div>
              {reviseOpen ? (
                <div className="mt-3 flex gap-2">
                  <input
                    value={reviseNote}
                    onChange={(e) => setReviseNote(e.target.value)}
                    placeholder="Góp ý cần sửa trong kế hoạch..."
                    className="flex-1 rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] px-3 py-1.5 text-xs text-[var(--ink)] placeholder:text-[var(--muted)]"
                  />
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={!reviseNote.trim() || waitingLeader || isPending(actionKey)}
                    onClick={() => void submit('revise', reviseNote)}
                  >
                    Gửi góp ý
                  </Button>
                </div>
              ) : null}
              {approveError ? (
                <div className="mt-2.5 rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-1.5 text-xs text-[var(--red-text)]">
                  {approveError}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      </div>

      <div className="px-4 pb-4 pt-2 sm:px-6">
        <div className="mx-auto w-full max-w-3xl">
          {needsResume && activeRun ? (
            <div className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--amber-border)] bg-[var(--amber-soft)] px-3 py-2 text-xs text-[var(--amber-text)]">
              <span>
                Run đang tạm dừng (chờ tiếp tục sau khi daemon khởi động lại). Bấm Tiếp tục để trò chuyện với Leader.
              </span>
              <Button
                size="sm"
                variant="primary"
                disabled={isPending(`control:${activeRun.state.run_id}`)}
                onClick={() =>
                  void runAction(`control:${activeRun.state.run_id}`, async () => {
                    await client.sendCommand('Resume', activeRun);
                    await refreshActive();
                  })
                }
              >
                Tiếp tục run
              </Button>
            </div>
          ) : isStopped && selectedRepo ? (
            <div className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--line-strong)] bg-[var(--surface)] px-3 py-2 text-xs text-[var(--ink-secondary)]">
              <span>Run này đã dừng. Hãy tạo Việc mới để bắt đầu cuộc trao đổi mới với Leader.</span>
              <Button size="sm" variant="primary" onClick={() => startNewDraft(selectedRepo)}>
                Tạo việc mới
              </Button>
            </div>
          ) : activeHolds.length > 0 ? (
            <div className="mb-2 rounded-lg border border-[var(--amber-border)] bg-[var(--amber-soft)] px-3 py-2 text-xs text-[var(--amber-text)]">
              Run đang tạm giữ ({activeHolds.join(', ')}). Hãy xử lý mục đang chờ trước khi gửi tin cho Leader.
            </div>
          ) : null}

          {errors[actionKey] ? (
            <div className="mb-2 rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-1.5 text-xs text-[var(--red-text)]">
              {errors[actionKey]}
            </div>
          ) : null}

          <form
            className="rounded-xl border border-[var(--line-strong)] bg-[var(--surface)] p-2.5 transition focus-within:border-[var(--indigo)]"
            onSubmit={(e) => {
              e.preventDefault();
              if (!draft.trim()) return;
              void submit(
                planning ? 'plan' : mode === 'direct' && !inRun ? 'plan' : 'discuss',
                draft,
                mode === 'direct' && !inRun,
              );
            }}
          >
            <textarea
              rows={2}
              value={draft}
              onChange={(e) => selectedRepo && setRepoDraft(selectedRepo, e.target.value)}
              placeholder="Bạn muốn trao đổi điều gì với Leader?"
              className="w-full resize-none bg-transparent px-2 py-1 text-[13.5px] leading-relaxed text-[var(--ink)] outline-none placeholder:text-[var(--muted)]"
            />
            <div className="mt-1.5 flex flex-wrap items-center gap-2 border-t border-[var(--line)] pt-2">
              {!inRun && selectedRepo ? (
                <div className="inline-flex rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-0.5 text-[11px]">
                  {(['plan', 'direct'] as const).map((m) => (
                    <button
                      key={m}
                      type="button"
                      onClick={() => setRepoMode(selectedRepo, m)}
                      className={cn(
                        'rounded-md border px-2.5 py-1 transition cursor-pointer',
                        mode === m
                          ? 'border-[var(--line-strong)] bg-[var(--surface)] font-semibold text-[var(--ink)] shadow-xs'
                          : 'border-transparent font-medium text-[var(--muted)] hover:text-[var(--ink)]',
                      )}
                    >
                      {m === 'plan' ? 'Trao đổi' : 'Chạy ngay'}
                    </button>
                  ))}
                </div>
              ) : null}
              {planning ? <Badge tone="indigo">Đang lập kế hoạch</Badge> : null}
              <div className="flex-1" />
              {!activeRun?.state.active_plan && turns.length > 0 && !planning ? (
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={waitingLeader || isPending(actionKey)}
                  onClick={() => void submit('plan', draft.trim() || 'Lập kế hoạch từ cuộc trao đổi')}
                >
                  <Sparkles className="h-3.5 w-3.5" /> Lập kế hoạch
                </Button>
              ) : null}
              {planning ? (
                <>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={waitingLeader || isPending(actionKey)}
                    onClick={() => void submit('discuss', draft.trim() || 'Quay lại thảo luận về yêu cầu này')}
                  >
                    Quay lại thảo luận
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={waitingLeader || isPending(actionKey)}
                    onClick={() => void submit('plan', draft.trim() || 'Lập ngay với giả định hợp lý', true)}
                  >
                    Lập ngay với giả định
                  </Button>
                </>
              ) : null}
              <Button
                type="submit"
                size="sm"
                variant="primary"
                disabled={!draft.trim() || waitingLeader || isPending(actionKey)}
              >
                <Send className="h-3.5 w-3.5" /> {waitingLeader ? 'Đang chờ...' : 'Gửi'}
              </Button>
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
