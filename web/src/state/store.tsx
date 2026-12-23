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
  LeaderPreviewState,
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
  previewState: LeaderPreviewState;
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
  syncRunHead: (run: RunSnapshot) => Promise<boolean>;
}

const CentralContext = createContext<CentralContextValue | null>(null);

export function CentralProvider({ children }: { children: ReactNode }) {
  const initialPrefs = useMemo(() => loadPreferences(), []);
  const [prefs, setPrefs] = useState<PreferencesV2>(initialPrefs);
  const [token, setToken] = useState<string>(() => loadSessionToken());
  const tokenRef = useRef(token);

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
  const [previewState, setPreviewState] = useState<LeaderPreviewState>({
    text: '',
    thinking: '',
    activities: [],
  });
  const previewReply = previewState.text;
  const [mutedDriftKeys, setMutedDriftKeys] = useState<Set<string>>(() => new Set());
  const [pendingMap, setPendingMap] = useState<Record<string, number>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});

  const activeRunId = selectedRepo && repos[selectedRepo] && !repos[selectedRepo].newDraft
    ? repos[selectedRepo].activeRunId
    : '';
  const activeRun = activeRunId ? snapshots[activeRunId] ?? null : null;

  const activeRunIdRef = useRef(activeRunId);
  activeRunIdRef.current = activeRunId;
  const inspectorRef = useRef(inspector);
  inspectorRef.current = inspector;
  const reposRef = useRef(repos);
  reposRef.current = repos;
  const instanceEpochRef = useRef('');
  const activeReqGenRef = useRef(0);
  const connectGenRef = useRef(0);

  useEffect(() => {
    document.documentElement.dataset.theme = prefs.theme;
    savePreferences(prefs);
  }, [prefs]);

  const resetEpochState = useCallback((nextEpoch: string): boolean => {
    if (!nextEpoch) return false;
    const currentEpoch = instanceEpochRef.current;
    if (!currentEpoch) {
      instanceEpochRef.current = nextEpoch;
      return false;
    }
    if (currentEpoch === nextEpoch) return false;
    instanceEpochRef.current = nextEpoch;
    activeReqGenRef.current += 1;
    activeRunIdRef.current = '';
    inspectorRef.current = { kind: 'none' };
    setMutedDriftKeys(new Set());
    setChat([]);
    setLogs([]);
    setArtifacts([]);
    setPreviewState({ text: '', thinking: '', activities: [] });
    setErrors({});
    setInspector({ kind: 'none' });
    setSnapshots((prev) => {
      const next: Record<string, RunSnapshot> = {};
      let changed = false;
      for (const [id, s] of Object.entries(prev)) {
        if (s.instance_epoch === nextEpoch) {
          next[id] = s;
        } else {
          changed = true;
        }
      }
      return changed ? next : prev;
    });
    setRepos({});
    return true;
  }, []);

  const upsertSnapshots = useCallback((list: RunSnapshot[], options?: { pruneMissing?: boolean }) => {
    const pruneMissing = Boolean(options?.pruneMissing);
    if (!list.length && !pruneMissing) return;
    const validIds = pruneMissing ? new Set(list.map((s) => s.state.run_id)) : null;

    setSnapshots((prev) => {
      let next: Record<string, RunSnapshot> | null = null;
      if (validIds) {
        for (const id of Object.keys(prev)) {
          if (!validIds.has(id)) {
            if (!next) next = { ...prev };
            delete next[id];
          }
        }
      }
      for (const incoming of list) {
        const id = incoming.state.run_id;
        const current = (next ?? prev)[id];
        if (!shouldAcceptSnapshot(current, incoming)) continue;
        if (!next) next = { ...prev };
        next[id] = incoming;
      }
      return next ?? prev;
    });

    setRepos((prev) => {
      let next: Record<string, RepoRuntime> | null = null;
      if (validIds) {
        for (const [repoPath, existing] of Object.entries(prev)) {
          const filteredIds = existing.runIds.filter((id) => validIds.has(id));
          if (filteredIds.length === existing.runIds.length) continue;
          if (!next) next = { ...prev };
          if (filteredIds.length === 0 && !existing.newDraft) {
            delete next[repoPath];
          } else {
            const nextActive = filteredIds.includes(existing.activeRunId)
              ? existing.activeRunId
              : (filteredIds.at(-1) ?? '');
            next[repoPath] = {
              ...existing,
              runIds: filteredIds,
              activeRunId: nextActive,
            };
          }
        }
      }

      for (const incoming of list) {
        const repoPath = incoming.state.repository;
        if (!repoPath) continue;
        const runId = incoming.state.run_id;
        const existing = (next ?? prev)[repoPath];
        if (!existing) {
          if (!next) next = { ...prev };
          next[repoPath] = {
            repository: repoPath,
            runIds: [runId],
            activeRunId: runId,
            newDraft: false,
            leaderAccess: null,
          };
          continue;
        }
        const hasRun = existing.runIds.includes(runId);
        const nextActive = existing.activeRunId || runId;
        if (hasRun && nextActive === existing.activeRunId) continue;
        if (!next) next = { ...prev };
        next[repoPath] = {
          ...existing,
          runIds: hasRun ? existing.runIds : [...existing.runIds, runId],
          activeRunId: nextActive,
        };
      }

      return next ?? prev;
    });
  }, []);

  const upsertSnapshot = useCallback(
    (incoming: RunSnapshot) => {
      upsertSnapshots([incoming]);
    },
    [upsertSnapshots],
  );

  const loadCatalog = useCallback(async () => {
    if (!tokenRef.current) return;
    const gen = connectGenRef.current;
    const [p, m] = await Promise.all([
      client.listProfiles().catch(() => null),
      client.listModels().catch(() => null),
    ]);
    if (gen !== connectGenRef.current || !tokenRef.current) return;
    if (p) setProfiles(p.items);
    if (m) setModels(m.items);
  }, [client]);

  const refreshAllRuns = useCallback(async () => {
    if (!tokenRef.current) return;
    const gen = connectGenRef.current;
    let cursor: string | null = null;
    const discovered: RunSnapshot[] = [];
    do {
      const page = await client.listRuns(cursor, 50);
      const snaps = await Promise.all(page.items.map((item) => client.getRun(item.run_id)));
      discovered.push(...snaps);
      cursor = page.next_cursor;
    } while (cursor);
    if (gen !== connectGenRef.current || !tokenRef.current) return;
    const discoveredEpoch = discovered.find((s) => s.instance_epoch)?.instance_epoch ?? '';
    const epochChanged = resetEpochState(discoveredEpoch);
    upsertSnapshots(discovered, { pruneMissing: true });
    if (epochChanged) {
      setSelectedRepo(discovered[0]?.state.repository || '');
    } else {
      const discoveredRepos = new Set(discovered.map((s) => s.state.repository).filter(Boolean));
      setSelectedRepo((prev) => {
        if (prev && discoveredRepos.has(prev)) return prev;
        if (prev && reposRef.current[prev]?.newDraft && reposRef.current[prev]?.runIds.length === 0) return prev;
        return discovered[0]?.state.repository || '';
      });
    }
  }, [client, resetEpochState, upsertSnapshots]);

  const refreshActive = useCallback(async () => {
    const runId = activeRunIdRef.current;
    if (!tokenRef.current || !runId) return;
    const reqGen = ++activeReqGenRef.current;
    const logAttemptId = inspectorRef.current.kind === 'worker' ? inspectorRef.current.attemptId : '';
    const [snap, chatRes, accessRes, artRes, logRes] = await Promise.all([
      client.getRun(runId),
      client.getChat(runId, 100).catch(() => null),
      client.getLeaderAccess(runId).catch(() => null),
      client.getArtifacts(runId).catch(() => null),
      logAttemptId ? client.getLogs(runId, logAttemptId, 50).catch(() => null) : Promise.resolve(null),
    ]);
    const isFresh = () =>
      reqGen === activeReqGenRef.current && runId === activeRunIdRef.current && Boolean(tokenRef.current);
    if (!isFresh()) return;
    if (resetEpochState(snap.instance_epoch)) {
      upsertSnapshot(snap);
      activeRunIdRef.current = snap.state.run_id;
      return;
    }
    upsertSnapshot(snap);
    if (!isFresh()) return;
    if (chatRes) setChat(chatRes.items);
    if (!isFresh()) return;
    if (artRes) setArtifacts(artRes.items);
    if (accessRes && isFresh()) {
      setRepos((prev) => {
        const repo = prev[snap.state.repository];
        if (!repo) return prev;
        const current = repo.leaderAccess;
        if (current && current.readable === accessRes.readable && current.reason === accessRes.reason) {
          return prev;
        }
        return { ...prev, [snap.state.repository]: { ...repo, leaderAccess: accessRes } };
      });
    }
    if (
      logAttemptId &&
      logRes &&
      isFresh() &&
      inspectorRef.current.kind === 'worker' &&
      inspectorRef.current.attemptId === logAttemptId
    ) {
      setLogs(logRes.entries);
    }
  }, [client, resetEpochState, upsertSnapshot]);

  const connect = useCallback(
    async (newToken: string) => {
      let normalized = newToken.trim();
      if (
        (normalized.startsWith('"') && normalized.endsWith('"')) ||
        (normalized.startsWith("'") && normalized.endsWith("'"))
      ) {
        normalized = normalized.slice(1, -1).trim();
      }
      if (/^bearer\s+/i.test(normalized)) {
        normalized = normalized.replace(/^bearer\s+/i, '').trim();
      }
      const trimmed = normalized;
      const gen = ++connectGenRef.current;
      if (!trimmed) {
        tokenRef.current = '';
        setToken('');
        setConnected(false);
        clearSessionToken();
        return;
      }
      tokenRef.current = trimmed;
      let meta: { api: string; version: string; instance_epoch: string };
      try {
        meta = await client.meta();
      } catch (err) {
        if (gen !== connectGenRef.current) return;
        tokenRef.current = '';
        setToken('');
        setConnected(false);
        clearSessionToken();
        throw err;
      }
      if (gen !== connectGenRef.current) return;
      resetEpochState(meta.instance_epoch);
      saveSessionToken(trimmed);
      setToken(trimmed);
      setConnected(true);
      await Promise.all([loadCatalog(), refreshAllRuns()]);
    },
    [client, loadCatalog, refreshAllRuns, resetEpochState],
  );

  const disconnect = useCallback(() => {
    connectGenRef.current += 1;
    activeReqGenRef.current += 1;
    clearSessionToken();
    tokenRef.current = '';
    activeRunIdRef.current = '';
    inspectorRef.current = { kind: 'none' };
    instanceEpochRef.current = '';
    setToken('');
    setConnected(false);
    setSnapshots({});
    setRepos((prev) => {
      let changed = false;
      const next: Record<string, RepoRuntime> = {};
      for (const [path, repo] of Object.entries(prev)) {
        if (repo.leaderAccess !== null) {
          changed = true;
          next[path] = { ...repo, leaderAccess: null };
        } else {
          next[path] = repo;
        }
      }
      return changed ? next : prev;
    });
    setChat([]);
    setLogs([]);
    setArtifacts([]);
    setPreviewState({ text: '', thinking: '', activities: [] });
    setProfiles([]);
    setModels([]);
    setErrors({});
    setMutedDriftKeys(new Set());
    setInspector({ kind: 'none' });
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

  // Fetch logs immediately when a worker inspector opens, and clear when it closes or changes.
  const workerAttemptId = inspector.kind === 'worker' ? inspector.attemptId : '';
  useEffect(() => {
    setLogs([]);
    if (!workerAttemptId || !connected || !activeRunId || !tokenRef.current) return;
    let alive = true;
    const runId = activeRunId;
    void client
      .getLogs(runId, workerAttemptId, 50)
      .then((logRes) => {
        if (
          !alive ||
          !tokenRef.current ||
          runId !== activeRunIdRef.current ||
          inspectorRef.current.kind !== 'worker' ||
          inspectorRef.current.attemptId !== workerAttemptId
        ) {
          return;
        }
        setLogs(logRes.entries);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [client, connected, activeRunId, workerAttemptId]);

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
    setPreviewState({ text: '', thinking: '', activities: [] });
    if (!connected || !activeRunId || !liveLeaderAttempt) {
      return;
    }
    const ac = new AbortController();
    void streamLeaderPreview(
      activeRunId,
      liveLeaderAttempt,
      tokenRef.current,
      (_text, nextState) => {
        if (!ac.signal.aborted) setPreviewState(nextState);
      },
      ac.signal,
    ).catch(() => undefined);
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
      const nextRepo = repos[repository];
      const nextRunId = nextRepo && !nextRepo.newDraft ? nextRepo.activeRunId : '';
      if (nextRunId !== activeRunIdRef.current) {
        activeReqGenRef.current += 1;
        activeRunIdRef.current = nextRunId;
        setChat([]);
        setLogs([]);
        setArtifacts([]);
        setPreviewState({ text: '', thinking: '', activities: [] });
      }
      inspectorRef.current = { kind: 'none' };
      setSelectedRepo(repository);
      setCenterView('repo');
      setInspector({ kind: 'none' });
      if (nextRepo?.newDraft) {
        setActiveTabState('leader');
      } else {
        const snap = nextRunId ? snapshots[nextRunId] : undefined;
        setActiveTabState(prefs.repos[repository]?.lastTab ?? defaultTabForRun(snap));
      }
      setPrefs((prev) => ({ ...prev, selectedRepo: repository }));
    },
    [prefs.repos, repos, snapshots],
  );

  const selectRun = useCallback(
    (repository: string, runId: string) => {
      if (runId !== activeRunIdRef.current) {
        activeReqGenRef.current += 1;
        activeRunIdRef.current = runId;
        setChat([]);
        setLogs([]);
        setArtifacts([]);
        setPreviewState({ text: '', thinking: '', activities: [] });
      }
      inspectorRef.current = { kind: 'none' };
      setSelectedRepo(repository);
      setCenterView('repo');
      setInspector({ kind: 'none' });
      setRepos((prev) => {
        const existing = prev[repository];
        if (!existing) {
          return {
            ...prev,
            [repository]: {
              repository,
              runIds: [runId],
              activeRunId: runId,
              newDraft: false,
              leaderAccess: null,
            },
          };
        }
        const hasRun = existing.runIds.includes(runId);
        if (hasRun && existing.activeRunId === runId && !existing.newDraft) return prev;
        return {
          ...prev,
          [repository]: {
            ...existing,
            runIds: hasRun ? existing.runIds : [...existing.runIds, runId],
            activeRunId: runId,
            newDraft: false,
          },
        };
      });
      setActiveTabState(defaultTabForRun(snapshots[runId]));
      setPrefs((prev) => ({ ...prev, selectedRepo: repository }));
    },
    [snapshots],
  );

  const startNewDraft = useCallback((repository: string) => {
    activeReqGenRef.current += 1;
    activeRunIdRef.current = '';
    inspectorRef.current = { kind: 'none' };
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
    setPreviewState({ text: '', thinking: '', activities: [] });
    setPrefs((prev) => ({ ...prev, selectedRepo: repository }));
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

  const openInspector = useCallback((target: InspectorTarget) => {
    inspectorRef.current = target;
    setInspector(target);
  }, []);

  const closeInspector = useCallback(() => {
    inspectorRef.current = { kind: 'none' };
    setInspector({ kind: 'none' });
  }, []);

  const openAttention = useCallback(
    (item: AttentionItem) => {
      selectRun(item.repo, item.runId);
      if (item.kind === 'inbox' && item.inboxKey) {
        openInspector({ kind: 'inbox', key: item.inboxKey });
      } else if (item.kind === 'plan') {
        setActiveTabState('plan');
      } else if (item.driftIssue) {
        setActiveTabState('workers');
        openInspector({ kind: 'drift', issue: item.driftIssue });
      }
    },
    [openInspector, selectRun],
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
      setMutedDriftKeys((prev) => {
        if (prev.has(key)) return prev;
        const next = new Set(prev);
        next.add(key);
        return next;
      });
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

  const syncRunHead = useCallback(
    async (run: RunSnapshot): Promise<boolean> => {
      let head = run.state.world_state?.head_ref?.trim() ?? '';
      if (!head) {
        const res = await client.driftCheck(run.state.run_id);
        head = res.world_state?.head_ref?.trim() ?? '';
      }
      if (!head) {
        return false;
      }
      await client.syncCommit(run.state.run_id, head, run.state.repository || undefined);
      return true;
    },
    [client],
  );

  const value: CentralContextValue = useMemo(
    () => ({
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
      previewState,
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
      openInspector,
      closeInspector,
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
      syncRunHead,
    }),
    [
      client,
      token,
      connected,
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
      previewState,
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
      setActiveTab,
      openAttention,
      openInspector,
      closeInspector,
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
      syncRunHead,
    ],
  );

  return <CentralContext.Provider value={value}>{children}</CentralContext.Provider>;
}

export function useCentral(): CentralContextValue {
  const ctx = useContext(CentralContext);
  if (!ctx) throw new Error('useCentral must be used inside CentralProvider');
  return ctx;
}
