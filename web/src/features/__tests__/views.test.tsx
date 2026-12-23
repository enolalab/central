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

function SelectRunButton({ repo, runId }: { repo: string; runId: string }) {
  const { selectRun } = useCentral();
  return (
    <button type="button" data-testid={`select-${runId}`} onClick={() => selectRun(repo, runId)}>
      Select {runId}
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

  it('surfaces ApprovePlan errors visibly and disables approval while waitingLeader', async () => {
    const snap = makeSnapshot({
      pending_plan: 'plan-hash-1234567890ab',
      plans: [makePlan('plan-hash-1234567890ab', 'Kế hoạch chờ duyệt')],
      leader_discussion: [
        {
          attempt_id: 'lead-1',
          intent: 'plan',
          user: 'Hãy lập kế hoạch',
          reply: 'Kế hoạch đề xuất',
          proposal: 'plan-hash-1234567890ab',
          error: null,
          status: 'Completed',
        },
      ],
    });

    const waitingSnap = makeSnapshot({
      run_id: 'run-wait',
      pending_plan: 'plan-hash-wait',
      plans: [makePlan('plan-hash-wait', 'Kế hoạch đang chờ leader')],
      leader_discussion: [
        {
          attempt_id: 'lead-wait',
          intent: 'revise',
          user: 'Sửa kế hoạch',
          reply: null,
          proposal: null,
          error: null,
          status: 'Running',
        },
      ],
    });

    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) {
        return jsonResponse({ items: [{ run_id: 'run-1' }, { run_id: 'run-wait' }], next_cursor: null });
      }
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url === '/v1/runs/run-wait') return jsonResponse(waitingSnap);
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      if (url.startsWith('/v1/commands')) {
        return jsonResponse({ error: { code: 'conflict', message: 'Kế hoạch đã thay đổi, không thể duyệt.' } }, 409);
      }
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <SelectRunButton repo="/repo/central" runId="run-1" />
        <SelectRunButton repo="/repo/central" runId="run-wait" />
        <LeaderChat />
        <StateProbe />
      </CentralProvider>,
    );

    await userEvent.click(screen.getByTestId('select-run-1'));
    const approveBtn = await screen.findByRole('button', { name: /Duyệt và chạy/i });
    expect(approveBtn).toBeEnabled();

    await userEvent.click(approveBtn);
    expect(await screen.findByText(/Kế hoạch đã thay đổi, không thể duyệt/i)).toBeInTheDocument();
    expect(screen.getByTestId('active-tab')).toHaveTextContent('leader');

    await userEvent.click(screen.getByTestId('select-run-wait'));
    expect(await screen.findByText('Sửa kế hoạch')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Duyệt và chạy/i })).toBeDisabled();
  });

  it('keeps planning false when latestTurn.proposal is set and pending_plan is null', async () => {
    const snap = makeSnapshot({
      active_plan: 'plan-hash-approved',
      pending_plan: null,
      plans: [makePlan('plan-hash-approved', 'Kế hoạch đã duyệt', 'Approved')],
      leader_discussion: [
        {
          attempt_id: 'lead-1',
          intent: 'plan',
          user: 'Lập kế hoạch',
          reply: 'Đã tạo kế hoạch',
          proposal: 'plan-hash-approved',
          error: null,
          status: 'Completed',
        },
      ],
    });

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
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <LeaderChat />
        <PlanView />
      </CentralProvider>,
    );

    expect(await screen.findByText('Đã tạo kế hoạch')).toBeInTheDocument();
    expect(screen.queryByText('Đang lập kế hoạch')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Lập ngay với giả định/i })).not.toBeInTheDocument();
    expect(screen.getByText('Đã duyệt')).toBeInTheDocument();
  });

  it('ignores stale in-flight diffPlans and resets diffLoading when switching runs', async () => {
    const p1 = { ...makePlan('hash-ccc-11111111', 'Bản 1', 'Superseded'), proposed_at: 10 };
    const p2 = { ...makePlan('hash-aaa-22222222', 'Bản 2', 'Superseded'), proposed_at: 20 };
    const p3 = { ...makePlan('hash-bbb-33333333', 'Bản 3', 'Proposed'), proposed_at: 30 };
    const p4 = { ...makePlan('hash-ddd-44444444', 'Run 2 Bản 1', 'Superseded'), proposed_at: 40 };
    const p5 = { ...makePlan('hash-eee-55555555', 'Run 2 Bản 2', 'Proposed'), proposed_at: 50 };

    // Deliberately order plans non-chronologically so only sorting by proposed_at selects p2 before p3
    const snap1 = makeSnapshot({ run_id: 'run-1', pending_plan: p3.hash, plans: [p2, p3, p1] });
    const snap2 = makeSnapshot({ run_id: 'run-2', pending_plan: p5.hash, plans: [p4, p5] });

    let resolveDiff!: (res: Response) => void;
    const diffUrls: string[] = [];

    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) {
        return jsonResponse({ items: [{ run_id: 'run-1' }, { run_id: 'run-2' }], next_cursor: null });
      }
      if (url === '/v1/runs/run-1') return jsonResponse(snap1);
      if (url === '/v1/runs/run-2') return jsonResponse(snap2);
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      if (url.includes('/plans/diff')) {
        diffUrls.push(url);
        return new Promise<Response>((resolve) => {
          resolveDiff = resolve;
        });
      }
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <SelectRunButton repo="/repo/central" runId="run-1" />
        <SelectRunButton repo="/repo/central" runId="run-2" />
        <PlanView />
      </CentralProvider>,
    );

    await userEvent.click(screen.getByTestId('select-run-1'));
    expect(await screen.findByText('Bản 3')).toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: /So sánh với bản trước/i }));
    expect(diffUrls[0]).toContain(`from=${p2.hash}&to=${p3.hash}`);
    expect(screen.getByRole('button', { name: /Đang so sánh/i })).toBeDisabled();

    await userEvent.click(screen.getByTestId('select-run-2'));
    expect(await screen.findByText('Run 2 Bản 2')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /So sánh với bản trước/i })).toBeEnabled();

    resolveDiff(jsonResponse({ stale_diff_result: true }));
    await waitFor(() => {
      expect(screen.getByRole('button', { name: /So sánh với bản trước/i })).toBeEnabled();
    });
    expect(screen.queryByText(/stale_diff_result/)).not.toBeInTheDocument();
  });

  it('renders Quay lại thảo luận when planning and submits intent discuss', async () => {
    const snap = makeSnapshot({
      pending_plan: null,
      leader_discussion: [
        {
          attempt_id: 'lead-plan-1',
          intent: 'plan',
          user: 'Lập kế hoạch',
          reply: 'Bạn muốn ưu tiên phần nào?',
          proposal: null,
          error: null,
          status: 'Completed',
        },
      ],
    });

    const postedBodies: unknown[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.includes('/leader-chat')) {
        postedBodies.push(init?.body ? JSON.parse(String(init.body)) : null);
        return jsonResponse({ ok: true });
      }
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <LeaderChat />
      </CentralProvider>,
    );

    const backBtn = await screen.findByRole('button', { name: 'Quay lại thảo luận' });
    await userEvent.click(backBtn);
    await waitFor(() => {
      expect(postedBodies).toHaveLength(1);
    });
    expect(postedBodies[0]).toMatchObject({ intent: 'discuss' });
  });

  it('shows Resume banner in LeaderChat when run is AwaitingResume and sends Resume command', async () => {
    const snap = makeSnapshot({ control: 'AwaitingResume' });
    const commandBodies: unknown[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.startsWith('/v1/commands')) {
        commandBodies.push(init?.body ? JSON.parse(String(init.body)) : null);
        return jsonResponse({ run_id: 'run-1', revision: 2, result: 'ok' });
      }
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <LeaderChat />
      </CentralProvider>,
    );

    expect(await screen.findByText(/Run đang tạm dừng/i)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Tiếp tục run' }));
    await waitFor(() => {
      expect(commandBodies).toHaveLength(1);
    });
    expect(commandBodies[0]).toMatchObject({ command: 'Resume' });
  });

  it('keeps turn thinking and tool activities collapsed by default and expands on click', async () => {
    const snap = makeSnapshot({
      leader_discussion: [
        {
          attempt_id: 'lead-think-1',
          intent: 'discuss',
          user: 'Review auth flow',
          reply: 'Auth looks solid.',
          thinking: 'Checked token validation and origin allowlist.',
          activities: [
            { id: 'tc-1', title: 'read_file auth.rs', kind: 'read', status: 'completed' },
          ],
          proposal: null,
          error: null,
          status: 'Completed',
        },
      ],
    });
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <LeaderChat />
      </CentralProvider>,
    );

    expect(await screen.findByText('Auth looks solid.')).toBeInTheDocument();
    const toggleBtn = screen.getByRole('button', { name: /Suy luận \(Thinking\) · 1 bước/i });
    expect(toggleBtn).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText(/Checked token validation/i)).not.toBeInTheDocument();
    expect(screen.queryByText('read_file auth.rs')).not.toBeInTheDocument();

    await userEvent.click(toggleBtn);
    expect(toggleBtn).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText(/Checked token validation/i)).toBeInTheDocument();
    expect(screen.getByText('read_file auth.rs')).toBeInTheDocument();
  });

  it('auto-syncs HEAD on ApprovePlan and shows sync banner for unsynced queued workers', async () => {
    const syncBodies: Array<{ url: string; body: unknown }> = [];
    const snap = makeSnapshot({
      control: 'Running',
      pending_plan: 'plan-hash-sync',
      synced_commit: null,
      world_state: {
        revision: 1,
        source_kind: 'scan_loop',
        head_ref: '10560673a9a2da1f5150d24786c265f1aa0993ba',
        dirty_fingerprint: 'clean',
        observed_at: 1,
      },
      worker_profile: 'w-1',
      tasks: [
        {
          task_id: 't-q',
          plan_hash: 'plan-hash-sync',
          kind: 'assessment',
          objective: 'Analyze repo',
          status: 'Running',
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
          attempt_id: 'att-q',
          task_id: 't-q',
          plan_hash: 'plan-hash-sync',
          status: 'Queued',
          profile_id: null,
          created_at: 1,
          session: null,
          validity: 'valid',
          drift_reason: null,
          drift_source: null,
          drifted_paths: [],
          base_world_revision: null,
          detected_at_world_revision: null,
          auto_cancel_requested: false,
          recommended_action: 'none',
          predecessor: null,
        },
      ],
    });
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.endsWith('/sync')) {
        syncBodies.push({ url, body: init?.body ? JSON.parse(String(init.body)) : null });
        return jsonResponse({ status: 'queued' });
      }
      if (url.startsWith('/v1/commands')) return jsonResponse({ run_id: 'run-1', revision: 2, result: 'ok' });
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <LeaderChat />
        <TasksWorkersView />
      </CentralProvider>,
    );

    const syncBtn = await screen.findByRole('button', { name: 'Đồng bộ HEAD & chạy ngay' });
    expect(screen.getByText(/1 worker đang xếp hàng chờ đồng bộ commit nền/i)).toBeInTheDocument();
    await userEvent.click(syncBtn);
    await waitFor(() => {
      expect(syncBodies).toHaveLength(1);
    });
    expect(syncBodies[0]).toEqual({
      url: '/v1/runs/run-1/sync',
      body: { commit: '10560673a9a2da1f5150d24786c265f1aa0993ba', repository: '/repo/central' },
    });

    await userEvent.click(screen.getByRole('button', { name: 'Duyệt và chạy' }));
    await waitFor(() => {
      expect(syncBodies).toHaveLength(2);
    });
  });

  it('submits pass verdict for AwaitingVerification task with sealed_candidate', async () => {
    const verdictBodies: Array<{ url: string; body: unknown }> = [];
    const snap = makeSnapshot({
      control: 'Running',
      tasks: [
        {
          task_id: 't-verify',
          plan_hash: 'p1',
          kind: 'assessment',
          objective: 'Survey IAM specs',
          status: 'AwaitingVerification',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'review', criteria: ['Cites source files'] },
          criteria_hash: 'crit-1',
          profile_id: null,
          max_repair_rounds: 1,
          repair_rounds_used: 0,
          auto_restarts_used: 0,
          drift_blocked: false,
          sealed_candidate: {
            attempt_id: 'att-v1',
            input_hash: 'in-hash',
            candidate_hash: 'cand-hash',
            criteria_hash: 'crit-1',
          },
        },
      ],
      attempts: [
        {
          attempt_id: 'att-v1',
          task_id: 't-verify',
          plan_hash: 'p1',
          status: 'Completed',
          profile_id: null,
          created_at: 1,
          session: null,
          validity: 'valid',
          drift_reason: null,
          drift_source: null,
          drifted_paths: [],
          base_world_revision: null,
          detected_at_world_revision: null,
          auto_cancel_requested: false,
          recommended_action: 'none',
          predecessor: null,
        },
      ],
    });
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'v1', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'run-1' }], next_cursor: null });
      if (url === '/v1/runs/run-1') return jsonResponse(snap);
      if (url.endsWith('/verdicts')) {
        verdictBodies.push({ url, body: init?.body ? JSON.parse(String(init.body)) : null });
        return jsonResponse({ run_id: 'run-1', receipt: {}, verdict: { task: 't-verify', status: 'Succeeded' } });
      }
      if (url.includes('/chat')) return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ readable: true });
      if (url.includes('/artifacts')) return jsonResponse({ items: [] });
      return jsonResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    sessionStorage.setItem('central.session.token.v1', 'tok-123');

    render(
      <CentralProvider>
        <TasksWorkersView />
      </CentralProvider>,
    );

    const passBtn = await screen.findByRole('button', { name: /Đạt \(Pass\)/i });
    await userEvent.click(passBtn);
    await waitFor(() => {
      expect(verdictBodies).toHaveLength(1);
    });
    expect(verdictBodies[0]).toMatchObject({
      url: '/v1/runs/run-1/verdicts',
      body: {
        task: 't-verify',
        attempt: 'att-v1',
        verdict: {
          version: 1,
          subjectHash: 'cand-hash',
          criteriaHash: 'crit-1',
          outcome: 'pass',
          evidenceIds: ['in-hash', 'cand-hash'],
        },
      },
    });
  });
});
