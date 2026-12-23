import { useEffect, useRef, useState } from 'react';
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
  const repoRunSig = `${selectedRepo}:${activeRun?.state.run_id ?? ''}`;
  const defaultsSig = `${defaultLeader}:${defaultWorker}`;
  const [syncedRepoRunSig, setSyncedRepoRunSig] = useState(repoRunSig);
  const [syncedDefaultsSig, setSyncedDefaultsSig] = useState(defaultsSig);
  const [dirty, setDirty] = useState(false);
  const [leaderId, setLeaderId] = useState(defaultLeader);
  const [workerId, setWorkerId] = useState(defaultWorker);
  const [saved, setSaved] = useState('');

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const repoRunSigRef = useRef(repoRunSig);
  repoRunSigRef.current = repoRunSig;

  if (repoRunSig !== syncedRepoRunSig) {
    setSyncedRepoRunSig(repoRunSig);
    setSyncedDefaultsSig(defaultsSig);
    setDirty(false);
    setLeaderId(defaultLeader);
    setWorkerId(defaultWorker);
    setSaved('');
  } else if (!dirty && defaultsSig !== syncedDefaultsSig) {
    setSyncedDefaultsSig(defaultsSig);
    setLeaderId(defaultLeader);
    setWorkerId(defaultWorker);
  }

  if (!selectedRepo) {
    return <p className="text-xs text-[var(--muted)]">Chưa chọn repository.</p>;
  }

  const access = repos[selectedRepo]?.leaderAccess;
  const actionKey = `defaults:${selectedRepo}`;
  const selectedLeaderProfile = profiles.find((p) => p.profile_id === leaderId);
  const selectedWorkerProfile = profiles.find((p) => p.profile_id === workerId);
  const hasUnsupportedProfile =
    selectedLeaderProfile?.capability?.status === 'unsupported' ||
    selectedWorkerProfile?.capability?.status === 'unsupported';

  return (
    <div className="flex flex-col gap-3 text-xs">
      <div className="font-mono-code break-all rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5 text-[11px] text-[var(--muted)]">
        {selectedRepo}
      </div>
      {access ? (
        <p className={access.readable ? 'text-[var(--teal-text)]' : 'text-[var(--muted)]'}>
          Workspace Leader:{' '}
          {access.readable
            ? 'Trực tiếp trên workspace ✓ (quyền do harness quản lý)'
            : `Chưa gắn workspace (${access.reason ?? 'giới hạn'})`}
        </p>
      ) : null}

      <label className="flex flex-col gap-1">
        <span className="text-[var(--muted)]">Leader mặc định cho repo này</span>
        <select
          value={leaderId}
          onChange={(e) => {
            setLeaderId(e.target.value);
            setDirty(true);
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
            setDirty(true);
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

      {hasUnsupportedProfile ? (
        <p className="rounded-lg border border-[var(--amber)] bg-[var(--amber-soft)] px-2.5 py-1.5 text-[var(--amber-text)]">
          Harness của profile đang chọn chưa được kích hoạt trên daemon (mở Cài đặt Agent → Harnesses trên daemon để kích hoạt và khởi động lại daemon).
        </p>
      ) : null}

      <Button
        variant="primary"
        size="sm"
        disabled={isPending(actionKey)}
        onClick={() => {
          const targetRepo = selectedRepo;
          const targetRun = activeRun;
          const nextLeader = leaderId;
          const nextWorker = workerId;
          const clickRepoRunSig = repoRunSig;
          setSaved('');
          void runAction(actionKey, async () => {
            if (targetRun) {
              if (nextLeader || targetRun.state.leader_profile) {
                await client.setRunProfile(targetRun.state.run_id, 'leader', nextLeader || null);
              }
              if (nextWorker || targetRun.state.worker_profile) {
                await client.setRunProfile(targetRun.state.run_id, 'worker', nextWorker || null);
              }
            }
            setRepoDefaults(targetRepo, nextLeader || undefined, nextWorker || undefined);
            if (targetRun) {
              await refreshActive();
            }
            if (mountedRef.current && repoRunSigRef.current === clickRepoRunSig) {
              setDirty(false);
              setSaved('Đã lưu cấu hình mặc định cho repo.');
            }
          });
        }}
      >
        Lưu mặc định
      </Button>
      {errors[actionKey] ? <p className="text-[var(--red-text)]">{errors[actionKey]}</p> : null}
      {saved ? <p className="text-[var(--teal-text)]">{saved}</p> : null}
    </div>
  );
}
