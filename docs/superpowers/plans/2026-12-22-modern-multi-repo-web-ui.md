# Central Web UI v2 (Command Cockpit) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace Central's legacy vanilla `/app` UI with a modern multi-repo, per-repo-Leader **Command Cockpit** built in React 19 + TypeScript + Vite + Tailwind CSS v4 (Obsidian Precision Dark-first theme with Light mode toggle), bundled into fixed static assets embedded directly inside `central-server`.

**Architecture:** All frontend source lives under `web/` (managed by `pnpm`). Vite builds a deterministic, split-free bundle into `crates/central-server/web/dist/{index.html,assets/app.js,assets/app.css}` with `base: '/app/'`. `crates/central-server/src/http/web.rs` embeds those 3 files via `include_str!` and preserves the exact strict CSP header. No new Rust crates and no new `/v1` or domain endpoints are added — the UI runs 100% over existing `/v1/*` and `/app/*` endpoints.

**Tech Stack:** `pnpm`, React 19, TypeScript (`strict: true`), Vite 6, Tailwind CSS v4 (`@tailwindcss/vite`), `@radix-ui/react-dialog`, `@radix-ui/react-tabs`, `lucide-react`, `marked`, `dompurify`, Vitest, `@testing-library/react`, `@testing-library/jest-dom`, `@testing-library/user-event`, `jsdom`.

## Global Constraints

- Exact CSP header preserved verbatim on `/app`, `/app/assets/app.js`, and `/app/assets/app.css`:
  `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'`
- Zero inline `<script>` or `<style>`, zero `eval`, zero external CDN fonts/icons/scripts.
- Zero `Văn phòng` pixel office routes, tabs, or `office.svg`.
- Zero new Cargo dependencies and zero new `/v1` domain endpoints; `cargo build` / `cargo test` must succeed without invoking Node.
- Bearer token stored ONLY in `sessionStorage` (`central.session.token.v1`) — never in `localStorage` or URL query strings.
- Per-repo preferences & drafts stored in `localStorage` (`central.workspace.preferences.v2`) with automatic migration from `central.workspace.preferences.v1`.
- Secret Inbox answers remain memory-only and are cleared immediately upon submit or closing the Inspector.
- All user-visible UI copy is written in concise, natural Vietnamese.
- All Leader Markdown goes through `marked` + `DOMPurify` with a safe link hook allowing only `http:`, `https:`, and `mailto:` plus `target="_blank" rel="noopener noreferrer"`; zero other raw HTML sinks.
- Never touch, revert, or stage pre-existing uncommitted WIP files in `/home/k0walski/Code/central`.

---

## File Structure

### Created (`web/`)
- `web/package.json`, `web/tsconfig.json`, `web/vite.config.ts`, `web/vitest.config.ts`, `web/index.html` — toolchain, strict TS, fixed `dist/` Vite build with dev proxy, Vitest `jsdom` setup.
- `web/src/test-setup.ts` — Testing Library & `jsdom` matchers/polyfills.
- `web/src/app.css` — Tailwind v4 import + Obsidian Precision `[data-theme="dark"]` / `[data-theme="light"]` tokens + safe scrollbar/typography helpers.
- `web/src/main.tsx` — React root mount.
- `web/src/components/ui.tsx` — reusable `Button`, `Badge`, `Kbd`, `EmptyState`, `StatusDot`, `DialogFrame` primitives (built on Radix Dialog where needed).
- `web/src/api/types.ts` — strict TypeScript interfaces matching `crates/central-server/src/api/read_models.rs`, `http/drift.rs`, `http/chat.rs`, `http/inbox.rs`, `http/plans.rs`, `http/web_providers.rs`.
- `web/src/api/token.ts` — `sessionStorage` bearer token helpers (`central.session.token.v1`).
- `web/src/api/client.ts` — typed `ApiClient` over existing `/v1/*` and `/app/*` routes + `ApiError`.
- `web/src/api/stream.ts` — SSE leader preview stream reader with `AbortController`.
- `web/src/domain/preferences.ts` — `PreferencesV2`, `localStorage` load/save, automatic `v1 → v2` migration, repo path validation & basename helpers.
- `web/src/domain/drift.ts` — `driftMuteKey`, `isDriftMuted`, `collectDriftIssues`, `buildDriftModalSpec`, `autoRestartBanner`, `statusLabel`, `shortSha`, `shortPath`, `isPostCompletionDriftAttempt`.
- `web/src/domain/attention.ts` — 5-tier cross-repo `GlobalAttentionItem` aggregator, `repoStatusSummary`, `defaultTabForRun`.
- `web/src/domain/markdown.ts` — `marked` + `DOMPurify` safe Markdown sanitizer & link hook.
- `web/src/state/store.tsx` — `CentralProvider` & `useCentral()` multi-repo store: dual-cadence polling (1.5s active, 4.5s background paused on `document.hidden`), `(instance_epoch, revision)` overwrite guard, per-action `pendingActions` map, in-memory `mutedDriftKeys` Set, SSE preview subscription, Inspector/Modal/Tab/Palette state.
- `web/src/features/sidebar/Sidebar.tsx` — left `240px` sidebar (brand, connection dot, `⌘K`, Global Attention row, per-repo Leader badge + expandable Run history + `+ Việc mới`, footer controls).
- `web/src/features/shell/ContextBar.tsx` — `48px` top context bar (`repo / Run #n`, clickable Leader badge, Git/World pill, Budget pill, `Tiếp tục` / `Dừng`).
- `web/src/features/attention/GlobalAttentionFeed.tsx` — 5-tier cross-repo triage view with 1-click jump into `(repo, run, tab, inspector)`.
- `web/src/features/command-palette/CommandPalette.tsx` — Radix Dialog `⌘K` / `Ctrl+K` switcher (repos, runs, attention items, theme toggle, settings, drift overview).
- `web/src/features/leader-chat/LeaderChat.tsx` — safe Markdown chat, SSE preview card, inline `pending_plan` approve/revise banner, full intent composer (`discuss` / `direct` / `plan` / `assume` / back to discuss) preserving per-repo `draft`.
- `web/src/features/tasks-workers/TasksWorkersView.tsx` — Task cards + Worker attempts with dual badges (`status` + `validity`), `(X/Y)` auto-restart banner, bottom quick-bar to Leader.
- `web/src/features/plan-view/PlanView.tsx` — full `pending_plan` / `active_plan` viewer + revision diff panel (`GET /v1/runs/{id}/plans/diff`).
- `web/src/features/inspector/Inspector.tsx` — wide right slide-over shell (`380px–440px`, sheet on `< 1100px`) routing `worker`, `drift`, `drift-overview`, `inbox`, `repo-defaults`.
- `web/src/features/inspector/DriftInspector.tsx` — all 3 drift branches (Live Stale/Uncertain, StaleCandidate Clean/Conflict/Unavailable, `drift_blocked`), `HEAD mới`, `Kiểm tra Drift ngay`, inline policy form (`0..=10`).
- `web/src/features/inspector/WorkerInspector.tsx` — attempt metadata, logs, artifacts/result summary, `Yêu cầu Leader xem lại`, inline Drift shortcut.
- `web/src/features/inspector/InboxInspector.tsx` — approval (`preview_hash` + Approve/Decline) and question (plain / memory-only secret cleared on submit/close).
- `web/src/features/inspector/RepoDefaultsInspector.tsx` — per-repo default Leader/Worker profile bindings & workspace read-access indicator.
- `web/src/features/settings/Modals.tsx` — `ConnectModal` (token input / `daemon.token` file upload), `AddRepoModal`, `AgentSettingsModal`, `StopConfirmModal`.
- `web/src/App.tsx` — Command Cockpit root assembling shell, adaptive center views, Inspector, Command Palette, and Modals.

### Created (Bundled Build Output)
- `crates/central-server/web/dist/index.html`
- `crates/central-server/web/dist/assets/app.js`
- `crates/central-server/web/dist/assets/app.css`

### Modified (Rust Server & Tests)
- `crates/central-server/src/http/web.rs` — serve `dist/index.html`, `dist/assets/app.js`, `dist/assets/app.css` via `include_str!` with exact CSP.
- `crates/central-server/src/http/mod.rs` — replace legacy `/app/*` static asset routes with `/app/assets/app.js` and `/app/assets/app.css` (keep all `/app/*` JSON/SSE API routes untouched).
- `crates/central-server/tests/release_security.rs` — verify `/app`, `/app/assets/app.js`, `/app/assets/app.css` + strict CSP + auth guards.
- `crates/central-server/tests/web_drift_ui.rs` — verify bundled `dist/` assets (no `office.svg`, no CDN, all 6 drift endpoints wired, strict CSP).

### Deleted (Legacy UI — Task 8)
- `crates/central-server/web/design.css`
- `crates/central-server/web/workspace.css`
- `crates/central-server/web/workspace.js`
- `crates/central-server/web/office.svg`
- `crates/central-server/web/vendor/marked.min.js`
- `crates/central-server/web/vendor/purify.min.js`

---

### Task 1: Frontend Scaffold, Obsidian Precision Tokens & UI Primitives

**Files:**
- Create: `web/package.json`
- Create: `web/tsconfig.json`
- Create: `web/vite.config.ts`
- Create: `web/vitest.config.ts`
- Create: `web/index.html`
- Create: `web/src/test-setup.ts`
- Create: `web/src/app.css`
- Create: `web/src/components/ui.tsx`
- Create: `web/src/main.tsx`
- Test: `web/src/components/__tests__/ui.test.tsx`

**Interfaces:**
- Produces:
  - `Button`: `React.FC<React.ButtonHTMLAttributes<HTMLButtonElement> & { variant?: 'primary' | 'secondary' | 'danger' | 'ghost'; size?: 'sm' | 'md' }>`
  - `Badge`: `React.FC<{ tone?: 'neutral' | 'indigo' | 'teal' | 'amber' | 'red'; className?: string; title?: string; children: React.ReactNode }>`
  - `StatusDot`: `React.FC<{ tone: 'teal' | 'indigo' | 'amber' | 'red' | 'muted'; className?: string; title?: string }>`
  - `Kbd`: `React.FC<{ children: React.ReactNode }>`
  - `EmptyState`: `React.FC<{ title: string; description?: string; action?: React.ReactNode }>`
  - `DialogFrame`: `React.FC<{ open: boolean; onOpenChange: (open: boolean) => void; title: string; description?: string; widthClass?: string; children: React.ReactNode }>`

- [ ] **Step 1: Create `web/package.json`, `web/tsconfig.json`, `web/vite.config.ts`, `web/vitest.config.ts`, `web/index.html`, and `web/src/test-setup.ts`**

`web/package.json`:
```json
{
  "name": "central-web",
  "private": true,
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "tsc --noEmit && vite build",
    "test": "vitest run",
    "typecheck": "tsc --noEmit"
  },
  "dependencies": {
    "@radix-ui/react-dialog": "^1.1.15",
    "@radix-ui/react-tabs": "^1.1.13",
    "dompurify": "^3.2.6",
    "lucide-react": "^0.511.0",
    "marked": "^15.0.12",
    "react": "^19.1.0",
    "react-dom": "^19.1.0"
  },
  "devDependencies": {
    "@tailwindcss/vite": "^4.1.7",
    "@testing-library/jest-dom": "^6.6.3",
    "@testing-library/react": "^16.3.0",
    "@testing-library/user-event": "^14.6.1",
    "@types/react": "^19.1.5",
    "@types/react-dom": "^19.1.5",
    "@vitejs/plugin-react": "^4.5.0",
    "jsdom": "^26.1.0",
    "tailwindcss": "^4.1.7",
    "typescript": "^5.8.3",
    "vite": "^6.3.5",
    "vitest": "^3.1.4"
  }
}
```

`web/tsconfig.json`:
```json
{
  "compilerOptions": {
    "target": "ES2022",
    "lib": ["ES2022", "DOM", "DOM.Iterable"],
    "module": "ESNext",
    "moduleResolution": "bundler",
    "jsx": "react-jsx",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "isolatedModules": true,
    "noUnusedLocals": true,
    "noUnusedParameters": true,
    "noFallthroughCasesInSwitch": true
  },
  "include": ["src"]
}
```

`web/vite.config.ts`:
```ts
import path from 'node:path';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

const daemon = process.env.CENTRAL_DEV_DAEMON || 'http://127.0.0.1:8765';

export default defineConfig({
  base: '/app/',
  plugins: [react(), tailwindcss()],
  build: {
    outDir: path.resolve(__dirname, '../crates/central-server/web/dist'),
    emptyOutDir: true,
    cssCodeSplit: false,
    rollupOptions: {
      output: {
        entryFileNames: 'assets/app.js',
        chunkFileNames: 'assets/app.js',
        assetFileNames: (info) =>
          info.name && info.name.endsWith('.css') ? 'assets/app.css' : 'assets/[name][extname]',
        inlineDynamicImports: true,
      },
    },
  },
  server: {
    port: 5173,
    proxy: {
      '/v1': daemon,
      '/app/runs': daemon,
      '/app/models': daemon,
      '/app/provider-settings': daemon,
    },
  },
});
```

`web/vitest.config.ts`:
```ts
import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  test: {
    environment: 'jsdom',
    globals: true,
    setupFiles: ['./src/test-setup.ts'],
  },
});
```

`web/index.html`:
```html
<!doctype html>
<html lang="vi" data-theme="dark">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Central</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>
```

`web/src/test-setup.ts`:
```ts
import '@testing-library/jest-dom/vitest';
import { afterEach } from 'vitest';
import { cleanup } from '@testing-library/react';

afterEach(() => {
  cleanup();
});
```

- [ ] **Step 2: Install dependencies with pnpm**

Run: `pnpm --dir web install`
Expected: `Done` with `web/pnpm-lock.yaml` created and zero peer dependency errors.

- [ ] **Step 3: Write the failing UI primitive test**

`web/src/components/__tests__/ui.test.tsx`:
```tsx
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Badge, Button, DialogFrame, EmptyState, Kbd, StatusDot } from '../ui';

describe('UI primitives', () => {
  it('renders Button variants and handles clicks', async () => {
    const onClick = vi.fn();
    render(
      <Button variant="danger" size="sm" onClick={onClick}>
        Dừng &amp; chạy lại
      </Button>,
    );
    const btn = screen.getByRole('button', { name: 'Dừng & chạy lại' });
    await userEvent.click(btn);
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(btn.className).toContain('bg-[var(--red)]');
  });

  it('renders Badge, StatusDot, Kbd, and EmptyState', () => {
    render(
      <>
        <Badge tone="red">Lỗi thời · src/auth.rs</Badge>
        <StatusDot tone="teal" title="Đang chạy" />
        <Kbd>⌘K</Kbd>
        <EmptyState title="Chưa có repo" description="Mở một thư mục Git để bắt đầu." />
      </>,
    );
    expect(screen.getByText('Lỗi thời · src/auth.rs')).toBeInTheDocument();
    expect(screen.getByTitle('Đang chạy')).toBeInTheDocument();
    expect(screen.getByText('⌘K')).toBeInTheDocument();
    expect(screen.getByText('Chưa có repo')).toBeInTheDocument();
  });

  it('opens DialogFrame and closes on Escape', async () => {
    const onOpenChange = vi.fn();
    render(
      <DialogFrame open onOpenChange={onOpenChange} title="Kết nối Central">
        <p>Nhập khoá truy cập</p>
      </DialogFrame>,
    );
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.getByText('Nhập khoá truy cập')).toBeInTheDocument();
    await userEvent.keyboard('{Escape}');
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
```

- [ ] **Step 4: Run test to verify it fails**

Run: `pnpm --dir web test -- src/components/__tests__/ui.test.tsx`
Expected: FAIL with module `../ui` not found.

- [ ] **Step 5: Create `web/src/app.css`, `web/src/components/ui.tsx`, and `web/src/main.tsx`**

