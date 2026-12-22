import { useEffect, useState } from 'react';
import { FileCheck2, Send, Sparkles } from 'lucide-react';
import { Badge, Button, EmptyState, cn } from '../../components/ui';
import { ACTIVE_ATTEMPT_STATUSES } from '../../domain/drift';
import { renderSafeMarkdown } from '../../domain/markdown';
import { useCentral } from '../../state/store';

export function LeaderChat() {
  const {
    selectedRepo,
    activeRun,
    repos,
    prefs,
    previewReply,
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
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
        {!turns.length ? (
          <div className="my-auto">
            <EmptyState
              title="Trao đổi với Leader của repo này"
              description="Thảo luận ý tưởng, yêu cầu lập kế hoạch, hoặc chuyển sang Chạy ngay khi đã rõ mục tiêu."
            />
          </div>
        ) : null}

        {turns.map((turn) => (
          <div key={turn.attempt_id} className="flex flex-col gap-2">
            <div className="max-w-[82%] self-end rounded-xl rounded-tr-sm border border-[var(--indigo)] bg-[var(--indigo-soft)] px-3.5 py-2.5 text-[13px] whitespace-pre-wrap break-words">
              {turn.user}
            </div>
            {turn.reply ? (
              <div className="max-w-[92%] self-start rounded-xl rounded-tl-sm border border-[var(--line)] bg-[var(--surface)] px-4 py-3 text-[13px]">
                <div
                  className="md-body"
                  dangerouslySetInnerHTML={{ __html: renderSafeMarkdown(turn.reply) }}
                />
              </div>
            ) : null}
            {turn.error ? (
              <div className="rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red-text)]">
                {turn.error}
              </div>
            ) : null}
          </div>
        ))}

        {previewReply ? (
          <div className="max-w-[92%] self-start rounded-xl border border-dashed border-[var(--indigo)] bg-[var(--surface)] px-4 py-3 text-[13px]">
            <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--indigo-text)]">
              Leader đang soạn...
            </div>
            <div className="md-body" dangerouslySetInnerHTML={{ __html: renderSafeMarkdown(previewReply) }} />
          </div>
        ) : null}

        {activeRun && pendingPlanHash ? (
          <div className="rounded-xl border border-[var(--amber)] bg-[var(--amber-soft)] p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--amber-text)]">
                <FileCheck2 className="h-4 w-4" /> Có kế hoạch chờ duyệt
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
              <div className="mt-2.5 flex gap-2">
                <input
                  value={reviseNote}
                  onChange={(e) => setReviseNote(e.target.value)}
                  placeholder="Góp ý cần sửa trong kế hoạch..."
                  className="flex-1 rounded-lg border border-[var(--line-strong)] bg-[var(--surface)] px-3 py-1.5 text-xs text-[var(--ink)]"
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

      {errors[actionKey] ? (
        <div className="mx-5 mb-2 rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-1.5 text-xs text-[var(--red-text)]">
          {errors[actionKey]}
        </div>
      ) : null}

      <form
        className="mx-5 mb-4 rounded-xl border border-[var(--line-strong)] bg-[var(--surface)] p-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (!draft.trim()) return;
          void submit(planning ? 'plan' : mode === 'direct' && !inRun ? 'plan' : 'discuss', draft, mode === 'direct' && !inRun);
        }}
      >
        <textarea
          rows={2}
          value={draft}
          onChange={(e) => selectedRepo && setRepoDraft(selectedRepo, e.target.value)}
          placeholder="Bạn muốn trao đổi điều gì với Leader?"
          className="w-full resize-none bg-transparent px-2 py-1.5 text-[13px] text-[var(--ink)] outline-none placeholder:text-[var(--muted)]"
        />
        <div className="mt-1 flex flex-wrap items-center gap-2 border-t border-[var(--line)] pt-2">
          {!inRun && selectedRepo ? (
            <div className="inline-flex rounded-lg border border-[var(--line)] bg-[var(--bg)] p-0.5 text-[11px]">
              {(['plan', 'direct'] as const).map((m) => (
                <button
                  key={m}
                  type="button"
                  onClick={() => setRepoMode(selectedRepo, m)}
                  className={cn(
                    'rounded-md px-2.5 py-1 font-medium cursor-pointer',
                    mode === m ? 'bg-[var(--elevated)] text-[var(--ink)]' : 'text-[var(--muted)]',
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
  );
}
