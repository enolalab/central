import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { createApiClient, type ApiClient } from '../api/client';
import { streamLeaderPreview } from '../api/stream';
import { clearSessionToken, loadSessionToken, saveSessionToken } from '../api/token';
import type {
  ArtifactView,
  AttemptView,
  ChatMessageView,
  LeaderWorkspaceAccess,
  LogEntryView,
  ModelCatalogItem,
  ProfileRecord,
  RunSnapshot,
} from '../api/types';
import { defaultTabForRun, type AttentionItem } from '../domain/attention';
import { ACTIVE_ATTEMPT_STATUSES, driftDetectedWorld, driftMuteKey, type DriftIssue } from '../domain/drift';
import { loadPreferences, savePreferences, type PreferencesV2, type RepoTab, type ThemeMode } from '../domain/preferences';

export type InspectorTarget =
  | { kind: 'none' }
  | { kind: 'worker'; attemptId: string }
  | { kind: 'drift'; issue: DriftIssue }
  | { kind: 'drift-overview' }
  | { kind: 'inbox'; key: string }
  | { kind: 'repo-defaults' };

export type ModalTarget = 'none' | 'connect' | 'add-repo' | 'agent-settings' | 'stop-confirm' | 'palette';
export type CenterView = 'attention' | 'repo';

export interface RepoRuntime {
  repository: string;
  runIds: string[];
  activeRunId: string;
  newDraft: boolean;
  leaderAccess: LeaderWorkspaceAccess | null;
}

export function shouldAcceptSnapshot(current: RunSnapshot | undefined, incoming: RunSnapshot): boolean {
  if (!current) return true;
  if (current.instance_epoch !== incoming.instance_epoch) return true;
  return incoming.revision >= current.revision;
}

interface CentralContextValue {
  client: ApiClient;
  token: string;
  connected: boolean;
  theme: ThemeMode;
  sidebarCollapsed: boolean;
  prefs: PreferencesV2;
  repos: Record<string, RepoRuntime>;
  snapshots: Record<string, RunSnapshot>;
  selectedRepo: string;
  activeRun: RunSnapshot | null;
  centerView: CenterView;
  activeTab: RepoTab;
  inspector: InspectorTarget;
  modal: ModalTarget;
  profiles: ProfileRecord[];
  models: ModelCatalogItem[];
  chat: ChatMessageView[];
  logs: LogEntryView[];
  artifacts: ArtifactView[];
  previewReply: string;
  mutedDriftKeys: Set<string>;
  errors: Record<string, string>;
  connect: (newToken: string) => Promise<void>;
  disconnect: () => void;
  toggleTheme: () => void;
  toggleSidebar: () => void;
  addRepo: (repository: string) => void;
  selectRepo: (repository: string) => void;
  selectRun: (repository: string, runId: string) => void;
  startNewDraft: (repository: string) => void;
  setCenterView: (view: CenterView) => void;
  setActiveTab: (tab: RepoTab) => void;
  openAttention: (item: AttentionItem) => void;
  openInspector: (target: InspectorTarget) => void;
  closeInspector: () => void;
  setModal: (modal: ModalTarget) => void;
  setRepoDraft: (repository: string, draft: string) => void;
  setRepoMode: (repository: string, mode: 'plan' | 'direct') => void;
  setRepoDefaults: (repository: string, leaderId?: string, workerId?: string) => void;
  muteAttempt: (attempt: AttemptView) => void;
  runAction: <T>(key: string, fn: () => Promise<T>) => Promise<T | undefined>;
  isPending: (key: string) => boolean;
  clearError: (key: string) => void;
  refreshActive: () => Promise<void>;
  refreshAllRuns: () => Promise<void>;
  loadCatalog: () => Promise<void>;
}

const CentralContext = createContext<CentralContextValue | null>(null);