`web/src/app.css`:
```css
@import "tailwindcss";

:root,
[data-theme="dark"] {
  --bg: #0d0f12;
  --sidebar: #101318;
  --surface: #14171d;
  --elevated: #1a1e26;
  --line: #242934;
  --line-strong: #323948;
  --ink: #e8ecf3;
  --muted: #8a93a6;
  --indigo: #5e6ad2;
  --indigo-soft: rgba(94, 106, 210, 0.18);
  --indigo-text: #a5b4fc;
  --teal: #2dd4bf;
  --teal-soft: rgba(45, 212, 191, 0.14);
  --teal-text: #5eead4;
  --amber: #f59e0b;
  --amber-soft: rgba(245, 158, 11, 0.16);
  --amber-text: #fcd34d;
  --red: #dc2626;
  --red-soft: rgba(220, 38, 38, 0.18);
  --red-border: #6f2b31;
  --red-text: #fca5a5;
  --backdrop: rgba(4, 6, 10, 0.72);
  color-scheme: dark;
}

[data-theme="light"] {
  --bg: #f8f9fb;
  --sidebar: #f1f3f7;
  --surface: #ffffff;
  --elevated: #f3f5f8;
  --line: #e4e7ec;
  --line-strong: #cfd5df;
  --ink: #111827;
  --muted: #667085;
  --indigo: #4f46e5;
  --indigo-soft: rgba(79, 70, 229, 0.1);
  --indigo-text: #4338ca;
  --teal: #0f766e;
  --teal-soft: rgba(15, 118, 110, 0.1);
  --teal-text: #0f766e;
  --amber: #b45309;
  --amber-soft: rgba(180, 83, 9, 0.1);
  --amber-text: #92400e;
  --red: #dc2626;
  --red-soft: rgba(220, 38, 38, 0.1);
  --red-border: #f3b8b8;
  --red-text: #b91c1c;
  --backdrop: rgba(17, 24, 39, 0.45);
  color-scheme: light;
}

* {
  box-sizing: border-box;
}

html,
body,
#root {
  margin: 0;
  height: 100%;
  background: var(--bg);
  color: var(--ink);
  font-family: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  font-size: 13.5px;
  line-height: 1.5;
  -webkit-font-smoothing: antialiased;
}

.font-mono-code {
  font-family: ui-monospace, "JetBrains Mono", Menlo, Monaco, Consolas, monospace;
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}

button,
input,
textarea,
select {
  font: inherit;
}

button:focus-visible,
input:focus-visible,
textarea:focus-visible,
select:focus-visible {
  outline: 2px solid var(--indigo);
  outline-offset: 2px;
}

.md-body > :first-child {
  margin-top: 0;
}
.md-body > :last-child {
  margin-bottom: 0;
}
.md-body h1,
.md-body h2,
.md-body h3,
.md-body h4 {
  margin: 0.85em 0 0.35em;
  font-weight: 650;
  line-height: 1.3;
}
.md-body h1 { font-size: 1.25em; }
.md-body h2 { font-size: 1.12em; }
.md-body h3 { font-size: 1.04em; }
.md-body p { margin: 0.5em 0; }
.md-body ul,
.md-body ol { margin: 0.5em 0; padding-left: 1.35em; }
.md-body li + li { margin-top: 0.2em; }
.md-body blockquote {
  margin: 0.65em 0;
  padding-left: 12px;
  border-left: 2px solid var(--indigo);
  color: var(--muted);
}
.md-body code {
  font-family: ui-monospace, Menlo, monospace;
  font-size: 0.9em;
  padding: 0.12em 0.38em;
  border-radius: 5px;
  background: var(--elevated);
  border: 1px solid var(--line);
}
.md-body pre {
  margin: 0.65em 0;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--bg);
  border: 1px solid var(--line);
  overflow-x: auto;
}
.md-body pre code {
  padding: 0;
  border: 0;
  background: transparent;
}
.md-body a {
  color: var(--indigo-text);
  text-decoration: underline;
  text-underline-offset: 2px;
}
.md-body table {
  display: block;
  max-width: 100%;
  overflow-x: auto;
  border-collapse: collapse;
  margin: 0.65em 0;
}
.md-body th,
.md-body td {
  border: 1px solid var(--line);
  padding: 5px 9px;
  text-align: left;
}
.md-body th {
  background: var(--elevated);
  font-weight: 600;
}
```

`web/src/components/ui.tsx`:
```tsx
import * as Dialog from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import type React from 'react';

export function cn(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ');
}

export interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: 'primary' | 'secondary' | 'danger' | 'ghost';
  size?: 'sm' | 'md';
}

export function Button({
  variant = 'secondary',
  size = 'md',
  type = 'button',
  className,
  ...rest
}: ButtonProps) {
  const variantClass =
    variant === 'primary'
      ? 'bg-[var(--indigo)] text-white border-transparent hover:brightness-110'
      : variant === 'danger'
        ? 'bg-[var(--red)] text-white border-transparent hover:brightness-110'
        : variant === 'ghost'
          ? 'bg-transparent text-[var(--muted)] border-transparent hover:bg-[var(--elevated)] hover:text-[var(--ink)]'
          : 'bg-[var(--surface)] text-[var(--ink)] border-[var(--line-strong)] hover:bg-[var(--elevated)]';
  const sizeClass =
    size === 'sm' ? 'h-7 px-2.5 text-xs rounded-md gap-1.5' : 'h-9 px-3.5 text-[13px] rounded-lg gap-2';
  return (
    <button
      type={type}
      className={cn(
        'inline-flex items-center justify-center border font-semibold whitespace-nowrap transition cursor-pointer disabled:opacity-50 disabled:cursor-default',
        variantClass,
        sizeClass,
        className,
      )}
      {...rest}
    />
  );
}

export type BadgeTone = 'neutral' | 'indigo' | 'teal' | 'amber' | 'red';

export function Badge({
  tone = 'neutral',
  className,
  title,
  children,
}: {
  tone?: BadgeTone;
  className?: string;
  title?: string;
  children: React.ReactNode;
}) {
  const toneClass =
    tone === 'indigo'
      ? 'bg-[var(--indigo-soft)] text-[var(--indigo-text)]'
      : tone === 'teal'
        ? 'bg-[var(--teal-soft)] text-[var(--teal-text)]'
        : tone === 'amber'
          ? 'bg-[var(--amber-soft)] text-[var(--amber-text)]'
          : tone === 'red'
            ? 'bg-[var(--red-soft)] text-[var(--red-text)]'
            : 'bg-[var(--elevated)] text-[var(--muted)]';
  return (
    <span
      title={title}
      className={cn(
        'inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-semibold leading-tight max-w-full break-words',
        toneClass,
        className,
      )}
    >
      {children}
    </span>
  );
}

export function StatusDot({
  tone,
  className,
  title,
}: {
  tone: 'teal' | 'indigo' | 'amber' | 'red' | 'muted';
  className?: string;
  title?: string;
}) {
  const color =
    tone === 'teal'
      ? 'bg-[var(--teal)]'
      : tone === 'indigo'
        ? 'bg-[var(--indigo)]'
        : tone === 'amber'
          ? 'bg-[var(--amber)]'
          : tone === 'red'
            ? 'bg-[var(--red)]'
            : 'bg-[var(--muted)]';
  return <span title={title} className={cn('inline-block h-2 w-2 shrink-0 rounded-full', color, className)} />;
}

export function Kbd({ children }: { children: React.ReactNode }) {
  return (
    <kbd className="font-mono-code inline-flex items-center rounded border border-[var(--line-strong)] bg-[var(--elevated)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--muted)]">
      {children}
    </kbd>
  );
}

export function EmptyState({
  title,
  description,
  action,
}: {
  title: string;
  description?: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="mx-auto flex max-w-sm flex-col items-center justify-center gap-2 rounded-xl border border-dashed border-[var(--line-strong)] bg-[var(--surface)] p-6 text-center">
      <h3 className="text-sm font-semibold text-[var(--ink)]">{title}</h3>
      {description ? <p className="text-xs text-[var(--muted)]">{description}</p> : null}
      {action ? <div className="mt-2">{action}</div> : null}
    </div>
  );
}

export function DialogFrame({
  open,
  onOpenChange,
  title,
  description,
  widthClass = 'max-w-lg',
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  widthClass?: string;
  children: React.ReactNode;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-[var(--backdrop)] backdrop-blur-[1px]" />
        <Dialog.Content
          className={cn(
            'fixed left-1/2 top-1/2 z-50 w-[calc(100%-24px)] -translate-x-1/2 -translate-y-1/2 rounded-xl border border-[var(--line-strong)] bg-[var(--surface)] p-5 shadow-2xl max-h-[88dvh] overflow-y-auto',
            widthClass,
          )}
        >
          <div className="mb-4 flex items-start justify-between gap-3">
            <div className="min-w-0">
              <Dialog.Title className="text-[15px] font-semibold text-[var(--ink)]">{title}</Dialog.Title>
              {description ? (
                <Dialog.Description className="mt-0.5 text-xs text-[var(--muted)]">
                  {description}
                </Dialog.Description>
              ) : null}
            </div>
            <Dialog.Close asChild>
              <Button variant="ghost" size="sm" aria-label="Đóng">
                <X className="h-4 w-4" />
              </Button>
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
```

`web/src/main.tsx`:
```tsx
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './app.css';

const root = document.getElementById('root');
if (!root) throw new Error('Missing #root element');
createRoot(root).render(
  <StrictMode>
    <div className="p-6 text-sm text-[var(--muted)]">Central đang khởi tạo...</div>
  </StrictMode>,
);
```

- [ ] **Step 6: Run test and typecheck**

Run: `pnpm --dir web typecheck && pnpm --dir web test`
Expected: PASS (3 passed).

- [ ] **Step 7: Commit Task 1**

```bash
git add web/package.json web/pnpm-lock.yaml web/tsconfig.json web/vite.config.ts web/vitest.config.ts web/index.html web/src/test-setup.ts web/src/app.css web/src/components/ui.tsx web/src/components/__tests__/ui.test.tsx web/src/main.tsx
git commit -m "feat(web): scaffold React 19 + Vite + Tailwind v4 Command Cockpit"
```

---

### Task 2: Typed API Client, Session Token & SSE Leader Preview Stream

**Files:**
- Create: `web/src/api/types.ts`
- Create: `web/src/api/token.ts`
- Create: `web/src/api/client.ts`
- Create: `web/src/api/stream.ts`
- Test: `web/src/api/__tests__/client.test.ts`

**Interfaces:**
- Consumes: nothing from Task 1 (pure TS).
- Produces:
  - Token helpers: `TOKEN_STORAGE_KEY = 'central.session.token.v1'`, `loadSessionToken()`, `saveSessionToken(token)`, `clearSessionToken()`.
  - Types: `RunSnapshot`, `RunStateView`, `TaskView`, `AttemptView`, `StaleCandidateView`, `WorldStateView`, `DriftPolicyView`, `InboxEntryView`, `LeaderTurnView`, `PlanRevisionView`, `PlanDocumentView`, `PlanTaskView`, `ChatMessageView`, `LogEntryView`, `ArtifactView`, `ProfileRecord`, `ModelCatalogItem`, `ProviderSettingsPayload`, `LeaderWorkspaceAccess`, `DriftCheckResponse`, `RestartAttemptResponse`, `ReverifyResponse`.
  - `ApiError` class (`status: number`, `code: string`, `message: string`).
  - `createApiClient(getToken: () => string, fetchImpl?: typeof fetch)` returning typed methods over all existing `/v1/*` and `/app/*` endpoints.
  - `streamLeaderPreview(runId, attemptId, token, callbacks, signal)` SSE consumer.

- [ ] **Step 1: Write the failing API client & token tests**

`web/src/api/__tests__/client.test.ts`:
```ts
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
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm --dir web test -- src/api/__tests__/client.test.ts`
Expected: FAIL with modules not found.

- [ ] **Step 3: Create `web/src/api/types.ts`, `token.ts`, `client.ts`, and `stream.ts`**

`web/src/api/token.ts`:
```ts
export const TOKEN_STORAGE_KEY = 'central.session.token.v1';

export function loadSessionToken(): string {
  try {
    return sessionStorage.getItem(TOKEN_STORAGE_KEY)?.trim() ?? '';
  } catch {
    return '';
  }
}

export function saveSessionToken(token: string): void {
  try {
    const trimmed = token.trim();
    if (trimmed) sessionStorage.setItem(TOKEN_STORAGE_KEY, trimmed);
    else sessionStorage.removeItem(TOKEN_STORAGE_KEY);
  } catch {
    // Session storage disabled; caller keeps token in memory.
  }
}

export function clearSessionToken(): void {
  try {
    sessionStorage.removeItem(TOKEN_STORAGE_KEY);
  } catch {
    // Ignore storage errors.
  }
}
```

`web/src/api/types.ts`:
```ts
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
  secret?: boolean;
}

export interface LeaderTurnView {
  attempt_id: string;
  intent: 'discuss' | 'plan' | 'revise' | string;
  user: string;
  reply: string | null;
  proposal: { plan_hash?: string; summary?: string } | null;
  error: string | null;
  status: string | null;
}

export interface ArtifactView {
  id: string;
  kind: string;
  hash: string;
  size_bytes?: number;
  attempt_id?: string | null;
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
  capability?: { status: string; detail?: string };
}

export interface ModelCatalogItem {
  provider: string;
  model: string;
  servable?: boolean;
  efforts?: string[];
}

export interface ProviderSettingItem {
  provider: 'codex' | 'muse' | 'opencode';
  configured: boolean;
  cli_version: string;
  supported_versions: string[];
  models: string[];
  discovered?: string[];
  enable_catalog_models: boolean;
  revision?: string | null;
}

export interface LeaderWorkspaceAccess {
  readable: boolean;
  reason?: string;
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
}
```

`web/src/api/client.ts`:
```ts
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
```

`web/src/api/stream.ts`:
```ts
export async function streamLeaderPreview(
  runId: string,
  attemptId: string,
  token: string,
  onChunk: (text: string) => void,
  signal: AbortSignal,
): Promise<void> {
  const url = `/app/runs/${encodeURIComponent(runId)}/leader-preview/${encodeURIComponent(attemptId)}`;
  const response = await fetch(url, {
    headers: { Authorization: 'Bearer ' + token, Accept: 'text/event-stream' },
    cache: 'no-store',
    signal,
  });
  if (!response.ok || !response.body) return;

  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let accumulated = '';
  try {
    while (!signal.aborted) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const frames = buffer.split('\n\n');
      buffer = frames.pop() ?? '';
      for (const frame of frames) {
        const dataLines = frame
          .split('\n')
          .filter((line) => line.startsWith('data:'))
          .map((line) => line.slice(5).trimStart());
        if (!dataLines.length) continue;
        const raw = dataLines.join('\n');
        try {
          const parsed = JSON.parse(raw) as { text?: string; delta?: string; done?: boolean };
          if (typeof parsed.text === 'string') {
            accumulated = parsed.text;
            onChunk(accumulated);
          } else if (typeof parsed.delta === 'string') {
            accumulated += parsed.delta;
            onChunk(accumulated);
          }
          if (parsed.done) return;
        } catch {
          // Non-JSON keepalive or comment frame.
        }
      }
    }
  } finally {
    await reader.cancel().catch(() => undefined);
  }
}
```

- [ ] **Step 4: Run test and typecheck**

Run: `pnpm --dir web typecheck && pnpm --dir web test -- src/api/__tests__/client.test.ts`
Expected: PASS (3 passed).

- [ ] **Step 5: Commit Task 2**

```bash
git add web/src/api/
git commit -m "feat(web): add typed API client, sessionStorage token, and SSE preview stream"
```

---

### Task 3: Pure Domain Logic (Preferences v1→v2, Drift, 5-Tier Attention, Safe Markdown)

**Files:**
- Create: `web/src/domain/preferences.ts`
- Create: `web/src/domain/drift.ts`
- Create: `web/src/domain/attention.ts`
- Create: `web/src/domain/markdown.ts`
- Test: `web/src/domain/__tests__/domain.test.ts`

**Interfaces:**
- Consumes: `RunSnapshot`, `RunStateView`, `TaskView`, `AttemptView`, `StaleCandidateView`, `DriftPolicyView` from `../api/types`.
- Produces:
  - `preferences.ts`: `PREFS_V1_KEY`, `PREFS_V2_KEY`, `RepoPreference`, `PreferencesV2`, `defaultPreferences()`, `loadPreferences()`, `savePreferences(prefs)`, `repoName(path)`, `isAbsoluteRepoPath(path)`.
  - `drift.ts`: `ACTIVE_ATTEMPT_STATUSES`, `driftDetectedWorld(attempt, state)`, `driftMuteKey(attemptId, detectedAtWorld)`, `isDriftMuted(attempt, state, mutedKeys)`, `isPostCompletionDriftAttempt(state, attempt, task?)`, `shortPath(path)`, `shortSha(sha)`, `statusLabel(status)`, `autoRestartBanner(task, policy)`, `DriftIssue`, `collectDriftIssues(state)`, `DriftModalSpec`, `buildDriftModalSpec(issue, state)`.
  - `attention.ts`: `AttentionItem`, `collectAttentionForRun(snapshot, mutedKeys)`, `collectGlobalAttention(snapshots, mutedKeys)`, `repoTone(snapshot, mutedKeys)`, `defaultTabForRun(snapshot)`.
  - `markdown.ts`: `renderSafeMarkdown(text): string`.

- [ ] **Step 1: Write the failing pure domain unit tests**

`web/src/domain/__tests__/domain.test.ts`:
```ts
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

    const global = collectGlobalAttention([snap, makeSnapshot({ repository: '/home/dev/repo-b', control: 'Paused' }, 'run-2')], muted);
    expect(global.map((i) => i.tier)).toEqual([1, 2, 3, 5]);
    expect(repoTone(snap, muted)).toBe('amber');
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
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm --dir web test -- src/domain/__tests__/domain.test.ts`
Expected: FAIL with modules not found.

