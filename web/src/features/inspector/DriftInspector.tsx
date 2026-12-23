import { useEffect, useRef, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import type { ReverifyResponse } from '../../api/types';
import { Badge, Button, cn } from '../../components/ui';
import {
  autoRestartBanner,
  buildDriftModalSpec,
  collectDriftIssues,
  driftDetectedWorld,
  shortSha,
  type DriftChoiceSpec,
  type DriftIssue,
} from '../../domain/drift';
import { useCentral } from '../../state/store';

function driftIssueKey(item: DriftIssue): string {
  return `${item.kind}:${item.candidate?.attempt_id ?? item.attempt?.attempt_id ?? item.task?.task_id ?? ''}`;
}

function needsAttemptId(action: DriftChoiceSpec['action']): boolean {
  return action === 'restart' || action === 'reverify' || action === 'repair' || action === 'discard';
}

function formatReverifyFailure(res: ReverifyResponse): string {
  const base = 'Không thể xác minh lại lượt chạy này — bạn có thể chọn Sửa lại hoặc Bỏ qua.';
  const rawDetail =
    res.reason ??
    res.detail ??
    (typeof res.probe?.reason === 'string' ? res.probe.reason : undefined) ??
    (typeof res.probe?.detail === 'string' ? res.probe.detail : undefined);
  const detail = rawDetail?.trim();
  return detail ? `${base} (${detail})` : base;
}

function PolicyForm() {
  const { activeRun, client, runAction, isPending, errors, refreshActive } = useCentral();
  const state = activeRun?.state;
  const policy = state?.drift_policy;
  const serverAutoCancel = Boolean(policy?.auto_cancel_on_stale);
  const serverMaxRestarts = String(policy?.max_auto_restarts_per_task ?? 2);
  const policySig = `${serverAutoCancel}:${serverMaxRestarts}`;
  const [syncedPolicySig, setSyncedPolicySig] = useState(policySig);
  const [dirty, setDirty] = useState(false);
  const [autoCancel, setAutoCancel] = useState(serverAutoCancel);
  const [maxRestarts, setMaxRestarts] = useState(serverMaxRestarts);
  const [savedMsg, setSavedMsg] = useState('');
  const [localErr, setLocalErr] = useState('');
  const key = `policy:${state?.run_id ?? 'none'}`;

  if (!dirty && policySig !== syncedPolicySig) {
    setSyncedPolicySig(policySig);
    setAutoCancel(serverAutoCancel);
    setMaxRestarts(serverMaxRestarts);
  }

  if (!state) return null;

  return (
    <div className="flex flex-col gap-2.5 border-t border-[var(--line)] pt-3.5">
      <div className="text-[10.5px] font-bold uppercase tracking-wider text-[var(--muted)]">
        Chính sách Drift cho run này
      </div>
      <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--ink)]">
        <input
          type="checkbox"
          checked={autoCancel}
          onChange={(e) => {
            setAutoCancel(e.target.checked);
            setDirty(true);
            setSavedMsg('');
          }}
        />
        <span>Tự dừng &amp; chạy lại khi phát hiện xung đột trực tiếp</span>
      </label>
      <label className="flex flex-col gap-1 text-xs">
        <span className="text-[var(--muted)]">Số lần tự chạy lại tối đa (0–10)</span>
        <input
          type="number"
          min={0}
          max={10}
          step={1}
          value={maxRestarts}
          onChange={(e) => {
            setMaxRestarts(e.target.value);
            setDirty(true);
            setSavedMsg('');
            setLocalErr('');
          }}
          className="font-mono-code tabular-nums rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] px-2.5 py-1.5 text-xs text-[var(--ink)]"
        />
      </label>
      <Button
        size="sm"
        disabled={isPending(key)}
        onClick={() => {
          const trimmed = maxRestarts.trim();
          const parsed = Number(trimmed);
          if (!/^\d+$/.test(trimmed) || !Number.isInteger(parsed) || parsed < 0 || parsed > 10) {
            setLocalErr('Số lần tự chạy lại tối đa phải là số nguyên từ 0 đến 10.');
            return;
          }
          void runAction(key, async () => {
            await client.setDriftPolicy(state.run_id, {
              auto_cancel_on_stale: autoCancel,
              max_auto_restarts_per_task: parsed,
            });
            await refreshActive();
            setDirty(false);
            setSyncedPolicySig(`${autoCancel}:${parsed}`);
            setSavedMsg('Đã lưu chính sách Drift.');
          });
        }}
      >
        Lưu chính sách Drift
      </Button>
      {localErr || errors[key] ? <p className="text-xs text-[var(--red-text)]">{localErr || errors[key]}</p> : null}
      {savedMsg ? <p className="text-xs text-[var(--teal-text)]">{savedMsg}</p> : null}
    </div>
  );
}

