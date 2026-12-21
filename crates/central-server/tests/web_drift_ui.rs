//! Verification of the `/app` Execution Validity & External Drift UX:
//! - static HTML/CSS/CSP checks on bundled assets
//! - Node runtime checks of pure helpers exported safely from `workspace.js`
//!   (PUT forwarding, 5-tier `actionFor` priority, session mute keys, dual
//!   badges, auto-restart banner, all 3 modal branches, exact Vietnamese copy,
//!   and strict `innerHTML`-free rendering against malicious drift paths).

use std::path::PathBuf;
use std::process::Command;

fn web_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web")
}

#[test]
fn html_css_and_csp_structure_include_drift_controls() {
    let html = std::fs::read_to_string(web_dir().join("index.html")).expect("read index.html");
    let css = std::fs::read_to_string(web_dir().join("workspace.css")).expect("read workspace.css");
    let js = std::fs::read_to_string(web_dir().join("workspace.js")).expect("read workspace.js");

    let worker_header_start = html
        .find("id=\"worker-count\"")
        .expect("worker-count present");
    let drift_btn = r#"<button type="button" class="btn" id="drift-settings">Drift</button>"#;
    let drift_btn_pos = html
        .find(drift_btn)
        .expect("Drift settings button beside #worker-count");
    let header_end = html[worker_header_start..]
        .find("</header>")
        .map(|offset| worker_header_start + offset)
        .expect("worker header closes");
    assert!(
        drift_btn_pos > worker_header_start && drift_btn_pos < header_end,
        "Drift button must be beside #worker-count inside the Worker header"
    );

    for selector in [".badge-uncertain", ".badge-stale", ".drift-banner"] {
        assert!(css.contains(selector), "missing CSS selector {selector}");
    }

    for endpoint_fragment in [
        "/drift/check",
        "/drift-policy",
        "/restart",
        "/reverify",
        "/repair",
        "/discard",
    ] {
        assert!(
            js.contains(endpoint_fragment),
            "workspace.js must wire {endpoint_fragment}"
        );
    }

    // Only the pre-existing DOMPurify leader markdown renderer may assign innerHTML.
    let inner_html_count = js.matches(".innerHTML").count();
    assert_eq!(
        inner_html_count, 1,
        "drift UI must never assign innerHTML (found {inner_html_count} occurrences)"
    );
}