- [ ] **Step 3: Create `web/src/domain/{preferences,drift,attention,markdown}.ts`**

`web/src/domain/preferences.ts`:
```ts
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
        repos: parsed.repos && typeof parsed.repos === 'object' ? parsed.repos : {},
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
```

`web/src/domain/drift.ts`:
```ts
import type { AttemptView, DriftPolicyView, RunStateView, StaleCandidateView, TaskView } from '../api/types';

export const ACTIVE_ATTEMPT_STATUSES = new Set([
  'Queued',
  'Dispatching',
  'Running',
  'WaitingForApproval',
  'WaitingForInput',
]);

export function statusLabel(status: string | null | undefined): string {
  const labels: Record<string, string> = {
    Queued: 'Đang xếp hàng',
    Dispatching: 'Đang mở phiên',
    Running: 'Đang chạy',
    WaitingForApproval: 'Chờ duyệt',
    WaitingForInput: 'Chờ trả lời',
    Reconciling: 'Đang đối soát',
    UnknownOutcome: 'Chưa xác nhận',
    Completed: 'Hoàn tất',
    Succeeded: 'Xong',
    Failed: 'Lỗi',
    Cancelled: 'Đã huỷ',
    Paused: 'Tạm dừng',
    AwaitingResume: 'Chờ tiếp tục',
    AwaitingVerification: 'Chờ xác minh',
    Pending: 'Chờ chạy',
    Ready: 'Sẵn sàng',
    Stopped: 'Đã dừng',
  };
  return (status && labels[status]) || status || 'Chưa giao việc';
}

export function shortPath(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.slice(-2).join('/') || path;
}

export function shortSha(sha: string | null | undefined): string {
  return sha ? String(sha).slice(0, 12) : '';
}

export function leaderAttemptIds(state: RunStateView | null | undefined): Set<string> {
  return new Set((state?.leader_discussion ?? []).map((t) => t.attempt_id));
}

export function driftDetectedWorld(attempt: AttemptView | null | undefined, state: RunStateView | null | undefined): number {
  return attempt?.detected_at_world_revision ?? state?.world_state?.revision ?? 0;
}

export function driftMuteKey(attemptId: string, detectedAtWorld: number): string {
  return `${attemptId}:${detectedAtWorld}`;
}

export function isDriftMuted(
  attempt: AttemptView,
  state: RunStateView,
  mutedKeys: ReadonlySet<string>,
): boolean {
  return mutedKeys.has(driftMuteKey(attempt.attempt_id, driftDetectedWorld(attempt, state)));
}

export function isPostCompletionDriftAttempt(
  state: RunStateView,
  attempt: AttemptView,
  task?: TaskView | null,
): boolean {
  if (attempt.status !== 'Completed') return false;
  if (attempt.validity !== 'stale' && attempt.validity !== 'uncertain') return false;
  const resolvedTask = task ?? state.tasks.find((t) => t.task_id === attempt.task_id);
  if (resolvedTask?.status !== 'AwaitingVerification') return false;
  const hasCandidate = state.stale_candidates.some(
    (c) => c.attempt_id === attempt.attempt_id && c.reason === 'external_drift' && c.reuse === 'NeedsAssessment',
  );
  return !hasCandidate;
}

export function autoRestartBanner(
  task: TaskView | null | undefined,
  policy: DriftPolicyView | null | undefined,
): { text: string; blocked: boolean } | null {
  if (!task) return null;
  const used = task.auto_restarts_used ?? 0;
  const max = policy?.max_auto_restarts_per_task ?? 2;
  if (task.drift_blocked) {
    return { text: `Tự dừng & chạy lại đã dừng (${used}/${max}) · Cần bạn xử lý`, blocked: true };
  }
  if (used > 0) {
    return { text: `Tự dừng & chạy lại (${used}/${max})`, blocked: false };
  }
  return null;
}

export type DriftIssueKind = 'drift_blocked' | 'live_stale' | 'stale_candidate';

export interface DriftIssue {
  kind: DriftIssueKind;
  tier: 3 | 4 | 5;
  task: TaskView | null;
  attempt: AttemptView | null;
  candidate?: StaleCandidateView;
  postCompletion?: boolean;
  detectedAtWorld?: number;
  label: string;
}

export function collectDriftIssues(state: RunStateView | null | undefined): DriftIssue[] {
  if (!state) return [];
  const issues: DriftIssue[] = [];
  const leader = leaderAttemptIds(state);
  for (const task of state.tasks) {
    if (task.drift_blocked) {
      const latest = state.attempts
        .filter((a) => a.task_id === task.task_id && !leader.has(a.attempt_id))
        .sort((l, r) => r.created_at - l.created_at)[0] ?? null;
      issues.push({
        kind: 'drift_blocked',
        tier: 3,
        task,
        attempt: latest,
        label: 'Task đã tự dừng do xung đột lặp lại',
      });
    }
  }
  for (const attempt of state.attempts) {
    if (leader.has(attempt.attempt_id)) continue;
    const task = state.tasks.find((t) => t.task_id === attempt.task_id) ?? null;
    if (ACTIVE_ATTEMPT_STATUSES.has(attempt.status) && (attempt.validity === 'stale' || attempt.validity === 'uncertain')) {
      issues.push({
        kind: 'live_stale',
        tier: 4,
        task,
        attempt,
        detectedAtWorld: driftDetectedWorld(attempt, state),
        label: attempt.validity === 'stale' ? 'Lỗi thời' : 'Cần kiểm lại',
      });
    } else if (isPostCompletionDriftAttempt(state, attempt, task)) {
      issues.push({
        kind: 'live_stale',
        tier: 5,
        postCompletion: true,
        task,
        attempt,
        detectedAtWorld: driftDetectedWorld(attempt, state),
        label: attempt.validity === 'stale' ? 'Kết quả hoàn tất lỗi thời' : 'Kết quả hoàn tất cần kiểm lại',
      });
    }
  }
  for (const candidate of state.stale_candidates) {
    if (candidate.reason !== 'external_drift' || candidate.reuse !== 'NeedsAssessment') continue;
    issues.push({
      kind: 'stale_candidate',
      tier: 5,
      task: state.tasks.find((t) => t.task_id === candidate.task_id) ?? null,
      attempt: state.attempts.find((a) => a.attempt_id === candidate.attempt_id) ?? null,
      candidate,
      label: `Kết quả bị drift (${candidate.probe_status})`,
    });
  }
  return issues;
}

export interface DriftChoiceSpec {
  label: string;
  action: 'restart' | 'reverify' | 'repair' | 'discard' | 'mute' | 'disable_auto_cancel';
  mode?: 'handover' | 'fresh';
}

export interface DriftModalSpec {
  title: string;
  headRef: string | null;
  primary: DriftChoiceSpec;
  secondary: DriftChoiceSpec;
}

export function buildDriftModalSpec(issue: DriftIssue, state: RunStateView): DriftModalSpec {
  const driftSource = issue.candidate?.drift_source ?? issue.attempt?.drift_source;
  const headRef = driftSource === 'repository_head' && state.world_state?.head_ref
    ? shortSha(state.world_state.head_ref)
    : null;

  if (issue.kind === 'drift_blocked') {
    return {
      title: 'Task đã bị chặn do tự chạy lại liên tiếp',
      headRef,
      primary: { label: 'Chạy lại trên nền mới (đặt lại bộ đếm)', action: 'restart', mode: 'handover' },
      secondary: { label: 'Tắt tự dừng cho run này', action: 'disable_auto_cancel' },
    };
  }
  if (issue.kind === 'stale_candidate' && issue.candidate) {
    if (issue.candidate.probe_status === 'clean') {
      return {
        title: 'Đánh giá lại kết quả trên nền mới',
        headRef,
        primary: {
          label: issue.candidate.has_runnable_checks
            ? 'Áp lên nền mới & chạy lại kiểm tra'
            : 'Áp lên nền mới & chuyển chờ duyệt (không gọi lại LLM)',
          action: 'reverify',
        },
        secondary: { label: 'Bỏ kết quả này & chạy lại từ đầu', action: 'discard' },
      };
    }
    return {
      title: 'Xung đột khi kiểm tra kết quả trên nền mới',
      headRef,
      primary: { label: 'Sửa xung đột với handover mới', action: 'repair' },
      secondary: { label: 'Bỏ kết quả này & chạy lại từ đầu', action: 'discard' },
    };
  }
  if (issue.postCompletion) {
    return {
      title: 'Kết quả đã hoàn tất bị ảnh hưởng bởi Drift',
      headRef,
      primary: { label: 'Chạy lại trên nền mới', action: 'restart', mode: 'handover' },
      secondary: { label: 'Bỏ qua tạm thời trong phiên này', action: 'mute' },
    };
  }
  return {
    title:
      issue.attempt?.validity === 'uncertain'
        ? 'Lượt đang chạy cần kiểm lại do Drift'
        : 'Lượt đang chạy bị lỗi thời do Drift',
    headRef,
    primary: { label: 'Dừng & chạy lại trên nền mới', action: 'restart', mode: 'handover' },
    secondary: { label: 'Để chạy tiếp (sẽ chặn merge)', action: 'mute' },
  };
}
```

`web/src/domain/attention.ts`:
```ts
import type { RunSnapshot } from '../api/types';
import { ACTIVE_ATTEMPT_STATUSES, collectDriftIssues, isDriftMuted, type DriftIssue } from './drift';
import type { RepoTab } from './preferences';

export type AttentionKind = 'inbox' | 'plan' | 'paused' | 'drift_blocked' | 'live_stale' | 'stale_candidate';

export interface AttentionItem {
  id: string;
  tier: 1 | 2 | 3 | 4 | 5;
  kind: AttentionKind;
  repo: string;
  runId: string;
  title: string;
  detail: string;
  inboxKey?: string;
  driftIssue?: DriftIssue;
}

export function collectAttentionForRun(
  snapshot: RunSnapshot,
  mutedKeys: ReadonlySet<string>,
): AttentionItem[] {
  const { state } = snapshot;
  const items: AttentionItem[] = [];

  for (const entry of state.inbox) {
    if (entry.status === 'Pending') {
      items.push({
        id: `inbox:${state.run_id}:${entry.key}`,
        tier: 1,
        kind: 'inbox',
        repo: state.repository,
        runId: state.run_id,
        title: entry.kind === 'approval' ? 'Yêu cầu phê duyệt' : 'Câu hỏi đang chờ trả lời',
        detail: entry.preview || entry.key,
        inboxKey: entry.key,
      });
    }
  }

  if (state.pending_plan) {
    items.push({
      id: `plan:${state.run_id}:${state.pending_plan}`,
      tier: 2,
      kind: 'plan',
      repo: state.repository,
      runId: state.run_id,
      title: 'Có kế hoạch chờ duyệt',
      detail: state.goal,
    });
  }

  if (state.control === 'Paused' || state.control === 'AwaitingResume') {
    items.push({
      id: `paused:${state.run_id}`,
      tier: 3,
      kind: 'paused',
      repo: state.repository,
      runId: state.run_id,
      title: 'Chờ bạn tiếp tục',
      detail: state.goal,
    });
  }

  for (const issue of collectDriftIssues(state)) {
    if (issue.kind === 'live_stale' && !issue.postCompletion && issue.attempt && isDriftMuted(issue.attempt, state, mutedKeys)) {
      continue;
    }
    items.push({
      id: `drift:${state.run_id}:${issue.kind}:${issue.candidate?.attempt_id ?? issue.attempt?.attempt_id ?? issue.task?.task_id ?? ''}`,
      tier: issue.tier,
      kind: issue.kind,
      repo: state.repository,
      runId: state.run_id,
      title:
        issue.kind === 'drift_blocked'
          ? 'Task đã tự dừng do xung đột lặp lại'
          : issue.kind === 'stale_candidate'
            ? issue.label
            : issue.attempt?.validity === 'uncertain'
              ? 'Lượt đang chạy cần kiểm lại do drift'
              : 'Lượt đang chạy bị lỗi thời do drift',
      detail: issue.task?.objective || state.goal,
      driftIssue: issue,
    });
  }

  return items.sort((a, b) => a.tier - b.tier);
}

export function collectGlobalAttention(
  snapshots: RunSnapshot[],
  mutedKeys: ReadonlySet<string>,
): AttentionItem[] {
  return snapshots
    .flatMap((snap) => collectAttentionForRun(snap, mutedKeys))
    .sort((a, b) => a.tier - b.tier);
}

export function repoTone(
  snapshot: RunSnapshot | null | undefined,
  mutedKeys: ReadonlySet<string>,
): 'red' | 'amber' | 'teal' | 'muted' {
  if (!snapshot) return 'muted';
  const items = collectAttentionForRun(snapshot, mutedKeys);
  if (items.some((i) => i.kind === 'drift_blocked' || i.kind === 'live_stale' || i.kind === 'stale_candidate')) {
    return 'red';
  }
  if (items.length > 0) return 'amber';
  if (snapshot.state.attempts.some((a) => ACTIVE_ATTEMPT_STATUSES.has(a.status))) return 'teal';
  return 'muted';
}

export function defaultTabForRun(snapshot: RunSnapshot | null | undefined): RepoTab {
  return snapshot?.state.active_plan ? 'workers' : 'leader';
}
```

`web/src/domain/markdown.ts`:
```ts
import DOMPurify from 'dompurify';
import { Marked } from 'marked';

let hookInstalled = false;

function ensureSafeLinkHook(): void {
  if (hookInstalled) return;
  hookInstalled = true;
  DOMPurify.addHook('afterSanitizeAttributes', (node) => {
    if (node.tagName === 'A') {
      const href = node.getAttribute('href') || '';
      const allowed = /^(?:https?:|mailto:)/i.test(href.trim());
      if (!allowed) {
        node.removeAttribute('href');
      } else {
        node.setAttribute('target', '_blank');
        node.setAttribute('rel', 'noopener noreferrer');
      }
    }
  });
}

const parser = new Marked({ breaks: true, gfm: true });

export function renderSafeMarkdown(text: string): string {
  ensureSafeLinkHook();
  const raw = parser.parse(text, { async: false });
  return DOMPurify.sanitize(String(raw), {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ['script', 'style', 'iframe', 'object', 'embed', 'form'],
    FORBID_ATTR: ['onerror', 'onload', 'onclick', 'onmouseover', 'style'],
  });
}
```

- [ ] **Step 4: Run tests and typecheck**

Run: `pnpm --dir web typecheck && pnpm --dir web test -- src/domain/__tests__/domain.test.ts`
Expected: PASS (5 passed).

- [ ] **Step 5: Commit Task 3**

```bash
git add web/src/domain/
git commit -m "feat(web): add pure domain modules for prefs v1->v2, drift, attention, and safe markdown"
```

---

### Task 4: Multi-Repo Store, Dual-Cadence Sync, SSE & Per-Action Pending State

**Files:**
- Create: `web/src/state/store.tsx`
- Test: `web/src/state/__tests__/store.test.tsx`

**Interfaces:**
- Consumes: `createApiClient`, `ApiClient`, `loadSessionToken`, `saveSessionToken`, `clearSessionToken`, `streamLeaderPreview`, `loadPreferences`, `savePreferences`, `defaultTabForRun`, `driftMuteKey`, `driftDetectedWorld`.
- Produces:
  - `InspectorTarget`: `{ kind: 'none' } | { kind: 'worker'; attemptId: string } | { kind: 'drift'; issue?: DriftIssue } | { kind: 'drift-overview' } | { kind: 'inbox'; key: string } | { kind: 'repo-defaults' }`
  - `ModalTarget`: `'none' | 'connect' | 'add-repo' | 'agent-settings' | 'stop-confirm' | 'palette'`
  - `shouldAcceptSnapshot(current, incoming): boolean` (exported for direct unit testing)
  - `CentralProvider`, `useCentral()` exposing state (`token`, `connected`, `theme`, `repos`, `selectedRepo`, `centerView`, `activeTab`, `inspector`, `modal`, `profiles`, `models`, `leaderAccess`, `logs`, `artifacts`, `chat`, `previewReply`, `mutedDriftKeys`, `pendingActions`, `errors`, `client`), and actions (`connect`, `disconnect`, `toggleTheme`, `addRepo`, `selectRepo`, `selectRun`, `startNewDraft`, `setActiveTab`, `openAttention`, `openInspector`, `closeInspector`, `setModal`, `setRepoDraft`, `setRepoMode`, `setRepoDefaults`, `muteAttempt`, `runAction`, `refreshActive`, `refreshAllRuns`).

- [ ] **Step 1: Write the failing store guard & concurrency test**

