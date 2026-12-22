import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TOKEN_STORAGE_KEY } from '../../api/token';
import type { ProfileRecord, RunSnapshot } from '../../api/types';
import { App } from '../../App';
import type { DriftIssue } from '../../domain/drift';
import { CentralProvider, useCentral } from '../../state/store';
import { DriftInspector } from '../inspector/DriftInspector';
import { InboxInspector } from '../inspector/InboxInspector';
import { RepoDefaultsInspector } from '../inspector/RepoDefaultsInspector';
import { WorkerInspector } from '../inspector/WorkerInspector';
import { AgentSettingsModal, StopConfirmModal } from '../settings/Modals';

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
  const { selectRepo, selectRun, setModal, openInspector, inspector, mutedDriftKeys, activeRun } = useCentral();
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

  it('initializes InboxInspector asSecret from entry.is_secret and clears secret value on submit/unmount', async () => {
    const run = makeSnapshot('run-inbox', '/repos/inbox', {
      inbox: [
        {
          key: 'q-secret',
          kind: 'question',
          status: 'pending',
          preview: 'Nhập API key của bạn',
          preview_hash: 'hash-sec',
          is_secret: true,
        },
      ],
    });
    const { calls } = setupSeededFetch({ runs: [run] });

    const { unmount } = render(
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

    await userEvent.type(input, 'sk-super-secret');
    expect(submitBtn).toBeEnabled();
    await userEvent.click(submitBtn);

    expect(input.value).toBe('');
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
    expect(within(dialog).getByText(/Vui lòng nhập tên profile và model id/i)).toBeInTheDocument();
    expect(calls.filter((c) => c.url === '/v1/profiles' && c.method === 'POST')).toHaveLength(0);

    await userEvent.type(within(dialog).getByPlaceholderText('Tên profile'), '  Fast Codex  ');
    await userEvent.type(within(dialog).getByPlaceholderText('model id'), '  gpt-5-mini  ');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Tạo profile' }));

    await waitFor(() => {
      const postCall = calls.find((c) => c.url === '/v1/profiles' && c.method === 'POST');
      expect(postCall?.body).toEqual({
        name: 'Fast Codex',
        provider: 'codex',
        model: 'gpt-5-mini',
      });
    });
  });

  it('WorkerInspector displays attempt logs, artifacts with path, and Leader review action', async () => {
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
    const { calls } = setupSeededFetch({ runs: [run] });

    render(
      <CentralProvider>
        <HarnessControls />
        <WorkerInspector attemptId="att-1" />
      </CentralProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('active-run-id')).toHaveTextContent('run-w'));
    await userEvent.click(screen.getByRole('button', { name: 'Open Worker' }));

    await waitFor(() => expect(screen.getByText('Worker started')).toBeInTheDocument());
    expect(screen.getByText('src/main.rs')).toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: /Yêu cầu Leader xem lại/i }));
    await waitFor(() => {
      const reviewCall = calls.find((c) => c.url === '/v1/runs/run-w/leader/review' && c.method === 'POST');
      expect(reviewCall?.body).toEqual({ task: 't1', objective: 'Rà soát tiến độ và tính hợp lệ' });
    });
  });
});
