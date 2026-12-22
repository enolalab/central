import { act, render, renderHook, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AttemptView, RunSnapshot } from '../../api/types';
import { CentralProvider, shouldAcceptSnapshot, useCentral } from '../store';

function makeAttempt(id = 'a1'): AttemptView {
  return {
    attempt_id: id,
    task_id: 't1',
    plan_hash: 'p1',
    status: 'Running',
    profile_id: null,
    created_at: 1,
    session: null,
    validity: 'stale',
    drift_reason: 'head_changed',
    drift_source: 'git',
    drifted_paths: ['src/a.ts'],
    base_world_revision: 1,
    detected_at_world_revision: 2,
    auto_cancel_requested: false,
    recommended_action: 'restart',
    predecessor: null,
  };
}

function snap(
  epoch: string,
  revision: number,
  runId = 'r1',
  repository = '/repo',
  attempts: AttemptView[] = [],
): RunSnapshot {
  return {
    instance_epoch: epoch,
    revision,
    last_seq: revision,
    state: {
      run_id: runId,
      revision,
      created: true,
      goal: 'g',
      repository,
      control: 'Running',
      holds: [],
      active_plan: null,
      pending_plan: null,
      worker_profile: null,
      leader_profile: null,
      world_state: {
        revision: 2,
        source_kind: 'git',
        head_ref: 'abc',
        dirty_fingerprint: 'fp',
        observed_at: 1,
      },
      drift_policy: { auto_cancel_on_stale: false, max_auto_restarts_per_task: 2, global_config_patterns: [] },
      leader_discussion: [],
      plans: [],
      tasks: [],
      attempts,
      inbox: [],
      artifacts: [],
      usage: {},
      stale_candidates: [],
    },
  };
}

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function setDocumentHidden(hidden: boolean) {
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
}

function wrapper({ children }: { children: React.ReactNode }) {
  return <CentralProvider>{children}</CentralProvider>;
}

function Probe() {
  const { theme, toggleTheme, runAction, isPending } = useCentral();
  return (
    <div>
      <span data-testid="theme">{theme}</span>
      <span data-testid="pA">{String(isPending('a'))}</span>
      <span data-testid="pB">{String(isPending('b'))}</span>
      <button onClick={toggleTheme}>Toggle</button>
      <button
        onClick={() => {
          void runAction('a', () => new Promise<void>(() => {}));
        }}
      >
        Start A
      </button>
    </div>
  );
}

