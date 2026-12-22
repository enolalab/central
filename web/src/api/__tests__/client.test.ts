import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiError, createApiClient } from '../client';
import { clearSessionToken, loadSessionToken, saveSessionToken, TOKEN_STORAGE_KEY } from '../token';

describe('sessionStorage token helpers', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  it('stores token only in sessionStorage and never in localStorage', () => {
    saveSessionToken('tok-abc');
    expect(loadSessionToken()).toBe('tok-abc');
    expect(sessionStorage.getItem(TOKEN_STORAGE_KEY)).toBe('tok-abc');
    expect(localStorage.getItem(TOKEN_STORAGE_KEY)).toBeNull();
    clearSessionToken();
    expect(loadSessionToken()).toBe('');
  });
});

describe('createApiClient', () => {
  it('sends Bearer header, PUT for drift-policy, and parses ApiError on 4xx/5xx', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(JSON.stringify({ policy: { auto_cancel_on_stale: true, max_auto_restarts_per_task: 3, global_config_patterns: [] } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    const client = createApiClient(() => 'secret-tok', fetchMock);
    await client.setDriftPolicy('run-1', { auto_cancel_on_stale: true, max_auto_restarts_per_task: 3 });
    expect(fetchMock).toHaveBeenCalledWith(
      '/v1/runs/run-1/drift-policy',
      expect.objectContaining({
        method: 'PUT',
        cache: 'no-store',
        headers: expect.objectContaining({
          Authorization: 'Bearer secret-tok',
          'Content-Type': 'application/json',
        }),
      }),
    );

    fetchMock.mockResolvedValueOnce(
      new Response(JSON.stringify({ error: { code: 'conflict', message: 'plan hash mismatch' } }), {
        status: 409,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    await expect(client.getRun('run-1')).rejects.toMatchObject({
      name: 'ApiError',
      status: 409,
      code: 'conflict',
      message: 'plan hash mismatch',
    });
    expect(new ApiError(401, 'unauthorized', 'bad token')).toBeInstanceOf(Error);
  });

  it('calls leader-chat, drift restart, stale reverify/repair/discard, and plan diff routes', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockImplementation(async () =>
      new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'Content-Type': 'application/json' } }),
    );
    const client = createApiClient(() => 't', fetchMock);
    await client.postLeaderChat('run-1', { body: 'hi', intent: 'plan', assume: true });
    await client.restartAttempt('run-1', 'att-1', 'handover');
    await client.reverifyStale('run-1', 'att-1');
    await client.repairStale('run-1', 'att-1');
    await client.discardStale('run-1', 'att-1');
    await client.diffPlans('run-1', 'h1', 'h2');

    const urls = fetchMock.mock.calls.map((c) => `${c[1]?.method} ${c[0]}`);
    expect(urls).toEqual([
      'POST /app/runs/run-1/leader-chat',
      'POST /v1/runs/run-1/attempts/att-1/restart',
      'POST /v1/runs/run-1/stale/att-1/reverify',
      'POST /v1/runs/run-1/stale/att-1/repair',
      'POST /v1/runs/run-1/stale/att-1/discard',
      'GET /v1/runs/run-1/plans/diff?from=h1&to=h2',
    ]);
  });
});
