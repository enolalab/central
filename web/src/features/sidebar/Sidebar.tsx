import { Bell, FolderPlus, KeyRound, Moon, Plus, Search, Settings, Sun } from 'lucide-react';
import { Badge, Button, Kbd, StatusDot, cn } from '../../components/ui';
import { collectAttentionForRun, collectGlobalAttention, repoTone } from '../../domain/attention';
import { statusLabel } from '../../domain/drift';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

const TONE_RANK: Record<'red' | 'amber' | 'indigo' | 'teal' | 'muted', number> = {
  muted: 0,
  teal: 1,
  indigo: 2,
  amber: 3,
  red: 4,
};

export function Sidebar() {
  const {
    connected,
    theme,
    repos,
    snapshots,
    selectedRepo,
    centerView,
    profiles,
    prefs,
    mutedDriftKeys,
    setCenterView,
    selectRepo,
    selectRun,
    startNewDraft,
    setModal,
    toggleTheme,
  } = useCentral();

  const allSnapshots = Object.values(snapshots);
  const globalItems = collectGlobalAttention(allSnapshots, mutedDriftKeys);
  const repoList = Object.values(repos);

  return (
    <aside className="flex h-full w-60 shrink-0 flex-col border-r border-[var(--line)] bg-[var(--sidebar)] p-2.5">
      <div className="mb-2.5 flex items-center justify-between border-b border-[var(--line)] px-1 pb-2.5">
        <div className="flex items-center gap-2">
          <span className="inline-block h-2.5 w-2.5 rotate-45 rounded-[2px] bg-[var(--indigo)]" />
          <span className="text-[13.5px] font-bold tracking-tight">Central</span>
          <StatusDot
            tone={connected ? 'teal' : 'muted'}
            title={connected ? 'Đã kết nối' : 'Chưa kết nối'}
            role="status"
            aria-label={connected ? 'Đã kết nối' : 'Chưa kết nối'}
          />
        </div>
        <button
          type="button"
          onClick={() => setModal('palette')}
          className="flex items-center gap-1 rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-1.5 py-0.5 text-[10px] text-[var(--muted)] hover:text-[var(--ink)] cursor-pointer"
          aria-label="Mở bảng lệnh ⌘K"
        >
          <Search className="h-3 w-3" />
          <Kbd>⌘K</Kbd>
        </button>
      </div>

      <button
        type="button"
        onClick={() => setCenterView('attention')}
        className={cn(
          'mb-3 flex w-full items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-xs font-semibold transition cursor-pointer',
          centerView === 'attention'
            ? 'border-[var(--indigo)] bg-[var(--indigo-soft)] text-[var(--ink)]'
            : globalItems.length > 0
              ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
              : 'border-[var(--line)] bg-[var(--surface)] text-[var(--muted)] hover:text-[var(--ink)]',
        )}
      >
        <Bell className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">Cần bạn</span>
        {globalItems.length > 0 ? <Badge tone="red">{globalItems.length}</Badge> : null}
      </button>

      <div className="mb-1 flex items-center justify-between px-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
        <span>Repos ({repoList.length})</span>
        <button
          type="button"
          onClick={() => setModal('add-repo')}
          className="rounded p-0.5 hover:bg-[var(--elevated)] hover:text-[var(--ink)] cursor-pointer"
          aria-label="Thêm repo"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto pr-0.5">
        {repoList.map((repo) => {
          const isSelected = centerView === 'repo' && selectedRepo === repo.repository;
          const activeSnap = repo.activeRunId ? snapshots[repo.activeRunId] : undefined;
          let tone: 'red' | 'amber' | 'indigo' | 'teal' | 'muted' = 'muted';
          let count = 0;
          for (const rid of repo.runIds) {
            const snap = snapshots[rid];
            if (!snap) continue;
            const snapTone = repoTone(snap, mutedDriftKeys);
            if (TONE_RANK[snapTone] > TONE_RANK[tone]) tone = snapTone;
            count += collectAttentionForRun(snap, mutedDriftKeys).length;
          }
          const leaderProfileId =
            activeSnap?.state.leader_profile ?? prefs.repos[repo.repository]?.defaultLeaderProfileId ?? null;
          const leaderProfile = profiles.find((p) => p.profile_id === leaderProfileId);
          const accessMark = repo.leaderAccess
            ? repo.leaderAccess.readable
              ? 'workspace ✓'
              : 'ngoài workspace'
            : '';

          return (
            <div key={repo.repository} className="flex flex-col gap-1">
              <button
                type="button"
                title={repo.repository}
                onClick={() => selectRepo(repo.repository)}
                className={cn(
                  'flex w-full items-start gap-2 rounded-lg border px-2 py-2 text-left transition cursor-pointer',
                  isSelected
                    ? 'border-[var(--indigo)] bg-[var(--indigo-soft)] text-[var(--ink)]'
                    : 'border-transparent hover:bg-[var(--elevated)] text-[var(--ink)]',
                )}
              >
                <StatusDot tone={tone} className="mt-1.5" />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-[12.5px] font-semibold">{repoName(repo.repository)}</div>
                  <div className="truncate text-[10.5px] text-[var(--muted)]">
                    {leaderProfile ? leaderProfile.name : 'Chưa chọn Leader'}
                    {accessMark ? ` · ${accessMark}` : ''}
                  </div>
                </div>
                {count > 0 ? <Badge tone={tone === 'red' ? 'red' : 'amber'}>{count}</Badge> : null}
              </button>

              {isSelected ? (
                <div className="ml-3 flex flex-col gap-0.5 border-l border-[var(--line)] pl-2.5 pb-1">
                  {repo.runIds.map((rid, idx) => {
                    const snap = snapshots[rid];
                    const on = !repo.newDraft && repo.activeRunId === rid;
                    return (
                      <button
                        key={rid}
                        type="button"
                        onClick={() => selectRun(repo.repository, rid)}
                        className={cn(
                          'flex items-center gap-1.5 rounded-md px-2 py-1 text-left text-[11px] cursor-pointer',
                          on
                            ? 'bg-[var(--elevated)] font-semibold text-[var(--ink)]'
                            : 'text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)]',
                        )}
                      >
                        <StatusDot tone={repoTone(snap, mutedDriftKeys)} />
                        <span className="flex-1 truncate">Run #{idx + 1}</span>
                        <span className="text-[10px] opacity-80">
                          {snap && snap.state.control !== 'Running' ? statusLabel(snap.state.control) : ''}
                        </span>
                      </button>
                    );
                  })}
                  <button
                    type="button"
                    onClick={() => startNewDraft(repo.repository)}
                    className={cn(
                      'flex items-center gap-1 rounded-md px-2 py-1 text-[11px] cursor-pointer',
                      repo.newDraft
                        ? 'bg-[var(--elevated)] font-semibold text-[var(--ink)]'
                        : 'font-medium text-[var(--indigo-text)] hover:bg-[var(--elevated)]',
                    )}
                  >
                    <Plus className="h-3 w-3" /> Việc mới
                  </button>
                </div>
              ) : null}
            </div>
          );
        })}
      </div>

      <div className="mt-2 flex flex-col gap-1.5 border-t border-[var(--line)] pt-2.5">
        <Button size="sm" variant="secondary" className="w-full justify-start" onClick={() => setModal('add-repo')}>
          <FolderPlus className="h-3.5 w-3.5" /> Mở repo
        </Button>
        <div className="flex gap-1">
          <Button size="sm" variant="ghost" className="flex-1" onClick={() => setModal('agent-settings')}>
            <Settings className="h-3.5 w-3.5" /> Agent
          </Button>
          <Button size="sm" variant="ghost" aria-label="Đổi giao diện sáng tối" onClick={toggleTheme}>
            {theme === 'dark' ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
          </Button>
          <Button size="sm" variant="ghost" aria-label="Kết nối" onClick={() => setModal('connect')}>
            <KeyRound className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>
    </aside>
  );
}
