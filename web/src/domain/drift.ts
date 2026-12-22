import type { AttemptView, DriftPolicyView, RunStateView, StaleCandidateView, TaskView } from '../api/types';

export const ACTIVE_ATTEMPT_STATUSES = new Set([
  'Queued',
  'Dispatching',
  'Running',
  'WaitingForApproval',
  'WaitingForInput',
]);

export function statusLabel(status: string | null | undefined): string {
  const labels: Record<string, string> = {
    Queued: 'Đang xếp hàng',
    Dispatching: 'Đang mở phiên',
    Running: 'Đang chạy',
    WaitingForApproval: 'Chờ duyệt',
    WaitingForInput: 'Chờ trả lời',
    Reconciling: 'Đang đối soát',
    UnknownOutcome: 'Chưa xác nhận',
    Completed: 'Hoàn tất',
    Succeeded: 'Xong',
    Failed: 'Lỗi',
    Cancelled: 'Đã huỷ',
    Paused: 'Tạm dừng',
    AwaitingResume: 'Chờ tiếp tục',
    AwaitingVerification: 'Chờ xác minh',
    Pending: 'Chờ chạy',
    Ready: 'Sẵn sàng',
    Stopped: 'Đã dừng',
  };
  return (status && labels[status]) || status || 'Chưa giao việc';
}

export function shortPath(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.slice(-2).join('/') || path;
}

export function shortSha(sha: string | null | undefined): string {
  return sha ? String(sha).slice(0, 12) : '';
}

export function leaderAttemptIds(state: RunStateView | null | undefined): Set<string> {
  return new Set((state?.leader_discussion ?? []).map((t) => t.attempt_id));
}

export function driftDetectedWorld(attempt: AttemptView | null | undefined, state: RunStateView | null | undefined): number {
  return attempt?.detected_at_world_revision ?? state?.world_state?.revision ?? 0;
}

export function driftMuteKey(attemptId: string, detectedAtWorld: number): string {
  return `${attemptId}:${detectedAtWorld}`;
}

export function isDriftMuted(
  attempt: AttemptView,
  state: RunStateView,
  mutedKeys: ReadonlySet<string>,
): boolean {
  return mutedKeys.has(driftMuteKey(attempt.attempt_id, driftDetectedWorld(attempt, state)));
}

export function isPostCompletionDriftAttempt(
  state: RunStateView,
  attempt: AttemptView,
  task?: TaskView | null,
): boolean {
  if (attempt.status !== 'Completed') return false;
  if (attempt.validity !== 'stale' && attempt.validity !== 'uncertain') return false;
  const resolvedTask = task ?? state.tasks.find((t) => t.task_id === attempt.task_id);
  if (resolvedTask?.status !== 'AwaitingVerification') return false;
  const hasCandidate = state.stale_candidates.some(
    (c) => c.attempt_id === attempt.attempt_id && c.reason === 'external_drift' && c.reuse === 'NeedsAssessment',
  );
  return !hasCandidate;
}

export function autoRestartBanner(
  task: TaskView | null | undefined,
  policy: DriftPolicyView | null | undefined,
): { text: string; blocked: boolean } | null {
  if (!task) return null;
  const used = task.auto_restarts_used ?? 0;
  const max = policy?.max_auto_restarts_per_task ?? 2;
  if (task.drift_blocked) {
    return { text: `Tự dừng & chạy lại đã dừng (${used}/${max}) · Cần bạn xử lý`, blocked: true };
  }
  if (used > 0) {
    return { text: `Tự dừng & chạy lại (${used}/${max})`, blocked: false };
  }
  return null;
}

export type DriftIssueKind = 'drift_blocked' | 'live_stale' | 'stale_candidate';

export interface DriftIssue {
  kind: DriftIssueKind;
  tier: 3 | 4 | 5;
  task: TaskView | null;
  attempt: AttemptView | null;
  candidate?: StaleCandidateView;
  postCompletion?: boolean;
  detectedAtWorld?: number;
  label: string;
}

