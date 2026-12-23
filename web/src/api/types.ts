export interface WorldStateView {
  revision: number;
  source_kind: string;
  head_ref: string;
  dirty_fingerprint: string;
  observed_at: number;
}

export interface DriftPolicyView {
  auto_cancel_on_stale: boolean;
  max_auto_restarts_per_task: number;
  global_config_patterns: string[];
}

export interface VerifySpecView {
  method: string;
  criteria: string[];
}

export interface PlanTaskView {
  id: string;
  kind: string;
  objective: string;
  inputs?: string[];
  scope: string[];
  outOfScope?: string[];
  dependsOn?: string[];
  dataDependsOn?: string[];
  outputs?: string[];
  verify?: VerifySpecView | null;
  profileId?: string | null;
  maxRepairRounds?: number;
  handover?: string;
}

export interface PlanDocumentView {
  version: number;
  goal: string;
  tasks: PlanTaskView[];
}

export interface PlanRevisionView {
  hash: string;
  status: string;
  document: PlanDocumentView;
  proposed_by: string;
  proposed_at: number;
  approved_by?: string | null;
  approved_at?: number | null;
}

export interface SealedCandidateRef {
  attempt_id: string;
  input_hash: string;
  candidate_hash: string;
  criteria_hash: string;
}

export interface TaskView {
  task_id: string;
  plan_hash: string;
  kind: string;
  objective: string;
  status: string;
  depends_on: string[];
  data_depends_on: string[];
  verify: VerifySpecView;
  criteria_hash: string;
  profile_id: string | null;
  max_repair_rounds: number;
  repair_rounds_used: number;
  auto_restarts_used: number;
  drift_blocked: boolean;
  sealed_candidate?: SealedCandidateRef | null;
}

export interface AttemptView {
  attempt_id: string;
  task_id: string;
  plan_hash: string;
  status: string;
  profile_id: string | null;
  created_at: number;
  session: { provider: string; instance_epoch: string; thread_id: string } | null;
  validity: 'valid' | 'uncertain' | 'stale';
  drift_reason: string | null;
  drift_source: string | null;
  drifted_paths: string[];
  base_world_revision: number | null;
  detected_at_world_revision: number | null;
  auto_cancel_requested: boolean;
  recommended_action: string;
  predecessor: string | null;
}

export interface StaleCandidateView {
  attempt_id: string;
  task_id: string;
  bound_plan: string;
  candidate_hash: string;
  reuse: string;
  reason: 'plan_superseded' | 'external_drift';
  drift_source: string | null;
  drifted_paths: string[];
  base_world_revision: number | null;
  detected_at_world_revision: number | null;
  probe_status: 'clean' | 'conflict' | 'unavailable' | 'pending';
  conflicting_paths: string[];
  has_runnable_checks: boolean;
  recommended_action: string;
}

export interface InboxEntryView {
  key: string;
  kind: string;
  status: string;
  preview: string;
  preview_hash: string;
  attempt_id?: string | null;
  is_secret?: boolean;
}

export interface LeaderActivityView {
  id: string;
  title: string;
  kind?: string | null;
  status: string;
}

export interface LeaderPreviewState {
  text: string;
  thinking: string;
  activities: LeaderActivityView[];
}

export interface LeaderTurnView {
  attempt_id: string;
  intent: 'discuss' | 'plan' | 'revise' | string;
  user: string;
  reply: string | null;
  thinking?: string | null;
  activities?: LeaderActivityView[];
  proposal: string | null;
  error: string | null;
  status: string | null;
}

export interface ArtifactView {
  id: string;
  kind: string;
  hash: string;
  path?: string | null;
  task_id?: string | null;
  attempt_id?: string | null;
}

export interface ArtifactContentView {
  id: string;
  hash: string;
  offset: number;
  truncated: boolean;
  content_hex: string;
  content_text: string | null;
  provenance?: {
    source_commit: string;
    candidate_commit: string;
    workspace: string;
  } | null;
}

export interface UsageView {
  observed_tokens?: number;
  estimated_tokens?: number;
  total_tokens?: number;
  unknown?: boolean;
  limits?: {
    max_tokens?: number | null;
    max_cost_minor?: number | null;
    max_attempts?: number | null;
    max_duration_ms?: number | null;
  };
}

