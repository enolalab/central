import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TOKEN_STORAGE_KEY } from '../../api/token';
import type { ProfileRecord, RunSnapshot } from '../../api/types';
import { CentralProvider, useCentral } from '../../state/store';
import { GlobalAttentionFeed } from '../attention/GlobalAttentionFeed';
import { CommandPalette } from '../command-palette/CommandPalette';
import { ContextBar } from '../shell/ContextBar';
import { Sidebar } from '../sidebar/Sidebar';

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function makeSnapshot(
  runId: string,
  repository: string,
  overrides: Partial<RunSnapshot['state']> = {},
): RunSnapshot {
  return {
    instance_epoch: 'ep-1',
    revision: 1,
    last_seq: 1,
    state: {
      run_id: runId,
      revision: 1,
      created: true,
      goal: `Goal for ${runId}`,
      repository,
      control: 'Running',
      holds: [],
      active_plan: null,
      pending_plan: null,
      worker_profile: null,
      leader_profile: null,
      world_state: {
        revision: 1,
        source_kind: 'git',
        head_ref: 'abcdef1234567890',
        dirty_fingerprint: 'clean',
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

function StoreProbe({ pendingHold }: { pendingHold?: Promise<void> }) {
  const { modal, inspector, theme, centerView, activeTab, selectedRepo, activeRun, runAction } = useCentral();
  return (
    <div data-testid="probe">
      <span data-testid="modal">{modal}</span>
      <span data-testid="inspector">{inspector.kind}</span>
      <span data-testid="inspector-detail">
        {inspector.kind === 'inbox' ? inspector.key : ''}
      </span>
      <span data-testid="theme">{theme}</span>
      <span data-testid="centerView">{centerView}</span>
      <span data-testid="activeTab">{activeTab}</span>
      <span data-testid="selectedRepo">{selectedRepo}</span>
      <span data-testid="activeRunId">{activeRun?.state.run_id ?? ''}</span>
      {pendingHold && activeRun ? (
        <button
          type="button"
          onClick={() => {
            void runAction(`control:${activeRun.state.run_id}`, () => pendingHold);
          }}
        >
          Hold Control Pending
        </button>
      ) : null}
    </div>
  );
}

function setupSeededFetch(options: {
  runs: RunSnapshot[];
  profiles?: ProfileRecord[];
  accessByRun?: Record<string, { readable: boolean; reason?: string }>;
  onCommand?: (body: unknown, url: string) => Promise<Response> | Response;
}) {
  const runMap = new Map(options.runs.map((r) => [r.state.run_id, r]));
  const profiles = options.profiles ?? [];

  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
    if (url === '/v1/profiles') return jsonResponse({ items: profiles });
    if (url === '/app/models') return jsonResponse({ items: [] });
    if (url.startsWith('/v1/runs?')) {
      return jsonResponse({
        items: options.runs.map((r) => ({ run_id: r.state.run_id })),
        next_cursor: null,
      });
    }
    for (const [id, snap] of runMap) {
      if (url === `/v1/runs/${encodeURIComponent(id)}`) return jsonResponse(snap);
      if (url.startsWith(`/v1/runs/${encodeURIComponent(id)}/chat`)) return jsonResponse({ items: [] });
      if (url === `/v1/runs/${encodeURIComponent(id)}/artifacts`) return jsonResponse({ items: [] });
      if (url === `/app/runs/${encodeURIComponent(id)}/leader-workspace-access`) {
        return jsonResponse(options.accessByRun?.[id] ?? { readable: true });
      }
    }
    if (url.startsWith('/v1/commands') && options.onCommand) {
      const parsed = init?.body ? JSON.parse(String(init.body)) : null;
      return options.onCommand(parsed, url);
    }
    return jsonResponse({}, 404);
  });

  vi.stubGlobal('fetch', fetchMock);
  sessionStorage.setItem(TOKEN_STORAGE_KEY, 'test-token');
  return fetchMock;
}

describe('Navigation shell', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    sessionStorage.clear();
    localStorage.clear();
  });

  it('renders brand, Global Attention entry, ⌘K trigger, and footer controls in Sidebar', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <ContextBar />
        <GlobalAttentionFeed />
        <CommandPalette />
      </CentralProvider>,
    );
    expect(screen.getByText('Central')).toBeInTheDocument();
    expect(screen.getByText('Cần bạn')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /⌘K/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Mở repo/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Agent/i })).toBeInTheDocument();
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByPlaceholderText(/Tìm repo, cảnh báo, lệnh/i)).toBeInTheDocument();
  });

  it('switches to GlobalAttentionFeed and updates ContextBar when clicking Cần bạn', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <ContextBar />
        <GlobalAttentionFeed />
        <CommandPalette />
      </CentralProvider>,
    );

    expect(screen.getByText('Chưa chọn repo')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /Cần bạn/i }));
    expect(screen.getByText('Hàng đợi cần bạn xử lý (toàn cục)')).toBeInTheDocument();
    expect(screen.getByText('Không có việc nào đang chờ bạn')).toBeInTheDocument();
  });

  it('supports multi-repo Sidebar selection, leader profile + leaderAccess display, run history, and new draft', async () => {
    const profiles: ProfileRecord[] = [
      { profile_id: 'prof-alpha', name: 'Leader Alpha', provider: 'codex', model: 'gpt-5', effort: 'high' },
      { profile_id: 'prof-beta', name: 'Leader Beta', provider: 'muse', model: 'sonnet', effort: 'medium' },
    ];
    const alphaRun1 = makeSnapshot('run-a1', '/repos/alpha', {
      leader_profile: 'prof-alpha',
      control: 'Paused',
      usage: { total_tokens: 0, observed_tokens: 1250 },
    });
    const alphaRun2 = makeSnapshot('run-a2', '/repos/alpha', {
      leader_profile: 'prof-alpha',
      control: 'Running',
      usage: { total_tokens: 4200 },
    });
    const betaRun1 = makeSnapshot('run-b1', '/repos/beta', {
      leader_profile: 'prof-beta',
      control: 'Running',
    });

    setupSeededFetch({
      runs: [alphaRun1, alphaRun2, betaRun1],
      profiles,
      accessByRun: {
        'run-a1': { readable: true },
        'run-a2': { readable: true },
        'run-b1': { readable: false, reason: 'Outside workspace' },
      },
    });

    render(
      <CentralProvider>
        <Sidebar />
        <ContextBar />
        <StoreProbe />
      </CentralProvider>,
    );

    await waitFor(() => {
      expect(screen.getByText('Repos (2)')).toBeInTheDocument();
      expect(screen.getByText(/Leader Alpha · workspace ✓/)).toBeInTheDocument();
    });

    // Alpha is initially selected with Run #1 active; run history is expanded.
    expect(screen.getByTestId('selectedRepo')).toHaveTextContent('/repos/alpha');
    expect(screen.getByTestId('activeRunId')).toHaveTextContent('run-a1');
    expect(screen.getByText('Run #1')).toBeInTheDocument();
    expect(screen.getByText('Run #2')).toBeInTheDocument();
    expect(screen.getByText('/ Run #1')).toBeInTheDocument();
    // Minor #6 check: total_tokens === 0 falls back to observed_tokens > 0.
    expect(screen.getByText(/1\.250 tok/)).toBeInTheDocument();

    // Select Run #2 in Alpha.
    await userEvent.click(screen.getByRole('button', { name: /Run #2/ }));
    expect(screen.getByTestId('activeRunId')).toHaveTextContent('run-a2');
    expect(screen.getByText('/ Run #2')).toBeInTheDocument();
    expect(screen.getByText(/4\.200 tok/)).toBeInTheDocument();

    // Start new draft in Alpha and verify highlight + cleared active run.
    const draftBtn = screen.getByRole('button', { name: /Việc mới/i });
    await userEvent.click(draftBtn);
    expect(screen.getByTestId('activeRunId')).toHaveTextContent('');
    expect(screen.queryByText(/\/ Run #/)).not.toBeInTheDocument();
    expect(draftBtn.className).toContain('bg-[var(--elevated-strong)]');
    expect(draftBtn.className).toContain('font-semibold');

    // Switch to Beta repo and verify leaderAccess display.
    await userEvent.click(screen.getByTitle('/repos/beta'));
    expect(screen.getByTestId('selectedRepo')).toHaveTextContent('/repos/beta');
    await waitFor(() => {
      expect(screen.getByText(/Leader Beta · ngoài workspace/)).toBeInTheDocument();
    });
  });

  it('handles ContextBar actions: repo-defaults, drift-overview, Resume pending gate, and Stop pending gate / modal', async () => {
    const commandGate = deferred<Response>();
    const pendingHold = deferred<void>();
    const profiles: ProfileRecord[] = [
      { profile_id: 'prof-1', name: 'Leader One', provider: 'codex', model: 'gpt-5', effort: 'high' },
    ];
    let currentControl = 'Paused';

    const pausedRun = () =>
      makeSnapshot('run-ctrl', '/repos/ctrl', {
        leader_profile: 'prof-1',
        control: currentControl,
        usage: { total_tokens: 900 },
        tasks: [
          {
            task_id: 't1',
            plan_hash: 'p1',
            kind: 'code',
            objective: 'Fix bug',
            status: 'Running',
            depends_on: [],
            data_depends_on: [],
            verify: { method: 'cmd', criteria: [] },
            criteria_hash: 'c1',
            profile_id: null,
            max_repair_rounds: 2,
            repair_rounds_used: 0,
            auto_restarts_used: 1,
            drift_blocked: true,
          },
        ],
      });

    const sentCommands: unknown[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: profiles });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-ctrl' }], next_cursor: null });
      if (url === '/v1/runs/run-ctrl') return jsonResponse(pausedRun());
      if (url.startsWith('/v1/runs/run-ctrl/chat')) return jsonResponse({ items: [] });
      if (url === '/v1/runs/run-ctrl/artifacts') return jsonResponse({ items: [] });
      if (url === '/app/runs/run-ctrl/leader-workspace-access') return jsonResponse({ readable: true });
      if (url.startsWith('/v1/commands')) {
        sentCommands.push(init?.body ? JSON.parse(String(init.body)) : null);
        return commandGate.promise;
      }
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem(TOKEN_STORAGE_KEY, 'test-token');

    render(
      <CentralProvider>
        <ContextBar />
        <StoreProbe pendingHold={pendingHold.promise} />
      </CentralProvider>,
    );

    await waitFor(() => {
      expect(screen.getByText(/Leader: Leader One/)).toBeInTheDocument();
      expect(screen.getByText('✓ workspace')).toBeInTheDocument();
    });

    // Breadcrumb & badges.
    expect(screen.getByText('/ Run #1')).toBeInTheDocument();
    expect(screen.getByText(/HEAD abcdef1 · 1 drift/)).toBeInTheDocument();
    expect(screen.getByText(/900 tok/)).toBeInTheDocument();

    // Leader pill opens repo-defaults.
    await userEvent.click(screen.getByRole('button', { name: /Leader: Leader One/i }));
    expect(screen.getByTestId('inspector')).toHaveTextContent('repo-defaults');

    // Drift badge opens drift-overview.
    await userEvent.click(screen.getByRole('button', { name: /Mở tổng quan Drift/i }));
    expect(screen.getByTestId('inspector')).toHaveTextContent('drift-overview');

    // Resume button calls sendCommand and is disabled while pending.
    const resumeBtn = screen.getByRole('button', { name: /Tiếp tục/i });
    await userEvent.click(resumeBtn);
    expect(resumeBtn).toBeDisabled();
    expect(sentCommands).toHaveLength(1);
    expect(sentCommands[0]).toMatchObject({ command: 'Resume' });

    // Resolve Resume -> run transitions to Running -> Stop button appears.
    currentControl = 'Running';
    commandGate.resolve(jsonResponse({ run_id: 'run-ctrl', revision: 2, result: 'ok' }));
    await waitFor(() => {
      expect(screen.getByRole('button', { name: /Dừng/i })).toBeInTheDocument();
    });

    // Stop button opens stop-confirm when not pending.
    const stopBtn = screen.getByRole('button', { name: /Dừng/i });
    expect(stopBtn).not.toBeDisabled();
    await userEvent.click(stopBtn);
    expect(screen.getByTestId('modal')).toHaveTextContent('stop-confirm');

    // Stop button is disabled while control:<run_id> is pending.
    await userEvent.click(screen.getByRole('button', { name: 'Hold Control Pending' }));
    expect(screen.getByRole('button', { name: /Dừng/i })).toBeDisabled();
    pendingHold.resolve();
    await waitFor(() => {
      expect(screen.getByRole('button', { name: /Dừng/i })).not.toBeDisabled();
    });
  });

  it('renders non-empty 5-tier GlobalAttentionFeed with kind-based badge tones and 1-click openAttention', async () => {
    const runTiers = makeSnapshot('run-tiers', '/repos/omega', {
      control: 'Paused',
      pending_plan: 'plan-2',
      inbox: [
        {
          key: 'inbox-1',
          kind: 'approval',
          status: 'Pending',
          preview: 'Approve deploy?',
          preview_hash: 'ph-1',
        },
      ],
      tasks: [
        {
          task_id: 't-blocked',
          plan_hash: 'p1',
          kind: 'code',
          objective: 'Blocked task',
          status: 'Paused',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'cmd', criteria: [] },
          criteria_hash: 'c1',
          profile_id: null,
          max_repair_rounds: 2,
          repair_rounds_used: 2,
          auto_restarts_used: 2,
          drift_blocked: true,
        },
      ],
      attempts: [
        {
          attempt_id: 'att-live',
          task_id: 't-blocked',
          plan_hash: 'p1',
          status: 'Running',
          profile_id: null,
          created_at: 1,
          session: null,
          validity: 'stale',
          drift_reason: 'head_changed',
          drift_source: 'repository_head',
          drifted_paths: ['src/a.ts'],
          base_world_revision: 1,
          detected_at_world_revision: 2,
          auto_cancel_requested: false,
          recommended_action: 'restart',
          predecessor: null,
        },
      ],
      stale_candidates: [
        {
          attempt_id: 'att-cand',
          task_id: 't-blocked',
          bound_plan: 'p1',
          candidate_hash: 'ch-1',
          reuse: 'NeedsAssessment',
          reason: 'external_drift',
          drift_source: 'repository_head',
          drifted_paths: ['src/b.ts'],
          base_world_revision: 1,
          detected_at_world_revision: 2,
          probe_status: 'clean',
          conflicting_paths: [],
          has_runnable_checks: true,
          recommended_action: 'reverify',
        },
      ],
    });

    setupSeededFetch({ runs: [runTiers] });

    render(
      <CentralProvider>
        <Sidebar />
        <GlobalAttentionFeed />
        <StoreProbe />
      </CentralProvider>,
    );

    await waitFor(() => {
      expect(screen.getByText('Yêu cầu phê duyệt')).toBeInTheDocument();
    });

    // All 5 tiers rendered: T1 (inbox), T2 (plan), T3 (paused + drift_blocked), T4 (live_stale), T5 (stale_candidate).
    const t1 = screen.getByText('T1');
    const t2 = screen.getByText('T2');
    const t3Badges = screen.getAllByText('T3');
    const t4 = screen.getByText('T4');
    const t5 = screen.getByText('T5');

    expect(t1.className).toContain('bg-[var(--amber-soft)]');
    expect(t2.className).toContain('bg-[var(--amber-soft)]');
    // Paused (amber) and drift_blocked (red) both have T3, keyed cleanly by item.kind.
    expect(t3Badges).toHaveLength(2);
    expect(t3Badges.some((b) => b.className.includes('bg-[var(--amber-soft)]'))).toBe(true);
    expect(t3Badges.some((b) => b.className.includes('bg-[var(--red-soft)]'))).toBe(true);
    expect(t4.className).toContain('bg-[var(--red-soft)]');
    expect(t5.className).toContain('bg-[var(--red-soft)]');

    // Switch to attention view first, then 1-click Xử lý on Tier 2 plan item.
    await userEvent.click(screen.getByRole('button', { name: /Cần bạn/i }));
    expect(screen.getByTestId('centerView')).toHaveTextContent('attention');

    const planCard = screen.getByText('Có kế hoạch chờ duyệt').closest('div.rounded-xl') as HTMLElement;
    await userEvent.click(within(planCard).getByRole('button', { name: /Xử lý/i }));
    expect(screen.getByTestId('centerView')).toHaveTextContent('repo');
    expect(screen.getByTestId('activeTab')).toHaveTextContent('plan');

    // 1-click Xử lý on Tier 1 inbox item opens inbox inspector with key.
    const inboxCard = screen.getByText('Yêu cầu phê duyệt').closest('div.rounded-xl') as HTMLElement;
    await userEvent.click(within(inboxCard).getByRole('button', { name: /Xử lý/i }));
    expect(screen.getByTestId('inspector')).toHaveTextContent('inbox');
    expect(screen.getByTestId('inspector-detail')).toHaveTextContent('inbox-1');
  });

  it('filters commands in CommandPalette, handles empty state, Enter, ⌘K query reset, and agent-settings persistence', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <CommandPalette />
        <StoreProbe />
      </CentralProvider>,
    );

    await userEvent.click(screen.getByRole('button', { name: /⌘K/i }));
    const input = screen.getByPlaceholderText(/Tìm repo, cảnh báo, lệnh/i);

    // Empty filter state.
    await userEvent.type(input, 'zzznonexistent');
    expect(screen.getByText('Không tìm thấy kết quả phù hợp.')).toBeInTheDocument();

    // Toggling closed & reopened with Ctrl+K resets query.
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByTestId('modal')).toHaveTextContent('none');
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByTestId('modal')).toHaveTextContent('palette');
    const reopenedInput = screen.getByPlaceholderText(/Tìm repo, cảnh báo, lệnh/i) as HTMLInputElement;
    expect(reopenedInput.value).toBe('');

    // Enter executes first matching entry.
    await userEvent.type(reopenedInput, 'Drift{Enter}');
    expect(screen.getByTestId('inspector')).toHaveTextContent('drift-overview');
    expect(screen.getByTestId('modal')).toHaveTextContent('none');

    // Agent settings stays open after selection.
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByTestId('modal')).toHaveTextContent('palette');
    await userEvent.click(screen.getByRole('button', { name: /Cài đặt Agent & Provider/i }));
    expect(screen.getByTestId('modal')).toHaveTextContent('agent-settings');

    // Theme toggle closes palette.
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByTestId('modal')).toHaveTextContent('palette');
    await userEvent.click(screen.getByRole('button', { name: /Chuyển giao diện Sáng \/ Tối/i }));
    expect(screen.getByTestId('theme')).toHaveTextContent('light');
    expect(screen.getByTestId('modal')).toHaveTextContent('none');
  });

  it('aggregates attention count and worst tone across all runs of a repo including non-active runs', async () => {
    const activeRun = makeSnapshot('run-active', '/repos/multi', {
      control: 'Running',
      inbox: [
        {
          key: 'in-1',
          kind: 'approval',
          status: 'Pending',
          preview: 'Approve?',
          preview_hash: 'h1',
        },
      ],
    });
    const backgroundRun = makeSnapshot('run-bg', '/repos/multi', {
      control: 'Running',
      tasks: [
        {
          task_id: 't-bg',
          plan_hash: 'p1',
          kind: 'code',
          objective: 'Blocked in background run',
          status: 'Running',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'cmd', criteria: [] },
          criteria_hash: 'c1',
          profile_id: null,
          max_repair_rounds: 1,
          repair_rounds_used: 0,
          auto_restarts_used: 1,
          drift_blocked: true,
        },
      ],
    });

    setupSeededFetch({ runs: [activeRun, backgroundRun] });

    render(
      <CentralProvider>
        <Sidebar />
      </CentralProvider>,
    );

    const repoBtn = await screen.findByTitle('/repos/multi');
    await waitFor(() => {
      expect(within(repoBtn).getByText('2')).toBeInTheDocument();
    });
    const badge = within(repoBtn).getByText('2');
    expect(badge.className).toContain('bg-[var(--red-soft)]');
    expect(screen.getByRole('status', { name: 'Đã kết nối' })).toBeInTheDocument();
  });

  it('collapses and expands Sidebar and filters GlobalAttentionFeed by category', async () => {
    const run = makeSnapshot('run-filter', '/repos/auth-service', {
      pending_plan: 'hash-plan-1',
      inbox: [
        {
          key: 'in-1',
          kind: 'approval',
          status: 'Pending',
          preview: 'Approve migration?',
          preview_hash: 'ph1',
        },
      ],
      tasks: [
        {
          task_id: 't-drift',
          plan_hash: 'p1',
          kind: 'code',
          objective: 'Rotate keys',
          status: 'Running',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'cmd', criteria: [] },
          criteria_hash: 'c1',
          profile_id: null,
          max_repair_rounds: 2,
          repair_rounds_used: 0,
          auto_restarts_used: 2,
          drift_blocked: true,
        },
      ],
    });
    setupSeededFetch({ runs: [run] });

    render(
      <CentralProvider>
        <Sidebar />
        <GlobalAttentionFeed />
      </CentralProvider>,
    );

    const collapseBtn = screen.getByRole('button', { name: 'Thu gọn thanh bên' });
    await userEvent.click(collapseBtn);
    const expandBtn = screen.getByRole('button', { name: 'Mở rộng thanh bên' });
    expect(expandBtn).toBeInTheDocument();
    await userEvent.click(expandBtn);
    expect(screen.getByRole('button', { name: 'Thu gọn thanh bên' })).toBeInTheDocument();

    expect(await screen.findByText('Tất cả (3)')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Inbox (1)' }));
    expect(screen.getByText('Yêu cầu phê duyệt')).toBeInTheDocument();
    expect(screen.queryByText('Có kế hoạch chờ duyệt')).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: 'Plan (1)' }));
    expect(screen.getByText('Có kế hoạch chờ duyệt')).toBeInTheDocument();
    expect(screen.queryByText('Yêu cầu phê duyệt')).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: 'Drift & Paused (1)' }));
    expect(screen.getByText(/Rotate keys/i)).toBeInTheDocument();
    expect(screen.queryByText('Có kế hoạch chờ duyệt')).not.toBeInTheDocument();
  });
});
