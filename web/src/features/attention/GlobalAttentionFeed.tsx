import { useState } from 'react';
import { ArrowRight, CheckCircle2 } from 'lucide-react';
import { Badge, Button, EmptyState, cn, type BadgeTone } from '../../components/ui';
import { collectGlobalAttention, type AttentionKind } from '../../domain/attention';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

type AttentionFilter = 'all' | 'inbox' | 'plan' | 'drift';

function toneForKind(kind: AttentionKind): BadgeTone {
  if (kind === 'drift_blocked' || kind === 'live_stale' || kind === 'stale_candidate') return 'red';
  if (kind === 'inbox' || kind === 'plan' || kind === 'paused') return 'amber';
  return 'indigo';
}

function matchesFilter(kind: AttentionKind, filter: AttentionFilter): boolean {
  if (filter === 'all') return true;
  if (filter === 'inbox') return kind === 'inbox';
  if (filter === 'plan') return kind === 'plan';
  return kind === 'paused' || kind === 'drift_blocked' || kind === 'live_stale' || kind === 'stale_candidate';
}

export function GlobalAttentionFeed() {
  const { snapshots, mutedDriftKeys, openAttention } = useCentral();
  const [filter, setFilter] = useState<AttentionFilter>('all');
  const items = collectGlobalAttention(Object.values(snapshots), mutedDriftKeys);

  if (!items.length) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          icon={<CheckCircle2 className="h-5 w-5 text-[var(--teal)]" />}
          title="Không có việc nào đang chờ bạn"
          description="Mọi repo đang chạy ổn định — cảnh báo Inbox, Plan và Drift mới sẽ tự xuất hiện ở đây."
        />
      </div>
    );
  }

  const inboxCount = items.filter((i) => matchesFilter(i.kind, 'inbox')).length;
  const planCount = items.filter((i) => matchesFilter(i.kind, 'plan')).length;
  const driftCount = items.filter((i) => matchesFilter(i.kind, 'drift')).length;
  const filtered = items.filter((i) => matchesFilter(i.kind, filter));

  return (
    <div className="min-h-0 flex-1 overflow-y-auto p-4 sm:p-6">
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-3">
        <div className="flex flex-wrap items-center gap-1.5 pb-1">
          {(
            [
              ['all', `Tất cả (${items.length})`],
              ['inbox', `Inbox (${inboxCount})`],
              ['plan', `Plan (${planCount})`],
              ['drift', `Drift & Paused (${driftCount})`],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              onClick={() => setFilter(id)}
              className={cn(
                'rounded-full border px-3 py-1 text-xs font-medium tabular-nums transition duration-100 ease-out cursor-pointer',
                filter === id
                  ? 'border-[var(--indigo-border)] bg-[var(--indigo-soft)] text-[var(--indigo-text)]'
                  : 'border-[var(--line)] bg-[var(--surface)] text-[var(--muted)] hover:border-[var(--line-strong)] hover:text-[var(--ink)]',
              )}
            >
              {label}
            </button>
          ))}
        </div>

        {filtered.map((item) => {
          const tone = toneForKind(item.kind);
          return (
            <div
              key={item.id}
              className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4 transition hover:border-[var(--line-strong)]"
            >
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge tone={tone}>T{item.tier}</Badge>
                  <span className="text-[13.5px] font-semibold tracking-tight text-[var(--ink)]">{item.title}</span>
                  <span className="font-mono-code rounded border border-[var(--line)] bg-[var(--bg-dim)] px-1.5 py-0.5 text-[11px] text-[var(--muted)]">
                    {repoName(item.repo)}
                  </span>
                </div>
                <p className="mt-1.5 truncate text-xs text-[var(--muted)]">{item.detail}</p>
              </div>
              <Button size="sm" variant="secondary" onClick={() => openAttention(item)}>
                Xử lý <ArrowRight className="h-3.5 w-3.5" />
              </Button>
            </div>
          );
        })}

        {filtered.length === 0 ? (
          <p className="py-8 text-center text-xs text-[var(--muted)]">Không có mục nào trong bộ lọc này.</p>
        ) : null}
      </div>
    </div>
  );
}
