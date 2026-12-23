import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiError, createApiClient } from '../client';
import { streamLeaderPreview } from '../stream';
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

  it('sends profile_id on createProfile and hits saveProviderSetting, setRunProfile, and new endpoints', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockImplementation(async () =>
      new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'Content-Type': 'application/json' } }),
    );
    const client = createApiClient(() => 'tok', fetchMock);

    await client.createProfile({
      profile_id: 'prof-1',
      name: 'Fast Codex',
      provider: 'codex',
      model: 'gpt-5',
      effort: 'low',
      config: { sandbox: 'read-only' },
    });
    await client.saveProviderSetting({
      provider: 'codex',
      cli_version: '0.1.0',
      models: ['gpt-5'],
      enable_catalog_models: true,
      revision: 'rev-1',
    });
    await client.setRunProfile('run-1', 'leader', 'prof-1');
    await client.dispatchRun('run-1');
    await client.getArtifactContent('run-1', 'art-1');
    await client.finishLeaderReview('run-1', 'att-2');
    await client.listEvents('run-1', 10, 25);
    await client.resolveUsage('run-1', { missing_key: 'k1', note: 'confirmed' });
    await client.reconcileInbox('run-1', {
      session: { provider: 'codex', instance_epoch: 'ep-1', thread_id: 'th-1' },
    });
    await client.runIntegration('run-1', {
      attempt: 'att-1',
      base: 'abc',
      refName: 'refs/heads/central-good',
      expectedParent: 'abc',
      approvedPlan: '0'.repeat(64),
      checks: { baseline: [{ program: 'cargo', args: ['test'] }] },
    });
    await client.answerInbox('run-1', {
      key: 'k',
      preview_hash: 'h',
      action: 'decline',
    });

    const createBody = JSON.parse(String(fetchMock.mock.calls[0]?.[1]?.body));
    expect(createBody).toEqual({
      profile_id: 'prof-1',
      name: 'Fast Codex',
      provider: 'codex',
      model: 'gpt-5',
      effort: 'low',
      config: { sandbox: 'read-only' },
    });

    const setProfileBody = JSON.parse(String(fetchMock.mock.calls[2]?.[1]?.body));
    expect(setProfileBody).toEqual({ role: 'leader', profile: 'prof-1' });

    const calls = fetchMock.mock.calls.map((c) => `${c[1]?.method} ${c[0]}`);
    expect(calls).toEqual([
      'POST /v1/profiles',
      'POST /app/provider-settings',
      'POST /v1/runs/run-1/profile',
      'POST /v1/runs/run-1/dispatch',
      'GET /v1/runs/run-1/artifacts/art-1/content',
      'POST /v1/runs/run-1/leader/finish',
      'GET /v1/runs/run-1/events?after=10&limit=25',
      'POST /v1/runs/run-1/usage/resolve',
      'POST /v1/runs/run-1/inbox/reconcile',
      'POST /v1/runs/run-1/integration/run',
      'POST /v1/runs/run-1/inbox/answer',
    ]);
  });

  it('saveProviderSetting accepts provider agy and POSTs to /app/provider-settings', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(JSON.stringify({ status: 'ok', restart_required: false }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    const client = createApiClient(() => 'tok', fetchMock);

    const res = await client.saveProviderSetting({
      provider: 'agy',
      cli_version: '1.6.2',
      models: ['gemini-4-neon', 'gemini-4-hydrogen'],
      enable_catalog_models: true,
      revision: 'rev-agy',
    });

    expect(res).toEqual({ status: 'ok', restart_required: false });
    expect(fetchMock).toHaveBeenCalledWith(
      '/app/provider-settings',
      expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({
          provider: 'agy',
          cli_version: '1.6.2',
          models: ['gemini-4-neon', 'gemini-4-hydrogen'],
          enable_catalog_models: true,
          revision: 'rev-agy',
        }),
      }),
    );
  });
});

