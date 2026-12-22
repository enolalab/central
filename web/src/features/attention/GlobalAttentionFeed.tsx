import { ArrowRight } from 'lucide-react';
import { Badge, Button, EmptyState, type BadgeTone } from '../../components/ui';
import { collectGlobalAttention, type AttentionKind } from '../../domain/attention';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

function toneForKind(kind: AttentionKind): BadgeTone {
  if (kind === 'drift_blocked' || kind === 'live_stale' || kind === 'stale_candidate') return 'red';
  if (kind === 'inbox' || kind === 'plan' || kind === 'paused') return 'amber';
  return 'indigo';
}

export function GlobalAttentionFeed() {
  const { snapshots, mutedDriftKeys, openAttention } = useCentral();
  const items = collectGlobalAttention(Object.values(snapshots), mutedDriftKeys);

  if (!items.length) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          title="Không có việc nào đang chờ bạn"
          description="Mọi repo đang chạy ổn định — cảnh báo Inbox, Plan và Drift mới sẽ tự xuất hiện ở đây."
        />
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col gap-2.5 overflow-y-auto p-5">
      {items.map((item) => {
        const tone = toneForKind(item.kind);
        return (
          <div
            key={item.id}
            className="flex items-center justify-between gap-3 rounded-xl border border-[var(--line)] bg-[var(--surface)] p-3.5"
          >
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <Badge tone={tone}>T{item.tier}</Badge>
                <span className="text-[13px] font-semibold text-[var(--ink)]">{item.title}</span>
                <span className="font-mono-code text-[11px] text-[var(--muted)]">{repoName(item.repo)}</span>
              </div>
              <p className="mt-1 truncate text-xs text-[var(--muted)]">{item.detail}</p>
            </div>
            <Button size="sm" variant="secondary" onClick={() => openAttention(item)}>
              Xử lý <ArrowRight className="h-3.5 w-3.5" />
            </Button>
          </div>
        );
      })}
    </div>
  );
}