#[test]
fn workspace_js_drift_helpers_priority_mute_modals_and_xss_safety() {
    let js_path = web_dir().join("workspace.js");
    let syntax = Command::new("node")
        .arg("--check")
        .arg(&js_path)
        .output()
        .expect("run node --check on workspace.js");
    assert!(
        syntax.status.success(),
        "node --check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&syntax.stdout),
        String::from_utf8_lossy(&syntax.stderr)
    );

    let script = r#"
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const jsPath = process.env.WORKSPACE_JS_PATH;

// Strict fake DOM that forbids innerHTML reads or writes anywhere in drift UI.
class FakeElement {
    constructor(tag) {
        this.tagName = String(tag).toUpperCase();
        this.textContent = '';
        this.className = '';
        this.children = [];
        this.attributes = new Map();
        this.listeners = new Map();
        this.title = '';
        this.type = '';
        this.value = '';
        this.checked = false;
        this.disabled = false;
        this.min = '';
        this.max = '';
        this.step = '';
        this.dataset = {};
    }
    get innerHTML() {
        throw new Error('innerHTML read is forbidden in drift UI');
    }
    set innerHTML(_v) {
        throw new Error('innerHTML write is forbidden in drift UI');
    }
    append(...nodes) {
        for (const n of nodes) {
            if (n !== null && n !== undefined) this.children.push(n);
        }
    }
    replaceChildren(...nodes) {
        this.children = [];
        this.append(...nodes);
    }
    setAttribute(name, value) {
        this.attributes.set(name, String(value));
    }
    getAttribute(name) {
        return this.attributes.get(name) ?? null;
    }
    addEventListener(event, handler) {
        const list = this.listeners.get(event) || [];
        list.push(handler);
        this.listeners.set(event, list);
    }
    querySelectorAll(pred) {
        const out = [];
        const walk = el => {
            if (!el || typeof el !== 'object') return;
            if (pred(el)) out.push(el);
            for (const c of el.children || []) walk(c);
        };
        walk(this);
        return out;
    }
}

function collectText(nodes) {
    const parts = [];
    const walk = item => {
        if (!item) return;
        if (typeof item === 'string') {
            parts.push(item);
            return;
        }
        if (item.textContent) parts.push(item.textContent);
        for (const child of item.children || []) walk(child);
    };
    for (const n of Array.isArray(nodes) ? nodes : [nodes]) walk(n);
    return parts.join('\n');
}

function collectTags(nodes) {
    const tags = new Set();
    const walk = item => {
        if (!item || typeof item !== 'object') return;
        if (item.tagName) tags.add(item.tagName);
        for (const child of item.children || []) walk(child);
    };
    for (const n of Array.isArray(nodes) ? nodes : [nodes]) walk(n);
    return tags;
}

function collectButtons(nodes) {
    const btns = [];
    const walk = item => {
        if (!item || typeof item !== 'object') return;
        if (item.tagName === 'BUTTON') btns.push(item.textContent);
        for (const child of item.children || []) walk(child);
    };
    for (const n of Array.isArray(nodes) ? nodes : [nodes]) walk(n);
    return btns;
}

let storageWrites = 0;
globalThis.localStorage = {
    getItem: () => null,
    setItem: () => { storageWrites += 1; },
};
globalThis.document = {
    createElement: tag => new FakeElement(tag),
    getElementById: () => null,
    querySelectorAll: () => [],
    addEventListener: () => {},
    hidden: false,
    activeElement: null,
};

const require = createRequire(import.meta.url);
const ws = require(jsPath);

for (const fn of [
    'api',
    'request',
    'mutedDriftKeys',
    'driftDetectedWorld',
    'driftMuteKey',
    'isDriftMuted',
    'muteDriftAttempt',
    'shortDriftPath',
    'driftActionFor',
    'actionFor',
    'renderWorkerValidityBadge',
    'buildAutoRestartBanner',
    'buildDriftModalSpec',
    'renderDriftModalContents',
    'buildDriftPolicySection',
]) {
    assert.ok(fn in ws, `missing export ${fn}`);
}

// 1. api() and request() must forward PUT (and keep GET/POST defaults).
const calls = [];
globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    return {
        ok: true,
        status: 200,
        json: async () => ({ ok: true }),
    };
};
await ws.api('runs/r1/drift-policy', { auto_cancel_on_stale: false, max_auto_restarts_per_task: 3 }, 'PUT');
assert.equal(calls[0].url, '/v1/runs/r1/drift-policy');
assert.equal(calls[0].init.method, 'PUT');
assert.equal(calls[0].init.headers['Content-Type'], 'application/json');
assert.deepEqual(JSON.parse(calls[0].init.body), { auto_cancel_on_stale: false, max_auto_restarts_per_task: 3 });

await ws.request('/v1/runs/r1/drift/check', {}, 'POST');
assert.equal(calls[1].init.method, 'POST');
await ws.api('runs/r1');
assert.equal(calls[2].init.method, 'GET');
assert.equal(calls[2].init.body, undefined);

