import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TOKEN_STORAGE_KEY } from '../../api/token';
import type { ProfileRecord, RunSnapshot } from '../../api/types';
import { App } from '../../App';
import { collectAttentionForRun } from '../../domain/attention';
import type { DriftIssue } from '../../domain/drift';
import { PREFS_V2_KEY } from '../../domain/preferences';
import { CentralProvider, useCentral } from '../../state/store';
import { DriftInspector } from '../inspector/DriftInspector';
import { InboxInspector } from '../inspector/InboxInspector';
import { RepoDefaultsInspector } from '../inspector/RepoDefaultsInspector';
import { WorkerInspector } from '../inspector/WorkerInspector';
import { AddRepoModal, AgentSettingsModal, ConnectModal, StopConfirmModal } from '../settings/Modals';

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function makeSnapshot(
  runId: string,
  repository: string,
  overrides: Partial<RunSnapshot['state']> = {},
): RunSnapshot {
  return {
    instance_epoch: 'ep-1',
    revision: 3,
    last_seq: 3,
    state: {
      run_id: runId,
      revision: 3,
      created: true,
      goal: `Goal for ${runId}`,
      repository,
      control: 'Running',
      holds: [],
      active_plan: 'plan-1',
      pending_plan: null,
      worker_profile: 'prof-worker',
      leader_profile: 'prof-leader',
      world_state: {
        revision: 5,
        source_kind: 'git',
        head_ref: 'abcdef1234567890',
        dirty_fingerprint: 'fp1234567890',
        observed_at: 100,
      },
      drift_policy: {
        auto_cancel_on_stale: false,
        max_auto_restarts_per_task: 2,
        global_config_patterns: [],
      },
      leader_discussion: [],
      plans: [],
      tasks: [],
      attempts: [],
      inbox: [],
      artifacts: [],
      usage: {},
      stale_candidates: [],
      ...overrides,
    },
  };
}

interface FetchCall {
  url: string;
  method: string;
  body: unknown;
}

function setupSeededFetch(options: {
  runs: RunSnapshot[];
  profiles?: ProfileRecord[];
  onRequest?: (call: FetchCall) => Response | Promise<Response> | undefined;
}) {
  const calls: FetchCall[] = [];
  const runMap = new Map(options.runs.map((r) => [r.state.run_id, r]));
  const profiles = options.profiles ?? [
    { profile_id: 'prof-leader', name: 'Leader One', provider: 'codex', model: 'gpt-5', effort: 'high' },
    { profile_id: 'prof-worker', name: 'Worker One', provider: 'muse', model: 'sonnet', effort: 'medium' },
  ];

  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? 'GET').toUpperCase();
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    const call: FetchCall = { url, method, body };
    calls.push(call);

    if (options.onRequest) {
      const custom = await options.onRequest(call);
      if (custom) return custom;
    }

    if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
    if (url === '/v1/profiles' && method === 'GET') return jsonResponse({ items: profiles });
    if (url === '/app/models') return jsonResponse({ items: [] });
    if (url === '/app/provider-settings') {
      return jsonResponse({
        items: [
          {
            provider: 'codex',
            active: true,
            configured: true,
            valid_json: true,
            installed: true,
            cli_version: '0.167.1',
            supported_versions: ['0.167.1'],
            models: ['gpt-5', 'gpt-5-mini'],
            enable_catalog_models: true,
            revision: 'rev-1',
          },
        ],
      });
    }
    if (url.startsWith('/v1/runs?')) {
      return jsonResponse({
        items: options.runs.map((r) => ({ run_id: r.state.run_id })),
        next_cursor: null,
      });
    }
    for (const [id, snap] of runMap) {
      if (url === `/v1/runs/${encodeURIComponent(id)}` && method === 'GET') return jsonResponse(snap);
      if (url.startsWith(`/v1/runs/${encodeURIComponent(id)}/chat`)) return jsonResponse({ items: [] });
      if (url.startsWith(`/v1/runs/${encodeURIComponent(id)}/logs`)) {
        return jsonResponse({ entries: [{ seq: 1, detail: 'Worker started' }] });
      }
      if (url === `/v1/runs/${encodeURIComponent(id)}/artifacts`) {
        return jsonResponse({
          items: [{ id: 'art-1', kind: 'patch', hash: 'abc123456789', path: 'src/main.rs', task_id: 't1' }],
        });
      }
      if (url === `/app/runs/${encodeURIComponent(id)}/leader-workspace-access`) {
        return jsonResponse({ readable: true });
      }
    }
    return jsonResponse({ ok: true });
  });

  vi.stubGlobal('fetch', fetchMock);
  sessionStorage.setItem(TOKEN_STORAGE_KEY, 'test-token');
  return { fetchMock, calls };
}

function HarnessControls({
  onSelectRepo,
}: {
  onSelectRepo?: string;
}) {
  const { selectRepo, selectRun, setModal, openInspector, refreshActive, inspector, mutedDriftKeys, activeRun } =
    useCentral();
  return (
    <div>
      {onSelectRepo ? (
        <button type="button" onClick={() => selectRepo(onSelectRepo)}>
          Switch Repo
        </button>
      ) : null}
      <button type="button" onClick={() => selectRun('/repos/a', 'run-a')}>
        Select Run A
      </button>
      <button type="button" onClick={() => selectRun('/repos/b', 'run-b')}>
        Select Run B
      </button>
      <button type="button" onClick={() => void refreshActive()}>
        Refresh Active
      </button>
      <button type="button" onClick={() => setModal('connect')}>
        Open Connect Modal
      </button>
      <button type="button" onClick={() => setModal('stop-confirm')}>
        Open Stop Modal
      </button>
      <button type="button" onClick={() => setModal('agent-settings')}>
        Open Agent Modal
      </button>
      <button type="button" onClick={() => openInspector({ kind: 'worker', attemptId: 'att-1' })}>
        Open Worker
      </button>
      <span data-testid="inspector-kind">{inspector.kind}</span>
      <span data-testid="muted-count">{mutedDriftKeys.size}</span>
      <span data-testid="active-run-id">{activeRun?.state.run_id ?? ''}</span>
    </div>
  );
}