export function collectDriftIssues(state: RunStateView | null | undefined): DriftIssue[] {
  if (!state) return [];
  const issues: DriftIssue[] = [];
  const leader = leaderAttemptIds(state);
  for (const task of state.tasks) {
    if (task.drift_blocked) {
      const latest = state.attempts
        .filter((a) => a.task_id === task.task_id && !leader.has(a.attempt_id))
        .sort((l, r) => r.created_at - l.created_at)[0] ?? null;
      issues.push({
        kind: 'drift_blocked',
        tier: 3,
        task,
        attempt: latest,
        label: 'Task đã tự dừng do xung đột lặp lại',
      });
    }
  }
  for (const attempt of state.attempts) {
    if (leader.has(attempt.attempt_id)) continue;
    const task = state.tasks.find((t) => t.task_id === attempt.task_id) ?? null;
    if (ACTIVE_ATTEMPT_STATUSES.has(attempt.status) && (attempt.validity === 'stale' || attempt.validity === 'uncertain')) {
      issues.push({
        kind: 'live_stale',
        tier: 4,
        task,
        attempt,
        detectedAtWorld: driftDetectedWorld(attempt, state),
        label: attempt.validity === 'stale' ? 'Lỗi thời' : 'Cần kiểm lại',
      });
    } else if (isPostCompletionDriftAttempt(state, attempt, task)) {
      issues.push({
        kind: 'live_stale',
        tier: 5,
        postCompletion: true,
        task,
        attempt,
        detectedAtWorld: driftDetectedWorld(attempt, state),
        label: attempt.validity === 'stale' ? 'Kết quả hoàn tất lỗi thời' : 'Kết quả hoàn tất cần kiểm lại',
      });
    }
  }
  for (const candidate of state.stale_candidates) {
    if (candidate.reason !== 'external_drift' || candidate.reuse !== 'NeedsAssessment') continue;
    issues.push({
      kind: 'stale_candidate',
      tier: 5,
      task: state.tasks.find((t) => t.task_id === candidate.task_id) ?? null,
      attempt: state.attempts.find((a) => a.attempt_id === candidate.attempt_id) ?? null,
      candidate,
      label: `Kết quả bị drift (${candidate.probe_status})`,
    });
  }
  return issues;
}

export interface DriftChoiceSpec {
  label: string;
  action: 'restart' | 'reverify' | 'repair' | 'discard' | 'mute' | 'disable_auto_cancel';
  mode?: 'handover' | 'fresh';
}

export interface DriftModalSpec {
  title: string;
  headRef: string | null;
  primary: DriftChoiceSpec;
  secondary: DriftChoiceSpec;
}

export function buildDriftModalSpec(issue: DriftIssue, state: RunStateView): DriftModalSpec {
  const driftSource = issue.candidate?.drift_source ?? issue.attempt?.drift_source;
  const headRef = driftSource === 'repository_head' && state.world_state?.head_ref
    ? shortSha(state.world_state.head_ref)
    : null;

  if (issue.kind === 'drift_blocked') {
    return {
      title: 'Task đã bị chặn do tự chạy lại liên tiếp',
      headRef,
      primary: { label: 'Chạy lại trên nền mới (đặt lại bộ đếm)', action: 'restart', mode: 'handover' },
      secondary: { label: 'Tắt tự dừng cho run này', action: 'disable_auto_cancel' },
    };
  }
  if (issue.kind === 'stale_candidate' && issue.candidate) {
    if (issue.candidate.probe_status === 'clean' || issue.candidate.probe_status === 'pending') {
      return {
        title: 'Đánh giá lại kết quả trên nền mới',
        headRef,
        primary: {
          label: issue.candidate.has_runnable_checks
            ? 'Áp lên nền mới & chạy lại kiểm tra'
            : 'Áp lên nền mới & chuyển chờ duyệt (không gọi lại LLM)',
          action: 'reverify',
        },
        secondary: { label: 'Bỏ kết quả này & chạy lại từ đầu', action: 'discard' },
      };
    }
    return {
      title: 'Xung đột khi kiểm tra kết quả trên nền mới',
      headRef,
      primary: { label: 'Sửa xung đột với handover mới', action: 'repair' },
      secondary: { label: 'Bỏ kết quả này & chạy lại từ đầu', action: 'discard' },
    };
  }
  if (issue.postCompletion) {
    return {
      title: 'Kết quả đã hoàn tất bị ảnh hưởng bởi Drift',
      headRef,
      primary: { label: 'Chạy lại trên nền mới', action: 'restart', mode: 'handover' },
      secondary: { label: 'Bỏ qua tạm thời trong phiên này', action: 'mute' },
    };
  }
  return {
    title:
      issue.attempt?.validity === 'uncertain'
        ? 'Lượt đang chạy cần kiểm lại do Drift'
        : 'Lượt đang chạy bị lỗi thời do Drift',
    headRef,
    primary: { label: 'Dừng & chạy lại trên nền mới', action: 'restart', mode: 'handover' },
    secondary: { label: 'Để chạy tiếp (sẽ chặn merge)', action: 'mute' },
  };
}
