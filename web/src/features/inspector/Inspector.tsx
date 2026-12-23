import { X } from 'lucide-react';
import { Button } from '../../components/ui';
import { useCentral } from '../../state/store';
import { DriftInspector } from './DriftInspector';
import { InboxInspector } from './InboxInspector';
import { RepoDefaultsInspector } from './RepoDefaultsInspector';
import { WorkerInspector } from './WorkerInspector';

export function Inspector() {
  const { inspector, closeInspector } = useCentral();
  if (inspector.kind === 'none') return null;

  const title =
    inspector.kind === 'worker'
      ? 'Chi tiết Worker'
      : inspector.kind === 'drift'
        ? 'Xử lý Drift'
        : inspector.kind === 'drift-overview'
          ? 'Drift & tính hợp lệ lượt chạy'
          : inspector.kind === 'inbox'
            ? 'Yêu cầu chờ bạn'
            : 'Mặc định Repository';

  return (
    <>
      <div
        aria-hidden="true"
        onClick={closeInspector}
        className="fixed inset-0 z-20 bg-[var(--backdrop)] backdrop-blur-[1px] lg:hidden"
      />
      <aside className="fixed inset-y-0 right-0 z-30 flex w-full max-w-[430px] flex-col border-l border-[var(--line-strong)] bg-[var(--surface)] shadow-2xl lg:static lg:w-[400px] lg:shrink-0 lg:shadow-none">
        <div className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--line)] bg-[var(--sidebar)] px-4">
          <span className="text-[11px] font-bold uppercase tracking-wider text-[var(--ink-secondary)]">{title}</span>
          <Button size="sm" variant="ghost" aria-label="Đóng Inspector" onClick={closeInspector}>
            <X className="h-4 w-4" />
          </Button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto p-4">
          {inspector.kind === 'worker' ? <WorkerInspector attemptId={inspector.attemptId} /> : null}
          {inspector.kind === 'drift' ? <DriftInspector issue={inspector.issue} /> : null}
          {inspector.kind === 'drift-overview' ? <DriftInspector /> : null}
          {inspector.kind === 'inbox' ? <InboxInspector inboxKey={inspector.key} /> : null}
          {inspector.kind === 'repo-defaults' ? <RepoDefaultsInspector /> : null}
        </div>
      </aside>
    </>
  );
}