`web/src/state/__tests__/store.test.tsx`:
```tsx
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import type { RunSnapshot } from '../../api/types';
import { CentralProvider, shouldAcceptSnapshot, useCentral } from '../store';

function snap(epoch: string, revision: number): RunSnapshot {
  return {
    instance_epoch: epoch,
    revision,
    last_seq: revision,
    state: {
      run_id: 'r1',
      revision,
      created: true,
      goal: 'g',
      repository: '/repo',
      control: 'Running',
      holds: [],
      active_plan: null,
      pending_plan: null,
      worker_profile: null,
      leader_profile: null,
      world_state: null,
      drift_policy: { auto_cancel_on_stale: false, max_auto_restarts_per_task: 2, global_config_patterns: [] },
      leader_discussion: [],
      plans: [],
      tasks: [],
      attempts: [],
      inbox: [],
      artifacts: [],
      usage: {},
      stale_candidates: [],
    },
  };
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
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm --dir web test -- src/state/__tests__/store.test.tsx`
Expected: FAIL with module `../store` not found.

- [ ] **Step 3: Create `web/src/state/store.tsx`**

```tsx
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
```

- [ ] **Step 4: Run tests and typecheck**

Run: `pnpm --dir web typecheck && pnpm --dir web test`
Expected: PASS (all tests green).

- [ ] **Step 5: Commit Task 4**

```bash
git add web/src/state/
git commit -m "feat(web): add multi-repo store with dual polling, epoch guard, and per-action pending state"
```

---

### Task 5: Sidebar, Context Bar, Global Attention Feed & Command Palette (`⌘K`)

**Files:**
- Create: `web/src/features/sidebar/Sidebar.tsx`
- Create: `web/src/features/shell/ContextBar.tsx`
- Create: `web/src/features/attention/GlobalAttentionFeed.tsx`
- Create: `web/src/features/command-palette/CommandPalette.tsx`
- Test: `web/src/features/__tests__/navigation.test.tsx`

**Interfaces:**
- Consumes: `useCentral()`, `collectAttentionForRun`, `collectGlobalAttention`, `repoTone`, `repoName`, `shortSha`, `statusLabel`, `Button`, `Badge`, `StatusDot`, `Kbd`, `EmptyState`, `DialogFrame`.
- Produces:
  - `Sidebar`: `React.FC<{}>`
  - `ContextBar`: `React.FC<{}>`
  - `GlobalAttentionFeed`: `React.FC<{}>`
  - `CommandPalette`: `React.FC<{}>`

- [ ] **Step 1: Write the failing navigation test**

`web/src/features/__tests__/navigation.test.tsx`:
```tsx
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { CentralProvider } from '../../state/store';
import { CommandPalette } from '../command-palette/CommandPalette';
import { GlobalAttentionFeed } from '../attention/GlobalAttentionFeed';
import { ContextBar } from '../shell/ContextBar';
import { Sidebar } from '../sidebar/Sidebar';

describe('Navigation shell', () => {
  it('renders brand, Global Attention entry, ⌘K trigger, and footer controls in Sidebar', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <ContextBar />
        <GlobalAttentionFeed />
        <CommandPalette />
      </CentralProvider>,
    );
    expect(screen.getByText('Central')).toBeInTheDocument();
    expect(screen.getByText('Cần bạn')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /⌘K/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Mở repo/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Agent/i })).toBeInTheDocument();
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByPlaceholderText(/Tìm repo, run, lệnh/i)).toBeInTheDocument();
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm --dir web test -- src/features/__tests__/navigation.test.tsx`
Expected: FAIL with modules not found.

- [ ] **Step 3: Create `Sidebar.tsx`, `ContextBar.tsx`, `GlobalAttentionFeed.tsx`, and `CommandPalette.tsx`**

`web/src/features/sidebar/Sidebar.tsx`:
```tsx
import { Bell, FolderPlus, KeyRound, Moon, Plus, Search, Settings, Sun } from 'lucide-react';
import { Badge, Button, Kbd, StatusDot, cn } from '../../components/ui';
import { collectAttentionForRun, collectGlobalAttention, repoTone } from '../../domain/attention';
import { statusLabel } from '../../domain/drift';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

export function Sidebar() {
  const {
    connected,
    theme,
    repos,
    snapshots,
    selectedRepo,
    centerView,
    profiles,
    prefs,
    mutedDriftKeys,
    setCenterView,
    selectRepo,
    selectRun,
    startNewDraft,
    setModal,
    toggleTheme,
  } = useCentral();

  const allSnapshots = Object.values(snapshots);
  const globalItems = collectGlobalAttention(allSnapshots, mutedDriftKeys);
  const repoList = Object.values(repos);

  return (
    <aside className="flex h-full w-60 shrink-0 flex-col border-r border-[var(--line)] bg-[var(--sidebar)] p-2.5">
      <div className="mb-2.5 flex items-center justify-between border-b border-[var(--line)] px-1 pb-2.5">
        <div className="flex items-center gap-2">
          <span className="inline-block h-2.5 w-2.5 rotate-45 rounded-[2px] bg-[var(--indigo)]" />
          <span className="text-[13.5px] font-bold tracking-tight">Central</span>
          <StatusDot tone={connected ? 'teal' : 'muted'} title={connected ? 'Đã kết nối' : 'Chưa kết nối'} />
        </div>
        <button
          type="button"
          onClick={() => setModal('palette')}
          className="flex items-center gap-1 rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-1.5 py-0.5 text-[10px] text-[var(--muted)] hover:text-[var(--ink)] cursor-pointer"
          aria-label="Mở bảng lệnh ⌘K"
        >
          <Search className="h-3 w-3" />
          <Kbd>⌘K</Kbd>
        </button>
      </div>

      <button
        type="button"
        onClick={() => setCenterView('attention')}
        className={cn(
          'mb-3 flex w-full items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-xs font-semibold transition cursor-pointer',
          centerView === 'attention'
            ? 'border-[var(--indigo)] bg-[var(--indigo-soft)] text-[var(--ink)]'
            : globalItems.length > 0
              ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
              : 'border-[var(--line)] bg-[var(--surface)] text-[var(--muted)] hover:text-[var(--ink)]',
        )}
      >
        <Bell className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1">Cần bạn</span>
        {globalItems.length > 0 ? <Badge tone="red">{globalItems.length}</Badge> : null}
      </button>

      <div className="mb-1 flex items-center justify-between px-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
        <span>Repos ({repoList.length})</span>
        <button
          type="button"
          onClick={() => setModal('add-repo')}
          className="rounded p-0.5 hover:bg-[var(--elevated)] hover:text-[var(--ink)] cursor-pointer"
          aria-label="Thêm repo"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto pr-0.5">
        {repoList.map((repo) => {
          const isSelected = centerView === 'repo' && selectedRepo === repo.repository;
          const activeSnap = repo.activeRunId ? snapshots[repo.activeRunId] : undefined;
          const tone = repoTone(activeSnap, mutedDriftKeys);
          const count = activeSnap ? collectAttentionForRun(activeSnap, mutedDriftKeys).length : 0;
          const leaderProfileId =
            activeSnap?.state.leader_profile ?? prefs.repos[repo.repository]?.defaultLeaderProfileId ?? null;
          const leaderProfile = profiles.find((p) => p.profile_id === leaderProfileId);
          const accessMark = repo.leaderAccess
            ? repo.leaderAccess.readable
              ? 'đọc mã ✓'
              : 'không đọc mã'
            : '';

          return (
            <div key={repo.repository} className="flex flex-col gap-1">
              <button
                type="button"
                title={repo.repository}
                onClick={() => selectRepo(repo.repository)}
                className={cn(
                  'flex w-full items-start gap-2 rounded-lg border px-2 py-2 text-left transition cursor-pointer',
                  isSelected
                    ? 'border-[var(--indigo)] bg-[var(--indigo-soft)] text-[var(--ink)]'
                    : 'border-transparent hover:bg-[var(--elevated)] text-[var(--ink)]',
                )}
              >
                <StatusDot tone={tone} className="mt-1.5" />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-[12.5px] font-semibold">{repoName(repo.repository)}</div>
                  <div className="truncate text-[10.5px] text-[var(--muted)]">
                    {leaderProfile ? `${leaderProfile.name}` : 'Chưa chọn Leader'}
                    {accessMark ? ` · ${accessMark}` : ''}
                  </div>
                </div>
                {count > 0 ? <Badge tone={tone === 'red' ? 'red' : 'amber'}>{count}</Badge> : null}
              </button>

              {isSelected ? (
                <div className="ml-3 flex flex-col gap-0.5 border-l border-[var(--line)] pl-2.5 pb-1">
                  {repo.runIds.map((rid, idx) => {
                    const snap = snapshots[rid];
                    const on = !repo.newDraft && repo.activeRunId === rid;
                    return (
                      <button
                        key={rid}
                        type="button"
                        onClick={() => selectRun(repo.repository, rid)}
                        className={cn(
                          'flex items-center gap-1.5 rounded-md px-2 py-1 text-left text-[11px] cursor-pointer',
                          on
                            ? 'bg-[var(--elevated)] font-semibold text-[var(--ink)]'
                            : 'text-[var(--muted)] hover:bg-[var(--elevated)] hover:text-[var(--ink)]',
                        )}
                      >
                        <StatusDot tone={repoTone(snap, mutedDriftKeys)} />
                        <span className="flex-1 truncate">Run #{idx + 1}</span>
                        <span className="text-[10px] opacity-80">
                          {snap ? statusLabel(snap.state.control === 'Running' ? undefined : snap.state.control) : ''}
                        </span>
                      </button>
                    );
                  })}
                  <button
                    type="button"
                    onClick={() => startNewDraft(repo.repository)}
                    className="flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium text-[var(--indigo-text)] hover:bg-[var(--elevated)] cursor-pointer"
                  >
                    <Plus className="h-3 w-3" /> Việc mới
                  </button>
                </div>
              ) : null}
            </div>
          );
        })}
      </div>

      <div className="mt-2 flex flex-col gap-1.5 border-t border-[var(--line)] pt-2.5">
        <Button size="sm" variant="secondary" className="w-full justify-start" onClick={() => setModal('add-repo')}>
          <FolderPlus className="h-3.5 w-3.5" /> Mở repo
        </Button>
        <div className="flex gap-1">
          <Button size="sm" variant="ghost" className="flex-1" onClick={() => setModal('agent-settings')}>
            <Settings className="h-3.5 w-3.5" /> Agent
          </Button>
          <Button size="sm" variant="ghost" aria-label="Đổi giao diện sáng tối" onClick={toggleTheme}>
            {theme === 'dark' ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
          </Button>
          <Button size="sm" variant="ghost" aria-label="Kết nối" onClick={() => setModal('connect')}>
            <KeyRound className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>
    </aside>
  );
}
```

`web/src/features/shell/ContextBar.tsx`:
```tsx
import { Coins, GitBranch, Play, Square } from 'lucide-react';
import { Badge, Button } from '../../components/ui';
import { collectDriftIssues, shortSha } from '../../domain/drift';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

export function ContextBar() {
  const {
    selectedRepo,
    activeRun,
    repos,
    profiles,
    prefs,
    centerView,
    openInspector,
    setModal,
    client,
    runAction,
    isPending,
    refreshActive,
  } = useCentral();

  if (centerView === 'attention') {
    return (
      <header className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--line)] bg-[var(--surface)] px-4">
        <span className="text-sm font-semibold">Hàng đợi cần bạn xử lý (toàn cục)</span>
      </header>
    );
  }

  const repo = selectedRepo ? repos[selectedRepo] : undefined;
  const runIdx = activeRun && repo ? repo.runIds.indexOf(activeRun.state.run_id) + 1 : 0;
  const leaderId = activeRun?.state.leader_profile ?? prefs.repos[selectedRepo]?.defaultLeaderProfileId ?? null;
  const leader = profiles.find((p) => p.profile_id === leaderId);
  const access = repo?.leaderAccess;
  const driftCount = collectDriftIssues(activeRun?.state).length;
  const world = activeRun?.state.world_state;
  const tokens = activeRun?.state.usage?.total_tokens ?? activeRun?.state.usage?.observed_tokens ?? 0;

  return (
    <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--line)] bg-[var(--surface)] px-4">
      <div className="flex min-w-0 items-center gap-2.5">
        <div className="min-w-0">
          <div className="truncate text-[13px] font-semibold">
            {selectedRepo ? repoName(selectedRepo) : 'Chưa chọn repo'}
            {runIdx > 0 ? <span className="font-normal text-[var(--muted)]"> / Run #{runIdx}</span> : null}
          </div>
        </div>
        {selectedRepo ? (
          <button
            type="button"
            onClick={() => openInspector({ kind: 'repo-defaults' })}
            className="hidden sm:inline-flex items-center gap-1.5 rounded-full border border-[var(--line-strong)] bg-[var(--elevated)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--ink)] hover:border-[var(--indigo)] cursor-pointer"
          >
            <span>Leader: {leader ? leader.name : 'chưa chọn'}</span>
            {access ? (
              <span className={access.readable ? 'text-[var(--teal-text)]' : 'text-[var(--muted)]'}>
                {access.readable ? '✓ đọc mã' : '✗ đọc mã'}
              </span>
            ) : null}
          </button>
        ) : null}
      </div>

      <div className="flex shrink-0 items-center gap-2">
        {activeRun ? (
          <button
            type="button"
            onClick={() => openInspector({ kind: 'drift-overview' })}
            className="cursor-pointer"
            aria-label="Mở tổng quan Drift"
          >
            <Badge tone={driftCount > 0 ? 'red' : 'teal'}>
              <GitBranch className="h-3 w-3" />
              {world?.head_ref ? `HEAD ${shortSha(world.head_ref).slice(0, 7)}` : 'Chưa quan sát'}
              {driftCount > 0 ? ` · ${driftCount} drift` : ' · sạch'}
            </Badge>
          </button>
        ) : null}

        {tokens > 0 ? (
          <Badge tone="indigo" className="hidden md:inline-flex tabular-nums">
            <Coins className="h-3 w-3" /> {tokens.toLocaleString('vi-VN')} tok
          </Badge>
        ) : null}

        {activeRun?.state.control === 'Paused' || activeRun?.state.control === 'AwaitingResume' ? (
          <Button
            size="sm"
            variant="primary"
            disabled={isPending(`control:${activeRun.state.run_id}`)}
            onClick={() =>
              void runAction(`control:${activeRun.state.run_id}`, async () => {
                await client.sendCommand({ Resume: {} }, activeRun);
                await refreshActive();
              })
            }
          >
            <Play className="h-3 w-3" /> Tiếp tục
          </Button>
        ) : null}

        {activeRun && activeRun.state.control === 'Running' ? (
          <Button size="sm" variant="secondary" onClick={() => setModal('stop-confirm')}>
            <Square className="h-3 w-3" /> Dừng
          </Button>
        ) : null}
      </div>
    </header>
  );
}
```

`web/src/features/attention/GlobalAttentionFeed.tsx`:
```tsx
import { ArrowRight } from 'lucide-react';
import { Badge, Button, EmptyState } from '../../components/ui';
import { collectGlobalAttention } from '../../domain/attention';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

export function GlobalAttentionFeed() {
  const { snapshots, mutedDriftKeys, openAttention } = useCentral();
  const items = collectGlobalAttention(Object.values(snapshots), mutedDriftKeys);

  if (!items.length) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          title="Không có việc nào đang chờ bạn"
          description="Mọi repo đang chạy ổn định — cảnh báo Inbox, Plan và Drift mới sẽ tự xuất hiện ở đây."
        />
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col gap-2.5 overflow-y-auto p-5">
      {items.map((item) => {
        const tone =
          item.tier <= 2 ? 'amber' : item.tier === 3 || item.tier === 4 || item.kind === 'stale_candidate' ? 'red' : 'indigo';
        return (
          <div
            key={item.id}
            className="flex items-center justify-between gap-3 rounded-xl border border-[var(--line)] bg-[var(--surface)] p-3.5"
          >
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <Badge tone={tone}>T{item.tier}</Badge>
                <span className="text-[13px] font-semibold text-[var(--ink)]">{item.title}</span>
                <span className="font-mono-code text-[11px] text-[var(--muted)]">{repoName(item.repo)}</span>
              </div>
              <p className="mt-1 truncate text-xs text-[var(--muted)]">{item.detail}</p>
            </div>
            <Button size="sm" variant="secondary" onClick={() => openAttention(item)}>
              Xử lý <ArrowRight className="h-3.5 w-3.5" />
            </Button>
          </div>
        );
      })}
    </div>
  );
}
```

