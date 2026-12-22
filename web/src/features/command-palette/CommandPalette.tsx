import { useEffect, useMemo, useState } from 'react';
import { Bell, FolderGit2, GitBranch, Moon, Settings } from 'lucide-react';
import { DialogFrame } from '../../components/ui';
import { collectGlobalAttention } from '../../domain/attention';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

export function CommandPalette() {
  const {
    modal,
    setModal,
    repos,
    snapshots,
    mutedDriftKeys,
    selectRepo,
    openAttention,
    openInspector,
    toggleTheme,
  } = useCentral();
  const [query, setQuery] = useState('');

  useEffect(() => {
    if (modal !== 'palette') setQuery('');
  }, [modal]);

  const entries = useMemo(() => {
    if (modal !== 'palette') return [];
    const list: Array<{ id: string; label: string; group: string; run: () => void; icon: typeof Bell }> = [];
    for (const item of collectGlobalAttention(Object.values(snapshots), mutedDriftKeys)) {
      list.push({
        id: item.id,
        group: 'Cần bạn',
        label: `${repoName(item.repo)} · ${item.title}`,
        icon: Bell,
        run: () => openAttention(item),
      });
    }
    for (const repo of Object.values(repos)) {
      list.push({
        id: `repo:${repo.repository}`,
        group: 'Repos',
        label: `${repoName(repo.repository)} (${repo.repository})`,
        icon: FolderGit2,
        run: () => selectRepo(repo.repository),
      });
    }
    list.push(
      {
        id: 'cmd:drift',
        group: 'Lệnh',
        label: 'Mở Drift & tính hợp lệ lượt chạy',
        icon: GitBranch,
        run: () => openInspector({ kind: 'drift-overview' }),
      },
      {
        id: 'cmd:agent',
        group: 'Lệnh',
        label: 'Cài đặt Agent & Provider',
        icon: Settings,
        run: () => setModal('agent-settings'),
      },
      {
        id: 'cmd:theme',
        group: 'Lệnh',
        label: 'Chuyển giao diện Sáng / Tối',
        icon: Moon,
        run: toggleTheme,
      },
    );
    const q = query.trim().toLowerCase();
    return q ? list.filter((e) => e.label.toLowerCase().includes(q) || e.group.toLowerCase().includes(q)) : list;
  }, [modal, mutedDriftKeys, openAttention, openInspector, query, repos, selectRepo, setModal, snapshots, toggleTheme]);

  const executeEntry = (entry: { id: string; run: () => void }) => {
    entry.run();
    setQuery('');
    if (entry.id !== 'cmd:agent') setModal('none');
  };

  return (
    <DialogFrame
      open={modal === 'palette'}
      onOpenChange={(open) => {
        if (!open) setQuery('');
        setModal(open ? 'palette' : 'none');
      }}
      title="Chuyển nhanh (⌘K)"
      widthClass="max-w-md"
    >
      <input
        autoFocus
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && entries.length > 0) {
            e.preventDefault();
            executeEntry(entries[0]);
          }
        }}
        placeholder="Tìm repo, cảnh báo, lệnh..."
        className="mb-3 w-full rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-3 py-2 text-sm text-[var(--ink)]"
      />
      <div className="flex max-h-72 flex-col gap-1 overflow-y-auto">
        {entries.length === 0 ? (
          <p className="py-4 text-center text-xs text-[var(--muted)]">Không tìm thấy kết quả phù hợp.</p>
        ) : (
          entries.map((entry) => {
            const Icon = entry.icon;
            return (
              <button
                key={entry.id}
                type="button"
                onClick={() => executeEntry(entry)}
                className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-xs hover:bg-[var(--elevated)] cursor-pointer"
              >
                <Icon className="h-3.5 w-3.5 text-[var(--muted)]" />
                <span className="flex-1 truncate text-[var(--ink)]">{entry.label}</span>
                <span className="text-[10px] uppercase tracking-wider text-[var(--muted)]">{entry.group}</span>
              </button>
            );
          })
        )}
      </div>
    </DialogFrame>
  );
}