describe('streamLeaderPreview', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  function sseStream(chunks: string[]): ReadableStream<Uint8Array> {
    const encoder = new TextEncoder();
    return new ReadableStream({
      start(controller) {
        for (const chunk of chunks) {
          controller.enqueue(encoder.encode(chunk));
        }
        controller.close();
      },
    });
  }

  it('parses event: preview frames with text/delta, ignores keepalive comments, and stops on event: done', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(
        sseStream([
          ': keep-alive\n\n',
          'event: other\ndata: {"text":"ignored"}\n\n',
          'event: preview\ndata: {"text":"Hello"}\n\n',
          'event: preview\ndata: {"delta":" world"}\n\n',
          'event: done\ndata: {}\n\n',
          'event: preview\ndata: {"text":"after-done"}\n\n',
        ]),
        { status: 200, headers: { 'Content-Type': 'text/event-stream' } },
      ),
    );
    vi.stubGlobal('fetch', fetchMock);

    const chunks: string[] = [];
    const controller = new AbortController();
    await streamLeaderPreview('run-1', 'att-1', 'tok-1', (text) => chunks.push(text), controller.signal);

    expect(chunks).toEqual(['Hello', 'Hello world']);
    expect(fetchMock).toHaveBeenCalledWith(
      '/app/runs/run-1/leader-preview/att-1',
      expect.objectContaining({
        headers: { Authorization: 'Bearer tok-1', Accept: 'text/event-stream' },
        cache: 'no-store',
        signal: controller.signal,
      }),
    );
  });

  it('cancels response.body when response is non-ok', async () => {
    const cancel = vi.fn().mockResolvedValue(undefined);
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce({
      ok: false,
      status: 404,
      body: { cancel } as unknown as ReadableStream<Uint8Array>,
    } as Response);
    vi.stubGlobal('fetch', fetchMock);

    const onChunk = vi.fn();
    await streamLeaderPreview('run-1', 'att-1', 'tok-1', onChunk, new AbortController().signal);

    expect(cancel).toHaveBeenCalledTimes(1);
    expect(onChunk).not.toHaveBeenCalled();
  });

  it('stops streaming and cancels reader when AbortSignal aborts', async () => {
    const controller = new AbortController();
    const cancel = vi.fn().mockResolvedValue(undefined);
    const encoder = new TextEncoder();
    let reads = 0;
    const read = vi.fn(async () => {
      reads += 1;
      if (reads === 1) {
        return {
          value: encoder.encode('event: preview\ndata: {"text":"partial"}\n\n'),
          done: false,
        };
      }
      controller.abort();
      return await new Promise<ReadableStreamReadResult<Uint8Array>>((_, reject) => {
        reject(new DOMException('Aborted', 'AbortError'));
      });
    });

    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce({
      ok: true,
      status: 200,
      body: {
        getReader: () => ({ read, cancel }),
      } as unknown as ReadableStream<Uint8Array>,
    } as Response);
    vi.stubGlobal('fetch', fetchMock);

    const chunks: string[] = [];
    await streamLeaderPreview('run-1', 'att-1', 'tok-1', (text) => chunks.push(text), controller.signal);

    expect(chunks).toEqual(['partial']);
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  it('parses thinking and tool activities in preview SSE frames', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(
        sseStream([
          'event: preview\ndata: {"text":"Hello","thinking":"Step 1","activities":[{"id":"c1","title":"read_file","kind":"read","status":"in_progress"}]}\n\n',
          'event: done\ndata: {}\n\n',
        ]),
        { status: 200, headers: { 'Content-Type': 'text/event-stream' } },
      ),
    );
    vi.stubGlobal('fetch', fetchMock);

    let lastState: unknown = null;
    await streamLeaderPreview(
      'run-1',
      'att-1',
      'tok-1',
      (_text, state) => {
        lastState = state;
      },
      new AbortController().signal,
    );

    expect(lastState).toEqual({
      text: 'Hello',
      thinking: 'Step 1',
      activities: [{ id: 'c1', title: 'read_file', kind: 'read', status: 'in_progress' }],
    });
  });
});