`web/src/features/command-palette/CommandPalette.tsx`:
```tsx
import { useMemo, useState } from 'react';
import { Bell, FolderGit2, GitBranch, Moon, Settings } from 'lucide-react';
import { DialogFrame } from '../../components/ui';
import { collectGlobalAttention } from '../../domain/attention';
import { repoName } from '../../domain/preferences';
import { useCentral } from '../../state/store';

export function CommandPalette() {
  const {
    modal,
    setModal,
    repos,
    snapshots,
    mutedDriftKeys,
    selectRepo,
    openAttention,
    openInspector,
    toggleTheme,
  } = useCentral();
  const [query, setQuery] = useState('');

  const entries = useMemo(() => {
    const list: Array<{ id: string; label: string; group: string; run: () => void; icon: typeof Bell }> = [];
    for (const item of collectGlobalAttention(Object.values(snapshots), mutedDriftKeys)) {
      list.push({
        id: item.id,
        group: 'Cần bạn',
        label: `${repoName(item.repo)} · ${item.title}`,
        icon: Bell,
        run: () => openAttention(item),
      });
    }
    for (const repo of Object.values(repos)) {
      list.push({
        id: `repo:${repo.repository}`,
        group: 'Repos',
        label: `${repoName(repo.repository)} (${repo.repository})`,
        icon: FolderGit2,
        run: () => selectRepo(repo.repository),
      });
    }
    list.push(
      {
        id: 'cmd:drift',
        group: 'Lệnh',
        label: 'Mở Drift & tính hợp lệ lượt chạy',
        icon: GitBranch,
        run: () => openInspector({ kind: 'drift-overview' }),
      },
      {
        id: 'cmd:agent',
        group: 'Lệnh',
        label: 'Cài đặt Agent & Provider',
        icon: Settings,
        run: () => setModal('agent-settings'),
      },
      {
        id: 'cmd:theme',
        group: 'Lệnh',
        label: 'Chuyển giao diện Sáng / Tối',
        icon: Moon,
        run: toggleTheme,
      },
    );
    const q = query.trim().toLowerCase();
    return q ? list.filter((e) => e.label.toLowerCase().includes(q) || e.group.toLowerCase().includes(q)) : list;
  }, [mutedDriftKeys, openAttention, openInspector, query, repos, selectRepo, setModal, snapshots, toggleTheme]);

  return (
    <DialogFrame
      open={modal === 'palette'}
      onOpenChange={(open) => setModal(open ? 'palette' : 'none')}
      title="Chuyển nhanh (⌘K)"
      widthClass="max-w-md"
    >
      <input
        autoFocus
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Tìm repo, run, lệnh..."
        className="mb-3 w-full rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-3 py-2 text-sm text-[var(--ink)]"
      />
      <div className="flex max-h-72 flex-col gap-1 overflow-y-auto">
        {entries.map((entry) => {
          const Icon = entry.icon;
          return (
            <button
              key={entry.id}
              type="button"
              onClick={() => {
                entry.run();
                setQuery('');
                if (entry.id !== 'cmd:agent') setModal('none');
              }}
              className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-xs hover:bg-[var(--elevated)] cursor-pointer"
            >
              <Icon className="h-3.5 w-3.5 text-[var(--muted)]" />
              <span className="flex-1 truncate text-[var(--ink)]">{entry.label}</span>
              <span className="text-[10px] uppercase tracking-wider text-[var(--muted)]">{entry.group}</span>
            </button>
          );
        })}
      </div>
    </DialogFrame>
  );
}
```

- [ ] **Step 4: Run tests and typecheck**

Run: `pnpm --dir web typecheck && pnpm --dir web test -- src/features/__tests__/navigation.test.tsx`
Expected: PASS.

- [ ] **Step 5: Commit Task 5**

```bash
git add web/src/features/sidebar/ web/src/features/shell/ web/src/features/attention/ web/src/features/command-palette/ web/src/features/__tests__/navigation.test.tsx
git commit -m "feat(web): add multi-repo Sidebar, ContextBar, Global Attention feed, and Cmd+K palette"
```

---

### Task 6: Adaptive Center Views (`LeaderChat`, `TasksWorkersView`, `PlanView`)

**Files:**
- Create: `web/src/features/leader-chat/LeaderChat.tsx`
- Create: `web/src/features/tasks-workers/TasksWorkersView.tsx`
- Create: `web/src/features/plan-view/PlanView.tsx`
- Test: `web/src/features/__tests__/views.test.tsx`

**Interfaces:**
- Consumes: `useCentral()`, `renderSafeMarkdown`, `autoRestartBanner`, `leaderAttemptIds`, `shortPath`, `statusLabel`, `Button`, `Badge`, `EmptyState`.
- Produces:
  - `LeaderChat`: `React.FC<{}>`
  - `TasksWorkersView`: `React.FC<{}>`
  - `PlanView`: `React.FC<{}>`

- [ ] **Step 1: Write the failing view tests**

`web/src/features/__tests__/views.test.tsx`:
```tsx
import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { CentralProvider } from '../../state/store';
import { LeaderChat } from '../leader-chat/LeaderChat';
import { PlanView } from '../plan-view/PlanView';
import { TasksWorkersView } from '../tasks-workers/TasksWorkersView';

describe('Center phase views', () => {
  it('renders clean empty states when no repo/run is selected', () => {
    render(
      <CentralProvider>
        <LeaderChat />
        <TasksWorkersView />
        <PlanView />
      </CentralProvider>,
    );
    expect(screen.getByPlaceholderText(/Bạn muốn trao đổi điều gì với Leader/i)).toBeInTheDocument();
    expect(screen.getByText(/Chưa có task nào/i)).toBeInTheDocument();
    expect(screen.getByText(/Chưa có kế hoạch/i)).toBeInTheDocument();
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm --dir web test -- src/features/__tests__/views.test.tsx`
Expected: FAIL with modules not found.

- [ ] **Step 3: Create `LeaderChat.tsx`, `TasksWorkersView.tsx`, and `PlanView.tsx`**

`web/src/features/leader-chat/LeaderChat.tsx`:
```tsx
import { useState } from 'react';
import { FileCheck2, Send, Sparkles } from 'lucide-react';
import { Badge, Button, EmptyState, cn } from '../../components/ui';
import { ACTIVE_ATTEMPT_STATUSES } from '../../domain/drift';
import { renderSafeMarkdown } from '../../domain/markdown';
import { useCentral } from '../../state/store';

export function LeaderChat() {
  const {
    selectedRepo,
    activeRun,
    repos,
    prefs,
    previewReply,
    errors,
    client,
    setRepoDraft,
    setRepoMode,
    setActiveTab,
    runAction,
    isPending,
    refreshActive,
    refreshAllRuns,
    selectRun,
    setModal,
    token,
  } = useCentral();

  const [reviseOpen, setReviseOpen] = useState(false);
  const [reviseNote, setReviseNote] = useState('');

  const repoPref = selectedRepo ? prefs.repos[selectedRepo] : undefined;
  const draft = repoPref?.draft ?? '';
  const mode = repoPref?.mode ?? 'plan';
  const turns = activeRun?.state.leader_discussion ?? [];
  const latestTurn = turns.at(-1);
  const waitingLeader = Boolean(
    activeRun?.state.control === 'Running' && latestTurn?.status && ACTIVE_ATTEMPT_STATUSES.has(latestTurn.status),
  );
  const planning = Boolean(
    latestTurn && (latestTurn.intent === 'plan' || latestTurn.intent === 'revise') && !activeRun?.state.pending_plan,
  );
  const inRun = Boolean(activeRun?.state.active_plan || activeRun?.state.pending_plan || turns.length > 0);
  const actionKey = `chat:${selectedRepo || 'none'}`;

  const submit = async (intent: 'discuss' | 'plan' | 'revise', bodyText: string, assume = false) => {
    if (!token) {
      setModal('connect');
      return;
    }
    if (!selectedRepo) {
      setModal('add-repo');
      return;
    }
    const text = bodyText.trim();
    if (!text) return;
    await runAction(actionKey, async () => {
      let runId = activeRun?.state.run_id ?? '';
      if (!runId || repos[selectedRepo]?.newDraft) {
        const created = await client.sendCommand({
          CreateRun: { goal: text, repository: selectedRepo },
        });
        runId = String(created.run_id ?? '');
        const snap = await client.getRun(runId);
        const leaderId = repoPref?.defaultLeaderProfileId;
        const workerId = repoPref?.defaultWorkerProfileId;
        if (leaderId) await client.sendCommand({ SetRunProfile: { role: 'Leader', profile: leaderId } }, snap);
        if (workerId) await client.sendCommand({ SetRunProfile: { role: 'Worker', profile: workerId } }, snap);
        await refreshAllRuns();
        selectRun(selectedRepo, runId);
      }
      await client.postLeaderChat(runId, { body: text, intent, assume });
      setRepoDraft(selectedRepo, '');
      setReviseOpen(false);
      setReviseNote('');
      await refreshActive();
    });
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
        {!turns.length ? (
          <div className="my-auto">
            <EmptyState
              title="Trao đổi với Leader của repo này"
              description="Thảo luận ý tưởng, yêu cầu lập kế hoạch, hoặc chuyển sang Chạy ngay khi đã rõ mục tiêu."
            />
          </div>
        ) : null}

        {turns.map((turn) => (
          <div key={turn.attempt_id} className="flex flex-col gap-2">
            <div className="max-w-[82%] self-end rounded-xl rounded-tr-sm border border-[var(--indigo)] bg-[var(--indigo-soft)] px-3.5 py-2.5 text-[13px] whitespace-pre-wrap break-words">
              {turn.user}
            </div>
            {turn.reply ? (
              <div className="max-w-[92%] self-start rounded-xl rounded-tl-sm border border-[var(--line)] bg-[var(--surface)] px-4 py-3 text-[13px]">
                <div
                  className="md-body"
                  dangerouslySetInnerHTML={{ __html: renderSafeMarkdown(turn.reply) }}
                />
              </div>
            ) : null}
            {turn.error ? (
              <div className="rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-2 text-xs text-[var(--red-text)]">
                {turn.error}
              </div>
            ) : null}
          </div>
        ))}

        {previewReply ? (
          <div className="max-w-[92%] self-start rounded-xl border border-dashed border-[var(--indigo)] bg-[var(--surface)] px-4 py-3 text-[13px]">
            <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--indigo-text)]">
              Leader đang soạn...
            </div>
            <div className="md-body" dangerouslySetInnerHTML={{ __html: renderSafeMarkdown(previewReply) }} />
          </div>
        ) : null}

        {activeRun?.state.pending_plan ? (
          <div className="rounded-xl border border-[var(--amber)] bg-[var(--amber-soft)] p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--amber-text)]">
                <FileCheck2 className="h-4 w-4" /> Có kế hoạch chờ duyệt
              </div>
              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="secondary" onClick={() => setActiveTab('plan')}>
                  Xem chi tiết
                </Button>
                <Button size="sm" variant="secondary" onClick={() => setReviseOpen((v) => !v)}>
                  Yêu cầu sửa
                </Button>
                <Button
                  size="sm"
                  variant="primary"
                  disabled={isPending(`approve:${activeRun.state.pending_plan}`)}
                  onClick={() =>
                    void runAction(`approve:${activeRun.state.pending_plan}`, async () => {
                      await client.sendCommand({ ApprovePlan: { hash: activeRun.state.pending_plan } }, activeRun);
                      await refreshActive();
                      setActiveTab('workers');
                    })
                  }
                >
                  Duyệt và chạy
                </Button>
              </div>
            </div>
            {reviseOpen ? (
              <div className="mt-2.5 flex gap-2">
                <input
                  value={reviseNote}
                  onChange={(e) => setReviseNote(e.target.value)}
                  placeholder="Góp ý cần sửa trong kế hoạch..."
                  className="flex-1 rounded-lg border border-[var(--line-strong)] bg-[var(--surface)] px-3 py-1.5 text-xs text-[var(--ink)]"
                />
                <Button size="sm" variant="primary" onClick={() => void submit('revise', reviseNote)}>
                  Gửi góp ý
                </Button>
              </div>
            ) : null}
          </div>
        ) : null}
      </div>

      {errors[actionKey] ? (
        <div className="mx-5 mb-2 rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] px-3 py-1.5 text-xs text-[var(--red-text)]">
          {errors[actionKey]}
        </div>
      ) : null}

      <form
        className="mx-5 mb-4 rounded-xl border border-[var(--line-strong)] bg-[var(--surface)] p-2"
        onSubmit={(e) => {
          e.preventDefault();
          void submit(planning ? 'plan' : mode === 'direct' && !inRun ? 'plan' : 'discuss', draft, mode === 'direct' && !inRun);
        }}
      >
        <textarea
          rows={2}
          value={draft}
          onChange={(e) => selectedRepo && setRepoDraft(selectedRepo, e.target.value)}
          placeholder="Bạn muốn trao đổi điều gì với Leader?"
          className="w-full resize-none bg-transparent px-2 py-1.5 text-[13px] text-[var(--ink)] outline-none placeholder:text-[var(--muted)]"
        />
        <div className="mt-1 flex flex-wrap items-center gap-2 border-t border-[var(--line)] pt-2">
          {!inRun && selectedRepo ? (
            <div className="inline-flex rounded-lg border border-[var(--line)] bg-[var(--bg)] p-0.5 text-[11px]">
              {(['plan', 'direct'] as const).map((m) => (
                <button
                  key={m}
                  type="button"
                  onClick={() => setRepoMode(selectedRepo, m)}
                  className={cn(
                    'rounded-md px-2.5 py-1 font-medium cursor-pointer',
                    mode === m ? 'bg-[var(--elevated)] text-[var(--ink)]' : 'text-[var(--muted)]',
                  )}
                >
                  {m === 'plan' ? 'Trao đổi' : 'Chạy ngay'}
                </button>
              ))}
            </div>
          ) : null}
          {planning ? <Badge tone="indigo">Đang lập kế hoạch</Badge> : null}
          <div className="flex-1" />
          {!activeRun?.state.active_plan && turns.length > 0 && !planning ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={waitingLeader || isPending(actionKey)}
              onClick={() => void submit('plan', draft || 'Lập kế hoạch từ cuộc trao đổi')}
            >
              <Sparkles className="h-3.5 w-3.5" /> Lập kế hoạch
            </Button>
          ) : null}
          {planning ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={waitingLeader || isPending(actionKey)}
              onClick={() => void submit('plan', draft || 'Lập ngay với giả định hợp lý', true)}
            >
              Lập ngay với giả định
            </Button>
          ) : null}
          <Button type="submit" size="sm" variant="primary" disabled={waitingLeader || isPending(actionKey)}>
            <Send className="h-3.5 w-3.5" /> {waitingLeader ? 'Đang chờ...' : 'Gửi'}
          </Button>
        </div>
      </form>
    </div>
  );
}
```

`web/src/features/tasks-workers/TasksWorkersView.tsx`:
```tsx
import { MessageSquare } from 'lucide-react';
import { Badge, Button, EmptyState, cn } from '../../components/ui';
import { autoRestartBanner, collectDriftIssues, leaderAttemptIds, shortPath, statusLabel } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function TasksWorkersView() {
  const { activeRun, profiles, inspector, openInspector, setActiveTab } = useCentral();
  const state = activeRun?.state;

  if (!state || !state.tasks.length) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          title="Chưa có task nào"
          description="Khi kế hoạch được duyệt, danh sách task và các lượt worker song song sẽ xuất hiện tại đây."
        />
      </div>
    );
  }

  const leaderIds = leaderAttemptIds(state);
  const driftIssues = collectDriftIssues(state);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
        {state.tasks.map((task) => {
          const attempts = state.attempts
            .filter((a) => a.task_id === task.task_id && !leaderIds.has(a.attempt_id))
            .sort((a, b) => b.created_at - a.created_at);
          const banner = autoRestartBanner(task, state.drift_policy);
          const taskIssue = driftIssues.find((i) => i.task?.task_id === task.task_id);

          return (
            <div
              key={task.task_id}
              className={cn(
                'rounded-xl border bg-[var(--surface)] p-4',
                task.drift_blocked || taskIssue ? 'border-[var(--red-border)]' : 'border-[var(--line)]',
              )}
            >
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="min-w-0 flex-1">
                  <div className="text-[13.5px] font-semibold text-[var(--ink)]">{task.objective}</div>
                  <div className="mt-0.5 text-[11px] text-[var(--muted)]">
                    {task.kind} · repair {task.repair_rounds_used}/{task.max_repair_rounds}
                  </div>
                </div>
                <Badge tone={task.status === 'Succeeded' ? 'teal' : task.drift_blocked ? 'red' : 'indigo'}>
                  {statusLabel(task.status)}
                </Badge>
              </div>

              {banner ? (
                <div
                  className={cn(
                    'mt-2.5 rounded-lg border px-2.5 py-1.5 text-xs font-semibold',
                    banner.blocked
                      ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
                      : 'border-[var(--amber)] bg-[var(--amber-soft)] text-[var(--amber-text)]',
                  )}
                >
                  {banner.text}
                </div>
              ) : null}

              {attempts.length > 0 ? (
                <div className="mt-3 flex flex-col gap-1.5">
                  {attempts.map((attempt, idx) => {
                    const prof = profiles.find((p) => p.profile_id === (attempt.profile_id ?? state.worker_profile));
                    const selected = inspector.kind === 'worker' && inspector.attemptId === attempt.attempt_id;
                    const firstPath = attempt.drifted_paths[0] ? shortPath(attempt.drifted_paths[0]) : '';
                    return (
                      <button
                        key={attempt.attempt_id}
                        type="button"
                        onClick={() => openInspector({ kind: 'worker', attemptId: attempt.attempt_id })}
                        className={cn(
                          'flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 text-left text-xs transition cursor-pointer',
                          selected
                            ? 'border-[var(--indigo)] bg-[var(--indigo-soft)]'
                            : 'border-[var(--line)] bg-[var(--bg)] hover:bg-[var(--elevated)]',
                        )}
                      >
                        <span className="font-semibold text-[var(--ink)]">
                          Lượt {attempts.length - idx}
                          {prof ? ` · ${prof.name}` : ''}
                        </span>
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Badge tone={attempt.status === 'Running' ? 'indigo' : attempt.status === 'Completed' ? 'teal' : 'neutral'}>
                            {statusLabel(attempt.status)}
                          </Badge>
                          {attempt.validity === 'stale' ? (
                            <Badge tone="red">Lỗi thời{firstPath ? ` · ${firstPath}` : ''}</Badge>
                          ) : attempt.validity === 'uncertain' ? (
                            <Badge tone="amber">Cần kiểm lại{firstPath ? ` · ${firstPath}` : ''}</Badge>
                          ) : null}
                        </div>
                      </button>
                    );
                  })}
                </div>
              ) : null}
            </div>
          );
        })}
      </div>

      <div className="flex items-center justify-between border-t border-[var(--line)] bg-[var(--surface)] px-5 py-2.5">
        <span className="text-xs text-[var(--muted)]">Cần trao đổi hướng xử lý với Leader của repo này?</span>
        <Button size="sm" variant="primary" onClick={() => setActiveTab('leader')}>
          <MessageSquare className="h-3.5 w-3.5" /> Mở Leader
        </Button>
      </div>
    </div>
  );
}
```