export function CentralProvider({ children }: { children: ReactNode }) {
  const initialPrefs = useMemo(() => loadPreferences(), []);
  const [prefs, setPrefs] = useState<PreferencesV2>(initialPrefs);
  const [token, setToken] = useState<string>(() => loadSessionToken());
  const tokenRef = useRef(token);
  tokenRef.current = token;

  const client = useMemo(() => createApiClient(() => tokenRef.current), []);

  const [connected, setConnected] = useState(false);
  const [repos, setRepos] = useState<Record<string, RepoRuntime>>(() => {
    const out: Record<string, RepoRuntime> = {};
    for (const [path, p] of Object.entries(initialPrefs.repos)) {
      out[path] = {
        repository: path,
        runIds: [...p.runIds],
        activeRunId: p.runIds.at(-1) ?? '',
        newDraft: false,
        leaderAccess: null,
      };
    }
    return out;
  });
  const [snapshots, setSnapshots] = useState<Record<string, RunSnapshot>>({});
  const [selectedRepo, setSelectedRepo] = useState<string>(initialPrefs.selectedRepo);
  const [centerView, setCenterView] = useState<CenterView>('repo');
  const [activeTab, setActiveTabState] = useState<RepoTab>('leader');
  const [inspector, setInspector] = useState<InspectorTarget>({ kind: 'none' });
  const [modal, setModal] = useState<ModalTarget>('none');
  const [profiles, setProfiles] = useState<ProfileRecord[]>([]);
  const [models, setModels] = useState<ModelCatalogItem[]>([]);
  const [chat, setChat] = useState<ChatMessageView[]>([]);
  const [logs, setLogs] = useState<LogEntryView[]>([]);
  const [artifacts, setArtifacts] = useState<ArtifactView[]>([]);
  const [previewReply, setPreviewReply] = useState('');
  const [mutedDriftKeys, setMutedDriftKeys] = useState<Set<string>>(() => new Set());
  const [pendingMap, setPendingMap] = useState<Record<string, number>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});

  useEffect(() => {
    document.documentElement.dataset.theme = prefs.theme;
    savePreferences(prefs);
  }, [prefs]);

  const activeRunId = selectedRepo && repos[selectedRepo] && !repos[selectedRepo].newDraft
    ? repos[selectedRepo].activeRunId
    : '';
  const activeRun = activeRunId ? snapshots[activeRunId] ?? null : null;

  const upsertSnapshot = useCallback((incoming: RunSnapshot) => {
    setSnapshots((prev) => {
      if (!shouldAcceptSnapshot(prev[incoming.state.run_id], incoming)) return prev;
      return { ...prev, [incoming.state.run_id]: incoming };
    });
    const repoPath = incoming.state.repository;
    if (!repoPath) return;
    setRepos((prev) => {
      const existing = prev[repoPath] ?? {
        repository: repoPath,
        runIds: [],
        activeRunId: incoming.state.run_id,
        newDraft: false,
        leaderAccess: null,
      };
      const runIds = existing.runIds.includes(incoming.state.run_id)
        ? existing.runIds
        : [...existing.runIds, incoming.state.run_id];
      return {
        ...prev,
        [repoPath]: {
          ...existing,
          runIds,
          activeRunId: existing.activeRunId || incoming.state.run_id,
        },
      };
    });
  }, []);

  const loadCatalog = useCallback(async () => {
    if (!tokenRef.current) return;
    const [p, m] = await Promise.all([
      client.listProfiles().catch(() => ({ items: [] })),
      client.listModels().catch(() => ({ items: [] })),
    ]);
    setProfiles(p.items);
    setModels(m.items);
  }, [client]);

  const refreshAllRuns = useCallback(async () => {
    if (!tokenRef.current) return;
    let cursor: string | null = null;
    const discovered: RunSnapshot[] = [];
    do {
      const page = await client.listRuns(cursor, 50);
      const snaps = await Promise.all(page.items.map((item) => client.getRun(item.run_id)));
      discovered.push(...snaps);
      cursor = page.next_cursor;
    } while (cursor);
    for (const snap of discovered) {
      upsertSnapshot(snap);
    }
    setSelectedRepo((prev) => prev || discovered[0]?.state.repository || '');
  }, [client, upsertSnapshot]);

  const refreshActive = useCallback(async () => {
    if (!tokenRef.current || !activeRunId) return;
    const [snap, chatRes, accessRes, artRes] = await Promise.all([
      client.getRun(activeRunId),
      client.getChat(activeRunId, 100).catch(() => ({ items: [] })),
      client.getLeaderAccess(activeRunId).catch(() => null),
      client.getArtifacts(activeRunId).catch(() => ({ items: [] })),
    ]);
    upsertSnapshot(snap);
    setChat(chatRes.items);
    setArtifacts(artRes.items);
    if (accessRes) {
      setRepos((prev) => {
        const repo = prev[snap.state.repository];
        if (!repo) return prev;
        return { ...prev, [snap.state.repository]: { ...repo, leaderAccess: accessRes } };
      });
    }
    if (inspector.kind === 'worker') {
      const logRes = await client.getLogs(activeRunId, inspector.attemptId, 50).catch(() => ({ entries: [] }));
      setLogs(logRes.entries);
    }
  }, [activeRunId, client, inspector, upsertSnapshot]);

  const connect = useCallback(
    async (newToken: string) => {
      const trimmed = newToken.trim();
      tokenRef.current = trimmed;
      try {
        await client.meta();
      } catch (err) {
        tokenRef.current = '';
        setToken('');
        setConnected(false);
        clearSessionToken();
        throw err;
      }
      saveSessionToken(trimmed);
      setToken(trimmed);
      setConnected(true);
      await Promise.all([loadCatalog(), refreshAllRuns()]);
    },
    [client, loadCatalog, refreshAllRuns],
  );

  const disconnect = useCallback(() => {
    clearSessionToken();
    tokenRef.current = '';
    setToken('');
    setConnected(false);
    setModal('connect');
  }, []);

  // Auto-connect if sessionStorage already holds a token (e.g. after F5 reload).
  useEffect(() => {
    if (token && !connected) {
      void connect(token).catch(() => undefined);
    }
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // Active repo fast polling (1.8s), paused when tab is hidden.
  useEffect(() => {
    if (!connected || !activeRunId) return;
    let alive = true;
    const tick = () => {
      if (!document.hidden && alive) void refreshActive().catch(() => undefined);
    };
    tick();
    const id = window.setInterval(tick, 1800);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [connected, activeRunId, refreshActive]);

  // Background multi-repo polling (4.5s) for Sidebar status dots & Global Attention.
  useEffect(() => {
    if (!connected) return;
    let alive = true;
    const id = window.setInterval(() => {
      if (!document.hidden && alive) void refreshAllRuns().catch(() => undefined);
    }, 4500);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [connected, refreshAllRuns]);

  // Leader live SSE preview stream for the latest active leader turn.
  const liveLeaderAttempt = useMemo(() => {
    const turn = activeRun?.state.leader_discussion.at(-1);
    if (!turn || !turn.status || !ACTIVE_ATTEMPT_STATUSES.has(turn.status)) return '';
    return turn.attempt_id;
  }, [activeRun]);

  useEffect(() => {
    if (!connected || !activeRunId || !liveLeaderAttempt) {
      setPreviewReply('');
      return;
    }
    const ac = new AbortController();
    void streamLeaderPreview(activeRunId, liveLeaderAttempt, tokenRef.current, setPreviewReply, ac.signal).catch(
      () => undefined,
    );
    return () => ac.abort();
  }, [connected, activeRunId, liveLeaderAttempt]);

  // Cmd/Ctrl+K global shortcut.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setModal((prev) => (prev === 'palette' ? 'none' : 'palette'));
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const toggleTheme = useCallback(() => {
    setPrefs((prev) => ({ ...prev, theme: prev.theme === 'dark' ? 'light' : 'dark' }));
  }, []);

  const toggleSidebar = useCallback(() => {
    setPrefs((prev) => ({ ...prev, sidebarCollapsed: !prev.sidebarCollapsed }));
  }, []);

  const addRepo = useCallback((repository: string) => {
    const trimmed = repository.trim();
    setRepos((prev) =>
      prev[trimmed]
        ? prev
        : {
            ...prev,
            [trimmed]: { repository: trimmed, runIds: [], activeRunId: '', newDraft: true, leaderAccess: null },
          },
    );
    setSelectedRepo(trimmed);
    setCenterView('repo');
    setActiveTabState('leader');
    setPrefs((prev) => ({
      ...prev,
      selectedRepo: trimmed,
      repos: { ...prev.repos, [trimmed]: prev.repos[trimmed] ?? { runIds: [] } },
    }));
  }, []);

  const selectRepo = useCallback(
    (repository: string) => {
      setSelectedRepo(repository);
      setCenterView('repo');
      setInspector({ kind: 'none' });
      const runId = repos[repository]?.activeRunId;
      const snap = runId ? snapshots[runId] : undefined;
      setActiveTabState(prefs.repos[repository]?.lastTab ?? defaultTabForRun(snap));
      setPrefs((prev) => ({ ...prev, selectedRepo: repository }));
    },
    [prefs.repos, repos, snapshots],
  );

  const selectRun = useCallback(
    (repository: string, runId: string) => {
      setSelectedRepo(repository);
      setCenterView('repo');
      setInspector({ kind: 'none' });
      setRepos((prev) => ({
        ...prev,
        [repository]: {
          ...(prev[repository] ?? { repository, runIds: [runId], leaderAccess: null }),
          activeRunId: runId,
          newDraft: false,
        },
      }));
      setActiveTabState(defaultTabForRun(snapshots[runId]));
      setPrefs((prev) => ({ ...prev, selectedRepo: repository }));
    },
    [snapshots],
  );

  const startNewDraft = useCallback((repository: string) => {
    setSelectedRepo(repository);
    setCenterView('repo');
    setInspector({ kind: 'none' });
    setActiveTabState('leader');
    setRepos((prev) => ({
      ...prev,
      [repository]: {
        ...(prev[repository] ?? { repository, runIds: [], leaderAccess: null }),
        newDraft: true,
      },
    }));
    setChat([]);
    setLogs([]);
    setArtifacts([]);
  }, []);

  const setActiveTab = useCallback(
    (tab: RepoTab) => {
      setActiveTabState(tab);
      if (selectedRepo) {
        setPrefs((prev) => ({
          ...prev,
          repos: { ...prev.repos, [selectedRepo]: { ...(prev.repos[selectedRepo] ?? { runIds: [] }), lastTab: tab } },
        }));
      }
    },
    [selectedRepo],
  );

  const openAttention = useCallback(
    (item: AttentionItem) => {
      selectRun(item.repo, item.runId);
      if (item.kind === 'inbox' && item.inboxKey) {
        setInspector({ kind: 'inbox', key: item.inboxKey });
      } else if (item.kind === 'plan') {
        setActiveTabState('plan');
      } else if (item.driftIssue) {
        setActiveTabState('workers');
        setInspector({ kind: 'drift', issue: item.driftIssue });
      }
    },
    [selectRun],
  );

  const setRepoDraft = useCallback((repository: string, draft: string) => {
    setPrefs((prev) => ({
      ...prev,
      repos: { ...prev.repos, [repository]: { ...(prev.repos[repository] ?? { runIds: [] }), draft } },
    }));
  }, []);

  const setRepoMode = useCallback((repository: string, mode: 'plan' | 'direct') => {
    setPrefs((prev) => ({
      ...prev,
      repos: { ...prev.repos, [repository]: { ...(prev.repos[repository] ?? { runIds: [] }), mode } },
    }));
  }, []);

  const setRepoDefaults = useCallback((repository: string, leaderId?: string, workerId?: string) => {
    setPrefs((prev) => ({
      ...prev,
      repos: {
        ...prev.repos,
        [repository]: {
          ...(prev.repos[repository] ?? { runIds: [] }),
          defaultLeaderProfileId: leaderId,
          defaultWorkerProfileId: workerId,
        },
      },
    }));
  }, []);

  const muteAttempt = useCallback(
    (attempt: AttemptView) => {
      if (!activeRun) return;
      const key = driftMuteKey(attempt.attempt_id, driftDetectedWorld(attempt, activeRun.state));
      setMutedDriftKeys((prev) => new Set(prev).add(key));
    },
    [activeRun],
  );

  const runAction = useCallback(async <T,>(key: string, fn: () => Promise<T>): Promise<T | undefined> => {
    setPendingMap((prev) => ({ ...prev, [key]: (prev[key] ?? 0) + 1 }));
    setErrors((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
    try {
      return await fn();
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Thao tác thất bại.';
      setErrors((prev) => ({ ...prev, [key]: msg }));
      return undefined;
    } finally {
      setPendingMap((prev) => {
        const count = (prev[key] ?? 1) - 1;
        if (count > 0) return { ...prev, [key]: count };
        const next = { ...prev };
        delete next[key];
        return next;
      });
    }
  }, []);

  const isPending = useCallback((key: string) => (pendingMap[key] ?? 0) > 0, [pendingMap]);

  const clearError = useCallback((key: string) => {
    setErrors((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
  }, []);

  const value: CentralContextValue = {
    client,
    token,
    connected,
    theme: prefs.theme,
    sidebarCollapsed: prefs.sidebarCollapsed,
    prefs,
    repos,
    snapshots,
    selectedRepo,
    activeRun,
    centerView,
    activeTab,
    inspector,
    modal,
    profiles,
    models,
    chat,
    logs,
    artifacts,
    previewReply,
    mutedDriftKeys,
    errors,
    connect,
    disconnect,
    toggleTheme,
    toggleSidebar,
    addRepo,
    selectRepo,
    selectRun,
    startNewDraft,
    setCenterView,
    setActiveTab,
    openAttention,
    openInspector: setInspector,
    closeInspector: () => setInspector({ kind: 'none' }),
    setModal,
    setRepoDraft,
    setRepoMode,
    setRepoDefaults,
    muteAttempt,
    runAction,
    isPending,
    clearError,
    refreshActive,
    refreshAllRuns,
    loadCatalog,
  };

  return <CentralContext.Provider value={value}>{children}</CentralContext.Provider>;
}

export function useCentral(): CentralContextValue {
  const ctx = useContext(CentralContext);
  if (!ctx) throw new Error('useCentral must be used inside CentralProvider');
  return ctx;
}
