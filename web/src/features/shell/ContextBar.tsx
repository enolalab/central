import { Coins, GitBranch, Menu, PanelRightClose, PanelRightOpen, Play, Square } from 'lucide-react';
import { Badge, Button } from '../../components/ui';
import { collectDriftIssues, shortSha } from '../../domain/drift';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

export function ContextBar({
  onOpenMobileSidebar,
}: {
  onOpenMobileSidebar?: () => void;
}) {
  const {
    selectedRepo,
    activeRun,
    repos,
    profiles,
    prefs,
    centerView,
    inspector,
    openInspector,
    closeInspector,
    setModal,
    client,
    runAction,
    isPending,
    refreshActive,
  } = useCentral();

  if (centerView === 'attention') {
    return (
      <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--line)] bg-[var(--surface)] px-4">
        <div className="flex min-w-0 items-center gap-2">
          <button
            type="button"
            onClick={onOpenMobileSidebar}
            aria-label="Mở danh sách repo"
            className="inline-flex md:hidden h-8 w-8 items-center justify-center rounded-md border border-[var(--line-strong)] bg-[var(--bg)] text-[var(--ink)] hover:bg-[var(--elevated)] cursor-pointer"
          >
            <Menu className="h-4 w-4" />
          </button>
          <span className="truncate text-[13.5px] font-semibold tracking-tight">
            Hàng đợi cần bạn xử lý (toàn cục)
          </span>
        </div>
      </header>
    );
  }

  const repo = selectedRepo ? repos[selectedRepo] : undefined;
  const runIdx = activeRun && repo ? repo.runIds.indexOf(activeRun.state.run_id) + 1 : 0;
  const leaderId =
    activeRun?.state.leader_profile ??
    (selectedRepo ? prefs.repos[selectedRepo]?.defaultLeaderProfileId : undefined) ??
    null;
  const leader = profiles.find((p) => p.profile_id === leaderId);
  const access = repo?.leaderAccess;
  const driftCount = collectDriftIssues(activeRun?.state).length;
  const world = activeRun?.state.world_state;
  const tokens = activeRun?.state.usage?.total_tokens || activeRun?.state.usage?.observed_tokens || 0;
  const inspectorOpen = inspector.kind !== 'none';

  return (
    <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--line)] bg-[var(--surface)] px-3 sm:px-4">
      <div className="flex min-w-0 items-center gap-2.5">
        <button
          type="button"
          onClick={onOpenMobileSidebar}
          aria-label="Mở danh sách repo"
          className="inline-flex md:hidden h-8 w-8 shrink-0 items-center justify-center rounded-md border border-[var(--line-strong)] bg-[var(--bg)] text-[var(--ink)] hover:bg-[var(--elevated)] cursor-pointer"
        >
          <Menu className="h-4 w-4" />
        </button>

        <div className="min-w-0">
          <div className="truncate text-[13.5px] font-semibold tracking-tight tabular-nums">
            {selectedRepo ? repoName(selectedRepo) : 'Chưa chọn repo'}
            {runIdx > 0 ? <span className="font-normal text-[var(--muted)]"> / Run #{runIdx}</span> : null}
          </div>
        </div>

        {selectedRepo ? (
          <button
            type="button"
            onClick={() => openInspector({ kind: 'repo-defaults' })}
            className="hidden sm:inline-flex items-center gap-1.5 rounded-full border border-[var(--line-strong)] bg-[var(--bg-dim)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--ink-secondary)] transition hover:border-[var(--indigo)] hover:text-[var(--ink)] cursor-pointer"
          >
            <span className="truncate max-w-[160px]">Leader: {leader ? leader.name : 'chưa chọn'}</span>
            {access ? (
              <span className={access.readable ? 'text-[var(--teal-text)]' : 'text-[var(--muted)]'}>
                {access.readable ? '✓ workspace' : '✗ workspace'}
              </span>
            ) : null}
          </button>
        ) : null}
      </div>

      <div className="flex shrink-0 items-center gap-1.5 sm:gap-2">
        {activeRun ? (
          <button
            type="button"
            onClick={() => openInspector({ kind: 'drift-overview' })}
            className="cursor-pointer rounded-full focus-visible:outline-2"
            aria-label="Mở tổng quan Drift"
          >
            <Badge tone={driftCount > 0 ? 'red' : 'teal'} className="font-mono-code">
              <GitBranch className="h-3 w-3 shrink-0" />
              <span className="tabular-nums">
                {world?.head_ref ? `HEAD ${shortSha(world.head_ref).slice(0, 7)}` : 'Chưa quan sát'}
                {driftCount > 0 ? ` · ${driftCount} drift` : ' · sạch'}
              </span>
            </Badge>
          </button>
        ) : null}

        {tokens > 0 ? (
          <Badge tone="indigo" className="hidden lg:inline-flex font-mono-code tabular-nums">
            <Coins className="h-3 w-3 shrink-0" /> {tokens.toLocaleString('vi-VN')} tok
          </Badge>
        ) : null}

        {activeRun?.state.control === 'Paused' || activeRun?.state.control === 'AwaitingResume' ? (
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
            <Play className="h-3 w-3" /> Tiếp tục
          </Button>
        ) : null}

        {activeRun && activeRun.state.control === 'Running' ? (
          <Button
            size="sm"
            variant="secondary"
            disabled={isPending(`control:${activeRun.state.run_id}`)}
            onClick={() => setModal('stop-confirm')}
          >
            <Square className="h-3 w-3" /> Dừng
          </Button>
        ) : null}

        {activeRun ? (
          <Button
            size="sm"
            variant={inspectorOpen ? 'secondary' : 'ghost'}
            aria-label={inspectorOpen ? 'Thu gọn Inspector' : 'Mở Inspector'}
            title={inspectorOpen ? 'Thu gọn Inspector' : 'Mở Inspector'}
            onClick={() => (inspectorOpen ? closeInspector() : openInspector({ kind: 'drift-overview' }))}
          >
            {inspectorOpen ? (
              <PanelRightClose className="h-3.5 w-3.5" />
            ) : (
              <PanelRightOpen className="h-3.5 w-3.5" />
            )}
          </Button>
        ) : null}
      </div>
    </header>
  );
}