`web/src/features/plan-view/PlanView.tsx`:
```tsx
import { useState } from 'react';
import { GitCompare } from 'lucide-react';
import { Badge, Button, EmptyState } from '../../components/ui';
import { shortSha } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function PlanView() {
  const { activeRun, client } = useCentral();
  const [diffText, setDiffText] = useState<string>('');
  const state = activeRun?.state;

  const targetHash = state?.pending_plan ?? state?.active_plan;
  const plan = state?.plans.find((p) => p.hash === targetHash) ?? state?.plans.at(-1);

  if (!state || !plan) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <EmptyState
          title="Chưa có kế hoạch"
          description="Thảo luận với Leader và bấm Lập kế hoạch để tạo bản nháp kế hoạch có cấu trúc."
        />
      </div>
    );
  }

  const canDiff = state.plans.length >= 2;
  const prevPlan = state.plans.find((p) => p.hash !== plan.hash);

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-semibold">{plan.document.goal}</h2>
            <Badge tone={plan.hash === state.pending_plan ? 'amber' : 'teal'}>
              {plan.hash === state.pending_plan ? 'Chờ duyệt' : plan.status}
            </Badge>
          </div>
          <div className="font-mono-code mt-1 text-[11px] text-[var(--muted)]">hash: {shortSha(plan.hash)}</div>
        </div>
        {canDiff && prevPlan ? (
          <Button
            size="sm"
            variant="secondary"
            onClick={() => {
              void client.diffPlans(state.run_id, prevPlan.hash, plan.hash).then((res) => {
                setDiffText(JSON.stringify(res, null, 2));
              });
            }}
          >
            <GitCompare className="h-3.5 w-3.5" /> So sánh với bản trước
          </Button>
        ) : null}
      </div>

      {diffText ? (
        <pre className="font-mono-code max-h-60 overflow-auto rounded-xl border border-[var(--line)] bg-[var(--bg)] p-3 text-[11px] text-[var(--ink)]">
          {diffText}
        </pre>
      ) : null}

      {plan.document.tasks.map((t, i) => (
        <div key={t.id} className="rounded-xl border border-[var(--line)] bg-[var(--surface)] p-4">
          <div className="flex items-center justify-between gap-2">
            <div className="text-[13px] font-semibold">
              {i + 1}. {t.objective}
            </div>
            <Badge tone="neutral">{t.kind}</Badge>
          </div>
          {t.scope?.length ? (
            <div className="mt-2 flex flex-wrap gap-1.5">
              {t.scope.map((s) => (
                <code key={s} className="font-mono-code rounded bg-[var(--elevated)] px-1.5 py-0.5 text-[11px]">
                  {s}
                </code>
              ))}
            </div>
          ) : null}
          {t.verify?.criteria?.length ? (
            <p className="mt-2 text-xs text-[var(--muted)]">
              Tiêu chí xác minh: {t.verify.criteria.join(' · ')}
            </p>
          ) : null}
        </div>
      ))}
    </div>
  );
}
```

- [ ] **Step 4: Run tests and typecheck**

Run: `pnpm --dir web typecheck && pnpm --dir web test -- src/features/__tests__/views.test.tsx`
Expected: PASS.

- [ ] **Step 5: Commit Task 6**

```bash
git add web/src/features/leader-chat/ web/src/features/tasks-workers/ web/src/features/plan-view/ web/src/features/__tests__/views.test.tsx
git commit -m "feat(web): add adaptive LeaderChat, TasksWorkersView, and PlanView"
```

---

### Task 7: Wide Right Inspector, Focused Modals & Root `App.tsx`

**Files:**
- Create: `web/src/features/inspector/DriftInspector.tsx`
- Create: `web/src/features/inspector/WorkerInspector.tsx`
- Create: `web/src/features/inspector/InboxInspector.tsx`
- Create: `web/src/features/inspector/RepoDefaultsInspector.tsx`
- Create: `web/src/features/inspector/Inspector.tsx`
- Create: `web/src/features/settings/Modals.tsx`
- Create: `web/src/App.tsx`
- Modify: `web/src/main.tsx`
- Test: `web/src/features/__tests__/inspector.test.tsx`

**Interfaces:**
- Consumes: `useCentral()`, `buildDriftModalSpec`, `collectDriftIssues`, `autoRestartBanner`, `shortSha`, `statusLabel`, `isAbsoluteRepoPath`, `Button`, `Badge`, `DialogFrame`, `Sidebar`, `ContextBar`, `GlobalAttentionFeed`, `CommandPalette`, `LeaderChat`, `TasksWorkersView`, `PlanView`.
- Produces: complete working `<App />` mounted by `web/src/main.tsx`.

- [ ] **Step 1: Write the failing Drift policy validation & Inspector render test**

`web/src/features/__tests__/inspector.test.tsx`:
```tsx
import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { CentralProvider } from '../../state/store';
import { App } from '../../App';

describe('App Command Cockpit shell', () => {
  it('renders Command Cockpit without any pixel office tab', () => {
    render(
      <CentralProvider>
        <App />
      </CentralProvider>,
    );
    expect(screen.getByText('Central')).toBeInTheDocument();
    expect(screen.getByText('Cần bạn')).toBeInTheDocument();
    expect(screen.queryByText(/Văn phòng/i)).not.toBeInTheDocument();
  });
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm --dir web test -- src/features/__tests__/inspector.test.tsx`
Expected: FAIL with module `../../App` not found.

- [ ] **Step 3: Create Inspector modules, Modals, `App.tsx`, and wire `main.tsx`**

`web/src/features/inspector/DriftInspector.tsx`:
```tsx
import { useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { Badge, Button, cn } from '../../components/ui';
import {
  autoRestartBanner,
  buildDriftModalSpec,
  collectDriftIssues,
  driftDetectedWorld,
  shortSha,
  type DriftIssue,
} from '../../domain/drift';
import { useCentral } from '../../state/store';

function PolicyForm() {
  const { activeRun, client, runAction, isPending, errors, refreshActive } = useCentral();
  const state = activeRun?.state;
  const policy = state?.drift_policy;
  const [autoCancel, setAutoCancel] = useState(Boolean(policy?.auto_cancel_on_stale));
  const [maxRestarts, setMaxRestarts] = useState(String(policy?.max_auto_restarts_per_task ?? 2));
  const [savedMsg, setSavedMsg] = useState('');
  const [localErr, setLocalErr] = useState('');
  const key = `policy:${state?.run_id ?? 'none'}`;

  if (!state) return null;

  return (
    <div className="flex flex-col gap-2.5 border-t border-[var(--line)] pt-3">
      <div className="text-[11px] font-bold uppercase tracking-wider text-[var(--muted)]">
        Chính sách Drift cho run này
      </div>
      <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--ink)]">
        <input
          type="checkbox"
          checked={autoCancel}
          onChange={(e) => {
            setAutoCancel(e.target.checked);
            setSavedMsg('');
          }}
        />
        <span>Tự dừng &amp; chạy lại khi phát hiện xung đột trực tiếp</span>
      </label>
      <label className="flex flex-col gap-1 text-xs">
        <span className="text-[var(--muted)]">Số lần tự chạy lại tối đa (0–10)</span>
        <input
          type="number"
          min={0}
          max={10}
          step={1}
          value={maxRestarts}
          onChange={(e) => {
            setMaxRestarts(e.target.value);
            setSavedMsg('');
            setLocalErr('');
          }}
          className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5 text-xs text-[var(--ink)]"
        />
      </label>
      <Button
        size="sm"
        disabled={isPending(key)}
        onClick={() => {
          const parsed = Number.parseInt(maxRestarts, 10);
          if (!Number.isFinite(parsed) || parsed < 0 || parsed > 10 || String(parsed) !== maxRestarts.trim()) {
            setLocalErr('max_auto_restarts_per_task phải là số nguyên từ 0 đến 10.');
            return;
          }
          void runAction(key, async () => {
            await client.setDriftPolicy(state.run_id, {
              auto_cancel_on_stale: autoCancel,
              max_auto_restarts_per_task: parsed,
            });
            await refreshActive();
            setSavedMsg('Đã lưu chính sách Drift.');
          });
        }}
      >
        Lưu chính sách Drift
      </Button>
      {localErr || errors[key] ? <p className="text-xs text-[var(--red-text)]">{localErr || errors[key]}</p> : null}
      {savedMsg ? <p className="text-xs text-[var(--teal-text)]">{savedMsg}</p> : null}
    </div>
  );
}

export function DriftInspector({ issue }: { issue?: DriftIssue }) {
  const { activeRun, client, openInspector, closeInspector, muteAttempt, runAction, isPending, errors, refreshActive } =
    useCentral();
  const [checkSummary, setCheckSummary] = useState('');
  const state = activeRun?.state;

  if (!state) {
    return <p className="text-xs text-[var(--muted)]">Chưa có công việc nào đang mở để kiểm tra Drift.</p>;
  }

  if (!issue) {
    const world = state.world_state;
    const issues = collectDriftIssues(state);
    const checkKey = `drift-check:${state.run_id}`;
    return (
      <div className="flex flex-col gap-3">
        <div className="rounded-lg border border-[var(--line)] bg-[var(--bg)] p-3 text-xs">
          <div className="mb-2 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Trạng thái mã nguồn (world_state)
          </div>
          {world ? (
            <dl className="grid grid-cols-[88px_1fr] gap-y-1">
              <dt className="text-[var(--muted)]">Revision</dt>
              <dd className="font-mono-code">{world.revision}</dd>
              <dt className="text-[var(--muted)]">Nguồn</dt>
              <dd className="font-mono-code">{world.source_kind}</dd>
              <dt className="text-[var(--muted)]">HEAD</dt>
              <dd className="font-mono-code">{shortSha(world.head_ref)}</dd>
              <dt className="text-[var(--muted)]">Dirty</dt>
              <dd className="font-mono-code">{shortSha(world.dirty_fingerprint)}</dd>
            </dl>
          ) : (
            <p className="text-[var(--muted)]">Chưa ghi nhận world_state cho run này.</p>
          )}
          <Button
            size="sm"
            variant="primary"
            className="mt-3 w-full"
            disabled={isPending(checkKey)}
            onClick={() =>
              void runAction(checkKey, async () => {
                const res = await client.driftCheck(state.run_id);
                await refreshActive();
                setCheckSummary(
                  `Đã kiểm tra: ${res.changes_recorded} thay đổi mới · ${res.impacted_attempts.length} lượt bị ảnh hưởng.`,
                );
              })
            }
          >
            <RefreshCw className="h-3.5 w-3.5" /> Kiểm tra Drift ngay
          </Button>
          {checkSummary ? <p className="mt-2 text-xs text-[var(--teal-text)]">{checkSummary}</p> : null}
          {errors[checkKey] ? <p className="mt-2 text-xs text-[var(--red-text)]">{errors[checkKey]}</p> : null}
        </div>

        <div className="flex flex-col gap-2">
          <div className="text-[11px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Mục cần xử lý ({issues.length})
          </div>
          {!issues.length ? (
            <p className="text-xs text-[var(--muted)]">Không có lượt chạy hay kết quả nào bị drift.</p>
          ) : (
            issues.map((item, idx) => (
              <div
                key={idx}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5"
              >
                <div className="min-w-0">
                  <div className="truncate text-xs font-semibold">{item.task?.objective ?? item.label}</div>
                  <div className="text-[11px] text-[var(--muted)]">{item.label}</div>
                </div>
                <Button size="sm" onClick={() => openInspector({ kind: 'drift', issue: item })}>
                  Chi tiết
                </Button>
              </div>
            ))
          )}
        </div>
        <PolicyForm />
      </div>
    );
  }

  const spec = buildDriftModalSpec(issue, state);
  const attemptId = issue.candidate?.attempt_id ?? issue.attempt?.attempt_id ?? '';
  const banner = autoRestartBanner(issue.task, state.drift_policy);
  const driftedPaths = issue.candidate?.drifted_paths ?? issue.attempt?.drifted_paths ?? [];
  const conflictPaths = issue.candidate?.conflicting_paths ?? [];
  const actionKey = `drift-act:${attemptId || state.run_id}`;

  const execute = (choice: typeof spec.primary) => {
    if (choice.action === 'mute') {
      if (issue.attempt) muteAttempt(issue.attempt);
      closeInspector();
      return;
    }
    void runAction(actionKey, async () => {
      if (choice.action === 'restart') {
        await client.restartAttempt(state.run_id, attemptId, choice.mode ?? 'handover');
        closeInspector();
      } else if (choice.action === 'reverify') {
        const res = await client.reverifyStale(state.run_id, attemptId);
        if (res.reverified) closeInspector();
      } else if (choice.action === 'repair') {
        await client.repairStale(state.run_id, attemptId);
        closeInspector();
      } else if (choice.action === 'discard') {
        await client.discardStale(state.run_id, attemptId);
        closeInspector();
      } else if (choice.action === 'disable_auto_cancel') {
        await client.setDriftPolicy(state.run_id, { auto_cancel_on_stale: false });
        closeInspector();
      }
      await refreshActive();
    });
  };

  return (
    <div className="flex flex-col gap-3 text-xs">
      <div>
        <Badge tone="red">{spec.title}</Badge>
        {issue.task?.objective ? <h3 className="mt-2 text-sm font-semibold">{issue.task.objective}</h3> : null}
      </div>

      {banner ? (
        <div
          className={cn(
            'rounded-lg border px-2.5 py-1.5 font-semibold',
            banner.blocked
              ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
              : 'border-[var(--amber)] bg-[var(--amber-soft)] text-[var(--amber-text)]',
          )}
        >
          {banner.text}
        </div>
      ) : null}

      <dl className="grid grid-cols-[100px_1fr] gap-y-1.5 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-3">
        <dt className="text-[var(--muted)]">Nguồn drift</dt>
        <dd className="font-mono-code">{issue.candidate?.drift_source ?? issue.attempt?.drift_source ?? '—'}</dd>
        {spec.headRef ? (
          <>
            <dt className="text-[var(--muted)]">HEAD mới</dt>
            <dd className="font-mono-code text-[var(--teal-text)]">{spec.headRef}</dd>
          </>
        ) : null}
        <dt className="text-[var(--muted)]">World</dt>
        <dd className="font-mono-code">
          {issue.candidate?.base_world_revision ?? issue.attempt?.base_world_revision ?? '—'} →{' '}
          {issue.candidate?.detected_at_world_revision ??
            (issue.attempt ? driftDetectedWorld(issue.attempt, state) : '—')}
        </dd>
        {issue.candidate ? (
          <>
            <dt className="text-[var(--muted)]">Probe</dt>
            <dd className="font-mono-code">{issue.candidate.probe_status}</dd>
          </>
        ) : null}
      </dl>

      {driftedPaths.length > 0 ? (
        <div>
          <div className="mb-1 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Đường dẫn bị thay đổi
          </div>
          <ul className="font-mono-code flex flex-col gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5 text-[11px]">
            {driftedPaths.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        </div>
      ) : null}

      {conflictPaths.length > 0 ? (
        <div>
          <div className="mb-1 text-[10px] font-bold uppercase tracking-wider text-[var(--red-text)]">
            Đường dẫn xung đột
          </div>
          <ul className="font-mono-code flex flex-col gap-1 rounded-lg border border-[var(--red-border)] bg-[var(--red-soft)] p-2.5 text-[11px] text-[var(--red-text)]">
            {conflictPaths.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        </div>
      ) : null}

      <div className="flex flex-col gap-2">
        <Button
          variant="danger"
          disabled={isPending(actionKey) || (spec.primary.action === 'restart' && !attemptId)}
          onClick={() => execute(spec.primary)}
        >
          {spec.primary.label}
        </Button>
        <Button variant="secondary" disabled={isPending(actionKey)} onClick={() => execute(spec.secondary)}>
          {spec.secondary.label}
        </Button>
      </div>
      {errors[actionKey] ? <p className="text-xs text-[var(--red-text)]">{errors[actionKey]}</p> : null}
      <PolicyForm />
    </div>
  );
}
```