export function DriftInspector({ issue }: { issue?: DriftIssue }) {
  const { activeRun, client, openInspector, closeInspector, muteAttempt, runAction, isPending, errors, refreshActive } =
    useCentral();
  const [checkSummary, setCheckSummary] = useState('');
  const [reverifyNotice, setReverifyNotice] = useState('');
  const state = activeRun?.state;
  const runId = state?.run_id ?? '';
  const attemptId = issue?.candidate?.attempt_id ?? issue?.attempt?.attempt_id ?? '';
  const targetSig = `${runId}:${issue?.kind ?? ''}:${attemptId}`;

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const runIdRef = useRef(runId);
  runIdRef.current = runId;
  const targetSigRef = useRef(targetSig);
  targetSigRef.current = targetSig;
  const checkSeqRef = useRef(0);

  useEffect(() => {
    checkSeqRef.current += 1;
    setCheckSummary('');
  }, [runId]);

  useEffect(() => {
    setReverifyNotice('');
  }, [targetSig]);

  if (!state) {
    return <p className="text-xs text-[var(--muted)]">Chưa có công việc nào đang mở để kiểm tra Drift.</p>;
  }

  if (!issue) {
    const world = state.world_state;
    const issues = collectDriftIssues(state);
    const checkKey = `drift-check:${state.run_id}`;
    return (
      <div className="flex flex-col gap-3.5">
        <div className="rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-3 text-xs">
          <div className="mb-2 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Trạng thái mã nguồn (world_state)
          </div>
          {world ? (
            <dl className="grid grid-cols-[88px_1fr] gap-y-1.5">
              <dt className="text-[var(--muted)]">Revision</dt>
              <dd className="font-mono-code tabular-nums text-[var(--ink)]">{world.revision}</dd>
              <dt className="text-[var(--muted)]">Nguồn</dt>
              <dd className="font-mono-code text-[var(--ink)]">{world.source_kind}</dd>
              <dt className="text-[var(--muted)]">HEAD</dt>
              <dd className="font-mono-code tabular-nums text-[var(--teal-text)]">{shortSha(world.head_ref)}</dd>
              <dt className="text-[var(--muted)]">Dirty</dt>
              <dd className="font-mono-code tabular-nums text-[var(--ink-secondary)]">
                {shortSha(world.dirty_fingerprint)}
              </dd>
            </dl>
          ) : (
            <p className="text-[var(--muted)]">Chưa ghi nhận world_state cho run này.</p>
          )}
          <Button
            size="sm"
            variant="primary"
            className="mt-3 w-full"
            disabled={isPending(checkKey)}
            onClick={() => {
              const targetRunId = state.run_id;
              const seq = ++checkSeqRef.current;
              void runAction(checkKey, async () => {
                const res = await client.driftCheck(targetRunId);
                await refreshActive();
                if (!mountedRef.current || runIdRef.current !== targetRunId || checkSeqRef.current !== seq) {
                  return;
                }
                setCheckSummary(
                  `Đã kiểm tra: ${res.changes_recorded} thay đổi mới · ${res.impacted_attempts.length} lượt bị ảnh hưởng.`,
                );
              });
            }}
          >
            <RefreshCw className="h-3.5 w-3.5" /> Kiểm tra Drift ngay
          </Button>
          {checkSummary ? <p className="mt-2 text-xs text-[var(--teal-text)]">{checkSummary}</p> : null}
          {errors[checkKey] ? <p className="mt-2 text-xs text-[var(--red-text)]">{errors[checkKey]}</p> : null}
        </div>

        <div className="flex flex-col gap-2">
          <div className="text-[10.5px] font-bold uppercase tracking-wider text-[var(--muted)] tabular-nums">
            Mục cần xử lý ({issues.length})
          </div>
          {!issues.length ? (
            <p className="rounded-lg border border-dashed border-[var(--line)] bg-[var(--bg-dim)] p-3 text-xs text-[var(--muted)]">
              Không có lượt chạy hay kết quả nào bị drift.
            </p>
          ) : (
            issues.map((item) => (
              <div
                key={driftIssueKey(item)}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-2.5"
              >
                <div className="min-w-0">
                  <div className="truncate text-xs font-semibold text-[var(--ink)]">
                    {item.task?.objective ?? item.label}
                  </div>
                  <div className="text-[11px] text-[var(--muted)]">{item.label}</div>
                </div>
                <Button size="sm" onClick={() => openInspector({ kind: 'drift', issue: item })}>
                  Chi tiết
                </Button>
              </div>
            ))
          )}
        </div>
        <PolicyForm key={state.run_id} />
      </div>
    );
  }

  const spec = buildDriftModalSpec(issue, state);
  const banner = autoRestartBanner(issue.task, state.drift_policy);
  const driftedPaths = issue.candidate?.drifted_paths ?? issue.attempt?.drifted_paths ?? [];
  const conflictPaths = issue.candidate?.conflicting_paths ?? [];
  const actionKey = `drift-act:${attemptId || state.run_id}`;

  const execute = (choice: DriftChoiceSpec) => {
    if (choice.action === 'mute') {
      if (issue.attempt) muteAttempt(issue.attempt);
      closeInspector();
      return;
    }
    const clickRunId = state.run_id;
    const clickAttemptId = attemptId;
    const clickTargetSig = targetSig;
    setReverifyNotice('');
    void runAction(actionKey, async () => {
      let shouldClose = true;
      if (choice.action === 'restart') {
        await client.restartAttempt(clickRunId, clickAttemptId, choice.mode ?? 'handover');
      } else if (choice.action === 'reverify') {
        const res = await client.reverifyStale(clickRunId, clickAttemptId);
        if (!res.reverified) {
          shouldClose = false;
          if (mountedRef.current && targetSigRef.current === clickTargetSig) {
            setReverifyNotice(formatReverifyFailure(res));
          }
        }
      } else if (choice.action === 'repair') {
        await client.repairStale(clickRunId, clickAttemptId);
      } else if (choice.action === 'discard') {
        await client.discardStale(clickRunId, clickAttemptId);
      } else if (choice.action === 'disable_auto_cancel') {
        await client.setDriftPolicy(clickRunId, { auto_cancel_on_stale: false });
      }
      await refreshActive();
      if (shouldClose && mountedRef.current && targetSigRef.current === clickTargetSig) {
        closeInspector();
      }
    });
  };

  return (
    <div className="flex flex-col gap-3.5 text-xs">
      <div>
        <Badge tone="red">{spec.title}</Badge>
        {issue.task?.objective ? (
          <h3 className="mt-2 text-[14px] font-semibold tracking-tight text-[var(--ink)]">{issue.task.objective}</h3>
        ) : null}
      </div>

      {banner ? (
        <div
          className={cn(
            'rounded-lg border px-3 py-2 font-semibold tabular-nums',
            banner.blocked
              ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
              : 'border-[var(--amber-border)] bg-[var(--amber-soft)] text-[var(--amber-text)]',
          )}
        >
          {banner.text}
        </div>
      ) : null}

      <dl className="grid grid-cols-[100px_1fr] gap-y-1.5 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-3">
        <dt className="text-[var(--muted)]">Nguồn drift</dt>
        <dd className="font-mono-code text-[var(--ink)]">
          {issue.candidate?.drift_source ?? issue.attempt?.drift_source ?? '—'}
        </dd>
        {spec.headRef ? (
          <>
            <dt className="text-[var(--muted)]">HEAD mới</dt>
            <dd className="font-mono-code tabular-nums text-[var(--teal-text)]">{spec.headRef}</dd>
          </>
        ) : null}
        <dt className="text-[var(--muted)]">World</dt>
        <dd className="font-mono-code tabular-nums text-[var(--ink)]">
          {issue.candidate?.base_world_revision ?? issue.attempt?.base_world_revision ?? '—'} →{' '}
          {issue.candidate?.detected_at_world_revision ??
            (issue.attempt ? driftDetectedWorld(issue.attempt, state) : '—')}
        </dd>
        {issue.candidate ? (
          <>
            <dt className="text-[var(--muted)]">Probe</dt>
            <dd className="font-mono-code text-[var(--ink)]">{issue.candidate.probe_status}</dd>
          </>
        ) : null}
      </dl>

      {driftedPaths.length > 0 ? (
        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Đường dẫn bị thay đổi ({driftedPaths.length})
          </div>
          <ul className="font-mono-code flex flex-col gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-2.5 text-[11px] text-[var(--ink-secondary)]">
            {driftedPaths.map((p) => (
              <li key={p} className="break-all">
                {p}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {conflictPaths.length > 0 ? (
        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--red-text)]">
            Đường dẫn xung đột ({conflictPaths.length})
          </div>
          <ul className="font-mono-code flex flex-col gap-1 rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] p-2.5 text-[11px] text-[var(--red-text)]">
            {conflictPaths.map((p) => (
              <li key={p} className="break-all">
                {p}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      <div className="flex flex-col gap-2">
        <Button
          variant="danger"
          disabled={isPending(actionKey) || (needsAttemptId(spec.primary.action) && !attemptId)}
          onClick={() => execute(spec.primary)}
        >
          {spec.primary.label}
        </Button>
        <Button
          variant="secondary"
          disabled={isPending(actionKey) || (needsAttemptId(spec.secondary.action) && !attemptId)}
          onClick={() => execute(spec.secondary)}
        >
          {spec.secondary.label}
        </Button>
      </div>
      {reverifyNotice ? (
        <p className="rounded-lg border border-[var(--amber-border)] bg-[var(--amber-soft)] px-3 py-2 text-xs text-[var(--amber-text)]">
          {reverifyNotice}
        </p>
      ) : null}
      {errors[actionKey] ? <p className="text-xs text-[var(--red-text)]">{errors[actionKey]}</p> : null}
      <PolicyForm key={state.run_id} />
    </div>
  );
}