// 2. 5-tier actionFor priority:
// (1) pending inbox > (2) pending_plan > (3) Paused/AwaitingResume or drift_blocked
// > (4) live Stale unmuted for (attempt_id, detected_at_world)
// > (5) StaleCandidate(ExternalDrift) with reuse == "NeedsAssessment"
function baseState(overrides = {}) {
    return {
        run_id: 'run-1',
        control: 'Running',
        active_plan: 'plan-1',
        pending_plan: null,
        world_state: { revision: 2, source_kind: 'working_tree_dirty', head_ref: 'abc', dirty_fingerprint: 'fp' },
        drift_policy: { auto_cancel_on_stale: false, max_auto_restarts_per_task: 2, global_config_patterns: [] },
        leader_discussion: [],
        inbox: [],
        tasks: [{ task_id: 'task-1', objective: 'Fix auth', status: 'Running', auto_restarts_used: 0, drift_blocked: false }],
        attempts: [{
            attempt_id: 'att-1',
            task_id: 'task-1',
            status: 'Running',
            created_at: 100,
            validity: 'valid',
            drift_reason: null,
            drift_source: null,
            drifted_paths: [],
            base_world_revision: 1,
        }],
        stale_candidates: [],
        ...overrides,
    };
}

function checkAction(state, mutedKeys = new Set()) {
    return ws.actionFor(
        { run: { state } },
        { connected: true, hasSelected: true, mutedKeys, roles: { worker: {}, leader: {} } },
    )[0];
}

const fullState = baseState({
    inbox: [{ key: 'k1', status: 'Pending', preview: 'approve?' }],
    pending_plan: 'plan-2',
    control: 'Paused',
    tasks: [{ task_id: 'task-1', objective: 'Fix auth', status: 'Running', auto_restarts_used: 2, drift_blocked: true }],
    attempts: [{
        attempt_id: 'att-1',
        task_id: 'task-1',
        status: 'Running',
        created_at: 100,
        validity: 'stale',
        drift_reason: 'direct_path_overlap',
        drift_source: 'repository_head',
        drifted_paths: ['src/auth.rs'],
        base_world_revision: 1,
        detected_at_world_revision: 2,
    }],
    stale_candidates: [{
        attempt_id: 'att-old',
        task_id: 'task-1',
        reuse: 'NeedsAssessment',
        reason: 'external_drift',
        probe_status: 'clean',
        has_runnable_checks: true,
        drifted_paths: ['src/auth.rs'],
        conflicting_paths: [],
    }],
});

assert.equal(checkAction(fullState), '1 yêu cầu đang chờ', 'tier 1: pending inbox wins');

const t2 = { ...fullState, inbox: [] };
assert.equal(checkAction(t2), 'Có kế hoạch chờ duyệt', 'tier 2: pending_plan beats Paused/AwaitingResume');

const t3a = { ...t2, pending_plan: null, control: 'AwaitingResume' };
assert.equal(checkAction(t3a), 'Chờ bạn tiếp tục', 'tier 3a: AwaitingResume beats drift_blocked/stale');

const t3bMuted = new Set([ws.driftMuteKey('att-1', 2)]);
const t3b = { ...t3a, control: 'Running' };
assert.ok(
    checkAction(t3b, t3bMuted).includes('tự dừng') || checkAction(t3b, t3bMuted).includes('chặn'),
    'tier 3b: drift_blocked beats live stale (even muted) and stale_candidate',
);
assert.equal(ws.driftActionFor(t3b, t3bMuted).kind, 'drift_blocked');

const t4 = {
    ...t3b,
    tasks: [{ task_id: 'task-1', objective: 'Fix auth', status: 'Running', auto_restarts_used: 0, drift_blocked: false }],
};
assert.equal(ws.driftActionFor(t4, new Set()).kind, 'live_stale', 'tier 4: live stale beats stale_candidate');

// Mute key (attempt_id, detected_at_world) suppresses tier 4 -> reveals tier 5.
const muted = new Set();
const liveAttempt = t4.attempts[0];
ws.muteDriftAttempt(liveAttempt, t4, muted);
assert.equal(storageWrites, 0, 'muting must stay strictly in browser session memory');
assert.equal(ws.isDriftMuted(liveAttempt, t4, muted), true);
assert.equal(ws.driftActionFor(t4, muted).kind, 'stale_candidate', 'muted live stale falls through to tier 5');

// Different attempt at the same world is NOT muted.
assert.equal(ws.isDriftMuted({ ...liveAttempt, attempt_id: 'att-other' }, t4, muted), false);

