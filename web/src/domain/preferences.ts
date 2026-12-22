export const PREFS_V1_KEY = 'central.workspace.preferences.v1';
export const PREFS_V2_KEY = 'central.workspace.preferences.v2';

export type ThemeMode = 'dark' | 'light';
export type RepoTab = 'leader' | 'workers' | 'plan';

export interface RepoPreference {
  runIds: string[];
  defaultLeaderProfileId?: string;
  defaultWorkerProfileId?: string;
  draft?: string;
  mode?: 'plan' | 'direct';
  lastTab?: RepoTab;
}

export interface PreferencesV2 {
  version: 2;
  theme: ThemeMode;
  selectedRepo: string;
  sidebarCollapsed: boolean;
  repos: Record<string, RepoPreference>;
}

export function defaultPreferences(): PreferencesV2 {
  return {
    version: 2,
    theme: 'dark',
    selectedRepo: '',
    sidebarCollapsed: false,
    repos: {},
  };
}

export function loadPreferences(): PreferencesV2 {
  try {
    const rawV2 = localStorage.getItem(PREFS_V2_KEY);
    if (rawV2) {
      const parsed = JSON.parse(rawV2) as Partial<PreferencesV2>;
      return {
        version: 2,
        theme: parsed.theme === 'light' ? 'light' : 'dark',
        selectedRepo: typeof parsed.selectedRepo === 'string' ? parsed.selectedRepo : '',
        sidebarCollapsed: Boolean(parsed.sidebarCollapsed),
        repos: parsed.repos && typeof parsed.repos === 'object' && !Array.isArray(parsed.repos) ? parsed.repos : {},
      };
    }
    const rawV1 = localStorage.getItem(PREFS_V1_KEY);
    if (rawV1) {
      const old = JSON.parse(rawV1) as { selected?: string; projects?: Record<string, string[]> };
      const repos: Record<string, RepoPreference> = {};
      for (const [path, ids] of Object.entries(old.projects ?? {})) {
        repos[path] = { runIds: Array.isArray(ids) ? ids : [] };
      }
      const migrated: PreferencesV2 = {
        version: 2,
        theme: 'dark',
        selectedRepo: typeof old.selected === 'string' ? old.selected : '',
        sidebarCollapsed: false,
        repos,
      };
      savePreferences(migrated);
      return migrated;
    }
  } catch {
    // Ignore corrupt or disabled storage.
  }
  return defaultPreferences();
}

export function savePreferences(prefs: PreferencesV2): void {
  try {
    localStorage.setItem(PREFS_V2_KEY, JSON.stringify(prefs));
  } catch {
    // Storage may be disabled; keep session usable.
  }
}

export function repoName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) || path;
}

export function isAbsoluteRepoPath(path: string): boolean {
  return /^(?:[/]|[a-zA-Z]:[\\/]|\\\\)/.test(path.trim());
}