export interface RunStateView {
  run_id: string;
  revision: number;
  created: boolean;
  goal: string;
  repository: string;
  control: string;
  holds: string[];
  active_plan: string | null;
  pending_plan: string | null;
  worker_profile: string | null;
  leader_profile: string | null;
  world_state: WorldStateView | null;
  synced_commit?: string | null;
  drift_policy: DriftPolicyView;
  leader_discussion: LeaderTurnView[];
  plans: PlanRevisionView[];
  tasks: TaskView[];
  attempts: AttemptView[];
  inbox: InboxEntryView[];
  artifacts: ArtifactView[];
  usage: UsageView;
  stale_candidates: StaleCandidateView[];
}

export interface RunSnapshot {
  instance_epoch: string;
  revision: number;
  last_seq: number;
  state: RunStateView;
}

export interface RunListPage {
  items: Array<{ run_id: string; goal?: string; repository?: string; control?: string }>;
  next_cursor: string | null;
}

export interface ChatMessageView {
  seq: number;
  author: string;
  body: string;
  at: number;
}

export interface LogEntryView {
  seq?: number;
  attempt_id?: string | null;
  kind?: string;
  outcome?: string;
  detail?: string;
  at?: number;
  payload?: Record<string, unknown>;
}

export interface ProfileRecord {
  profile_id: string;
  name: string;
  provider: string;
  model: string;
  effort: string;
  config?: unknown;
  updated_at?: number;
  capability?: { status: string; detail?: string };
}

export interface ModelCatalogItem {
  provider: string;
  models: string[];
  discovered?: string[];
  reasoning_efforts?: Record<string, { values?: string[]; default?: string | null }>;
}

export interface ProviderSettingItem {
  provider: 'codex' | 'muse' | 'opencode' | 'agy';
  active: boolean;
  configured: boolean;
  valid_json: boolean;
  installed: boolean;
  cli_version: string;
  supported_versions: string[];
  models: string[];
  enable_catalog_models: boolean;
  revision?: string | null;
}

export interface ProviderSettingsSaveResult {
  status: string;
  restart_required: boolean;
}

export interface LeaderWorkspaceAccess {
  readable: boolean;
  reason?: string | null;
}

export interface FsBrowseRoot {
  label: string;
  path: string;
}

export interface FsBrowseEntry {
  name: string;
  path: string;
  is_git: boolean;
}

export interface FsBrowseResponse {
  current: string;
  parent: string | null;
  is_git: boolean;
  roots: FsBrowseRoot[];
  entries: FsBrowseEntry[];
}

export interface EventView {
  seq: number;
  run_id: string;
  kind: string;
  at: number;
  payload: unknown;
}

export interface PlannedCheck {
  program: string;
  args?: string[];
}

export interface IntegrationRunBody {
  attempt: string;
  base: string;
  refName: string;
  expectedParent: string;
  approvedPlan: string;
  checks: {
    baseline?: PlannedCheck[];
    affected?: PlannedCheck[];
    acceptance?: PlannedCheck[];
  };
}

export interface IntegrationRunResult {
  run_id: string;
  candidate: unknown;
  worktree: unknown;
  checks: Array<{
    program: string;
    args: string[];
    exit_code: number;
    timed_out: boolean;
    stdout_hash: string;
    stderr_hash: string;
  }>;
  summary: {
    passed: boolean;
    baseline_ok: boolean;
    affected_ok: boolean;
    acceptance_ok: boolean;
  };
  receipt: {
    previous_head: string;
    new_head: string;
  };
}

export interface DriftCheckResponse {
  observer_available: boolean;
  world_state: WorldStateView | null;
  changes_recorded: number;
  impacted_attempts: string[];
  synced_commit?: string | null;
}

export interface RestartAttemptResponse {
  new_attempt: string;
  awaiting_cancel: boolean;
  synced_commit?: string | null;
}

export interface ReverifyResponse {
  reverified: boolean;
  has_runnable_checks: boolean;
  probe: Record<string, unknown>;
  reason?: string;
  detail?: string;
}