// New detected_at_world unmutes the same attempt.
const t4NewWorld = {
    ...t4,
    world_state: { ...t4.world_state, revision: 3 },
    attempts: [{ ...liveAttempt, detected_at_world_revision: 3 }],
};
assert.equal(ws.isDriftMuted(t4NewWorld.attempts[0], t4NewWorld, muted), false);
assert.equal(ws.driftActionFor(t4NewWorld, muted).kind, 'live_stale', 'new detected_at_world unmutes');

// Fallback to state.world_state.revision when attempt omits detected_at_world_revision.
const fallbackAttempt = { ...liveAttempt };
delete fallbackAttempt.detected_at_world_revision;
const fallbackState = { ...t4, attempts: [fallbackAttempt], world_state: { revision: 5 } };
const fallbackMuted = new Set();
ws.muteDriftAttempt(fallbackAttempt, fallbackState, fallbackMuted);
assert.equal(ws.isDriftMuted(fallbackAttempt, fallbackState, fallbackMuted), true);
assert.equal(ws.isDriftMuted(fallbackAttempt, { ...fallbackState, world_state: { revision: 6 } }, fallbackMuted), false);

// Leader attempts and non-live attempts never trigger live_stale.
const leaderStale = {
    ...t4,
    stale_candidates: [],
    leader_discussion: [{ attempt_id: 'att-1' }],
};
assert.equal(ws.driftActionFor(leaderStale, new Set()), null);
const completedStale = {
    ...t4,
    stale_candidates: [],
    attempts: [{ ...liveAttempt, status: 'Completed' }],
};
assert.equal(ws.driftActionFor(completedStale, new Set()), null);

// Non-ExternalDrift or already-assessed candidates never trigger tier 5.
const superseded = {
    ...t4,
    attempts: [{ ...liveAttempt, validity: 'valid' }],
    stale_candidates: [{ attempt_id: 'att-old', task_id: 'task-1', reason: 'plan_superseded', reuse: 'NeedsAssessment' }],
};
assert.equal(ws.driftActionFor(superseded, new Set()), null);
const assessed = {
    ...superseded,
    stale_candidates: [{ attempt_id: 'att-old', task_id: 'task-1', reason: 'external_drift', reuse: 'Discard' }],
};
assert.equal(ws.driftActionFor(assessed, new Set()), null);

// 3. Dual badges & auto-restart banner (X/Y).
assert.equal(ws.renderWorkerValidityBadge({ validity: 'valid', drifted_paths: [] }), null);
const uncertainBadge = ws.renderWorkerValidityBadge({ validity: 'uncertain', drifted_paths: ['a/b/c.rs'] });
assert.ok(uncertainBadge.className.includes('badge-uncertain'));
assert.ok(uncertainBadge.textContent.includes('Cần kiểm lại'));

const staleBadge = ws.renderWorkerValidityBadge({ validity: 'stale', drifted_paths: ['a/b/c.rs'] });
assert.ok(staleBadge.className.includes('badge-stale'));
assert.ok(staleBadge.textContent.includes('Lỗi thời'));
assert.ok(staleBadge.textContent.includes('c.rs'));

assert.equal(ws.buildAutoRestartBanner({ auto_restarts_used: 0 }, { max_auto_restarts_per_task: 2 }), null);
const banner = ws.buildAutoRestartBanner({ auto_restarts_used: 1, drift_blocked: false }, { max_auto_restarts_per_task: 3 });
assert.ok(banner.className.includes('drift-banner'));
assert.ok(banner.textContent.includes('(1/3)'));

// 4. Exact Vietnamese copy for all 3 modal branches and both VerifyAgain sub-branches.
const liveSpec = ws.buildDriftModalSpec({ kind: 'live_stale', attempt: liveAttempt, task: t4.tasks[0] });
assert.equal(liveSpec.primary.label, 'Dừng & chạy lại trên nền mới');
assert.equal(liveSpec.secondary.label, 'Để chạy tiếp (sẽ chặn merge)');