describe('Inspector, Modals & App Command Cockpit', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    sessionStorage.clear();
    localStorage.clear();
  });

  it('renders App Command Cockpit shell without any Văn phòng tab', () => {
    render(
      <CentralProvider>
        <App />
      </CentralProvider>,
    );
    expect(screen.getByText('Central')).toBeInTheDocument();
    expect(screen.getByText('Cần bạn')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Leader' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Plan' })).toBeInTheDocument();
    expect(screen.queryByText(/Văn phòng/i)).not.toBeInTheDocument();
  });

  it('validates Drift policy max_auto_restarts_per_task and submits valid values, resetting when run changes', async () => {
    const runA = makeSnapshot('run-a', '/repos/a', {
      drift_policy: { auto_cancel_on_stale: true, max_auto_restarts_per_task: 4, global_config_patterns: [] },
    });
    const runB = makeSnapshot('run-b', '/repos/b', {
      drift_policy: { auto_cancel_on_stale: false, max_auto_restarts_per_task: 1, global_config_patterns: [] },
    });
    const { calls } = setupSeededFetch({
      runs: [runA, runB],
      onRequest: ({ url, method }) => {
        if (url.endsWith('/drift-policy') && method === 'PUT') {
          return jsonResponse({ policy: { auto_cancel_on_stale: true, max_auto_restarts_per_task: 3, global_config_patterns: [] } });
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-a'));
    await userEvent.click(screen.getByRole('button', { name: 'Select Run A' }));

    const numberInput = screen.getByLabelText(/Số lần tự chạy lại tối đa/i) as HTMLInputElement;
    expect(numberInput.value).toBe('4');

    for (const invalid of ['-1', '11', '1.5']) {
      fireEvent.change(numberInput, { target: { value: invalid } });
      await userEvent.click(screen.getByRole('button', { name: 'Lưu chính sách Drift' }));
      expect(screen.getByText(/số nguyên từ 0 đến 10/i)).toBeInTheDocument();
    }
    expect(calls.filter((c) => c.url.endsWith('/drift-policy'))).toHaveLength(0);

    fireEvent.change(numberInput, { target: { value: '3' } });
    await userEvent.click(screen.getByRole('button', { name: 'Lưu chính sách Drift' }));
    await waitFor(() => {
      const policyCall = calls.find((c) => c.url === '/v1/runs/run-a/drift-policy' && c.method === 'PUT');
      expect(policyCall?.body).toEqual({
        auto_cancel_on_stale: true,
        max_auto_restarts_per_task: 3,
      });
    });

    await userEvent.click(screen.getByRole('button', { name: 'Select Run B' }));
    await waitFor(() => {
      expect((screen.getByLabelText(/Số lần tự chạy lại tối đa/i) as HTMLInputElement).value).toBe('1');
    });
  });

  it('invokes expected DriftInspector endpoints for restart, reverify, repair, discard, mute, and disable_auto_cancel', async () => {
    const task = {
      task_id: 't1',
      plan_hash: 'p1',
      kind: 'code',
      objective: 'Sửa module auth',
      status: 'Running',
      depends_on: [],
      data_depends_on: [],
      verify: { method: 'command', criteria: ['cargo test'] },
      criteria_hash: 'c1',
      profile_id: null,
      max_repair_rounds: 2,
      repair_rounds_used: 0,
      auto_restarts_used: 1,
      drift_blocked: false,
    };
    const attempt = {
      attempt_id: 'att-1',
      task_id: 't1',
      plan_hash: 'p1',
      status: 'Running',
      profile_id: 'prof-worker',
      created_at: 10,
      session: null,
      validity: 'stale' as const,
      drift_reason: 'head_moved',
      drift_source: 'repository_head',
      drifted_paths: ['src/auth.rs'],
      base_world_revision: 1,
      detected_at_world_revision: 5,
      auto_cancel_requested: false,
      recommended_action: 'restart',
      predecessor: null,
    };
    const run = makeSnapshot('run-drift', '/repos/drift', {
      tasks: [task],
      attempts: [attempt],
    });

    const { calls } = setupSeededFetch({
      runs: [run],
      onRequest: ({ url }) => {
        if (url.endsWith('/reverify')) return jsonResponse({ reverified: true, has_runnable_checks: true, probe: {} });
        if (url.endsWith('/restart')) return jsonResponse({ new_attempt: 'att-2', awaiting_cancel: false });
        if (url.endsWith('/repair')) return jsonResponse({ new_attempt: 'att-3' });
        if (url.endsWith('/discard')) return jsonResponse({ synced_commit: null });
        if (url.endsWith('/drift-policy')) return jsonResponse({ policy: run.state.drift_policy });
        return undefined;
      },
    });

    const liveIssue: DriftIssue = {
      kind: 'live_stale',
      tier: 4,
      task,
      attempt,
      label: 'Lỗi thời',
    };
    const cleanCandidateIssue: DriftIssue = {
      kind: 'stale_candidate',
      tier: 5,
      task,
      attempt,
      candidate: {
        attempt_id: 'att-1',
        task_id: 't1',
        bound_plan: 'p1',
        candidate_hash: 'cand-1',
        reuse: 'NeedsAssessment',
        reason: 'external_drift',
        drift_source: 'repository_head',
        drifted_paths: ['src/auth.rs'],
        base_world_revision: 1,
        detected_at_world_revision: 5,
        probe_status: 'clean',
        conflicting_paths: [],
        has_runnable_checks: true,
        recommended_action: 'reverify',
      },
      label: 'Kết quả bị drift (clean)',
    };
    const conflictCandidateIssue: DriftIssue = {
      ...cleanCandidateIssue,
      candidate: {
        ...cleanCandidateIssue.candidate!,
        probe_status: 'conflict',
        conflicting_paths: ['src/auth.rs'],
      },
      label: 'Kết quả bị drift (conflict)',
    };
    const blockedIssue: DriftIssue = {
      kind: 'drift_blocked',
      tier: 3,
      task: { ...task, drift_blocked: true },
      attempt,
      label: 'Task đã tự dừng',
    };

    const { rerender } = render(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector issue={liveIssue} />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-drift'));

    // live_stale: restart + mute
    await userEvent.click(screen.getByRole('button', { name: /Dừng & chạy lại trên nền mới/i }));
    await waitFor(() =>
      expect(calls.some((c) => c.url === '/v1/runs/run-drift/attempts/att-1/restart' && c.method === 'POST')).toBe(true),
    );
    await userEvent.click(screen.getByRole('button', { name: /Để chạy tiếp/i }));
    expect(screen.getByTestId('muted-count')).toHaveTextContent('1');

    // stale_candidate (clean): reverify + discard
    rerender(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector issue={cleanCandidateIssue} />
      </CentralProvider>,
    );
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-drift'));
    await userEvent.click(screen.getByRole('button', { name: /Áp lên nền mới & chạy lại kiểm tra/i }));
    await waitFor(() =>
      expect(calls.some((c) => c.url === '/v1/runs/run-drift/stale/att-1/reverify' && c.method === 'POST')).toBe(true),
    );
    await userEvent.click(screen.getByRole('button', { name: /Bỏ kết quả này & chạy lại từ đầu/i }));
    await waitFor(() =>
      expect(calls.some((c) => c.url === '/v1/runs/run-drift/stale/att-1/discard' && c.method === 'POST')).toBe(true),
    );

    // stale_candidate (conflict): repair
    rerender(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector issue={conflictCandidateIssue} />
      </CentralProvider>,
    );
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-drift'));
    await userEvent.click(screen.getByRole('button', { name: /Sửa xung đột với handover mới/i }));
    await waitFor(() =>
      expect(calls.some((c) => c.url === '/v1/runs/run-drift/stale/att-1/repair' && c.method === 'POST')).toBe(true),
    );

    // drift_blocked: disable_auto_cancel
    rerender(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector issue={blockedIssue} />
      </CentralProvider>,
    );
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-drift'));
    await userEvent.click(screen.getByRole('button', { name: /Tắt tự dừng cho run này/i }));
    await waitFor(() => {
      const policyCall = calls.find((c) => c.url === '/v1/runs/run-drift/drift-policy' && c.method === 'PUT');
      expect(policyCall?.body).toEqual({ auto_cancel_on_stale: false });
    });
  });

  it('initializes InboxInspector asSecret from entry.is_secret and clears secret value on submit/switch/unmount', async () => {
    const run = makeSnapshot('run-inbox', '/repos/inbox', {
      inbox: [
        {
          key: 'q-secret',
          kind: 'Question',
          status: 'Pending',
          preview: 'Nhập API key của bạn',
          preview_hash: 'hash-sec',
          is_secret: true,
        },
        {
          key: 'q-secret-2',
          kind: 'Question',
          status: 'Pending',
          preview: 'Nhập token thứ hai',
          preview_hash: 'hash-sec-2',
          is_secret: true,
        },
      ],
    });
    const { calls } = setupSeededFetch({ runs: [run] });

    const { rerender, unmount } = render(
      <CentralProvider>
        <HarnessControls />
        <InboxInspector inboxKey="q-secret" />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByText('Nhập API key của bạn')).toBeInTheDocument());

    const checkbox = screen.getByRole('checkbox') as HTMLInputElement;
    expect(checkbox.checked).toBe(true);

    const input = screen.getByPlaceholderText('Nhập giá trị mật...') as HTMLInputElement;
    expect(input.type).toBe('password');

    // Guard empty submit
    const submitBtn = screen.getByRole('button', { name: 'Gửi trả lời' });
    expect(submitBtn).toBeDisabled();

    // Switching inboxKey clears secretValue immediately
    await userEvent.type(input, 'unsaved-secret');
    expect(input.value).toBe('unsaved-secret');
    rerender(
      <CentralProvider>
        <HarnessControls />
        <InboxInspector inboxKey="q-secret-2" />
      </CentralProvider>,
    );
    await waitFor(() => expect(screen.getByText('Nhập token thứ hai')).toBeInTheDocument());
    expect((screen.getByPlaceholderText('Nhập giá trị mật...') as HTMLInputElement).value).toBe('');

    // Switch back and submit secret
    rerender(
      <CentralProvider>
        <HarnessControls />
        <InboxInspector inboxKey="q-secret" />
      </CentralProvider>,
    );
    await waitFor(() => expect(screen.getByText('Nhập API key của bạn')).toBeInTheDocument());

    const secretInput = screen.getByPlaceholderText('Nhập giá trị mật...') as HTMLInputElement;
    await userEvent.type(secretInput, 'sk-super-secret');
    const submitBtn2 = screen.getByRole('button', { name: 'Gửi trả lời' });
    expect(submitBtn2).toBeEnabled();
    await userEvent.click(submitBtn2);

    expect(secretInput.value).toBe('');
    await waitFor(() => {
      const ansCall = calls.find((c) => c.url === '/v1/runs/run-inbox/inbox/answer');
      expect(ansCall?.body).toEqual({
        key: 'q-secret',
        preview_hash: 'hash-sec',
        secret: 'sk-super-secret',
      });
    });

    unmount();
  });

  it('handles PascalCase Approval inbox entry: approve and trimmed required decline reason', async () => {
    const run = makeSnapshot('run-app', '/repos/app', {
      inbox: [
        {
          key: 'app-1',
          kind: 'Approval',
          status: 'Pending',
          preview: 'Cho phép chạy migration?',
          preview_hash: 'hash-app',
        },
      ],
    });
    expect(collectAttentionForRun(run, new Set())[0]?.title).toBe('Yêu cầu phê duyệt');

    const { calls } = setupSeededFetch({ runs: [run] });

    render(
      <CentralProvider>
        <HarnessControls />
        <InboxInspector inboxKey="app-1" />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByText('Cho phép chạy migration?')).toBeInTheDocument());
    expect(screen.getByText('Yêu cầu phê duyệt')).toBeInTheDocument();

    const reasonInput = screen.getByPlaceholderText('Lý do từ chối (bắt buộc)');
    const declineBtn = screen.getByRole('button', { name: 'Từ chối' });
    const approveBtn = screen.getByRole('button', { name: 'Chấp thuận' });

    // Blank / whitespace reason keeps Từ chối disabled
    expect(declineBtn).toBeDisabled();
    await userEvent.type(reasonInput, '   ');
    expect(declineBtn).toBeDisabled();

    // Non-empty reason enables Từ chối and sends trimmed reason
    await userEvent.type(reasonInput, '  Không an toàn  ');
    expect(declineBtn).toBeEnabled();
    await userEvent.click(declineBtn);

    await waitFor(() => {
      const declineCall = calls.find((c) => c.url === '/v1/runs/run-app/inbox/decline' && c.method === 'POST');
      expect(declineCall?.body).toEqual({
        key: 'app-1',
        preview_hash: 'hash-app',
        reason: 'Không an toàn',
      });
    });

    await userEvent.click(approveBtn);
    await waitFor(() => {
      const approveCall = calls.find((c) => c.url === '/v1/runs/run-app/inbox/approve' && c.method === 'POST');
      expect(approveCall?.body).toEqual({
        key: 'app-1',
        preview_hash: 'hash-app',
      });
    });
  });

  it('StopConfirmModal sends string unit variant "Stop" rather than { Stop: {} }', async () => {
    const run = makeSnapshot('run-stop', '/repos/stop', { control: 'Running' });
    const { calls } = setupSeededFetch({
      runs: [run],
      onRequest: ({ url }) => {
        if (url.startsWith('/v1/commands')) return jsonResponse({ run_id: 'run-stop', revision: 4, result: 'ok' });
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <StopConfirmModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-stop'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Stop Modal' }));

    const dialog = await screen.findByRole('dialog');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Dừng công việc' }));

    await waitFor(() => {
      const cmdCall = calls.find((c) => c.url.startsWith('/v1/commands'));
      expect(cmdCall).toBeDefined();
      expect((cmdCall?.body as { command: unknown }).command).toBe('Stop');
    });
  });

  it('RepoDefaultsInspector calls POST /v1/runs/{id}/profile and syncs defaults when selectedRepo changes', async () => {
    const runA = makeSnapshot('run-a', '/repos/a', {
      leader_profile: 'prof-leader',
      worker_profile: 'prof-worker',
    });
    const runB = makeSnapshot('run-b', '/repos/b', {
      leader_profile: 'prof-worker',
      worker_profile: 'prof-leader',
    });
    const { calls } = setupSeededFetch({ runs: [runA, runB] });

    render(
      <CentralProvider>
        <HarnessControls onSelectRepo="/repos/b" />
        <RepoDefaultsInspector />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-a'));
    await userEvent.click(screen.getByRole('button', { name: 'Select Run A' }));

    const leaderSelect = screen.getByLabelText(/Leader mặc định/i) as HTMLSelectElement;
    const workerSelect = screen.getByLabelText(/Worker mặc định/i) as HTMLSelectElement;
    expect(leaderSelect.value).toBe('prof-leader');
    expect(workerSelect.value).toBe('prof-worker');

    await userEvent.selectOptions(leaderSelect, 'prof-worker');
    await userEvent.click(screen.getByRole('button', { name: 'Lưu mặc định' }));

    await waitFor(() => {
      const profileCalls = calls.filter((c) => c.url === '/v1/runs/run-a/profile' && c.method === 'POST');
      expect(profileCalls).toHaveLength(2);
      expect(profileCalls[0].body).toEqual({ role: 'leader', profile: 'prof-worker' });
      expect(profileCalls[1].body).toEqual({ role: 'worker', profile: 'prof-worker' });
    });
    expect(calls.some((c) => c.url.startsWith('/v1/commands'))).toBe(false);

    // Switch repo -> dropdowns sync to repo B's run/defaults
    await userEvent.click(screen.getByRole('button', { name: 'Switch Repo' }));
    await waitFor(() => {
      expect((screen.getByLabelText(/Leader mặc định/i) as HTMLSelectElement).value).toBe('prof-worker');
      expect((screen.getByLabelText(/Worker mặc định/i) as HTMLSelectElement).value).toBe('prof-leader');
    });
  });

  it('RepoDefaultsInspector does not persist localStorage defaults when setRunProfile fails and preserves dirty choice on poll', async () => {
    let serverLeader = 'prof-leader';
    let serverRev = 3;
    const baseRun = makeSnapshot('run-a', '/repos/a', {
      leader_profile: 'prof-leader',
      worker_profile: 'prof-worker',
    });
    setupSeededFetch({
      runs: [baseRun],
      onRequest: ({ url, method }) => {
        if (url === '/v1/runs/run-a' && method === 'GET') {
          return jsonResponse({
            ...baseRun,
            revision: serverRev,
            state: { ...baseRun.state, revision: serverRev, leader_profile: serverLeader },
          });
        }
        if (url === '/v1/runs/run-a/profile' && method === 'POST') {
          return jsonResponse({ error: { code: 'save_failed', message: 'Không thể cập nhật profile run' } }, 500);
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <RepoDefaultsInspector />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-a'));

    const leaderSelect = screen.getByLabelText(/Leader mặc định/i) as HTMLSelectElement;
    await userEvent.selectOptions(leaderSelect, 'prof-worker');

    // Simulate background poll updating server leader_profile while user has unsaved selection
    serverLeader = 'prof-leader';
    serverRev = 4;
    await userEvent.click(screen.getByRole('button', { name: 'Refresh Active' }));
    await waitFor(() => expect(leaderSelect.value).toBe('prof-worker'));

    // Remote failure must surface error and NOT persist preferences in localStorage
    await userEvent.click(screen.getByRole('button', { name: 'Lưu mặc định' }));
    await waitFor(() => expect(screen.getByText('Không thể cập nhật profile run')).toBeInTheDocument());
    expect(screen.queryByText(/Đã lưu cấu hình mặc định/i)).not.toBeInTheDocument();
    const rawPrefs = localStorage.getItem(PREFS_V2_KEY);
    const parsedPrefs = rawPrefs ? (JSON.parse(rawPrefs) as { repos?: Record<string, { defaultLeaderProfileId?: string }> }) : {};
    expect(parsedPrefs.repos?.['/repos/a']?.defaultLeaderProfileId).toBeUndefined();
  });

  it('AgentSettingsModal validates non-empty name and model before submitting', async () => {
    const run = makeSnapshot('run-s', '/repos/s');
    const { calls } = setupSeededFetch({
      runs: [run],
      onRequest: ({ url, method }) => {
        if (url === '/v1/profiles' && method === 'POST') {
          return jsonResponse({
            profile_id: 'prof-new',
            name: 'Fast Codex',
            provider: 'codex',
            model: 'gpt-5-mini',
            effort: 'medium',
          });
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <AgentSettingsModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-s'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Agent Modal' }));

    const dialog = await screen.findByRole('dialog');
    await waitFor(() => expect(within(dialog).getByText(/v0\.167\.1 · 2 models/i)).toBeInTheDocument());

    await userEvent.click(within(dialog).getByRole('button', { name: 'Tạo profile' }));
    expect(within(dialog).getByText(/Vui lòng nhập tên profile và chọn model/i)).toBeInTheDocument();
    expect(calls.filter((c) => c.url === '/v1/profiles' && c.method === 'POST')).toHaveLength(0);

    await userEvent.type(within(dialog).getByPlaceholderText('Tên profile'), '  Fast Codex  ');
    await userEvent.selectOptions(within(dialog).getByLabelText('Chọn model'), 'gpt-5-mini');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Tạo profile' }));

    await waitFor(() => {
      const postCall = calls.find((c) => c.url === '/v1/profiles' && c.method === 'POST');
      expect(postCall?.body).toEqual({
        name: 'Fast Codex',
        provider: 'codex',
        model: 'gpt-5-mini',
        effort: 'medium',
      });
    });
  });

  it('AgentSettingsModal lists agy provider, populates model dropdown from /app/models, and submits provider agy', async () => {
    const run = makeSnapshot('run-agy', '/repos/agy');
    const { calls } = setupSeededFetch({
      runs: [run],
      onRequest: ({ url, method }) => {
        if (url === '/app/provider-settings' && method === 'GET') {
          return jsonResponse({
            items: [
              {
                provider: 'codex',
                active: true,
                configured: true,
                valid_json: true,
                installed: true,
                cli_version: '0.167.1',
                supported_versions: ['0.167.1'],
                models: ['gpt-5'],
                enable_catalog_models: true,
                revision: 'rev-1',
              },
              {
                provider: 'agy',
                active: false,
                configured: true,
                valid_json: true,
                installed: true,
                cli_version: '1.6.2',
                supported_versions: ['1.6.2'],
                models: ['gemini-4-neon'],
                enable_catalog_models: true,
                revision: 'rev-2',
              },
            ],
          });
        }
        if (url === '/app/models' && method === 'GET') {
          return jsonResponse({
            items: [
              {
                provider: 'codex',
                models: ['gpt-5'],
                discovered: ['gpt-5-mini'],
              },
              {
                provider: 'agy',
                models: ['gemini-4-neon', 'gemini-4-hydrogen'],
                discovered: ['gemini-4-hydrogen', 'gemini-pro-orchestrator-neon'],
              },
            ],
          });
        }
        if (url === '/v1/profiles' && method === 'POST') {
          return jsonResponse({
            profile_id: 'prof-agy',
            name: 'Agy Neon',
            provider: 'agy',
            model: 'gemini-4-neon',
            effort: 'medium',
          });
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <AgentSettingsModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-agy'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Agent Modal' }));

    const dialog = await screen.findByRole('dialog');
    const providerSelect = dialog.querySelector('select') as HTMLSelectElement;
    expect(providerSelect).not.toBeNull();
    const agyOption = within(providerSelect).getByRole('option', { name: 'agy' }) as HTMLOptionElement;
    expect(agyOption.value).toBe('agy');

    const modelSelect = within(dialog).getByLabelText('Chọn model') as HTMLSelectElement;
    await waitFor(() => expect(modelSelect.value).toBe('gpt-5'));

    await userEvent.selectOptions(providerSelect, 'agy');
    await waitFor(() => expect(within(dialog).getByText('Chờ khởi động lại')).toBeInTheDocument());

    await waitFor(() => {
      const optionValues = Array.from(modelSelect.querySelectorAll('option')).map((opt) => opt.value);
      expect(optionValues).toEqual([
        'gemini-4-hydrogen',
        'gemini-4-neon',
        'gemini-pro-orchestrator-neon',
        '__custom__',
      ]);
    });

    await userEvent.type(within(dialog).getByPlaceholderText('Tên profile'), 'Agy Neon');
    await userEvent.selectOptions(modelSelect, 'gemini-4-neon');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Tạo profile' }));

    await waitFor(() => {
      const postCall = calls.find((c) => c.url === '/v1/profiles' && c.method === 'POST');
      expect(postCall?.body).toEqual({
        name: 'Agy Neon',
        provider: 'agy',
        model: 'gemini-4-neon',
        effort: 'medium',
      });
    });
  });

  it('WorkerInspector scopes artifacts to attempt/task, formats empty logs, and supports Leader review', async () => {
    const run = makeSnapshot('run-w', '/repos/w', {
      tasks: [
        {
          task_id: 't1',
          plan_hash: 'p1',
          kind: 'code',
          objective: 'Viết test',
          status: 'Running',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'command', criteria: ['pnpm test'] },
          criteria_hash: 'c1',
          profile_id: null,
          max_repair_rounds: 2,
          repair_rounds_used: 0,
          auto_restarts_used: 0,
          drift_blocked: false,
        },
      ],
      attempts: [
        {
          attempt_id: 'att-1',
          task_id: 't1',
          plan_hash: 'p1',
          status: 'Running',
          profile_id: 'prof-worker',
          created_at: 10,
          session: null,
          validity: 'valid',
          drift_reason: null,
          drift_source: null,
          drifted_paths: [],
          base_world_revision: 1,
          detected_at_world_revision: null,
          auto_cancel_requested: false,
          recommended_action: 'none',
          predecessor: null,
        },
      ],
    });
    const { calls } = setupSeededFetch({
      runs: [run],
      onRequest: ({ url }) => {
        if (url === '/v1/runs/run-w/logs?limit=50&attempt=att-1') {
          return jsonResponse({ entries: [{ seq: 1, detail: 'Worker started' }, { seq: 2 }] });
        }
        if (url === '/v1/runs/run-w/artifacts') {
          return jsonResponse({
            items: [
              { id: 'art-1', kind: 'patch', hash: 'aaa111222333', path: 'src/main.rs', task_id: 't1', attempt_id: 'att-1' },
              { id: 'art-2', kind: 'patch', hash: 'bbb111222333', path: 'src/other_att.rs', task_id: 't1', attempt_id: 'att-2' },
              { id: 'art-3', kind: 'log', hash: 'ccc111222333', path: 'src/task_legacy.rs', task_id: 't1', attempt_id: null },
              { id: 'art-4', kind: 'patch', hash: 'ddd111222333', path: 'src/other_task.rs', task_id: 't2', attempt_id: null },
            ],
          });
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <WorkerInspector attemptId="att-1" />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-w'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Worker' }));

    await waitFor(() => expect(screen.getByText('Worker started')).toBeInTheDocument());
    expect(screen.getByText('(không có chi tiết)')).toBeInTheDocument();
    expect(screen.getByText('Kết quả / Artifacts (2)')).toBeInTheDocument();
    expect(screen.getByText('src/main.rs')).toBeInTheDocument();
    expect(screen.getByText('src/task_legacy.rs')).toBeInTheDocument();
    expect(screen.queryByText('src/other_att.rs')).not.toBeInTheDocument();
    expect(screen.queryByText('src/other_task.rs')).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: /Yêu cầu Leader xem lại/i }));
    await waitFor(() => {
      const reviewCall = calls.find((c) => c.url === '/v1/runs/run-w/leader/review' && c.method === 'POST');
      expect(reviewCall?.body).toEqual({ task: 't1', objective: 'Rà soát tiến độ và tính hợp lệ' });
    });
  });

  it('DriftInspector resets driftCheck summary on run_id change, ignores stale check completion, and shows reverified: false feedback', async () => {
    const task = {
      task_id: 't1',
      plan_hash: 'p1',
      kind: 'code',
      objective: 'Kiểm tra stale drift',
      status: 'AwaitingVerification',
      depends_on: [],
      data_depends_on: [],
      verify: { method: 'command', criteria: ['cargo test'] },
      criteria_hash: 'c1',
      profile_id: null,
      max_repair_rounds: 2,
      repair_rounds_used: 0,
      auto_restarts_used: 0,
      drift_blocked: false,
    };
    const runA = makeSnapshot('run-a', '/repos/a', {
      tasks: [task],
      stale_candidates: [
        {
          attempt_id: 'att-1',
          task_id: 't1',
          bound_plan: 'p1',
          candidate_hash: 'cand-1',
          reuse: 'NeedsAssessment',
          reason: 'external_drift',
          drift_source: 'repository_head',
          drifted_paths: ['src/auth.rs'],
          base_world_revision: 1,
          detected_at_world_revision: 5,
          probe_status: 'clean',
          conflicting_paths: [],
          has_runnable_checks: true,
          recommended_action: 'reverify',
        },
      ],
    });
    const runB = makeSnapshot('run-b', '/repos/b');

    let resolveDriftA!: (res: Response) => void;
    let driftCheckMode: 'sync' | 'deferred' = 'sync';
    setupSeededFetch({
      runs: [runA, runB],
      onRequest: ({ url, method }) => {
        if (url === '/v1/runs/run-a/drift/check' && method === 'POST') {
          if (driftCheckMode === 'deferred') {
            return new Promise<Response>((resolve) => {
              resolveDriftA = resolve;
            });
          }
          return jsonResponse({
            observer_available: true,
            world_state: runA.state.world_state,
            changes_recorded: 2,
            impacted_attempts: ['att-1'],
          });
        }
        if (url === '/v1/runs/run-a/stale/att-1/reverify' && method === 'POST') {
          return jsonResponse({
            reverified: false,
            has_runnable_checks: true,
            probe: { reason: 'check_failed' },
          });
        }
        return undefined;
      },
    });

    const { rerender } = render(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-a'));
    await userEvent.click(screen.getByRole('button', { name: 'Select Run A' }));

    // Normal driftCheck shows summary, then switching run resets it
    await userEvent.click(screen.getByRole('button', { name: /Kiểm tra Drift ngay/i }));
    await waitFor(() =>
      expect(screen.getByText('Đã kiểm tra: 2 thay đổi mới · 1 lượt bị ảnh hưởng.')).toBeInTheDocument(),
    );

    await userEvent.click(screen.getByRole('button', { name: 'Select Run B' }));
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-b'));
    expect(screen.queryByText(/Đã kiểm tra: 2 thay đổi mới/)).not.toBeInTheDocument();

    // Deferred driftCheck on run-a does not overwrite run-b after switching
    await userEvent.click(screen.getByRole('button', { name: 'Select Run A' }));
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-a'));
    driftCheckMode = 'deferred';
    await userEvent.click(screen.getByRole('button', { name: /Kiểm tra Drift ngay/i }));
    await userEvent.click(screen.getByRole('button', { name: 'Select Run B' }));
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-b'));

    await act(async () => {
      resolveDriftA(
        jsonResponse({
          observer_available: true,
          world_state: runA.state.world_state,
          changes_recorded: 9,
          impacted_attempts: ['att-1', 'att-2'],
        }),
      );
      await new Promise((r) => setTimeout(r, 20));
    });
    expect(screen.queryByText(/Đã kiểm tra: 9 thay đổi mới/)).not.toBeInTheDocument();

    // Reverify returning reverified: false keeps inspector open and shows notice
    await userEvent.click(screen.getByRole('button', { name: 'Select Run A' }));
    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-a'));
    const candidateIssue: DriftIssue = {
      kind: 'stale_candidate',
      tier: 5,
      task,
      attempt: null,
      candidate: runA.state.stale_candidates[0],
      label: 'Kết quả bị drift (clean)',
    };
    rerender(
      <CentralProvider>
        <HarnessControls />
        <DriftInspector issue={candidateIssue} />
      </CentralProvider>,
    );
    await userEvent.click(screen.getByRole('button', { name: /Áp lên nền mới & chạy lại kiểm tra/i }));
    await waitFor(() =>
      expect(
        screen.getByText(
          'Không thể xác minh lại lượt chạy này — bạn có thể chọn Sửa lại hoặc Bỏ qua. (check_failed)',
        ),
      ).toBeInTheDocument(),
    );
  });

  it('AgentSettingsModal displays provider and createProfile errors cleanly, and ConnectModal handles file upload & reset safely', async () => {
    const run = makeSnapshot('run-m', '/repos/m');
    setupSeededFetch({
      runs: [run],
      onRequest: ({ url, method }) => {
        if (url === '/app/provider-settings') {
          return jsonResponse({ error: { code: 'daemon_err', message: 'Harness tạm thời không khả dụng' } }, 503);
        }
        if (url === '/v1/profiles' && method === 'POST') {
          return jsonResponse({ error: { code: 'conflict', message: 'Tên profile đã tồn tại' } }, 409);
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <AgentSettingsModal />
        <ConnectModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-m'));

    // AgentSettingsModal error display
    await userEvent.click(screen.getByRole('button', { name: 'Open Agent Modal' }));
    const agentDialog = await screen.findByRole('dialog');
    await waitFor(() =>
      expect(within(agentDialog).getByText('Harness tạm thời không khả dụng')).toBeInTheDocument(),
    );

    await userEvent.type(within(agentDialog).getByPlaceholderText('Tên profile'), 'Dup Profile');
    await userEvent.selectOptions(within(agentDialog).getByLabelText('Chọn model'), '__custom__');
    await userEvent.type(within(agentDialog).getByPlaceholderText('Nhập model id...'), 'gpt-5');
    await userEvent.click(within(agentDialog).getByRole('button', { name: 'Tạo profile' }));
    await waitFor(() => expect(within(agentDialog).getByText('Tên profile đã tồn tại')).toBeInTheDocument());

    await userEvent.keyboard('{Escape}');

    // ConnectModal file upload reads token & resets file input value
    await userEvent.click(screen.getByRole('button', { name: 'Open Connect Modal' }));
    const connectDialog = await screen.findByRole('dialog');
    const fileInput = within(connectDialog).getByLabelText(/Chọn tệp khoá/i) as HTMLInputElement;
    const tokenInput = within(connectDialog).getByLabelText('Khoá truy cập') as HTMLInputElement;

    const goodFile = new File(['  file-secret-token  \n'], 'daemon.token', { type: 'text/plain' });
    await userEvent.upload(fileInput, goodFile);
    await waitFor(() => expect(tokenInput.value).toBe('file-secret-token'));
    expect(fileInput.value).toBe('');

    // Failing file.text() displays error cleanly and still resets input
    const badFile = new File(['x'], 'bad.token', { type: 'text/plain' });
    badFile.text = () => Promise.reject(new Error('Không thể đọc file'));
    fireEvent.change(fileInput, { target: { files: [badFile] } });
    await waitFor(() => expect(within(connectDialog).getByText('Không thể đọc file')).toBeInTheDocument());
    expect(fileInput.value).toBe('');
  });

  it('AgentSettingsModal populates model & effort dropdowns and handles disconnected / 401 auth states cleanly', async () => {
    const run = makeSnapshot('run-prof', '/repos/p');
    const { calls } = setupSeededFetch({
      runs: [run],
      onRequest: ({ url, method }) => {
        if (url === '/app/models') {
          return jsonResponse({
            items: [
              {
                provider: 'agy',
                models: ['gemini-4-neon'],
                discovered: ['gemini-4-hydrogen'],
                reasoning_efforts: {
                  'gemini-4-neon': { values: ['low', 'high'], default: 'high' },
                  'gemini-4-hydrogen': { values: ['low', 'medium'], default: 'medium' },
                },
              },
            ],
          });
        }
        if (url === '/v1/profiles' && method === 'POST') {
          return jsonResponse({ error: { code: 'auth_required', message: 'missing or invalid bearer token' } }, 401);
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <AgentSettingsModal />
        <ConnectModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-prof'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Agent Modal' }));
    const agentDialog = await screen.findByRole('dialog');

    await userEvent.selectOptions(within(agentDialog).getByLabelText('Chọn provider'), 'agy');
    const modelSelect = within(agentDialog).getByLabelText('Chọn model') as HTMLSelectElement;
    await waitFor(() => expect(within(modelSelect).getByRole('option', { name: 'gemini-4-neon' })).toBeInTheDocument());
    await userEvent.selectOptions(modelSelect, 'gemini-4-neon');

    const effortSelect = within(agentDialog).getByLabelText('Mức suy luận') as HTMLSelectElement;
    await waitFor(() => expect(effortSelect.value).toBe('high'));

    await userEvent.type(within(agentDialog).getByPlaceholderText('Tên profile'), 'Neon Leader');
    await userEvent.click(within(agentDialog).getByRole('button', { name: 'Tạo profile' }));

    await waitFor(() => {
      const post = calls.find((c) => c.url === '/v1/profiles' && c.method === 'POST');
      expect(post?.body).toEqual({
        name: 'Neon Leader',
        provider: 'agy',
        model: 'gemini-4-neon',
        effort: 'high',
      });
    });
    await waitFor(() =>
      expect(within(agentDialog).getAllByText(/Phiên kết nối không hợp lệ hoặc đã hết hạn/).length).toBeGreaterThan(0),
    );
    await userEvent.click(within(agentDialog).getAllByRole('button', { name: 'Kết nối lại' })[0]);
    expect(await screen.findByRole('heading', { name: 'Kết nối Central' })).toBeInTheDocument();
  });

  it('AddRepoModal browses directories, shows Git badges, navigates into folders, and opens selected repo', async () => {
    const run = makeSnapshot('run-fs', '/home/user/Code/alpha');
    setupSeededFetch({
      runs: [run],
      onRequest: ({ url }) => {
        if (url === '/app/fs/browse') {
          return jsonResponse({
            current: '/home/user',
            parent: '/home',
            is_git: false,
            roots: [{ label: 'Home', path: '/home/user' }],
            entries: [{ name: 'Code', path: '/home/user/Code', is_git: false }],
          });
        }
        if (url === '/app/fs/browse?path=%2Fhome%2Fuser%2FCode') {
          return jsonResponse({
            current: '/home/user/Code',
            parent: '/home/user',
            is_git: false,
            roots: [{ label: 'Home', path: '/home/user' }],
            entries: [{ name: 'demo-repo', path: '/home/user/Code/demo-repo', is_git: true }],
          });
        }
        return undefined;
      },
    });

    function OpenAddRepoButton() {
      const { setModal, selectedRepo } = useCentral();
      return (
        <div>
          <button type="button" onClick={() => setModal('add-repo')}>
            Open Add Repo Modal
          </button>
          <span data-testid="picked-repo">{selectedRepo}</span>
        </div>
      );
    }

    render(
      <CentralProvider>
        <OpenAddRepoButton />
        <AddRepoModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('picked-repo')).toHaveTextContent('/home/user/Code/alpha'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Add Repo Modal' }));
    const dialog = await screen.findByRole('dialog');

    await waitFor(() => expect(within(dialog).getByText('Code')).toBeInTheDocument());
    await userEvent.click(within(dialog).getByRole('button', { name: 'Vào' }));

    await waitFor(() => expect(within(dialog).getByText('demo-repo')).toBeInTheDocument());
    expect(within(dialog).getByText('Git')).toBeInTheDocument();

    await userEvent.click(within(dialog).getByText('demo-repo'));
    await userEvent.click(within(dialog).getByRole('button', { name: 'Mở repo' }));

    await waitFor(() => expect(screen.getByTestId('picked-repo')).toHaveTextContent('/home/user/Code/demo-repo'));
  });

  it('AgentSettingsModal disables submit and offers Kết nối ngay when disconnected', async () => {
    vi.stubGlobal('fetch', vi.fn());
    sessionStorage.clear();

    render(
      <CentralProvider>
        <HarnessControls />
        <AgentSettingsModal />
        <ConnectModal />
      </CentralProvider>,
    );

    await userEvent.click(screen.getByRole('button', { name: 'Open Agent Modal' }));
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(/Bạn chưa kết nối với daemon Central/)).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Tạo profile' })).toBeDisabled();
    await userEvent.click(within(dialog).getByRole('button', { name: 'Kết nối ngay' }));
    expect(await screen.findByRole('heading', { name: 'Kết nối Central' })).toBeInTheDocument();
  });

  it('AgentSettingsModal activates an installed unconfigured agy harness and shows restart notice', async () => {
    const run = makeSnapshot('run-agy', '/home/user/Code/hrm');
    let saved = false;
    const { calls } = setupSeededFetch({
      runs: [run],
      profiles: [
        {
          profile_id: 'prof-agy',
          name: 'AGY',
          provider: 'agy',
          model: 'gemini-4-carbon',
          effort: 'medium',
          capability: { status: 'unsupported', detail: 'provider not configured' },
        },
      ],
      onRequest: ({ url, method }) => {
        if (url === '/app/models') {
          return jsonResponse({
            items: [
              {
                provider: 'agy',
                models: [],
                discovered: ['gemini-4-carbon', 'gemini-helium'],
              },
            ],
          });
        }
        if (url === '/app/provider-settings' && method === 'GET') {
          return jsonResponse({
            items: [
              {
                provider: 'agy',
                active: false,
                configured: saved,
                valid_json: true,
                installed: true,
                cli_version: '1.6.2',
                supported_versions: ['1.6.2'],
                models: saved ? ['gemini-4-carbon', 'gemini-helium'] : [],
                enable_catalog_models: true,
                revision: saved ? 'rev-agy-2' : null,
              },
            ],
          });
        }
        if (url === '/app/provider-settings' && method === 'POST') {
          saved = true;
          return jsonResponse({ status: 'saved', restart_required: true });
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <HarnessControls />
        <AgentSettingsModal />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-agy'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Agent Modal' }));
    const dialog = await screen.findByRole('dialog');

    expect(await within(dialog).findByText('Chưa khả dụng')).toBeInTheDocument();
    expect(within(dialog).getByText('Chưa kích hoạt')).toBeInTheDocument();

    await userEvent.click(within(dialog).getByRole('button', { name: 'Kích hoạt' }));

    await waitFor(() => {
      const post = calls.find((c) => c.url === '/app/provider-settings' && c.method === 'POST');
      expect(post?.body).toEqual({
        provider: 'agy',
        cli_version: '1.6.2',
        models: ['gemini-4-carbon', 'gemini-helium'],
        enable_catalog_models: true,
        revision: null,
      });
    });

    expect(await within(dialog).findByText('Chờ khởi động lại')).toBeInTheDocument();
    expect(
      within(dialog).getByText(/Đã lưu cấu hình agy vào ~\/\.central\/agy\.json\. Hãy khởi động lại daemon Central để kích hoạt\./),
    ).toBeInTheDocument();
  });

  it('RepoDefaultsInspector warns when a selected profile harness is unsupported', async () => {
    const run = makeSnapshot('run-hrm', '/home/user/Code/hrm', {
      leader_profile: 'prof-agy-leader',
    });
    setupSeededFetch({
      runs: [run],
      profiles: [
        {
          profile_id: 'prof-agy-leader',
          name: 'AGY',
          provider: 'agy',
          model: 'gemini-4-carbon',
          effort: 'medium',
          capability: { status: 'unsupported', detail: 'provider not configured' },
        },
      ],
    });

    render(
      <CentralProvider>
        <RepoDefaultsInspector />
      </CentralProvider>,
    );

    expect(
      await screen.findByText(/Harness của profile đang chọn chưa được kích hoạt trên daemon/i),
    ).toBeInTheDocument();
  });

  it('InboxInspector toggles secret input visibility and WorkerInspector previews artifact content inline', async () => {
    const run = makeSnapshot('run-art', '/home/user/Code/auth', {
      tasks: [
        {
          task_id: 't1',
          plan_hash: 'p1',
          kind: 'code',
          objective: 'Emit patch',
          status: 'Completed',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'cmd', criteria: [] },
          criteria_hash: 'c1',
          profile_id: null,
          max_repair_rounds: 1,
          repair_rounds_used: 0,
          auto_restarts_used: 0,
          drift_blocked: false,
        },
      ],
      attempts: [
        {
          attempt_id: 'att-1',
          task_id: 't1',
          plan_hash: 'p1',
          status: 'Completed',
          profile_id: null,
          created_at: 1,
          session: null,
          validity: 'valid',
          drift_reason: null,
          drift_source: null,
          drifted_paths: [],
          base_world_revision: 1,
          detected_at_world_revision: null,
          auto_cancel_requested: false,
          recommended_action: 'none',
          predecessor: null,
        },
      ],
      inbox: [
        {
          key: 'sec-1',
          kind: 'question',
          status: 'Pending',
          preview: 'Enter API secret',
          preview_hash: 'sh1',
          is_secret: true,
        },
      ],
    });
    setupSeededFetch({
      runs: [run],
      onRequest: ({ url }) => {
        if (url === '/v1/runs/run-art/artifacts') {
          return jsonResponse({
            items: [
              { id: 'art-1', kind: 'patch', hash: 'abc123456789', path: 'src/auth.rs', task_id: 't1', attempt_id: 'att-1' },
            ],
          });
        }
        if (url.startsWith('/v1/runs/run-art/artifacts/art-1/content')) {
          return jsonResponse({
            id: 'art-1',
            hash: 'abc123456789',
            offset: 0,
            truncated: false,
            content_hex: '',
            content_text: '@@ -1 +1 @@\n+fn verify() {}',
          });
        }
        return undefined;
      },
    });

    render(
      <CentralProvider>
        <InboxInspector inboxKey="sec-1" />
        <WorkerInspector attemptId="att-1" />
      </CentralProvider>,
    );

    const secretInput = (await screen.findByPlaceholderText('Nhập giá trị mật...')) as HTMLInputElement;
    expect(secretInput.type).toBe('password');
    await userEvent.click(screen.getByRole('button', { name: 'Hiện giá trị mật' }));
    expect(secretInput.type).toBe('text');
    await userEvent.click(screen.getByRole('button', { name: 'Ẩn giá trị mật' }));
    expect(secretInput.type).toBe('password');

    await userEvent.click(await screen.findByRole('button', { name: /src\/auth\.rs/i }));
    expect(await screen.findByText(/\+fn verify\(\) \{\}/)).toBeInTheDocument();
  });

  it('ConnectModal toggles token visibility and strips optional Bearer prefix and quotes', async () => {
    const authHeaders: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const headers = (init?.headers ?? {}) as Record<string, string>;
        if (headers.Authorization) authHeaders.push(headers.Authorization);
        if (url === '/v1/meta') {
          return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-conn' });
        }
        if (url.startsWith('/v1/runs')) return jsonResponse({ items: [], next_cursor: null });
        if (url === '/v1/profiles') return jsonResponse({ items: [] });
        if (url === '/app/models') return jsonResponse({ items: [] });
        return jsonResponse({ ok: true });
      }),
    );
    sessionStorage.clear();

    render(
      <CentralProvider>
        <HarnessControls />
        <ConnectModal />
      </CentralProvider>,
    );

    await userEvent.click(screen.getByRole('button', { name: 'Open Connect Modal' }));
    const dialog = await screen.findByRole('dialog');
    const tokenInput = within(dialog).getByLabelText('Khoá truy cập') as HTMLInputElement;
    expect(tokenInput.type).toBe('password');

    await userEvent.click(within(dialog).getByRole('button', { name: 'Hiện khoá truy cập' }));
    expect(tokenInput.type).toBe('text');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Ẩn khoá truy cập' }));
    expect(tokenInput.type).toBe('password');

    await userEvent.type(tokenInput, '"Bearer my-clean-token"');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Kết nối' }));

    await waitFor(() => {
      expect(authHeaders[0]).toBe('Bearer my-clean-token');
    });
  });
});
