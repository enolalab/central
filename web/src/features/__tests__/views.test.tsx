import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AttemptView, PlanRevisionView, RunSnapshot, TaskView } from '../../api/types';
import { CentralProvider, useCentral } from '../../state/store';
import { LeaderChat } from '../leader-chat/LeaderChat';
import { PlanView } from '../plan-view/PlanView';
import { TasksWorkersView } from '../tasks-workers/TasksWorkersView';

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function makePlan(hash: string, goal: string, status = 'Proposed'): PlanRevisionView {
  return {
    hash,
    status,
    proposed_by: 'leader',
    proposed_at: 10,
    document: {
      version: 1,
      goal,
      tasks: [
        {
          id: 't1',
          kind: 'code',
          objective: `Thực hiện ${goal}`,
          scope: ['web/src/app.tsx'],
          verify: { method: 'command', criteria: ['pnpm test'] },
        },
      ],
    },
  };
}

function makeTask(overrides: Partial<TaskView> = {}): TaskView {
  return {
    task_id: 't1',
    plan_hash: 'plan-hash-1234567890ab',
    kind: 'code',
    objective: 'Cập nhật giao diện',
    status: 'Running',
    depends_on: [],
    data_depends_on: [],
    verify: { method: 'command', criteria: ['pnpm test'] },
    criteria_hash: 'ch1',
    profile_id: null,
    max_repair_rounds: 2,
    repair_rounds_used: 0,
    auto_restarts_used: 0,
    drift_blocked: false,
    ...overrides,
  };
}

function makeAttempt(overrides: Partial<AttemptView> = {}): AttemptView {
  return {
    attempt_id: 'att-1',
    task_id: 't1',
    plan_hash: 'plan-hash-1234567890ab',
    status: 'Running',
    profile_id: 'prof-1',
    created_at: 100,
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
    ...overrides,
  };
}