const verifyWithChecks = ws.buildDriftModalSpec({
    kind: 'stale_candidate',
    candidate: { probe_status: 'clean', has_runnable_checks: true },
});
assert.equal(verifyWithChecks.primary.label, 'Áp lên nền mới & chạy checks (không gọi lại LLM)');
assert.equal(verifyWithChecks.secondary.label, 'Chạy lại từ đầu');
assert.equal(verifyWithChecks.secondary.mode, 'fresh');

const verifyWithoutChecks = ws.buildDriftModalSpec({
    kind: 'stale_candidate',
    candidate: { probe_status: 'clean', has_runnable_checks: false },
});
assert.equal(verifyWithoutChecks.primary.label, 'Áp lên nền mới & chuyển chờ duyệt (không gọi lại LLM)');
assert.equal(verifyWithoutChecks.secondary.label, 'Chạy lại từ đầu');

const pendingWithChecks = ws.buildDriftModalSpec({
    kind: 'stale_candidate',
    candidate: { probe_status: 'pending', has_runnable_checks: true },
});
assert.equal(pendingWithChecks.primary.label, 'Áp lên nền mới & chạy checks (không gọi lại LLM)');

for (const status of ['conflict', 'unavailable']) {
    const conflictSpec = ws.buildDriftModalSpec({
        kind: 'stale_candidate',
        candidate: { probe_status: status, has_runnable_checks: true },
    });
    assert.equal(conflictSpec.primary.label, 'Sửa xung đột với handover mới');
    assert.equal(conflictSpec.secondary.label, 'Bỏ kết quả này & chạy lại từ đầu');
}

const blockedSpec = ws.buildDriftModalSpec({
    kind: 'drift_blocked',
    task: t3b.tasks[0],
    attempt: t3b.attempts[0],
});
assert.equal(blockedSpec.primary.label, 'Chạy lại trên nền mới (đặt lại bộ đếm)');
assert.equal(blockedSpec.secondary.label, 'Tắt tự dừng cho run này');

// 5. XSS safety + policy section present at bottom of all 3 modal branches.
const evil = '<img src=x onerror=alert(1)>';
const evilBadge = ws.renderWorkerValidityBadge({ validity: 'stale', drifted_paths: [evil] });
assert.ok(evilBadge.textContent.includes(evil), 'malicious path rendered literally as text');
assert.ok(!collectTags(evilBadge).has('IMG'), 'no IMG element created in badge');

const evilState = baseState({
    tasks: [{ task_id: evil, objective: 'Check XSS', status: 'Running', auto_restarts_used: 2, drift_blocked: true }],
    attempts: [{
        attempt_id: evil,
        task_id: evil,
        status: 'Running',
        created_at: 100,
        validity: 'stale',
        drift_reason: evil,
        drift_source: evil,
        drifted_paths: [evil],
        base_world_revision: 1,
        detected_at_world_revision: 2,
    }],
    stale_candidates: [{
        attempt_id: evil,
        task_id: evil,
        reuse: 'NeedsAssessment',
        reason: 'external_drift',
        drift_source: evil,
        probe_status: 'conflict',
        drifted_paths: [evil],
        conflicting_paths: [evil],
        has_runnable_checks: false,
    }],
});

for (const target of [
    { kind: 'live_stale', task: evilState.tasks[0], attempt: evilState.attempts[0], detectedAtWorld: 2 },
    { kind: 'stale_candidate', task: evilState.tasks[0], attempt: evilState.attempts[0], candidate: evilState.stale_candidates[0] },
    { kind: 'drift_blocked', task: evilState.tasks[0], attempt: evilState.attempts[0] },
]) {
    const nodes = ws.renderDriftModalContents({ run: { state: evilState } }, target, { close: () => {}, refresh: async () => {}, perform: fn => fn() });
    const text = collectText(nodes);
    const tags = collectTags(nodes);
    const btns = collectButtons(nodes);
    assert.ok(!tags.has('IMG'), `no IMG element created for ${target.kind}`);
    assert.ok(text.includes(evil), `malicious payload kept as plain text in ${target.kind}`);
    assert.ok(text.includes('Tự dừng & chạy lại khi phát hiện xung đột trực tiếp'), `policy toggle missing in ${target.kind}`);
    assert.ok(text.includes('max_auto_restarts_per_task'), `max_auto_restarts_per_task missing in ${target.kind}`);
    assert.ok(btns.length >= 3, `expected action buttons + save policy button in ${target.kind}`);
}

