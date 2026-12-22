import { useState } from 'react';
import { Button } from '../../components/ui';
import { useCentral } from '../../state/store';

export function RepoDefaultsInspector() {
  const {
    selectedRepo,
    repos,
    profiles,
    prefs,
    activeRun,
    client,
    setRepoDefaults,
    runAction,
    isPending,
    errors,
    refreshActive,
  } = useCentral();
  const repoPref = selectedRepo ? prefs.repos[selectedRepo] : undefined;
  const defaultLeader = repoPref?.defaultLeaderProfileId ?? activeRun?.state.leader_profile ?? '';
  const defaultWorker = repoPref?.defaultWorkerProfileId ?? activeRun?.state.worker_profile ?? '';
  const syncSig = `${selectedRepo}:${activeRun?.state.run_id ?? ''}:${defaultLeader}:${defaultWorker}`;
  const [syncedSig, setSyncedSig] = useState(syncSig);
  const [leaderId, setLeaderId] = useState(defaultLeader);
  const [workerId, setWorkerId] = useState(defaultWorker);
  const [saved, setSaved] = useState('');

  if (syncSig !== syncedSig) {
    setSyncedSig(syncSig);
    setLeaderId(defaultLeader);
    setWorkerId(defaultWorker);
    setSaved('');
  }

  if (!selectedRepo) {
    return <p className="text-xs text-[var(--muted)]">Chưa chọn repository.</p>;
  }

  const access = repos[selectedRepo]?.leaderAccess;
  const actionKey = `defaults:${selectedRepo}`;

  return (
    <div className="flex flex-col gap-3 text-xs">
      <div className="font-mono-code break-all rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5 text-[11px] text-[var(--muted)]">
        {selectedRepo}
      </div>
      {access ? (
        <p className={access.readable ? 'text-[var(--teal-text)]' : 'text-[var(--muted)]'}>
          Quyền đọc mã workspace: {access.readable ? 'Có thể đọc ✓' : `Không đọc được (${access.reason ?? 'giới hạn'})`}
        </p>
      ) : null}

      <label className="flex flex-col gap-1">
        <span className="text-[var(--muted)]">Leader mặc định cho repo này</span>
        <select
          value={leaderId}
          onChange={(e) => {
            setLeaderId(e.target.value);
            setSaved('');
          }}
          className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
        >
          <option value="">-- Chưa chọn --</option>
          {profiles.map((p) => (
            <option key={p.profile_id} value={p.profile_id}>
              {p.name} ({p.provider} · {p.model})
            </option>
          ))}
        </select>
      </label>

      <label className="flex flex-col gap-1">
        <span className="text-[var(--muted)]">Worker mặc định cho repo này</span>
        <select
          value={workerId}
          onChange={(e) => {
            setWorkerId(e.target.value);
            setSaved('');
          }}
          className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
        >
          <option value="">-- Chưa chọn --</option>
          {profiles.map((p) => (
            <option key={p.profile_id} value={p.profile_id}>
              {p.name} ({p.provider} · {p.model})
            </option>
          ))}
        </select>
      </label>

      <Button
        variant="primary"
        size="sm"
        disabled={isPending(actionKey)}
        onClick={() =>
          void runAction(actionKey, async () => {
            setRepoDefaults(selectedRepo, leaderId || undefined, workerId || undefined);
            if (activeRun) {
              if (leaderId || activeRun.state.leader_profile) {
                await client.setRunProfile(activeRun.state.run_id, 'leader', leaderId || null);
              }
              if (workerId || activeRun.state.worker_profile) {
                await client.setRunProfile(activeRun.state.run_id, 'worker', workerId || null);
              }
              await refreshActive();
            }
            setSaved('Đã lưu cấu hình mặc định cho repo.');
          })
        }
      >
        Lưu mặc định
      </Button>
      {errors[actionKey] ? <p className="text-[var(--red-text)]">{errors[actionKey]}</p> : null}
      {saved ? <p className="text-[var(--teal-text)]">{saved}</p> : null}
    </div>
  );
}
