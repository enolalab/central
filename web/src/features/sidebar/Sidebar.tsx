import {
  Bell,
  FolderPlus,
  KeyRound,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Search,
  Settings,
  Sun,
  X,
} from 'lucide-react';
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

function repoMonogram(path: string): string {
  const name = repoName(path).trim();
  const parts = name.split(/[-_\s.]+/).filter(Boolean);
  if (parts.length >= 2) {
    return `${parts[0][0] ?? ''}${parts[1][0] ?? ''}`.toUpperCase();
  }
  return name.slice(0, 2).toUpperCase() || 'RP';
}

export function Sidebar({
  mobileOpen = false,
  onCloseMobile,
}: {
  mobileOpen?: boolean;
  onCloseMobile?: () => void;
}) {
  const {
    connected,
    theme,
    sidebarCollapsed,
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
    toggleSidebar,
  } = useCentral();

  const allSnapshots = Object.values(snapshots);
  const globalItems = collectGlobalAttention(allSnapshots, mutedDriftKeys);
  const repoList = Object.values(repos);

  const handleClose = () => onCloseMobile?.();

  const desktopCollapsed = sidebarCollapsed;

  return (
    <>
      {mobileOpen ? (
        <div
          aria-hidden="true"
          onClick={handleClose}
          className="fixed inset-0 z-30 bg-[var(--backdrop)] backdrop-blur-[2px] md:hidden"
        />
      ) : null}

      <aside
        className={cn(
          'fixed inset-y-0 left-0 z-40 flex h-full shrink-0 flex-col border-r border-[var(--line)] bg-[var(--sidebar)] transition-transform duration-150 ease-out md:static md:translate-x-0 md:transition-[width] md:duration-150',
          mobileOpen ? 'translate-x-0 w-64 shadow-2xl' : '-translate-x-full',
          desktopCollapsed ? 'md:w-14 md:p-2' : 'md:w-64 p-2.5',
        )}
      >
        {/* Brand header */}
        <div
          className={cn(
            'mb-2.5 flex items-center border-b border-[var(--line)] pb-2.5',
            desktopCollapsed ? 'md:flex-col md:gap-2 md:px-0' : 'justify-between px-1',
          )}
        >
          <div className="flex items-center gap-2 min-w-0">
            <span className="inline-block h-2.5 w-2.5 shrink-0 rotate-45 rounded-[2px] bg-[var(--indigo)]" />
            <span className={cn('text-[13.5px] font-bold tracking-tight', desktopCollapsed && 'md:hidden')}>
              Central
            </span>
            <StatusDot
              tone={connected ? 'teal' : 'muted'}
              pulse={connected}
              title={connected ? 'Đã kết nối' : 'Chưa kết nối'}
              role="status"
              aria-label={connected ? 'Đã kết nối' : 'Chưa kết nối'}
            />
          </div>

          <div className="flex items-center gap-1">
            <button
              type="button"
              onClick={toggleSidebar}
              aria-label={desktopCollapsed ? 'Mở rộng thanh bên' : 'Thu gọn thanh bên'}
              title={desktopCollapsed ? 'Mở rộng thanh bên' : 'Thu gọn thanh bên'}
              className="hidden md:inline-flex h-6 w-6 items-center justify-center rounded-md text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)] cursor-pointer"
            >
              {desktopCollapsed ? <PanelLeftOpen className="h-3.5 w-3.5" /> : <PanelLeftClose className="h-3.5 w-3.5" />}
            </button>
            <button
              type="button"
              onClick={handleClose}
              aria-label="Đóng danh sách repo"
              className="inline-flex md:hidden h-6 w-6 items-center justify-center rounded-md text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)] cursor-pointer"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        {/* Command Palette trigger */}
        <button
          type="button"
          onClick={() => {
            setModal('palette');
            handleClose();
          }}
          className={cn(
            'mb-2 flex items-center rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] text-[var(--muted)] transition hover:border-[var(--indigo)] hover:text-[var(--ink)] cursor-pointer',
            desktopCollapsed ? 'md:justify-center md:h-8 md:w-full md:px-0' : 'w-full gap-2 px-2.5 py-1.5 text-xs',
          )}
          aria-label="Mở bảng lệnh ⌘K"
          title="Tìm repo, cảnh báo, lệnh (⌘K)"
        >
          <Search className="h-3.5 w-3.5 shrink-0" />
          <span className={cn('flex-1 truncate text-left', desktopCollapsed && 'md:hidden')}>Tìm nhanh…</span>
          <span className={cn(desktopCollapsed && 'md:hidden')}>
            <Kbd>⌘K</Kbd>
          </span>
        </button>

        {/* Pinned Global Attention */}
        <button
          type="button"
          onClick={() => {
            setCenterView('attention');
            handleClose();
          }}
          title="Cần bạn xử lý"
          className={cn(
            'relative mb-3 flex w-full items-center rounded-lg border text-xs font-semibold transition cursor-pointer',
            desktopCollapsed ? 'md:justify-center md:h-9 md:px-0' : 'gap-2 px-2.5 py-2 text-left',
            centerView === 'attention'
              ? 'border-[var(--indigo-border)] bg-[var(--indigo-soft)] text-[var(--ink)]'
              : globalItems.length > 0
                ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
                : 'border-[var(--line)] bg-[var(--surface)] text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)]',
          )}
        >
          <Bell className="h-3.5 w-3.5 shrink-0" />
          <span className={cn('flex-1', desktopCollapsed && 'md:hidden')}>Cần bạn</span>
          {globalItems.length > 0 ? (
            <Badge
              tone="red"
              className={cn(desktopCollapsed && 'md:absolute md:-top-1 md:-right-1 md:px-1 md:py-0 md:text-[9px]')}
            >
              {globalItems.length}
            </Badge>
          ) : null}
        </button>

        {/* Repo section heading */}
        <div
          className={cn(
            'mb-1.5 flex items-center justify-between px-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]',
            desktopCollapsed && 'md:hidden',
          )}
        >
          <span className="tabular-nums">Repos ({repoList.length})</span>
          <button
            type="button"
            onClick={() => {
              setModal('add-repo');
              handleClose();
            }}
            className="rounded p-0.5 hover:bg-[var(--elevated)] hover:text-[var(--ink)] cursor-pointer"
            aria-label="Thêm repo"
          >
            <Plus className="h-3.5 w-3.5" />
          </button>
        </div>

        {/* Repository list */}
        <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto pr-0.5">
          {repoList.map((repo) => {
            const isSelected = centerView === 'repo' && selectedRepo === repo.repository;
            const activeSnap = repo.activeRunId ? snapshots[repo.activeRunId] : undefined;
            let tone: 'red' | 'amber' | 'teal' | 'muted' = 'muted';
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
                  onClick={() => {
                    selectRepo(repo.repository);
                    handleClose();
                  }}
                  className={cn(
                    'relative flex w-full items-start rounded-lg border text-left transition cursor-pointer',
                    desktopCollapsed ? 'md:h-9 md:items-center md:justify-center md:px-0 md:py-0' : 'gap-2 px-2.5 py-2',
                    isSelected
                      ? 'border-[var(--indigo-border)] bg-[var(--indigo-soft)] text-[var(--ink)]'
                      : 'border-transparent hover:bg-[var(--elevated)] text-[var(--ink)]',
                  )}
                >
                  <StatusDot
                    tone={tone}
                    pulse={tone === 'teal'}
                    className={cn('mt-1.5', desktopCollapsed && 'md:mt-0 md:absolute md:top-1 md:right-1 md:h-1.5 md:w-1.5')}
                  />
                  <span className={cn('hidden font-mono-code text-[10px] font-bold', desktopCollapsed && 'md:inline')}>
                    {repoMonogram(repo.repository)}
                  </span>
                  <div className={cn('min-w-0 flex-1', desktopCollapsed && 'md:hidden')}>
                    <div className="truncate text-[12.5px] font-semibold leading-snug">{repoName(repo.repository)}</div>
                    <div className="truncate text-[10.5px] text-[var(--muted)]">
                      {leaderProfile ? leaderProfile.name : 'Chưa chọn Leader'}
                      {accessMark ? ` · ${accessMark}` : ''}
                    </div>
                  </div>
                  {count > 0 ? (
                    <Badge tone={tone === 'red' ? 'red' : 'amber'} className={cn(desktopCollapsed && 'md:hidden')}>
                      {count}
                    </Badge>
                  ) : null}
                </button>

                {isSelected && !desktopCollapsed ? (
                  <div className="ml-3.5 flex flex-col gap-0.5 border-l border-[var(--line-strong)] pl-2.5 pb-1">
                    {repo.runIds.map((rid, idx) => {
                      const snap = snapshots[rid];
                      const on = !repo.newDraft && repo.activeRunId === rid;
                      const rTone = repoTone(snap, mutedDriftKeys);
                      return (
                        <button
                          key={rid}
                          type="button"
                          onClick={() => {
                            selectRun(repo.repository, rid);
                            handleClose();
                          }}
                          className={cn(
                            'flex items-center gap-1.5 rounded-md px-2 py-1 text-left text-[11px] tabular-nums transition cursor-pointer',
                            on
                              ? 'bg-[var(--elevated-strong)] font-semibold text-[var(--ink)]'
                              : 'text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)]',
                          )}
                        >
                          <StatusDot tone={rTone} pulse={rTone === 'teal'} />
                          <span className="flex-1 truncate">Run #{idx + 1}</span>
                          <span className="text-[10px] opacity-80">
                            {snap && snap.state.control !== 'Running' ? statusLabel(snap.state.control) : ''}
                          </span>
                        </button>
                      );
                    })}
                    <button
                      type="button"
                      onClick={() => {
                        startNewDraft(repo.repository);
                        handleClose();
                      }}
                      className={cn(
                        'flex items-center gap-1 rounded-md px-2 py-1 text-[11px] transition cursor-pointer',
                        repo.newDraft
                          ? 'bg-[var(--elevated-strong)] font-semibold text-[var(--ink)]'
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

        {/* Footer actions */}
        <div className="mt-2 flex flex-col gap-1.5 border-t border-[var(--line)] pt-2.5">
          <Button
            size="sm"
            variant="secondary"
            className={cn('w-full', desktopCollapsed ? 'md:justify-center md:px-0' : 'justify-start')}
            title="Mở repo"
            onClick={() => {
              setModal('add-repo');
              handleClose();
            }}
          >
            <FolderPlus className="h-3.5 w-3.5 shrink-0" />
            <span className={cn(desktopCollapsed && 'md:hidden')}>Mở repo</span>
          </Button>
          <div className={cn('flex gap-1', desktopCollapsed && 'md:flex-col md:items-center')}>
            <Button
              size="sm"
              variant="ghost"
              className={cn(desktopCollapsed ? 'md:w-full md:px-0' : 'flex-1')}
              title="Cài đặt Agent"
              onClick={() => {
                setModal('agent-settings');
                handleClose();
              }}
            >
              <Settings className="h-3.5 w-3.5 shrink-0" />
              <span className={cn(desktopCollapsed && 'md:hidden')}>Agent</span>
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className={cn(desktopCollapsed && 'md:w-full md:px-0')}
              aria-label="Đổi giao diện sáng tối"
              title="Đổi giao diện sáng tối"
              onClick={toggleTheme}
            >
              {theme === 'dark' ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className={cn(desktopCollapsed && 'md:w-full md:px-0')}
              aria-label="Kết nối"
              title="Kết nối daemon"
              onClick={() => {
                setModal('connect');
                handleClose();
              }}
            >
              <KeyRound className="h-3.5 w-3.5" />
            </Button>
          </div>
        </div>
      </aside>
    </>
  );
}