// 6. Verify action buttons wire all 6 endpoints with expected HTTP methods & bodies.
function findButton(nodes, label) {
    const found = [];
    const walk = item => {
        if (!item || typeof item !== 'object') return;
        if (item.tagName === 'BUTTON' && item.textContent === label) found.push(item);
        for (const child of item.children || []) walk(child);
    };
    for (const n of Array.isArray(nodes) ? nodes : [nodes]) walk(n);
    assert.ok(found.length > 0, `button not found: ${label}`);
    return found[0];
}
async function clickButton(btn) {
    for (const handler of btn.listeners.get('click') || []) {
        await handler();
    }
}
const actionState = baseState({
    tasks: [{ task_id: 'task-1', objective: 'Fix auth', status: 'Running', auto_restarts_used: 2, drift_blocked: true }],
    attempts: [{
        attempt_id: 'att-1',
        task_id: 'task-1',
        status: 'Running',
        created_at: 100,
        validity: 'stale',
        drift_reason: 'direct_path_overlap',
        drift_source: 'repository_head',
        drifted_paths: ['src/auth.rs'],
        base_world_revision: 1,
        detected_at_world_revision: 2,
    }],
    stale_candidates: [{
        attempt_id: 'att-old',
        task_id: 'task-1',
        reuse: 'NeedsAssessment',
        reason: 'external_drift',
        probe_status: 'clean',
        has_runnable_checks: true,
        drifted_paths: ['src/auth.rs'],
        conflicting_paths: [],
    }],
});
let reopened = null;
const ops = {
    close: () => {},
    refresh: async () => {},
    perform: fn => fn(),
    rerender: () => {},
    reopen: next => { reopened = next; },
};
calls.length = 0;

