import { beforeEach, describe, expect, it } from 'vitest';
import type { RunSnapshot } from '../../api/types';
import { collectAttentionForRun, collectGlobalAttention, defaultTabForRun, repoTone } from '../attention';
import { autoRestartBanner, buildDriftModalSpec, collectDriftIssues, driftMuteKey, shortSha } from '../drift';
import { renderSafeMarkdown } from '../markdown';
import { isAbsoluteRepoPath, loadPreferences, PREFS_V1_KEY, PREFS_V2_KEY, repoName } from '../preferences';

function makeSnapshot(overrides: Partial<RunSnapshot['state']> = {}, runId = 'run-1'): RunSnapshot {
  return {
    instance_epoch: 'ep-1',
    revision: 1,
    last_seq: 1,
    state: {
      run_id: runId,
      revision: 1,
      created: true,
      goal: 'Test goal',
      repository: '/home/dev/repo-a',
      control: 'Running',
      holds: [],
      active_plan: null,
      pending_plan: null,
      worker_profile: null,
      leader_profile: null,
      world_state: {
        revision: 2,
        source_kind: 'manual_drift_check',
        head_ref: 'fb0d374ffa501234567890abcdef',
        dirty_fingerprint: 'clean',
        observed_at: 1000,
      },
      drift_policy: { auto_cancel_on_stale: false, max_auto_restarts_per_task: 2, global_config_patterns: [] },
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

describe('preferences v1 -> v2 migration', () => {
  beforeEach(() => localStorage.clear());

  it('migrates legacy v1 workspace map without losing repos', () => {
    localStorage.setItem(
      PREFS_V1_KEY,
      JSON.stringify({ selected: '/home/dev/a', projects: { '/home/dev/a': ['r1', 'r2'] } }),
    );
    const prefs = loadPreferences();
    expect(prefs.theme).toBe('dark');
    expect(prefs.selectedRepo).toBe('/home/dev/a');
    expect(prefs.repos['/home/dev/a']?.runIds).toEqual(['r1', 'r2']);
    expect(localStorage.getItem(PREFS_V2_KEY)).not.toBeNull();
  });

  it('validates absolute POSIX and Windows paths', () => {
    expect(isAbsoluteRepoPath('/home/dev/repo')).toBe(true);
    expect(isAbsoluteRepoPath('D:\\code\\repo')).toBe(true);
    expect(isAbsoluteRepoPath('relative/path')).toBe(false);
    expect(repoName('/home/dev/central-core')).toBe('central-core');
  });

  it('rejects array repos in v2 preferences', () => {
    localStorage.setItem(
      PREFS_V2_KEY,
      JSON.stringify({ version: 2, theme: 'light', selectedRepo: '/repo/a', sidebarCollapsed: true, repos: ['bad'] }),
    );
    const prefs = loadPreferences();
    expect(prefs.theme).toBe('light');
    expect(prefs.repos).toEqual({});
    expect(Array.isArray(prefs.repos)).toBe(false);
  });
});

describe('drift & 5-tier attention', () => {
  it('orders all 5 attention tiers across repos and respects session mute keys', () => {
    const baseTask = {
      task_id: 't1',
      plan_hash: 'p1',
      kind: 'Implementation',
      objective: 'Auth fix',
      status: 'Running',
      depends_on: [],
      data_depends_on: [],
      verify: { method: 'manual', criteria: ['ok'] },
      criteria_hash: 'c1',
      profile_id: null,
      max_repair_rounds: 1,
      repair_rounds_used: 0,
      auto_restarts_used: 0,
      drift_blocked: false,
    };
    const staleAttempt = {
      attempt_id: 'att-1',
      task_id: 't1',
      plan_hash: 'p1',
      status: 'Running',
      profile_id: null,
      created_at: 10,
      session: null,
      validity: 'stale' as const,
      drift_reason: 'direct_path_overlap',
      drift_source: 'repository_head',
      drifted_paths: ['src/auth.rs'],
      base_world_revision: 1,
      detected_at_world_revision: 2,
      auto_cancel_requested: false,
      recommended_action: 'restart_with_handover',
      predecessor: null,
    };
    const snap = makeSnapshot({
      tasks: [baseTask],
      attempts: [staleAttempt],
      inbox: [{ key: 'k1', kind: 'approval', status: 'Pending', preview: 'Allow?', preview_hash: 'h1' }],
      pending_plan: 'plan-2',
      stale_candidates: [
        {
          attempt_id: 'att-2',
          task_id: 't1',
          bound_plan: 'p1',
          candidate_hash: 'ch',
          reuse: 'NeedsAssessment',
          reason: 'external_drift',
          drift_source: 'repository_head',
          drifted_paths: ['calc.py'],
          base_world_revision: 1,
          detected_at_world_revision: 2,
          probe_status: 'conflict',
          conflicting_paths: ['calc.py'],
          has_runnable_checks: false,
          recommended_action: 'repair',
        },
      ],
    });
    const items = collectAttentionForRun(snap, new Set());
    expect(items.map((i) => i.tier)).toEqual([1, 2, 4, 5]);

    const muted = new Set([driftMuteKey('att-1', 2)]);
    const afterMute = collectAttentionForRun(snap, muted);
    expect(afterMute.map((i) => i.tier)).toEqual([1, 2, 5]);

    const pausedSnap = makeSnapshot({ repository: '/home/dev/repo-b', control: 'Paused' }, 'run-2');
    const global = collectGlobalAttention([snap, pausedSnap], muted);
    expect(global.map((i) => i.tier)).toEqual([1, 2, 3, 5]);
    expect(repoTone(snap, muted)).toBe('red');
    expect(repoTone(pausedSnap, muted)).toBe('amber');
    expect(repoTone({ ...snap, state: { ...snap.state, stale_candidates: [] } }, muted)).toBe('amber');
  });

  it('builds drift modal spec with HEAD mới, (X/Y) banner, and default tab by phase', () => {
    const snap = makeSnapshot({
      tasks: [
        {
          task_id: 't1',
          plan_hash: 'p1',
          kind: 'Implementation',
          objective: 'Core',
          status: 'Running',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'manual', criteria: [] },
          criteria_hash: 'c1',
          profile_id: null,
          max_repair_rounds: 1,
          repair_rounds_used: 0,
          auto_restarts_used: 2,
          drift_blocked: true,
        },
      ],
      attempts: [],
    });
    expect(defaultTabForRun(snap)).toBe('leader');
    expect(defaultTabForRun(makeSnapshot({ active_plan: 'p1' }))).toBe('workers');
    expect(autoRestartBanner(snap.state.tasks[0], snap.state.drift_policy)?.text).toContain('(2/2)');
    const issues = collectDriftIssues(snap.state);
    expect(issues[0].kind).toBe('drift_blocked');
    const spec = buildDriftModalSpec(issues[0], snap.state);
    expect(spec.primary.label).toContain('đặt lại bộ đếm');
    expect(shortSha('fb0d374ffa50123456')).toBe('fb0d374ffa50');
  });

  it('maps stale_candidate probe_status clean/pending to reverify and conflict/unavailable to repair', () => {
    const snap = makeSnapshot();
    const cases: Array<{ status: 'clean' | 'pending' | 'conflict' | 'unavailable'; expected: 'reverify' | 'repair' }> = [
      { status: 'clean', expected: 'reverify' },
      { status: 'pending', expected: 'reverify' },
      { status: 'conflict', expected: 'repair' },
      { status: 'unavailable', expected: 'repair' },
    ];
    for (const c of cases) {
      const spec = buildDriftModalSpec(
        {
          kind: 'stale_candidate',
          tier: 5,
          task: null,
          attempt: null,
          candidate: {
            attempt_id: `att-${c.status}`,
            task_id: 't1',
            bound_plan: 'p1',
            candidate_hash: 'ch',
            reuse: 'NeedsAssessment',
            reason: 'external_drift',
            drift_source: 'repository_head',
            drifted_paths: ['src/a.rs'],
            base_world_revision: 1,
            detected_at_world_revision: 2,
            probe_status: c.status,
            conflicting_paths: c.status === 'conflict' ? ['src/a.rs'] : [],
            has_runnable_checks: true,
            recommended_action: c.expected,
          },
          label: `Drift (${c.status})`,
        },
        snap.state,
      );
      expect(spec.primary.action).toBe(c.expected);
    }
  });

  it('hides postCompletion live_stale drift issue when its mute key is present', () => {
    const snap = makeSnapshot({
      tasks: [
        {
          task_id: 't-post',
          plan_hash: 'p1',
          kind: 'Implementation',
          objective: 'Post completion check',
          status: 'AwaitingVerification',
          depends_on: [],
          data_depends_on: [],
          verify: { method: 'manual', criteria: [] },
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
          attempt_id: 'att-post',
          task_id: 't-post',
          plan_hash: 'p1',
          status: 'Completed',
          profile_id: null,
          created_at: 10,
          session: null,
          validity: 'stale',
          drift_reason: 'direct_path_overlap',
          drift_source: 'repository_head',
          drifted_paths: ['src/post.rs'],
          base_world_revision: 1,
          detected_at_world_revision: 3,
          auto_cancel_requested: false,
          recommended_action: 'restart_with_handover',
          predecessor: null,
        },
      ],
    });

    const unmuted = collectAttentionForRun(snap, new Set());
    expect(unmuted).toHaveLength(1);
    expect(unmuted[0].driftIssue?.postCompletion).toBe(true);

    const muted = collectAttentionForRun(snap, new Set([driftMuteKey('att-post', 3)]));
    expect(muted).toHaveLength(0);
  });
});

describe('renderSafeMarkdown XSS filtering', () => {
  it('strips script tags, event handlers, and javascript:/data: links while keeping safe https links', () => {
    const dirty = [
      '# Tiêu đề',
      '<script>alert(1)</script>',
      '<img src="x" onerror="alert(2)">',
      '[xấu](javascript:alert(3))',
      '[data](data:text/html,<h1>hi</h1>)',
      '[tốt](https://example.com)',
    ].join('\n\n');
    const html = renderSafeMarkdown(dirty);
    expect(html).not.toContain('<script');
    expect(html).not.toContain('onerror');
    expect(html).not.toContain('javascript:');
    expect(html).not.toContain('data:text/html');
    expect(html).toContain('href="https://example.com"');
    expect(html).toContain('rel="noopener noreferrer"');
  });
});