`web/src/features/inspector/WorkerInspector.tsx`:
```tsx
import { AlertTriangle, MessageSquare } from 'lucide-react';
import { Badge, Button } from '../../components/ui';
import { collectDriftIssues, statusLabel } from '../../domain/drift';
import { useCentral } from '../../state/store';

export function WorkerInspector({ attemptId }: { attemptId: string }) {
  const { activeRun, logs, artifacts, openInspector, client, runAction, isPending, refreshActive } = useCentral();
  const state = activeRun?.state;
  const attempt = state?.attempts.find((a) => a.attempt_id === attemptId);
  const task = state?.tasks.find((t) => t.task_id === attempt?.task_id);

  if (!state || !attempt) {
    return <p className="text-xs text-[var(--muted)]">Không tìm thấy lượt làm việc.</p>;
  }

  const issue = collectDriftIssues(state).find(
    (i) => i.attempt?.attempt_id === attemptId || i.candidate?.attempt_id === attemptId,
  );

  return (
    <div className="flex flex-col gap-3 text-xs">
      <div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge tone="indigo">{statusLabel(attempt.status)}</Badge>
          {attempt.validity === 'stale' ? <Badge tone="red">Lỗi thời</Badge> : null}
          {attempt.validity === 'uncertain' ? <Badge tone="amber">Cần kiểm lại</Badge> : null}
        </div>
        {task ? <h3 className="mt-2 text-sm font-semibold">{task.objective}</h3> : null}
        <p className="font-mono-code mt-0.5 text-[10.5px] text-[var(--muted)]">{attempt.attempt_id}</p>
      </div>

      {issue ? (
        <Button variant="danger" size="sm" onClick={() => openInspector({ kind: 'drift', issue })}>
          <AlertTriangle className="h-3.5 w-3.5" /> Mở xử lý Drift
        </Button>
      ) : null}

      <div>
        <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
          Nhật ký ({logs.length})
        </div>
        <div className="font-mono-code flex max-h-64 flex-col gap-1 overflow-y-auto rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5 text-[11px] text-[var(--muted)]">
          {logs.length ? (
            logs.map((entry, idx) => (
              <div key={entry.seq ?? idx} className="break-words">
                {entry.detail || entry.kind || statusLabel(entry.outcome)}
              </div>
            ))
          ) : (
            <span>Chưa có nhật ký được ghi nhận.</span>
          )}
        </div>
      </div>

      {artifacts.length > 0 ? (
        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Kết quả / Artifacts ({artifacts.length})
          </div>
          <div className="flex flex-col gap-1 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5">
            {artifacts.map((a) => (
              <div key={a.id} className="flex items-center justify-between gap-2 text-[11px]">
                <span className="font-mono-code truncate">{a.kind}</span>
                <span className="font-mono-code text-[var(--muted)]">{a.hash.slice(0, 10)}</span>
              </div>
            ))}
          </div>
        </div>
      ) : null}

      {task && state.active_plan && state.leader_profile && state.control === 'Running' ? (
        <Button
          size="sm"
          disabled={isPending(`review:${task.task_id}`)}
          onClick={() =>
            void runAction(`review:${task.task_id}`, async () => {
              await client.requestLeaderReview(state.run_id, task.task_id, 'Rà soát tiến độ và tính hợp lệ');
              await refreshActive();
            })
          }
        >
          <MessageSquare className="h-3.5 w-3.5" /> Yêu cầu Leader xem lại
        </Button>
      ) : null}
    </div>
  );
}
```

`web/src/features/inspector/InboxInspector.tsx`:
```tsx
import { useEffect, useState } from 'react';
import { Badge, Button } from '../../components/ui';
import { useCentral } from '../../state/store';

export function InboxInspector({ inboxKey }: { inboxKey: string }) {
  const { activeRun, client, runAction, isPending, errors, closeInspector, refreshActive } = useCentral();
  const [reason, setReason] = useState('');
  const [message, setMessage] = useState('');
  const [secretValue, setSecretValue] = useState('');
  const [asSecret, setAsSecret] = useState(false);

  useEffect(() => {
    setSecretValue('');
    return () => setSecretValue('');
  }, [inboxKey]);

  const entry = activeRun?.state.inbox.find((e) => e.key === inboxKey);
  if (!activeRun || !entry) {
    return <p className="text-xs text-[var(--muted)]">Yêu cầu này đã được xử lý hoặc không còn tồn tại.</p>;
  }

  const key = `inbox:${entry.key}`;
  const isApproval = entry.kind === 'approval';

  return (
    <div className="flex flex-col gap-3 text-xs">
      <Badge tone="amber">{isApproval ? 'Yêu cầu phê duyệt' : 'Câu hỏi đang chờ'}</Badge>
      <p className="rounded-lg border border-[var(--line)] bg-[var(--bg)] p-3 whitespace-pre-wrap text-[var(--ink)]">
        {entry.preview}
      </p>
      <div className="font-mono-code break-all text-[10px] text-[var(--muted)]">
        preview_hash: {entry.preview_hash}
      </div>

      {isApproval ? (
        <div className="flex flex-col gap-2">
          <input
            value={reason}
            onChange={(e) => setReason(e.target.value)}
            placeholder="Lý do từ chối (tuỳ chọn)"
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
          />
          <div className="flex gap-2">
            <Button
              variant="primary"
              className="flex-1"
              disabled={isPending(key)}
              onClick={() =>
                void runAction(key, async () => {
                  await client.approveInbox(activeRun.state.run_id, entry.key, entry.preview_hash);
                  await refreshActive();
                  closeInspector();
                })
              }
            >
              Chấp thuận
            </Button>
            <Button
              variant="danger"
              className="flex-1"
              disabled={isPending(key)}
              onClick={() =>
                void runAction(key, async () => {
                  await client.declineInbox(activeRun.state.run_id, entry.key, entry.preview_hash, reason || undefined);
                  await refreshActive();
                  closeInspector();
                })
              }
            >
              Từ chối
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-2">
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={asSecret}
              onChange={(e) => {
                setAsSecret(e.target.checked);
                setSecretValue('');
                setMessage('');
              }}
            />
            <span>Trả lời bảo mật (chỉ giữ trong RAM, không lưu)</span>
          </label>
          <input
            type={asSecret ? 'password' : 'text'}
            autoComplete="off"
            value={asSecret ? secretValue : message}
            onChange={(e) => (asSecret ? setSecretValue(e.target.value) : setMessage(e.target.value))}
            placeholder={asSecret ? 'Nhập giá trị mật...' : 'Nhập câu trả lời...'}
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
          />
          <Button
            variant="primary"
            disabled={isPending(key)}
            onClick={() =>
              void runAction(key, async () => {
                const payload = asSecret
                  ? { key: entry.key, preview_hash: entry.preview_hash, secret: secretValue }
                  : { key: entry.key, preview_hash: entry.preview_hash, message };
                setSecretValue('');
                setMessage('');
                await client.answerInbox(activeRun.state.run_id, payload);
                await refreshActive();
                closeInspector();
              })
            }
          >
            Gửi trả lời
          </Button>
        </div>
      )}
      {errors[key] ? <p className="text-xs text-[var(--red-text)]">{errors[key]}</p> : null}
    </div>
  );
}
```

`web/src/features/inspector/RepoDefaultsInspector.tsx`:
```tsx
import { useState } from 'react';
import { Button } from '../../components/ui';
import { useCentral } from '../../state/store';

export function RepoDefaultsInspector() {
  const { selectedRepo, repos, profiles, prefs, activeRun, client, setRepoDefaults, runAction, isPending, refreshActive } =
    useCentral();
  const repoPref = selectedRepo ? prefs.repos[selectedRepo] : undefined;
  const [leaderId, setLeaderId] = useState(repoPref?.defaultLeaderProfileId ?? activeRun?.state.leader_profile ?? '');
  const [workerId, setWorkerId] = useState(repoPref?.defaultWorkerProfileId ?? activeRun?.state.worker_profile ?? '');
  const [saved, setSaved] = useState('');

  if (!selectedRepo) {
    return <p className="text-xs text-[var(--muted)]">Chưa chọn repository.</p>;
  }

  const access = repos[selectedRepo]?.leaderAccess;

  return (
    <div className="flex flex-col gap-3 text-xs">
      <div className="font-mono-code break-all rounded-lg border border-[var(--line)] bg-[var(--bg)] p-2.5 text-[11px] text-[var(--muted)]">
        {selectedRepo}
      </div>
      {access ? (
        <p className={access.readable ? 'text-[var(--teal-text)]' : 'text-[var(--muted)]'}>
          Quyền đọc mã workspace: {access.readable ? 'Có thể đọc ✓' : `Không đọc được (${access.reason ?? 'giới hạn'})`}
        </p>
      ) : null}

      <label className="flex flex-col gap-1">
        <span className="text-[var(--muted)]">Leader mặc định cho repo này</span>
        <select
          value={leaderId}
          onChange={(e) => setLeaderId(e.target.value)}
          className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
        >
          <option value="">-- Chưa chọn --</option>
          {profiles.map((p) => (
            <option key={p.profile_id} value={p.profile_id}>
              {p.name} ({p.provider} · {p.model})
            </option>
          ))}
        </select>
      </label>

      <label className="flex flex-col gap-1">
        <span className="text-[var(--muted)]">Worker mặc định cho repo này</span>
        <select
          value={workerId}
          onChange={(e) => setWorkerId(e.target.value)}
          className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
        >
          <option value="">-- Chưa chọn --</option>
          {profiles.map((p) => (
            <option key={p.profile_id} value={p.profile_id}>
              {p.name} ({p.provider} · {p.model})
            </option>
          ))}
        </select>
      </label>

      <Button
        variant="primary"
        size="sm"
        disabled={isPending(`defaults:${selectedRepo}`)}
        onClick={() =>
          void runAction(`defaults:${selectedRepo}`, async () => {
            setRepoDefaults(selectedRepo, leaderId || undefined, workerId || undefined);
            if (activeRun) {
              if (leaderId) await client.sendCommand({ SetRunProfile: { role: 'Leader', profile: leaderId } }, activeRun);
              if (workerId) await client.sendCommand({ SetRunProfile: { role: 'Worker', profile: workerId } }, activeRun);
              await refreshActive();
            }
            setSaved('Đã lưu cấu hình mặc định cho repo.');
          })
        }
      >
        Lưu mặc định
      </Button>
      {saved ? <p className="text-[var(--teal-text)]">{saved}</p> : null}
    </div>
  );
}
```

`web/src/features/inspector/Inspector.tsx`:
```tsx
import { X } from 'lucide-react';
import { Button } from '../../components/ui';
import { useCentral } from '../../state/store';
import { DriftInspector } from './DriftInspector';
import { InboxInspector } from './InboxInspector';
import { RepoDefaultsInspector } from './RepoDefaultsInspector';
import { WorkerInspector } from './WorkerInspector';

export function Inspector() {
  const { inspector, closeInspector } = useCentral();
  if (inspector.kind === 'none') return null;

  const title =
    inspector.kind === 'worker'
      ? 'Chi tiết Worker'
      : inspector.kind === 'drift'
        ? 'Xử lý Drift'
        : inspector.kind === 'drift-overview'
          ? 'Drift & tính hợp lệ lượt chạy'
          : inspector.kind === 'inbox'
            ? 'Yêu cầu chờ bạn'
            : 'Mặc định Repository';

  return (
    <aside className="fixed inset-y-0 right-0 z-30 flex w-full max-w-[420px] flex-col border-l border-[var(--line-strong)] bg-[var(--surface)] shadow-2xl lg:static lg:w-[400px] lg:shrink-0 lg:shadow-none">
      <div className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--line)] px-4">
        <span className="text-[12px] font-bold uppercase tracking-wider text-[var(--muted)]">{title}</span>
        <Button size="sm" variant="ghost" aria-label="Đóng Inspector" onClick={closeInspector}>
          <X className="h-4 w-4" />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-4">
        {inspector.kind === 'worker' ? <WorkerInspector attemptId={inspector.attemptId} /> : null}
        {inspector.kind === 'drift' ? <DriftInspector issue={inspector.issue} /> : null}
        {inspector.kind === 'drift-overview' ? <DriftInspector /> : null}
        {inspector.kind === 'inbox' ? <InboxInspector inboxKey={inspector.key} /> : null}
        {inspector.kind === 'repo-defaults' ? <RepoDefaultsInspector /> : null}
      </div>
    </aside>
  );
}
```

