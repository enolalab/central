import type { RunSnapshot } from '../api/types';
import { ACTIVE_ATTEMPT_STATUSES, collectDriftIssues, isDriftMuted, type DriftIssue } from './drift';
import type { RepoTab } from './preferences';

export type AttentionKind = 'inbox' | 'plan' | 'paused' | 'drift_blocked' | 'live_stale' | 'stale_candidate';

export interface AttentionItem {
  id: string;
  tier: 1 | 2 | 3 | 4 | 5;
  kind: AttentionKind;
  repo: string;
  runId: string;
  title: string;
  detail: string;
  inboxKey?: string;
  driftIssue?: DriftIssue;
}

export function collectAttentionForRun(
  snapshot: RunSnapshot,
  mutedKeys: ReadonlySet<string>,
): AttentionItem[] {
  const { state } = snapshot;
  const items: AttentionItem[] = [];

  for (const entry of state.inbox) {
    if (entry.status === 'Pending') {
      items.push({
        id: `inbox:${state.run_id}:${entry.key}`,
        tier: 1,
        kind: 'inbox',
        repo: state.repository,
        runId: state.run_id,
        title: entry.kind.toLowerCase() === 'approval' ? 'Yêu cầu phê duyệt' : 'Câu hỏi đang chờ trả lời',
        detail: entry.preview || entry.key,
        inboxKey: entry.key,
      });
    }
  }

  if (state.pending_plan) {
    items.push({
      id: `plan:${state.run_id}:${state.pending_plan}`,
      tier: 2,
      kind: 'plan',
      repo: state.repository,
      runId: state.run_id,
      title: 'Có kế hoạch chờ duyệt',
      detail: state.goal,
    });
  }

  if (state.control === 'Paused' || state.control === 'AwaitingResume') {
    items.push({
      id: `paused:${state.run_id}`,
      tier: 3,
      kind: 'paused',
      repo: state.repository,
      runId: state.run_id,
      title: 'Chờ bạn tiếp tục',
      detail: state.goal,
    });
  }

  for (const issue of collectDriftIssues(state)) {
    if (issue.kind === 'live_stale' && !issue.postCompletion && issue.attempt && isDriftMuted(issue.attempt, state, mutedKeys)) {
      continue;
    }
    items.push({
      id: `drift:${state.run_id}:${issue.kind}:${issue.candidate?.attempt_id ?? issue.attempt?.attempt_id ?? issue.task?.task_id ?? ''}`,
      tier: issue.tier,
      kind: issue.kind,
      repo: state.repository,
      runId: state.run_id,
      title:
        issue.kind === 'drift_blocked'
          ? 'Task đã tự dừng do xung đột lặp lại'
          : issue.kind === 'stale_candidate'
            ? issue.label
            : issue.attempt?.validity === 'uncertain'
              ? 'Lượt đang chạy cần kiểm lại do drift'
              : 'Lượt đang chạy bị lỗi thời do drift',
      detail: issue.task?.objective || state.goal,
      driftIssue: issue,
    });
  }

  return items.sort((a, b) => a.tier - b.tier);
}

export function collectGlobalAttention(
  snapshots: RunSnapshot[],
  mutedKeys: ReadonlySet<string>,
): AttentionItem[] {
  return snapshots
    .flatMap((snap) => collectAttentionForRun(snap, mutedKeys))
    .sort((a, b) => a.tier - b.tier);
}

export function repoTone(
  snapshot: RunSnapshot | null | undefined,
  mutedKeys: ReadonlySet<string>,
): 'red' | 'amber' | 'teal' | 'muted' {
  if (!snapshot) return 'muted';
  const items = collectAttentionForRun(snapshot, mutedKeys);
  if (items.some((i) => i.kind === 'drift_blocked' || i.kind === 'live_stale' || i.kind === 'stale_candidate')) {
    return 'red';
  }
  if (items.length > 0) return 'amber';
  if (snapshot.state.attempts.some((a) => ACTIVE_ATTEMPT_STATUSES.has(a.status))) return 'teal';
  return 'muted';
}

export function defaultTabForRun(snapshot: RunSnapshot | null | undefined): RepoTab {
  return snapshot?.state.active_plan ? 'workers' : 'leader';
}