describe('Central store', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
    setDocumentHidden(false);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
    setDocumentHidden(false);
    sessionStorage.clear();
    localStorage.clear();
  });

  it('rejects stale revisions inside the same instance_epoch and accepts new epochs', () => {
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-1', 4))).toBe(false);
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-1', 5))).toBe(true);
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-1', 6))).toBe(true);
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-2', 1))).toBe(true);
  });

  it('toggles theme and tracks pendingActions independently per action key', async () => {
    render(
      <CentralProvider>
        <Probe />
      </CentralProvider>,
    );
    expect(screen.getByTestId('theme')).toHaveTextContent('dark');
    await userEvent.click(screen.getByText('Toggle'));
    expect(screen.getByTestId('theme')).toHaveTextContent('light');
    expect(document.documentElement.dataset.theme).toBe('light');

    await userEvent.click(screen.getByText('Start A'));
    expect(screen.getByTestId('pA')).toHaveTextContent('true');
    expect(screen.getByTestId('pB')).toHaveTextContent('false');
  });

  it('ignores stale refreshActive responses when switching runs mid-flight', async () => {
    const r1 = snap('ep-1', 1, 'r1', '/repo');
    const r2 = snap('ep-1', 1, 'r2', '/repo');
    const staleR1Snap = deferred<Response>();
    const staleR1Chat = deferred<Response>();
    const staleR1Art = deferred<Response>();
    let holdR1 = false;

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) {
        return jsonResponse({ items: [{ run_id: 'r1' }, { run_id: 'r2' }], next_cursor: null });
      }
      if (url === '/v1/runs/r1') return holdR1 ? staleR1Snap.promise : jsonResponse(r1);
      if (url === '/v1/runs/r1/chat?limit=100') {
        return holdR1
          ? staleR1Chat.promise
          : jsonResponse({ items: [{ seq: 1, author: 'user', body: 'chat-r1', at: 1 }] });
      }
      if (url === '/v1/runs/r1/artifacts') {
        return holdR1 ? staleR1Art.promise : jsonResponse({ items: [{ id: 'art-r1', kind: 'diff', hash: 'h1' }] });
      }
      if (url === '/v1/runs/r2') return jsonResponse(r2);
      if (url === '/v1/runs/r2/chat?limit=100') {
        return jsonResponse({ items: [{ seq: 2, author: 'user', body: 'chat-r2', at: 2 }] });
      }
      if (url === '/v1/runs/r2/artifacts') {
        return jsonResponse({ items: [{ id: 'art-r2', kind: 'diff', hash: 'h2' }] });
      }
      if (url.includes('/leader-workspace-access')) return jsonResponse({ enabled: false });
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);

    const { result } = renderHook(() => useCentral(), { wrapper });
    await act(async () => {
      await result.current.connect('tok');
    });
    await waitFor(() => expect(result.current.activeRun?.state.run_id).toBe('r1'));

    holdR1 = true;
    let inFlight!: Promise<void>;
    act(() => {
      inFlight = result.current.refreshActive();
    });

    act(() => {
      result.current.selectRun('/repo', 'r2');
    });
    await waitFor(() => {
      expect(result.current.chat[0]?.body).toBe('chat-r2');
      expect(result.current.artifacts[0]?.id).toBe('art-r2');
    });

    await act(async () => {
      staleR1Snap.resolve(jsonResponse(snap('ep-1', 9, 'r1', '/repo')));
      staleR1Chat.resolve(jsonResponse({ items: [{ seq: 9, author: 'user', body: 'stale-r1', at: 9 }] }));
      staleR1Art.resolve(jsonResponse({ items: [{ id: 'stale-art-r1', kind: 'diff', hash: 'h9' }] }));
      await inFlight;
    });

    expect(result.current.activeRun?.state.run_id).toBe('r2');
    expect(result.current.chat.map((m) => m.body)).toEqual(['chat-r2']);
    expect(result.current.artifacts.map((a) => a.id)).toEqual(['art-r2']);
    expect(result.current.snapshots.r1?.revision).toBe(1);
  });

  it('resets mutedDriftKeys, chat, and old-epoch runs when instance_epoch changes', async () => {
    const attempt = makeAttempt('a1');
    let epoch = 'ep-1';
    const r1 = snap('ep-1', 2, 'r1', '/repo', [attempt]);
    const r2 = snap('ep-2', 1, 'r2', '/repo');

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: epoch });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) {
        return jsonResponse({ items: [{ run_id: epoch === 'ep-1' ? 'r1' : 'r2' }], next_cursor: null });
      }
      if (url === '/v1/runs/r1') return jsonResponse(r1);
      if (url === '/v1/runs/r1/chat?limit=100') {
        return jsonResponse({ items: [{ seq: 1, author: 'user', body: 'old-chat', at: 1 }] });
      }
      if (url === '/v1/runs/r1/artifacts') return jsonResponse({ items: [{ id: 'old-art', kind: 'diff', hash: 'h' }] });
      if (url === '/v1/runs/r2') return jsonResponse(r2);
      if (url === '/v1/runs/r2/chat?limit=100') return jsonResponse({ items: [] });
      if (url === '/v1/runs/r2/artifacts') return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ enabled: false });
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);

    const { result } = renderHook(() => useCentral(), { wrapper });
    await act(async () => {
      await result.current.connect('tok');
    });
    await waitFor(() => expect(result.current.chat[0]?.body).toBe('old-chat'));

    act(() => {
      result.current.muteAttempt(attempt);
    });
    expect(result.current.mutedDriftKeys.size).toBe(1);

    epoch = 'ep-2';
    await act(async () => {
      await result.current.refreshAllRuns();
    });

    expect(result.current.mutedDriftKeys.size).toBe(0);
    expect(result.current.chat).toEqual([]);
    expect(result.current.artifacts).toEqual([]);
    expect(result.current.snapshots.r1).toBeUndefined();
    expect(result.current.snapshots.r2?.instance_epoch).toBe('ep-2');
    expect(result.current.repos['/repo']?.runIds).toEqual(['r2']);
  });

  it('guards connect/disconnect races and clears all session state on disconnect', async () => {
    const attempt = makeAttempt('a1');
    const r1 = snap('ep-1', 1, 'r1', '/repo', [attempt]);
    const slowMeta = deferred<Response>();
    const badMeta = deferred<Response>();
    let metaMode: 'ok' | 'slow' | 'bad' = 'ok';

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') {
        if (metaMode === 'slow') return slowMeta.promise;
        if (metaMode === 'bad') return badMeta.promise;
        return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
      }
      if (url === '/v1/profiles') {
        return jsonResponse({ items: [{ profile_id: 'p1', name: 'P1', provider: 'x', model: 'm', effort: 'low' }] });
      }
      if (url === '/app/models') {
        return jsonResponse({ items: [{ provider: 'x', model: 'm', label: 'M' }] });
      }
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'r1' }], next_cursor: null });
      if (url === '/v1/runs/r1') return jsonResponse(r1);
      if (url === '/v1/runs/r1/chat?limit=100') {
        return jsonResponse({ items: [{ seq: 1, author: 'user', body: 'hi', at: 1 }] });
      }
      if (url === '/v1/runs/r1/artifacts') return jsonResponse({ items: [{ id: 'art-1', kind: 'diff', hash: 'h1' }] });
      if (url.startsWith('/v1/runs/r1/logs')) return jsonResponse({ entries: [{ seq: 1, detail: 'log-1' }] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ enabled: false });
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);

    const { result } = renderHook(() => useCentral(), { wrapper });

    // Empty token must not call /v1/meta.
    await act(async () => {
      await result.current.connect('   ');
    });
    expect(fetchMock).not.toHaveBeenCalled();

    // Populate full state.
    await act(async () => {
      await result.current.connect('tok-1');
    });
    await waitFor(() => expect(result.current.chat).toHaveLength(1));
    act(() => {
      result.current.muteAttempt(attempt);
      result.current.openInspector({ kind: 'worker', attemptId: 'a1' });
    });
    await act(async () => {
      await result.current.runAction('op', () => Promise.reject(new Error('boom')));
    });
    await waitFor(() => expect(result.current.logs).toHaveLength(1));
    expect(result.current.profiles).toHaveLength(1);
    expect(result.current.models).toHaveLength(1);
    expect(result.current.errors.op).toBe('boom');

    // Start slow connect then disconnect mid-flight.
    metaMode = 'slow';
    let slowConnect!: Promise<void>;
    act(() => {
      slowConnect = result.current.connect('slow-tok');
    });
    act(() => {
      result.current.disconnect();
    });

    expect(result.current.connected).toBe(false);
    expect(result.current.token).toBe('');
    expect(result.current.snapshots).toEqual({});
    expect(result.current.chat).toEqual([]);
    expect(result.current.logs).toEqual([]);
    expect(result.current.artifacts).toEqual([]);
    expect(result.current.previewReply).toBe('');
    expect(result.current.profiles).toEqual([]);
    expect(result.current.models).toEqual([]);
    expect(result.current.errors).toEqual({});
    expect(result.current.mutedDriftKeys.size).toBe(0);
    expect(result.current.inspector).toEqual({ kind: 'none' });

    await act(async () => {
      slowMeta.resolve(jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' }));
      await slowConnect;
    });
    expect(result.current.connected).toBe(false);
    expect(result.current.token).toBe('');

    // Stale failing connect must not wipe a newer successful connect.
    metaMode = 'bad';
    let badConnect!: Promise<void>;
    act(() => {
      badConnect = result.current.connect('bad-tok');
    });
    metaMode = 'ok';
    await act(async () => {
      await result.current.connect('good-tok');
    });
    await act(async () => {
      badMeta.reject(new Error('unauthorized'));
      await badConnect;
    });
    expect(result.current.connected).toBe(true);
    expect(result.current.token).toBe('good-tok');
  });

  it('preserves existing chat and artifacts on transient API errors', async () => {
    const r1 = snap('ep-1', 1, 'r1', '/repo');
    let failTransient = false;

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'r1' }], next_cursor: null });
      if (url === '/v1/runs/r1') return jsonResponse(r1);
      if (url === '/v1/runs/r1/chat?limit=100') {
        return failTransient
          ? jsonResponse({ error: { code: 'err', message: 'boom' } }, 500)
          : jsonResponse({ items: [{ seq: 1, author: 'user', body: 'keep-me', at: 1 }] });
      }
      if (url === '/v1/runs/r1/artifacts') {
        return failTransient
          ? jsonResponse({ error: { code: 'err', message: 'boom' } }, 500)
          : jsonResponse({ items: [{ id: 'keep-art', kind: 'diff', hash: 'h1' }] });
      }
      if (url.includes('/leader-workspace-access')) return jsonResponse({ enabled: false });
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);

    const { result } = renderHook(() => useCentral(), { wrapper });
    await act(async () => {
      await result.current.connect('tok');
    });
    await waitFor(() => {
      expect(result.current.chat[0]?.body).toBe('keep-me');
      expect(result.current.artifacts[0]?.id).toBe('keep-art');
    });

    failTransient = true;
    await act(async () => {
      await result.current.refreshActive();
    });

    expect(result.current.chat.map((m) => m.body)).toEqual(['keep-me']);
    expect(result.current.artifacts.map((a) => a.id)).toEqual(['keep-art']);
  });

  it('pauses 1.8s and 4.5s polling intervals when document.hidden is true', async () => {
    vi.useFakeTimers();
    const r1 = snap('ep-1', 1, 'r1', '/repo');

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'r1' }], next_cursor: null });
      if (url === '/v1/runs/r1') return jsonResponse(r1);
      if (url === '/v1/runs/r1/chat?limit=100') return jsonResponse({ items: [] });
      if (url === '/v1/runs/r1/artifacts') return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ enabled: false });
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);

    const { result } = renderHook(() => useCentral(), { wrapper });
    await act(async () => {
      await result.current.connect('tok');
      await Promise.resolve();
    });

    fetchMock.mockClear();
    setDocumentHidden(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(fetchMock).not.toHaveBeenCalled();

    setDocumentHidden(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1800);
    });
    expect(fetchMock.mock.calls.some(([u]) => String(u) === '/v1/runs/r1/chat?limit=100')).toBe(true);
    expect(fetchMock.mock.calls.some(([u]) => String(u).startsWith('/v1/runs?'))).toBe(false);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2700);
    });
    expect(fetchMock.mock.calls.some(([u]) => String(u).startsWith('/v1/runs?'))).toBe(true);
  });

  it('keeps muteAttempt idempotent and adds missing runId to runIds in selectRun', async () => {
    const attempt = makeAttempt('a1');
    const r1 = snap('ep-1', 1, 'r1', '/repo', [attempt]);

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/v1/meta') return jsonResponse({ api: 'central', version: '1', instance_epoch: 'ep-1' });
      if (url === '/v1/profiles') return jsonResponse({ items: [] });
      if (url === '/app/models') return jsonResponse({ items: [] });
      if (url.startsWith('/v1/runs?')) return jsonResponse({ items: [{ run_id: 'r1' }], next_cursor: null });
      if (url === '/v1/runs/r1') return jsonResponse(r1);
      if (url === '/v1/runs/r1/chat?limit=100') return jsonResponse({ items: [] });
      if (url === '/v1/runs/r1/artifacts') return jsonResponse({ items: [] });
      if (url.includes('/leader-workspace-access')) return jsonResponse({ enabled: false });
      return jsonResponse({}, 404);
    });
    vi.stubGlobal('fetch', fetchMock);

    const { result } = renderHook(() => useCentral(), { wrapper });
    await act(async () => {
      await result.current.connect('tok');
    });
    await waitFor(() => expect(result.current.activeRun?.state.run_id).toBe('r1'));

    act(() => {
      result.current.muteAttempt(attempt);
    });
    const firstSet = result.current.mutedDriftKeys;
    expect(firstSet.size).toBe(1);
    act(() => {
      result.current.muteAttempt(attempt);
    });
    expect(result.current.mutedDriftKeys).toBe(firstSet);

    act(() => {
      result.current.selectRun('/repo', 'r-missing');
    });
    expect(result.current.repos['/repo']?.runIds).toEqual(['r1', 'r-missing']);
    expect(result.current.repos['/repo']?.activeRunId).toBe('r-missing');
  });
});