function makeSnapshot(overrides: Partial<RunSnapshot['state']> = {}): RunSnapshot {
  return {
    instance_epoch: 'ep-1',
    revision: 3,
    last_seq: 3,
    state: {
      run_id: 'run-1',
      revision: 3,
      created: true,
      goal: 'Mục tiêu thử nghiệm',
      repository: '/repo/central',
      control: 'Running',
      holds: [],
      active_plan: null,
      pending_plan: null,
      worker_profile: 'prof-1',
      leader_profile: 'prof-1',
      world_state: {
        revision: 2,
        source_kind: 'git',
        head_ref: 'abcdef1234567890',
        dirty_fingerprint: 'fp',
        observed_at: 1,
      },
      drift_policy: {
        auto_cancel_on_stale: true,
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

function AddRepoButton({ repo }: { repo: string }) {
  const { addRepo, connected } = useCentral();
  return (
    <button type="button" data-testid="add-repo-btn" disabled={!connected} onClick={() => addRepo(repo)}>
      Add Repo
    </button>
  );
}

function StateProbe() {
  const { activeTab, inspector } = useCentral();
  return (
    <div>
      <span data-testid="active-tab">{activeTab}</span>
      <span data-testid="inspector-kind">{inspector.kind}</span>
      <span data-testid="inspector-attempt">{inspector.kind === 'worker' ? inspector.attemptId : ''}</span>
    </div>
  );
}

describe('Center phase views', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    sessionStorage.clear();
    localStorage.clear();
  });

  it('renders clean empty states when no repo/run is selected', () => {
    render(
      <CentralProvider>
        <LeaderChat />
        <TasksWorkersView />
        <PlanView />
      </CentralProvider>,
    );
    expect(screen.getByPlaceholderText(/Bạn muốn trao đổi điều gì với Leader/i)).toBeInTheDocument();
    expect(screen.getByText(/Chưa có task nào/i)).toBeInTheDocument();
    expect(screen.getByText(/Chưa có kế hoạch/i)).toBeInTheDocument();
  });

  it('renders Leader Markdown safely without script tags and guards empty draft/revise submits', async () => {
    const snap = makeSnapshot({
      pending_plan: 'plan-hash-1234567890ab',
      plans: [makePlan('plan-hash-1234567890ab', 'Kế hoạch mẫu')],
      leader_discussion: [
        {
          attempt_id: 'lead-1',
          intent: 'plan',
          user: 'Hãy lập kế hoạch',
          reply:
            '## Đề xuất\n\nNội dung **an toàn** [tài liệu](https://example.com) và [xấu](javascript:alert(1))<script>window.__xss=1</script>',
          proposal: 'plan-hash-1234567890ab',
          error: null,
          status: 'Completed',
        },
      ],
    });

    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') {
        return jsonResponse({
          items: [{ profile_id: 'prof-1', name: 'Codex', provider: 'codex', model: 'gpt-5', effort: 'medium' }],
        });
      }
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      if (url.startsWith('/v1/commands')) return jsonResponse({ run_id: 'run-1', revision: 4, result: 'ok' });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <LeaderChat />
        <StateProbe />
      </CentralProvider>,
    );

    const heading = await screen.findByRole('heading', { name: 'Đề xuất' });
    expect(heading).toBeInTheDocument();
    expect(document.querySelector('script')).toBeNull();

    const safeLink = screen.getByRole('link', { name: 'tài liệu' });
    expect(safeLink).toHaveAttribute('href', 'https://example.com');
    expect(safeLink).toHaveAttribute('target', '_blank');
    expect(safeLink).toHaveAttribute('rel', 'noopener noreferrer');

    const badLink = screen.getByText('xấu');
    expect(badLink.closest('a')).not.toHaveAttribute('href');

    const sendBtn = screen.getByRole('button', { name: /Gửi/i });
    expect(sendBtn).toBeDisabled();

    await userEvent.click(screen.getByRole('button', { name: /Yêu cầu sửa/i }));
    const reviseBtn = screen.getByRole('button', { name: /Gửi góp ý/i });
    expect(reviseBtn).toBeDisabled();

    await userEvent.click(screen.getByRole('button', { name: /Duyệt và chạy/i }));
    await waitFor(() => {
      const cmdCall = fetchMock.mock.calls.find(([u]) => String(u).startsWith('/v1/commands'));
      expect(cmdCall).toBeTruthy();
      const body = JSON.parse(String(cmdCall?.[1]?.body));
      expect(body.command).toEqual({ ApprovePlan: { plan_hash: 'plan-hash-1234567890ab' } });
    });
    expect(screen.getByTestId('active-tab')).toHaveTextContent('workers');
  });

  it('shows an error if CreateRun omits run_id without throwing unhandled rejection', async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [], next_cursor: null });
      if (url.startsWith('/v1/commands')) return jsonResponse({ revision: 1 });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <AddRepoButton repo="/repo/new" />
        <LeaderChat />
      </CentralProvider>,
    );

    const addBtn = screen.getByTestId('add-repo-btn');
    await waitFor(() => expect(addBtn).toBeEnabled());
    await userEvent.click(addBtn);

    const textarea = await screen.findByPlaceholderText(/Bạn muốn trao đổi điều gì với Leader/i);
    await userEvent.type(textarea, 'Tạo việc mới');
    expect(textarea).toHaveValue('Tạo việc mới');

    await userEvent.click(screen.getByRole('button', { name: /^Gửi$/i }));
    expect(await screen.findByText(/Không nhận được mã run mới/i)).toBeInTheDocument();
  });

  it('renders TasksWorkersView drift badges, auto-restart banners, and opens worker inspector', async () => {
    const snap = makeSnapshot({
      tasks: [
        makeTask({ task_id: 't1', objective: 'Task bị drift', auto_restarts_used: 1, drift_blocked: false }),
        makeTask({
          task_id: 't2',
          objective: 'Task bị chặn',
          status: 'AwaitingVerification',
          auto_restarts_used: 2,
          drift_blocked: true,
        }),
      ],
      attempts: [
        makeAttempt({
          attempt_id: 'att-stale',
          task_id: 't1',
          status: 'Running',
          validity: 'stale',
          drifted_paths: ['src/features/app.tsx'],
        }),
        makeAttempt({
          attempt_id: 'att-uncertain',
          task_id: 't2',
          status: 'Completed',
          validity: 'uncertain',
          drifted_paths: undefined as unknown as string[],
        }),
      ],
    });

    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') {
        return jsonResponse({
          items: [{ profile_id: 'prof-1', name: 'Worker Alpha', provider: 'codex', model: 'gpt-5', effort: 'medium' }],
        });
      }
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      if (url.includes('/logs')) return jsonResponse({ entries: [] });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <TasksWorkersView />
        <StateProbe />
      </CentralProvider>,
    );

    expect(await screen.findByText('Task bị drift')).toBeInTheDocument();
    expect(screen.getByText('Tự dừng & chạy lại (1/2)')).toBeInTheDocument();
    expect(screen.getByText('Tự dừng & chạy lại đã dừng (2/2) · Cần bạn xử lý')).toBeInTheDocument();
    expect(screen.getByText(/Lỗi thời · features\/app\.tsx/)).toBeInTheDocument();
    expect(screen.getByText('Cần kiểm lại')).toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: /Lượt 1 · Worker Alpha.*Đang chạy/i }));
    expect(screen.getByTestId('inspector-kind')).toHaveTextContent('worker');
    expect(screen.getByTestId('inspector-attempt')).toHaveTextContent('att-stale');

    await userEvent.click(screen.getByRole('button', { name: /Mở Leader/i }));
    expect(screen.getByTestId('active-tab')).toHaveTextContent('leader');
  });

  it('renders PlanView details and handles diffPlans success and failure safely', async () => {
    const p1 = makePlan('hash-old-11111111', 'Bản kế hoạch cũ', 'Superseded');
    const p2 = makePlan('hash-new-22222222', 'Bản kế hoạch mới', 'Proposed');
    const snap = makeSnapshot({
      pending_plan: p2.hash,
      plans: [p1, p2],
    });

    let shouldFailDiff = false;
    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      if (url.includes('/plans/diff')) {
        if (shouldFailDiff) {
          return jsonResponse({ error: { code: 'diff_failed', message: 'Không thể đối chiếu bản kế hoạch.' } }, 500);
        }
        return jsonResponse({ added: ['t1'], removed: [] });
      }
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <PlanView />
      </CentralProvider>,
    );

    expect(await screen.findByText('Bản kế hoạch mới')).toBeInTheDocument();
    expect(screen.getByText('Chờ duyệt')).toBeInTheDocument();
    expect(screen.getByText(/Tiêu chí xác minh: pnpm test/)).toBeInTheDocument();

    const compareBtn = screen.getByRole('button', { name: /So sánh với bản trước/i });
    await userEvent.click(compareBtn);
    expect(await screen.findByText(/"added": \[/)).toBeInTheDocument();

    shouldFailDiff = true;
    await userEvent.click(compareBtn);
    expect(await screen.findByText(/Không thể đối chiếu bản kế hoạch/i)).toBeInTheDocument();
  });
});