`web/src/features/settings/Modals.tsx`:
```tsx
import { useEffect, useState } from 'react';
import { Button, DialogFrame } from '../../components/ui';
import { isAbsoluteRepoPath } from '../../domain/preferences';
import type { ProviderSettingItem } from '../../api/types';
import { useCentral } from '../../state/store';

export function ConnectModal() {
  const { modal, setModal, connect } = useCentral();
  const [input, setInput] = useState('');
  const [err, setErr] = useState('');
  const [submitting, setSubmitting] = useState(false);

  return (
    <DialogFrame
      open={modal === 'connect'}
      onOpenChange={(open) => setModal(open ? 'connect' : 'none')}
      title="Kết nối Central"
      description="Nhập khoá truy cập hoặc chọn tệp daemon.token. Khoá chỉ giữ trong phiên tab này (sessionStorage)."
    >
      <div className="flex flex-col gap-3">
        <label className="flex flex-col gap-1 text-xs">
          <span className="text-[var(--muted)]">Khoá truy cập</span>
          <input
            type="password"
            autoComplete="off"
            value={input}
            onChange={(e) => setInput(e.target.value)}
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-3 py-2 text-sm"
          />
        </label>
        <label className="flex flex-col gap-1 text-xs">
          <span className="text-[var(--muted)]">Chọn tệp khoá (daemon.token)</span>
          <input
            type="file"
            onChange={async (e) => {
              const file = e.target.files?.[0];
              if (file) setInput((await file.text()).trim());
            }}
            className="text-xs text-[var(--muted)]"
          />
        </label>
        {err ? <p className="text-xs text-[var(--red-text)]">{err}</p> : null}
        <Button
          variant="primary"
          disabled={submitting || !input.trim()}
          onClick={async () => {
            setSubmitting(true);
            setErr('');
            try {
              await connect(input);
              setInput('');
              setModal('none');
            } catch (e) {
              setErr(e instanceof Error ? e.message : 'Không thể kết nối.');
            } finally {
              setSubmitting(false);
            }
          }}
        >
          {submitting ? 'Đang kết nối...' : 'Kết nối'}
        </Button>
      </div>
    </DialogFrame>
  );
}

export function AddRepoModal() {
  const { modal, setModal, addRepo } = useCentral();
  const [path, setPath] = useState('');
  const [err, setErr] = useState('');

  return (
    <DialogFrame
      open={modal === 'add-repo'}
      onOpenChange={(open) => setModal(open ? 'add-repo' : 'none')}
      title="Mở repository"
      description="Nhập đường dẫn tuyệt đối tới thư mục Git trên máy."
    >
      <div className="flex flex-col gap-3">
        <input
          autoFocus
          value={path}
          onChange={(e) => {
            setPath(e.target.value);
            setErr('');
          }}
          placeholder="/home/ban/Code/project"
          className="font-mono-code rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-3 py-2 text-xs"
        />
        {err ? <p className="text-xs text-[var(--red-text)]">{err}</p> : null}
        <Button
          variant="primary"
          onClick={() => {
            if (!isAbsoluteRepoPath(path)) {
              setErr('Vui lòng nhập đường dẫn đầy đủ đến thư mục Git trên máy.');
              return;
            }
            addRepo(path);
            setPath('');
            setModal('none');
          }}
        >
          Mở repo
        </Button>
      </div>
    </DialogFrame>
  );
}

export function AgentSettingsModal() {
  const { modal, setModal, profiles, client, loadCatalog, connected } = useCentral();
  const [providers, setProviders] = useState<ProviderSettingItem[]>([]);
  const [name, setName] = useState('');
  const [provider, setProvider] = useState('codex');
  const [model, setModel] = useState('');
  const [err, setErr] = useState('');

  useEffect(() => {
    if (modal !== 'agent-settings' || !connected) return;
    void client
      .listProviderSettings()
      .then((res) => setProviders(res.items))
      .catch(() => setProviders([]));
  }, [client, connected, modal]);

  return (
    <DialogFrame
      open={modal === 'agent-settings'}
      onOpenChange={(open) => setModal(open ? 'agent-settings' : 'none')}
      title="Cài đặt Agent & Profiles"
      widthClass="max-w-xl"
    >
      <div className="flex flex-col gap-4 text-xs">
        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Profiles ({profiles.length})
          </div>
          <div className="flex max-h-40 flex-col gap-1 overflow-y-auto">
            {profiles.map((p) => (
              <div
                key={p.profile_id}
                className="flex items-center justify-between rounded-lg border border-[var(--line)] bg-[var(--bg)] px-3 py-1.5"
              >
                <span className="font-semibold">{p.name}</span>
                <span className="font-mono-code text-[var(--muted)]">
                  {p.provider} · {p.model}
                </span>
              </div>
            ))}
          </div>
        </div>

        <div className="grid grid-cols-1 gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-3 sm:grid-cols-3">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Tên profile"
            className="rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          />
          <select
            value={provider}
            onChange={(e) => setProvider(e.target.value)}
            className="rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          >
            <option value="codex">codex</option>
            <option value="muse">muse</option>
            <option value="opencode">opencode</option>
            <option value="fake">fake</option>
          </select>
          <input
            value={model}
            onChange={(e) => setModel(e.target.value)}
            placeholder="model id"
            className="font-mono-code rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          />
          <Button
            size="sm"
            variant="primary"
            className="sm:col-span-3"
            onClick={async () => {
              setErr('');
              try {
                await client.createProfile({ name: name.trim(), provider, model: model.trim() });
                setName('');
                setModel('');
                await loadCatalog();
              } catch (e) {
                setErr(e instanceof Error ? e.message : 'Không thể tạo profile.');
              }
            }}
          >
            Tạo profile
          </Button>
          {err ? <p className="text-[var(--red-text)] sm:col-span-3">{err}</p> : null}
        </div>

        {providers.length > 0 ? (
          <div>
            <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
              Harnesses trên daemon
            </div>
            <div className="flex flex-col gap-1">
              {providers.map((item) => (
                <div
                  key={item.provider}
                  className="flex items-center justify-between rounded-lg border border-[var(--line)] bg-[var(--bg)] px-3 py-1.5"
                >
                  <span className="font-semibold">{item.provider}</span>
                  <span className="font-mono-code text-[var(--muted)]">
                    v{item.cli_version} · {item.models.length} models
                  </span>
                </div>
              ))}
            </div>
          </div>
        ) : null}
      </div>
    </DialogFrame>
  );
}

export function StopConfirmModal() {
  const { modal, setModal, activeRun, client, runAction, isPending, refreshActive } = useCentral();
  if (!activeRun) return null;
  const key = `stop:${activeRun.state.run_id}`;
  return (
    <DialogFrame
      open={modal === 'stop-confirm'}
      onOpenChange={(open) => setModal(open ? 'stop-confirm' : 'none')}
      title="Dừng công việc hiện tại?"
      description="Central sẽ yêu cầu huỷ các attempt đang chạy của run này."
      widthClass="max-w-sm"
    >
      <div className="flex justify-end gap-2">
        <Button onClick={() => setModal('none')}>Huỷ</Button>
        <Button
          variant="danger"
          disabled={isPending(key)}
          onClick={() =>
            void runAction(key, async () => {
              await client.sendCommand({ Stop: {} }, activeRun);
              await refreshActive();
              setModal('none');
            })
          }
        >
          Dừng công việc
        </Button>
      </div>
    </DialogFrame>
  );
}
```

`web/src/App.tsx`:
```tsx
import { cn } from './components/ui';
import { GlobalAttentionFeed } from './features/attention/GlobalAttentionFeed';
import { CommandPalette } from './features/command-palette/CommandPalette';
import { Inspector } from './features/inspector/Inspector';
import { LeaderChat } from './features/leader-chat/LeaderChat';
import { PlanView } from './features/plan-view/PlanView';
import { AddRepoModal, AgentSettingsModal, ConnectModal, StopConfirmModal } from './features/settings/Modals';
import { ContextBar } from './features/shell/ContextBar';
import { Sidebar } from './features/sidebar/Sidebar';
import { TasksWorkersView } from './features/tasks-workers/TasksWorkersView';
import { collectDriftIssues } from './domain/drift';
import { useCentral } from './state/store';

export function App() {
  const { centerView, activeTab, setActiveTab, activeRun } = useCentral();
  const driftCount = collectDriftIssues(activeRun?.state).length;

  return (
    <div className="flex h-dvh w-full overflow-hidden bg-[var(--bg)] text-[var(--ink)]">
      <Sidebar />

      <div className="flex min-w-0 flex-1 flex-col">
        <ContextBar />

        {centerView === 'attention' ? (
          <GlobalAttentionFeed />
        ) : (
          <div className="flex min-h-0 flex-1 flex-col">
            <nav className="flex shrink-0 items-center gap-1 border-b border-[var(--line)] bg-[var(--surface)] px-4">
              {(
                [
                  ['leader', 'Leader'],
                  ['workers', `Tasks & Workers${activeRun?.state.tasks.length ? ` (${activeRun.state.tasks.length})` : ''}`],
                  ['plan', 'Plan'],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setActiveTab(id)}
                  className={cn(
                    'border-b-2 px-3 py-2.5 text-xs font-semibold transition cursor-pointer',
                    activeTab === id
                      ? 'border-[var(--indigo)] text-[var(--ink)]'
                      : 'border-transparent text-[var(--muted)] hover:text-[var(--ink)]',
                  )}
                >
                  {label}
                </button>
              ))}
              {driftCount > 0 ? (
                <span className="ml-auto text-[11px] font-semibold text-[var(--red-text)]">
                  Drift ({driftCount})
                </span>
              ) : null}
            </nav>

            {activeTab === 'leader' ? <LeaderChat /> : null}
            {activeTab === 'workers' ? <TasksWorkersView /> : null}
            {activeTab === 'plan' ? <PlanView /> : null}
          </div>
        )}
      </div>

      <Inspector />
      <CommandPalette />
      <ConnectModal />
      <AddRepoModal />
      <AgentSettingsModal />
      <StopConfirmModal />
    </div>
  );
}
```

Update `web/src/main.tsx`:
```tsx
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import './app.css';
import { CentralProvider } from './state/store';

const root = document.getElementById('root');
if (!root) throw new Error('Missing #root element');
createRoot(root).render(
  <StrictMode>
    <CentralProvider>
      <App />
    </CentralProvider>
  </StrictMode>,
);
```

- [ ] **Step 4: Run full frontend typecheck and unit test suite**

Run: `pnpm --dir web typecheck && pnpm --dir web test`
Expected: PASS (all test files green).

- [ ] **Step 5: Commit Task 7**

```bash
git add web/src/features/inspector/ web/src/features/settings/ web/src/App.tsx web/src/main.tsx web/src/features/__tests__/inspector.test.tsx
git commit -m "feat(web): add wide right Inspector, modals, and complete Command Cockpit App"
```

---

### Task 8: Production Bundle, Rust `include_str!` Embedding, Legacy Cleanup & 3-Layer Verification

**Files:**
- Create (build output): `crates/central-server/web/dist/index.html`
- Create (build output): `crates/central-server/web/dist/assets/app.js`
- Create (build output): `crates/central-server/web/dist/assets/app.css`
- Modify: `crates/central-server/src/http/web.rs`
- Modify: `crates/central-server/src/http/mod.rs:113-120`
- Modify: `crates/central-server/tests/release_security.rs:120-266`
- Modify: `crates/central-server/tests/web_drift_ui.rs`
- Delete: `crates/central-server/web/design.css`
- Delete: `crates/central-server/web/workspace.css`
- Delete: `crates/central-server/web/workspace.js`
- Delete: `crates/central-server/web/office.svg`
- Delete: `crates/central-server/web/vendor/marked.min.js`
- Delete: `crates/central-server/web/vendor/purify.min.js`

**Interfaces:**
- Consumes: built assets in `crates/central-server/web/dist/{index.html,assets/app.js,assets/app.css}`.
- Produces:
  - `GET /app` → `text/html; charset=utf-8` + strict CSP
  - `GET /app/assets/app.js` → `text/javascript; charset=utf-8` + strict CSP
  - `GET /app/assets/app.css` → `text/css; charset=utf-8` + strict CSP
  - Legacy `/app/office.svg`, `/app/design.css`, `/app/workspace.css`, `/app/workspace.js`, `/app/vendor/*` return `404`.

- [ ] **Step 1: Build the production bundle with Vite**

Run: `pnpm --dir web build && ls -la crates/central-server/web/dist crates/central-server/web/dist/assets`
Expected: `crates/central-server/web/dist/index.html`, `assets/app.js`, and `assets/app.css` created with zero TS/Vite errors.

- [ ] **Step 2: Update `crates/central-server/src/http/web.rs` and `crates/central-server/src/http/mod.rs`**

`crates/central-server/src/http/web.rs`:
```rust
//! The bundled Command Cockpit browser client. Its assets are public and contain no run data.
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::IntoResponse;

const POLICY: &str =
    "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";

pub async fn index() -> impl IntoResponse {
    (
        [
            (CONTENT_TYPE.as_str(), "text/html; charset=utf-8"),
            (CACHE_CONTROL.as_str(), "no-store"),
            ("content-security-policy", POLICY),
            ("referrer-policy", "no-referrer"),
            ("x-content-type-options", "nosniff"),
        ],
        include_str!("../../web/dist/index.html"),
    )
}

fn asset(kind: &'static str, content: &'static str) -> impl IntoResponse {
    (
        [
            (CONTENT_TYPE.as_str(), kind),
            ("content-security-policy", POLICY),
            ("x-content-type-options", "nosniff"),
        ],
        content,
    )
}

pub async fn app_css() -> impl IntoResponse {
    asset(
        "text/css; charset=utf-8",
        include_str!("../../web/dist/assets/app.css"),
    )
}

pub async fn app_js() -> impl IntoResponse {
    asset(
        "text/javascript; charset=utf-8",
        include_str!("../../web/dist/assets/app.js"),
    )
}
```

In `crates/central-server/src/http/mod.rs`, replace lines 113–119 with:
```rust
        .route("/app", get(web::index))
        .route("/app/assets/app.js", get(web::app_js))
        .route("/app/assets/app.css", get(web::app_css))
```

- [ ] **Step 3: Remove legacy UI files**

Run:
```bash
git rm crates/central-server/web/design.css crates/central-server/web/workspace.css crates/central-server/web/workspace.js crates/central-server/web/office.svg crates/central-server/web/vendor/marked.min.js crates/central-server/web/vendor/purify.min.js
```

- [ ] **Step 4: Update `crates/central-server/tests/release_security.rs` and `crates/central-server/tests/web_drift_ui.rs`**

In `release_security.rs`, update `release_serves_workspace_but_keeps_api_authenticated` to assert:
- `/app` returns `200` and contains `/app/assets/app.js` and `/app/assets/app.css`
- `/app/office.svg`, `/app/workspace.js`, `/app/design.css` return `404`
And update `vendor_markdown_assets_are_served_with_csp_and_referenced_by_index` to verify `/app/assets/app.js` and `/app/assets/app.css`:
- `200 OK`, exact `Content-Type` (`text/javascript` / `text/css`), strict CSP (`default-src 'none'`, `script-src 'self'`, `style-src 'self'`, no `'unsafe-inline'`), `x-content-type-options: nosniff`, bundle contains `DOMPurify` marker.

Replace `crates/central-server/tests/web_drift_ui.rs` with clean static bundle verification:
```rust
use std::path::PathBuf;

fn dist_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/dist")
}

#[test]
fn dist_bundle_wires_drift_endpoints_and_omits_legacy_office_and_cdn() {
    let html = std::fs::read_to_string(dist_dir().join("index.html")).expect("read dist/index.html");
    let css = std::fs::read_to_string(dist_dir().join("assets/app.css")).expect("read dist/assets/app.css");
    let js = std::fs::read_to_string(dist_dir().join("assets/app.js")).expect("read dist/assets/app.js");

    assert!(html.contains("/app/assets/app.js"), "index loads app.js");
    assert!(html.contains("/app/assets/app.css"), "index loads app.css");
    assert!(!html.contains("<style"), "no inline <style> in index.html");
    assert!(!html.contains("http://") && !html.contains("https://"), "no external CDN in index.html");
    assert!(!js.contains("office.svg"), "pixel office asset removed");
    assert!(css.contains("[data-theme=\"light\"]"), "light theme tokens bundled");

    for endpoint in [
        "/drift/check",
        "/drift-policy",
        "/restart",
        "/reverify",
        "/repair",
        "/discard",
    ] {
        assert!(js.contains(endpoint), "bundle missing endpoint {endpoint}");
    }
}
```

- [ ] **Step 5: Run full verification suite (Layer 1 + Layer 2)**

Run:
```bash
pnpm --dir web typecheck && pnpm --dir web test && cargo test -p central-server --test release_security --test web_drift_ui && cargo test --workspace --quiet
```
Expected: ALL pass with exit code 0.

- [ ] **Step 6: Live Multi-Repo Browser E2E Verification (Layer 3)**

Start a temporary `central-server --fake-agent` on `127.0.0.1:18768` with 3 isolated temp Git repos (`repo-restart`, `repo-candidate`, `repo-autoblock`), stage `daemon.token`, and delegate to the `browser` subagent (`Model: "flash"`) to verify:
1. Connect via `daemon.token` upload → `"Đã kết nối"`, reload (F5) stays connected (`sessionStorage`).
2. Sidebar displays all 3 repos with Leader status + expandable Run history + `Cần bạn` Global Attention count.
3. Global Attention feed jumps cleanly across repos into the right tab & Inspector.
4. Dark / Light mode toggle switches cleanly.
5. `⌘K` Command Palette finds repos & commands.
6. All 3 drift branches work inside the wide right **Drift Inspector** (1-click restart onto `HEAD mới`, Reverify/Repair/Discard, `drift_blocked` `(2/2)` unblock).
7. Zero JS console errors, zero CSP violations, zero HTTP 4xx/5xx.
8. Shut down daemon and delete temporary dirs & staged token.

- [ ] **Step 7: Commit Task 8 (only Task 8 files — never pre-existing WIP)**

```bash
git add crates/central-server/web/dist/ crates/central-server/src/http/web.rs crates/central-server/tests/release_security.rs crates/central-server/tests/web_drift_ui.rs
# For crates/central-server/src/http/mod.rs, ensure only the 3 /app static route lines are staged if pre-existing WIP exists.
git commit -m "feat(web): embed Command Cockpit bundle in central-server and drop legacy UI"
```

---

## Self-Review Checklist
1. **Spec coverage:** Every requirement in `docs/superpowers/specs/2026-12-22-modern-multi-repo-web-ui-design.md` maps directly to a task:
   - Obsidian Precision Dark-first + Light mode toggle → Task 1 (`app.css`), Task 4 (`toggleTheme`), Task 5 (`Sidebar`).
   - 3-column adaptive layout, Sidebar multi-repo + per-repo Leader + Run history + `+ Việc mới` → Task 5.
   - Global Attention 5-tier cross-repo feed + `⌘K` Command Palette → Tasks 3, 5.
   - Phase-aware Center (`LeaderChat` Markdown/SSE/intent/`pending_plan` approve+revise, `TasksWorkersView` dual badges + `(X/Y)`, `PlanView` + diff) → Tasks 3, 6.
   - Wide Right Inspector (Worker, Drift 3-branch + policy `0..=10`, Inbox memory-only secret, Repo Defaults) & focused Modals → Task 7.
   - `sessionStorage` token, `localStorage` `v1 → v2` migration, `(instance_epoch, revision)` guard, per-action `pendingActions`, session-only `mutedDriftKeys` → Tasks 2, 3, 4.
   - Fixed `dist/` bundle, `include_str!`, strict CSP verbatim, legacy cleanup, 3-layer testing → Task 8.
2. **Placeholders:** Zero `TBD`, `TODO`, `FIXME`, or "Similar to Task N". Every file has concrete code and exact commands.
3. **Type consistency:** All exports/imports across Tasks 1–8 match (`createApiClient`, `loadSessionToken`, `collectAttentionForRun`, `collectGlobalAttention`, `buildDriftModalSpec`, `autoRestartBanner`, `renderSafeMarkdown`, `useCentral`, `InspectorTarget`, `ModalTarget`).
