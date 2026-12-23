import { useState } from 'react';
import { Badge, StatusDot, cn } from './components/ui';
import { collectDriftIssues } from './domain/drift';
import { GlobalAttentionFeed } from './features/attention/GlobalAttentionFeed';
import { CommandPalette } from './features/command-palette/CommandPalette';
import { Inspector } from './features/inspector/Inspector';
import { LeaderChat } from './features/leader-chat/LeaderChat';
import { PlanView } from './features/plan-view/PlanView';
import { AddRepoModal, AgentSettingsModal, ConnectModal, StopConfirmModal } from './features/settings/Modals';
import { ContextBar } from './features/shell/ContextBar';
import { Sidebar } from './features/sidebar/Sidebar';
import { TasksWorkersView } from './features/tasks-workers/TasksWorkersView';
import { useCentral } from './state/store';

export function App() {
  const { centerView, activeTab, setActiveTab, activeRun, openInspector } = useCentral();
  const [mobileSidebarOpen, setMobileSidebarOpen] = useState(false);
  const driftCount = collectDriftIssues(activeRun?.state).length;
  const hasPendingPlan = Boolean(activeRun?.state.pending_plan);

  return (
    <div className="flex h-dvh w-full overflow-hidden bg-[var(--bg)] text-[var(--ink)]">
      <Sidebar mobileOpen={mobileSidebarOpen} onCloseMobile={() => setMobileSidebarOpen(false)} />

      <div className="flex min-w-0 flex-1 flex-col">
        <ContextBar onOpenMobileSidebar={() => setMobileSidebarOpen(true)} />

        {centerView === 'attention' ? (
          <GlobalAttentionFeed />
        ) : (
          <div className="flex min-h-0 flex-1 flex-col">
            <nav className="flex shrink-0 items-center gap-1 border-b border-[var(--line)] bg-[var(--sidebar)] px-4">
              {(
                [
                  ['leader', 'Leader'],
                  [
                    'workers',
                    `Tasks & Workers${activeRun?.state.tasks.length ? ` (${activeRun.state.tasks.length})` : ''}`,
                  ],
                  ['plan', 'Plan'],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setActiveTab(id)}
                  className={cn(
                    'inline-flex items-center gap-1.5 border-b-2 px-3 py-2.5 text-[12.5px] font-medium tabular-nums transition duration-100 ease-out cursor-pointer',
                    activeTab === id
                      ? 'border-[var(--indigo)] text-[var(--ink)] font-semibold'
                      : 'border-transparent text-[var(--muted)] hover:text-[var(--ink)]',
                  )}
                >
                  <span>{label}</span>
                  {id === 'plan' && hasPendingPlan ? <StatusDot tone="amber" title="Có kế hoạch chờ duyệt" /> : null}
                </button>
              ))}
              {driftCount > 0 ? (
                <button
                  type="button"
                  onClick={() => openInspector({ kind: 'drift-overview' })}
                  className="ml-auto cursor-pointer"
                >
                  <Badge tone="red">Drift ({driftCount})</Badge>
                </button>
              ) : null}
            </nav>

            {activeTab === 'leader' ? <LeaderChat /> : null}
            {activeTab === 'workers' ? <TasksWorkersView /> : null}
            {activeTab === 'plan' ? <PlanView /> : null}
          </div>
        )}
      </div>

      <Inspector />
      <CommandPalette />
      <ConnectModal />
      <AddRepoModal />
      <AgentSettingsModal />
      <StopConfirmModal />
    </div>
  );
}
