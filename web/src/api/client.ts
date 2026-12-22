import type {
  ArtifactView,
  ChatMessageView,
  DriftCheckResponse,
  DriftPolicyView,
  LeaderWorkspaceAccess,
  LogEntryView,
  ModelCatalogItem,
  ProfileRecord,
  ProviderSettingItem,
  RestartAttemptResponse,
  ReverifyResponse,
  RunListPage,
  RunSnapshot,
} from './types';

export class ApiError extends Error {
  status: number;
  code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

export function createApiClient(getToken: () => string, fetchImpl: typeof fetch = fetch) {
  async function request<T>(path: string, body?: unknown, method?: string): Promise<T> {
    const verb = (method ?? (body !== undefined ? 'POST' : 'GET')).toUpperCase();
    const hasBody = body !== undefined;
    const headers: Record<string, string> = {
      Authorization: 'Bearer ' + getToken(),
    };
    if (hasBody) headers['Content-Type'] = 'application/json';
    const response = await fetchImpl(path, {
      method: verb,
      cache: 'no-store',
      headers,
      body: hasBody ? JSON.stringify(body) : undefined,
    });
    const text = await response.text();
    let data: unknown = null;
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = null;
      }
    }
    if (!response.ok) {
      const err = (data as { error?: { code?: string; message?: string } } | null)?.error;
      throw new ApiError(
        response.status,
        err?.code || 'request_failed',
        err?.message || `Yêu cầu thất bại (HTTP ${response.status}).`,
      );
    }
    return data as T;
  }

  const runPath = (runId: string, suffix = '') => `/v1/runs/${encodeURIComponent(runId)}${suffix}`;

  return {
    request,
    meta: () => request<{ api: string; version: string; instance_epoch: string }>('/v1/meta'),
    listRuns: (cursor?: string | null, limit = 50) =>
      request<RunListPage>(`/v1/runs?limit=${limit}${cursor ? '&cursor=' + encodeURIComponent(cursor) : ''}`),
    getRun: (runId: string) => request<RunSnapshot>(runPath(runId)),
    getChat: (runId: string, limit = 100) =>
      request<{ items: ChatMessageView[] }>(runPath(runId, `/chat?limit=${limit}`)),
    getLogs: (runId: string, attemptId: string, limit = 50) =>
      request<{ entries: LogEntryView[] }>(
        runPath(runId, `/logs?limit=${limit}&attempt=${encodeURIComponent(attemptId)}`),
      ),
    getArtifacts: (runId: string) => request<{ items: ArtifactView[] }>(runPath(runId, '/artifacts')),
    diffPlans: (runId: string, from: string, to: string) =>
      request<Record<string, unknown>>(
        runPath(runId, `/plans/diff?from=${encodeURIComponent(from)}&to=${encodeURIComponent(to)}`),
      ),
    getLeaderAccess: (runId: string) =>
      request<LeaderWorkspaceAccess>(`/app/runs/${encodeURIComponent(runId)}/leader-workspace-access`),
    listProfiles: () => request<{ items: ProfileRecord[] }>('/v1/profiles'),
    createProfile: (body: { id?: string; name: string; provider: string; model: string; effort?: string }) =>
      request<ProfileRecord>('/v1/profiles', body, 'POST'),
    listModels: () => request<{ items: ModelCatalogItem[] }>('/app/models'),
    listProviderSettings: () => request<{ items: ProviderSettingItem[] }>('/app/provider-settings'),
    saveProviderSetting: (body: {
      provider: 'codex' | 'muse' | 'opencode';
      cli_version: string;
      models: string[];
      enable_catalog_models?: boolean;
      revision?: string | null;
    }) => request<ProviderSettingItem>('/app/provider-settings', body, 'POST'),
    sendCommand: (command: Record<string, unknown>, snapshot?: RunSnapshot | null) => {
      const suffix = snapshot ? `?run=${encodeURIComponent(snapshot.state.run_id)}` : '';
      return request<{ run_id?: string; revision?: number; result?: string }>(`/v1/commands${suffix}`, {
        id: crypto.randomUUID(),
        expected_revision: snapshot?.revision ?? null,
        command,
      });
    },
    postLeaderChat: (
      runId: string,
      body: { body: string; intent: 'discuss' | 'plan' | 'revise'; assume?: boolean },
    ) => request<Record<string, unknown>>(`/app/runs/${encodeURIComponent(runId)}/leader-chat`, body, 'POST'),
    requestLeaderReview: (runId: string, taskId: string, objective: string) =>
      request<Record<string, unknown>>(runPath(runId, '/leader/review'), { task: taskId, objective }, 'POST'),
    approveInbox: (runId: string, key: string, previewHash: string) =>
      request(runPath(runId, '/inbox/approve'), { key, preview_hash: previewHash }, 'POST'),
    declineInbox: (runId: string, key: string, previewHash: string, reason?: string) =>
      request(runPath(runId, '/inbox/decline'), { key, preview_hash: previewHash, reason }, 'POST'),
    answerInbox: (
      runId: string,
      body: { key: string; preview_hash: string; message?: string; secret?: string },
    ) => request(runPath(runId, '/inbox/answer'), body, 'POST'),
    syncCommit: (runId: string, commit: string, repository?: string) =>
      request(runPath(runId, '/sync'), { commit, repository }, 'POST'),
    driftCheck: (runId: string) => request<DriftCheckResponse>(runPath(runId, '/drift/check'), {}, 'POST'),
    setDriftPolicy: (
      runId: string,
      body: { auto_cancel_on_stale: boolean; max_auto_restarts_per_task?: number; global_config_patterns?: string[] },
    ) => request<{ policy: DriftPolicyView }>(runPath(runId, '/drift-policy'), body, 'PUT'),
    restartAttempt: (runId: string, attemptId: string, mode: 'handover' | 'fresh' = 'handover') =>
      request<RestartAttemptResponse>(
        runPath(runId, `/attempts/${encodeURIComponent(attemptId)}/restart`),
        { mode },
        'POST',
      ),
    reverifyStale: (runId: string, attemptId: string) =>
      request<ReverifyResponse>(runPath(runId, `/stale/${encodeURIComponent(attemptId)}/reverify`), {}, 'POST'),
    repairStale: (runId: string, attemptId: string) =>
      request<{ new_attempt: string; synced_commit?: string | null }>(
        runPath(runId, `/stale/${encodeURIComponent(attemptId)}/repair`),
        {},
        'POST',
      ),
    discardStale: (runId: string, attemptId: string) =>
      request<{ synced_commit?: string | null }>(
        runPath(runId, `/stale/${encodeURIComponent(attemptId)}/discard`),
        {},
        'POST',
      ),
  };
}

export type ApiClient = ReturnType<typeof createApiClient>;