// Live stale: restart handover + mute without network call.
const liveNodes = ws.renderDriftModalContents(
    { run: { state: actionState } },
    { kind: 'live_stale', task: actionState.tasks[0], attempt: actionState.attempts[0], detectedAtWorld: 2 },
    ops,
);
await clickButton(findButton(liveNodes, 'Dừng & chạy lại trên nền mới'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/attempts/att-1/restart');
assert.equal(calls.at(-1).init.method, 'POST');
assert.deepEqual(JSON.parse(calls.at(-1).init.body), { mode: 'handover' });

const beforeMute = calls.length;
await clickButton(findButton(liveNodes, 'Để chạy tiếp (sẽ chặn merge)'));
assert.equal(calls.length, beforeMute, 'mute must not hit network');
assert.equal(ws.isDriftMuted(actionState.attempts[0], actionState, ws.mutedDriftKeys), true);

// Clean stale_candidate: reverify (unreverified reopens updated candidate) + fresh restart.
const cleanNodes = ws.renderDriftModalContents(
    { run: { state: actionState } },
    { kind: 'stale_candidate', task: actionState.tasks[0], attempt: actionState.attempts[0], candidate: actionState.stale_candidates[0] },
    ops,
);
await clickButton(findButton(cleanNodes, 'Áp lên nền mới & chạy checks (không gọi lại LLM)'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/stale/att-old/reverify');
assert.equal(calls.at(-1).init.method, 'POST');
assert.equal(reopened?.candidate?.attempt_id, 'att-old');
await clickButton(findButton(cleanNodes, 'Chạy lại từ đầu'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/attempts/att-old/restart');
assert.deepEqual(JSON.parse(calls.at(-1).init.body), { mode: 'fresh' });

// Conflict stale_candidate: repair + discard.
const conflictCandidate = { ...actionState.stale_candidates[0], probe_status: 'conflict', conflicting_paths: ['src/auth.rs'] };
const conflictNodes = ws.renderDriftModalContents(
    { run: { state: actionState } },
    { kind: 'stale_candidate', task: actionState.tasks[0], attempt: actionState.attempts[0], candidate: conflictCandidate },
    ops,
);
await clickButton(findButton(conflictNodes, 'Sửa xung đột với handover mới'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/stale/att-old/repair');
assert.equal(calls.at(-1).init.method, 'POST');
await clickButton(findButton(conflictNodes, 'Bỏ kết quả này & chạy lại từ đầu'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/stale/att-old/discard');
assert.equal(calls.at(-1).init.method, 'POST');

// Blocked task: restart + disable auto_cancel_on_stale via PUT.
const blockedNodes = ws.renderDriftModalContents(
    { run: { state: actionState } },
    { kind: 'drift_blocked', task: actionState.tasks[0], attempt: actionState.attempts[0] },
    ops,
);
await clickButton(findButton(blockedNodes, 'Chạy lại trên nền mới (đặt lại bộ đếm)'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/attempts/att-1/restart');
assert.equal(calls.at(-1).init.method, 'POST');
assert.deepEqual(JSON.parse(calls.at(-1).init.body), { mode: 'handover' });
await clickButton(findButton(blockedNodes, 'Tắt tự dừng cho run này'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/drift-policy');
assert.equal(calls.at(-1).init.method, 'PUT');
assert.deepEqual(JSON.parse(calls.at(-1).init.body), { auto_cancel_on_stale: false });

// Non-live stale attempts (Cancelled) never open the live_stale modal.
const nonLiveTask = { task_id: 'task-nl', objective: 'Cancelled run', status: 'Pending', auto_restarts_used: 0, drift_blocked: false };
const cancelledAttempt = {
    attempt_id: 'att-cancelled',
    task_id: 'task-nl',
    status: 'Cancelled',
    created_at: 200,
    validity: 'stale',
    drifted_paths: ['src/auth.rs'],
    detected_at_world_revision: 2,
};
const nonLiveState = baseState({ tasks: [nonLiveTask], attempts: [cancelledAttempt], stale_candidates: [] });
assert.equal(ws.driftTargetForAttempt(nonLiveState, cancelledAttempt, nonLiveTask), null);
assert.equal(ws.collectDriftIssues(nonLiveState).length, 0);

// Discarded stale_candidate is excluded from driftTargetForAttempt and collectDriftIssues.
const completedAttempt = { ...cancelledAttempt, attempt_id: 'att-disc', status: 'Completed' };
const discardedCandidate = {
    attempt_id: 'att-disc',
    task_id: 'task-nl',
    reason: 'external_drift',
    reuse: 'Discard',
    probe_status: 'conflict',
    has_runnable_checks: false,
    drifted_paths: ['src/auth.rs'],
    conflicting_paths: ['src/auth.rs'],
};
const discardedState = baseState({
    tasks: [nonLiveTask],
    attempts: [completedAttempt],
    stale_candidates: [discardedCandidate],
});
assert.equal(ws.driftTargetForAttempt(discardedState, completedAttempt, nonLiveTask), null);
assert.equal(ws.collectDriftIssues(discardedState).length, 0);

// Policy section save button sends PUT with auto_cancel_on_stale + max_auto_restarts_per_task.
const policyBox = ws.buildDriftPolicySection({ run: { state: actionState } }, ops);
const checkbox = policyBox.querySelectorAll(el => el.tagName === 'INPUT' && el.type === 'checkbox')[0];
const numInput = policyBox.querySelectorAll(el => el.tagName === 'INPUT' && el.type === 'number')[0];
assert.equal(numInput.min, '0');
assert.equal(numInput.max, '10');
checkbox.checked = true;
numInput.value = '10';
await clickButton(findButton(policyBox, 'Lưu chính sách Drift'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/drift-policy');
assert.equal(calls.at(-1).init.method, 'PUT');
assert.deepEqual(JSON.parse(calls.at(-1).init.body), { auto_cancel_on_stale: true, max_auto_restarts_per_task: 10 });

// Default fallback for max_auto_restarts_per_task matches domain default (2),
// and values above 10 (e.g. 11) are rejected client-side.
const defaultBanner = ws.buildAutoRestartBanner({ auto_restarts_used: 1, drift_blocked: false }, {});
assert.ok(defaultBanner.textContent.includes('(1/2)'), 'expected default max 2 in banner: ' + defaultBanner.textContent);
const defaultPolicyBox = ws.buildDriftPolicySection({ run: { state: baseState({ drift_policy: {} }) } }, ops);
const defaultNumInput = defaultPolicyBox.querySelectorAll(el => el.tagName === 'INPUT' && el.type === 'number')[0];
assert.equal(defaultNumInput.value, '2', 'expected default max 2 in policy input');
defaultNumInput.value = '11';
let rejectedMsg = '';
const rejectOps = {
    ...ops,
    perform: async fn => {
        try {
            await fn();
        } catch (err) {
            rejectedMsg = String(err.message || err);
        }
    },
};
const rejectPolicyBox = ws.buildDriftPolicySection({ run: { state: actionState } }, rejectOps);
const rejectNumInput = rejectPolicyBox.querySelectorAll(el => el.tagName === 'INPUT' && el.type === 'number')[0];
rejectNumInput.value = '11';
await clickButton(findButton(rejectPolicyBox, 'Lưu chính sách Drift'));
assert.ok(rejectedMsg.includes('0 đến 10'), 'expected 0..10 validation error, got: ' + rejectedMsg);

// Important #4: Completed non-valid attempt on AwaitingVerification task with NO
// stale_candidates entry is surfaced everywhere and routes to restart-with-handover.
const postTask = {
    task_id: 'task-post',
    objective: 'Post-completion drifted task',
    status: 'AwaitingVerification',
    auto_restarts_used: 0,
    drift_blocked: false,
};
const postAttempt = {
    attempt_id: 'att-post',
    task_id: 'task-post',
    status: 'Completed',
    created_at: 300,
    validity: 'stale',
    drifted_paths: ['src/post.rs'],
    detected_at_world_revision: 5,
};
const postState = baseState({ tasks: [postTask], attempts: [postAttempt], stale_candidates: [] });
const postAction = ws.driftActionFor(postState, new Set());
assert.ok(postAction, 'post-completion drift must appear in driftActionFor');
assert.equal(postAction.kind, 'live_stale');
assert.equal(postAction.postCompletion, true);
assert.equal(postAction.attempt.attempt_id, 'att-post');
const postTarget = ws.driftTargetForAttempt(postState, postAttempt, postTask);
assert.ok(postTarget, 'post-completion drift must appear in driftTargetForAttempt');
assert.equal(postTarget.postCompletion, true);
const postIssues = ws.collectDriftIssues(postState);
assert.equal(postIssues.length, 1, 'post-completion drift must appear in collectDriftIssues');
assert.equal(postIssues[0].attempt.attempt_id, 'att-post');
const postModalNodes = ws.renderDriftModalContents({ run: { state: postState } }, postTarget, ops);
await clickButton(findButton(postModalNodes, 'Chạy lại trên nền mới với handover'));
assert.equal(calls.at(-1).url, '/v1/runs/run-1/attempts/att-post/restart');
assert.equal(calls.at(-1).init.method, 'POST');
assert.deepEqual(JSON.parse(calls.at(-1).init.body), { mode: 'handover' });

console.log('WEB_DRIFT_UI_OK');
"#;

    let output = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .env("WORKSPACE_JS_PATH", &js_path)
        .output()
        .expect("run node drift UI assertions");
    assert!(
        output.status.success(),
        "node drift UI assertions failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("WEB_DRIFT_UI_OK"),
        "expected WEB_DRIFT_UI_OK marker, got: {stdout}"
    );
}
