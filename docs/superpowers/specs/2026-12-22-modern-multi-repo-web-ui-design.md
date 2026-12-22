# Central Web UI v2 — Command Cockpit Đa-Repo & Đa-Leader

Trạng thái: **Chờ user duyệt spec** (đã chốt toàn bộ quyết định thiết kế qua brainstorming).
Ngày: 2026-12-22, múi giờ Asia/Bangkok.

## 1. Bối cảnh & Mục tiêu (User Jobs-to-be-Done)

Người dùng chính của Central là developer vận hành **nhiều Git repository cục bộ song song**, trong đó **mỗi repo gắn với một Leader riêng** (model, khả năng đọc mã workspace, chính sách Drift khác nhau) và nhiều Worker chạy trong các Git worktree tách biệt.

Giao diện hiện tại (`crates/central-server/web/{index.html,design.css,workspace.css,workspace.js}`) có 5 điểm nghẽn cốt lõi khi làm việc ở quy mô đa-repo:
- Cài đặt/kết nối/chọn model rải rác 3 góc màn hình.
- Chia cứng 50/50 giữa Leader Chat và Worker bất kể đang bàn kế hoạch hay đang chạy task.
- Ô `#need` chỉ hiện 1 việc ưu tiên nhất; các thông tin Git/HEAD/Drift/Budget bị giấu sâu.
- Mọi việc nặng tính đọc–đối chiếu (Plan, Log, Kết quả, Diff, Drift, Inbox) bị nhốt trong `<dialog>` rộng `540px`.
- Thanh tab ngang nhanh tràn khi mở 5–8 repo; lịch sử Run bị giấu trong `<select>` cuối panel Worker.

### 9 nhu cầu người dùng đã chốt
1. Vào việc tức thì, kết nối/mở repo/cấu hình agent tập trung một chỗ rõ ràng.
2. Không gian làm việc thích ứng theo từng pha (thảo luận/lập Plan vs điều phối Tasks & Workers).
3. Nhìn thấy toàn cảnh trong 2 giây và gom rõ mọi mục **Cần bạn xử lý** chéo repo.
4. Ra quyết định với đủ ngữ cảnh trong **Inspector trượt ngang rộng**, không bị nhốt trong modal nhỏ.
5. Quản lý nhiều repo và lịch sử nhiều Run trực quan trên Sidebar.
6. Không bị "mù chéo" giữa các repo đang chạy song song (**Global Attention**).
7. Hiển thị rõ danh tính **Leader riêng của từng repo** (model, quyền đọc mã ✓) và lưu mặc định theo từng repo.
8. Chuyển ngữ cảnh nhanh bằng **Command Palette (`⌘K` / `Ctrl+K`)**, giữ nguyên bản nháp chat ở từng repo.
9. Cập nhật trực tiếp (polling + SSE) mà **không khoá cứng toàn app** bằng biến `busy` toàn cục, đồng thời giữ nguyên chuẩn bảo mật CSP & XSS chặt.

### Ngoài phạm vi (Non-Goals)
- **Bỏ hẳn chế độ `Văn phòng` (pixel office):** không migrate `office.svg` và không dựng lại bản đồ pixel.
- **Không thêm endpoint backend domain/`/v1` mới trong đợt 1:** 100% tính năng chạy trên các route `/v1/*` và `/app/*` hiện có. Thay đổi Rust chỉ giới hạn ở phục vụ static bundle mới trong `crates/central-server/src/http/web.rs`, cập nhật route static trong `crates/central-server/src/http/mod.rs`, và cập nhật các bài test asset/CSP tương ứng.
- Không thêm thư viện runtime tải từ CDN ngoài (font, icon, script).
- Không thay đổi schema `LeaderReplyV1`, `PlanDocumentV1`, hay bất biến domain (chat không tự duyệt plan; chỉ user duyệt theo hash; mutation hệ thống giữ nguyên system-only guards).

## 2. Quyết định thiết kế đã chốt

| Hạng mục | Quyết định |
|---|---|
| Phạm vi nâng cấp | Xây mới frontend bằng framework hiện đại, xuất bundle tĩnh nhúng vào `central-server` |
| Bố cục | **Command Cockpit 3 cột thích ứng** (Sidebar trái + Vùng trung tâm theo pha + Inspector trượt ngang rộng bên phải) |
| Phong cách thẩm mỹ | **Obsidian Precision** (Dark-first kiểu Linear / Cursor, có nút chuyển Light mode) |
| Chế độ `Văn phòng` | Bỏ hẳn |
| Backend scope | Thuần frontend trên API hiện có (chỉ đổi cách phục vụ static bundle & CSP tests) |
| Tech stack | **React 19 + TypeScript (strict) + Vite + Tailwind CSS v4 + Radix UI + Lucide Icons** (`pnpm`) |

## 3. Kiến trúc thông tin & Giao diện

### 3.1 Hệ thống thị giác (Obsidian Precision)
- Dùng CSS custom properties thông qua Tailwind CSS v4 với `data-theme="dark" | "light"` trên `<html>`, mặc định `dark`.
- **Dark tokens (mặc định):**
  - Canvas nền: `#0D0F12` · Surface pane/card: `#14171D` · Sidebar: `#101318` · Elevated/Hover: `#1A1E26`
  - Border hairline: `#242934` · Text chính: `#E8ECF3` · Text phụ: `#8A93A6`
  - Accent chính (Indigo): `#5E6AD2` · Thành công/Valid (Teal): `#2DD4BF` · Cảnh báo/Uncertain (Amber): `#F59E0B` · Lỗi/Drift/Stale (Coral-Red): `#DC2626` / `#FCA5A5`
- **Light tokens:** nền `#F8F9FB`, surface `#FFFFFF`, border `#E4E7EC`, ink `#111827`, muted `#667085`, giữ nguyên ngữ nghĩa màu trạng thái.
- **Typography:** font stack hệ thống (`system-ui, -apple-system, "Segoe UI", sans-serif`) cho UI và `ui-monospace, Menlo, monospace` cho SHA, path, log, diff; `tabular-nums` cho thời gian, token, revision.
- **Icons:** SVG component nội bộ qua `lucide-react` (không icon font, không request mạng ngoài).

### 3.2 Bố cục 3 cột thích ứng (`Command Cockpit`)

#### Cột 1 — Sidebar trái (`240px`, thu gọn thành drawer trên `< 960px`)
- **Header:** logo Central (hình thoi Indigo), chấm trạng thái kết nối daemon (`Đã kết nối` / `Chưa kết nối`), nút tìm/chuyển nhanh **`⌘K`**.
- **Global Attention (`Cần bạn`):** mục cố định ngay dưới header, hiển thị tổng số mục cần quyết định trên **tất cả** repo và tóm tắt nhanh theo loại (Inbox · Plan · Drift). Bấm vào để mở **Global Attention Feed**.
- **Danh sách Repos:**
  - Mỗi repo hiện: tên repo (basename + tooltip đường dẫn đầy đủ), **Leader riêng** (provider/model + ký hiệu đọc mã ✓ hoặc ✗ từ `leader-workspace-access`), chấm trạng thái sống ưu tiên (Đỏ = Drift/Blocked · Vàng = Inbox/Plan chờ · Xanh = Đang chạy · Xám = Rảnh), và badge số mục cần xử lý của riêng repo đó.
  - Repo đang chọn (hoặc người dùng mở rộng) hiển thị **Lịch sử Run** trực tiếp bên dưới (`Run #n` + trạng thái ngắn) cùng nút **`+ Việc mới`**.
- **Footer Sidebar:** nút **`+ Mở repo`**, **`Cài đặt Agent`**, nút chuyển **`Dark / Light`**, và **`Kết nối`**.

#### Cột 2 — Vùng trung tâm thích ứng theo pha
- **Context Bar (`48px`):**
  - Trái: `<repo> / Run #n` + **Leader badge** (bấm được để mở Inspector cấu hình mặc định của repo).
  - Phải:
    - **Git/World pill:** `HEAD <short-sha>` + trạng thái sạch / dirty / số drift (bấm để mở **Drift Inspector**).
    - **Budget/tokens pill:** hiển thị khi snapshot có dữ liệu `usage` hoặc hold ngân sách.
    - Nút điều khiển run: **`Tiếp tục`** (khi `Paused`/`AwaitingResume`) hoặc **`Dừng`** (khi `Running` — mở dialog xác nhận).
- **Chế độ xem `Global Attention Feed` (khi bấm `Cần bạn` trên Sidebar):**
  - Gom toàn bộ mục cần xử lý từ mọi repo đã kết nối, sắp xếp đúng theo **5 tầng ưu tiên**:
    1. Pending inbox (approval / question)
    2. `pending_plan` chờ duyệt hoặc góp ý sửa
    3. Run `Paused`/`AwaitingResume` hoặc task `drift_blocked === true`
    4. Live Worker attempt `stale` / `uncertain` chưa bị mute trong session cho `(attempt_id, detected_at_world)`
    5. `StaleCandidate(ExternalDrift)` có `reuse === "NeedsAssessment"`
  - Mỗi dòng ghi rõ `<repo> · <run> · <loại> · <tóm tắt>` và nút 1-click nhảy thẳng tới đúng `(repo, run, tab, inspector)`.
- **Tab pha làm việc trong từng Repo:**
  - Quy tắc tự chọn tab mặc định khi mở một Run mới:
    - Chưa có `active_plan` → mở **`Leader`**.
    - Đã có `active_plan` → mở **`Tasks & Workers`**.
  - Tab **`Leader`:**
    - Lịch sử hội thoại Markdown đã render an toàn (`marked` + `DOMPurify` kèm hook lọc URL nguy hiểm).
    - Streaming preview phản hồi Leader trực tiếp qua SSE (`GET /app/runs/{id}/leader-preview/{attempt}`).
    - Khi có `pending_plan`: hiển thị thẻ hành động nổi bật đầu/cuối chat để mở xem song song và bấm **`Duyệt và chạy`** hoặc **`Yêu cầu sửa`**.
    - Composer giữ nguyên đầy đủ ý định đã có: `Trao đổi` (`discuss`), `Chạy ngay` (`direct`), `Lập kế hoạch` (`plan`), `Lập ngay với giả định` (`assume: true`), `Quay lại thảo luận`, giữ `draft` riêng theo từng repo.
  - Tab **`Tasks & Workers`:**
    - Danh sách Task có cấu trúc: tiêu đề/mục tiêu, phạm vi `scope`, trạng thái, tiến độ, banner tự dừng/chạy lại `(X/Y)` (vàng khi đang đếm, đỏ khi `drift_blocked`).
    - Các Worker attempt thuộc task hiển thị **badge kép** (`status` + `validity`: `Lỗi thời · <short-path>` đỏ hoặc `Cần kiểm lại · <short-path>` vàng).
    - Thanh tác vụ nhanh ở đáy để nhắn nhanh hoặc mở tab **`Leader`** của đúng repo (giữ mạch điều phối giữa Worker và Leader).
  - Tab **`Plan`:**
    - Hiển thị đầy đủ kế hoạch đang chờ (`pending_plan`) hoặc đang chạy (`active_plan`): `goal`, `plan_hash`, danh sách task, phụ thuộc (`dependsOn`/`dataDependsOn`), `scope`/`outOfScope`, tiêu chí `verify`.
    - Khi run có từ 2 phiên bản plan trở lên, cung cấp chế độ đối chiếu diff qua `GET /v1/runs/{id}/plans/diff`.

#### Cột 3 — Inspector trượt ngang rộng bên phải (`380px–440px`, đóng được; overlay sheet trên `< 1100px`)
Thay thế hoàn toàn `<dialog>` rộng `540px` cũ cho các tác vụ cần đọc và đối chiếu:
- **Worker Detail:** metadata attempt, nhật ký (`GET /v1/runs/{id}/logs`), tóm tắt kết quả/artifacts (`GET /v1/runs/{id}/artifacts`), nút **`Yêu cầu Leader xem lại`**, và khối **Drift** (nếu attempt có drift).
- **Drift & Validity Inspector:** hợp nhất toàn bộ 3 nhánh drift + cấu hình chính sách:
  - *Tổng quan run:* `world_state` (`revision`, `source_kind`, `HEAD`, `dirty_fingerprint`), nút **`Kiểm tra Drift ngay`** (`POST /v1/runs/{id}/drift/check`), danh sách mọi mục drift đang mở (`Mục cần xử lý (N)`).
  - *Live Stale / Uncertain:* hiện `Nguồn drift`, `Lý do drift`, `HEAD mới` (short SHA khi `repository_head`), `World nền → World phát hiện`, `drifted_paths`; nút chính **`Dừng & chạy lại trên nền mới`** (`POST .../restart` kèm `synced_commit`), nút phụ **`Để chạy tiếp (sẽ chặn merge)`** (chỉ mute trong RAM phiên hiện tại cho `(attempt_id, detected_at_world)` và giữ nguyên badge đỏ trên Worker).
  - *`StaleCandidate(ExternalDrift)`:* hiện `probe_status`, `has_runnable_checks`, `drifted_paths`, `conflicting_paths`, `HEAD mới`; đầy đủ 3 hành động **Reverify** (`POST .../stale/{aid}/reverify`), **Repair** (`POST .../stale/{aid}/repair`), **Discard** (`POST .../stale/{aid}/discard`).
  - *`drift_blocked`:* hiện banner `(X/Y)`, nút chính **`Chạy lại trên nền mới (đặt lại bộ đếm)`** (`POST .../restart`), nút phụ **`Tắt tự dừng cho run này`** (`PUT .../drift-policy`).
  - *Chính sách Drift inline:* checkbox `auto_cancel_on_stale`, input số nguyên `max_auto_restarts_per_task` (`0..=10`, mặc định `2`), nút **`Lưu chính sách Drift`**.
- **Inbox Inspector:** hiển thị chi tiết approval (kèm `preview_hash`, `Approve` / `Decline` + lý do) hoặc question (chế độ trả lời thường / **secret memory-only** xoá ngay sau khi gửi).
- **Per-Repo Defaults Inspector:** đặt mặc định `Leader profile`, `Worker profile`, và xem trạng thái đọc mã workspace cho repo hiện tại.

#### Modals gọn (`Radix Dialog`)
Chỉ dùng cho các luồng cấu hình ngắn, có focus-trap chuẩn accessibility:
- **Kết nối Central:** nhập khoá hoặc tải tệp `daemon.token` (`<input type="file">`).
- **Mở repo:** nhập và kiểm tra định dạng đường dẫn tuyệt đối (POSIX / Windows).
- **Command Palette (`⌘K` / `Ctrl+K`):** tìm & nhảy nhanh tới repo, run, task, mục Global Attention, đổi theme, mở cài đặt Agent, mở Drift.
- **Cài đặt Agent & Provider:** quản lý `/v1/profiles`, `/app/models`, `/app/provider-settings`.
- **Xác nhận `Dừng công việc`:** bảo vệ khỏi thao tác bấm nhầm.

## 4. Kiến trúc Frontend, State & Luồng dữ liệu

### 4.1 Cấu trúc thư mục (`web/`)
```text
web/
├── package.json              # pnpm, React 19, TS, Vite, Tailwind v4, Radix, Lucide, Vitest
├── tsconfig.json             # strict: true
├── vite.config.ts            # base: '/app/', fixed dist output, dev proxy tới 127.0.0.1:8765
├── index.html                # HTML shell sạch, không inline script/style
└── src/
    ├── main.tsx
    ├── app.css               # Tailwind v4 + Obsidian Precision dark/light tokens
    ├── api/                  # Typed HTTP client & SSE leader preview stream (existing routes only)
    ├── domain/               # Logic thuần: attention 5-tier, drift spec, selectors, prefs v1→v2, markdown
    ├── state/                # Multi-repo store, polling scheduler, per-action pending & error state
    ├── components/           # Primitives dùng lại (Button, Badge, Dialog, Drawer, Tabs, Kbd, EmptyState)
    └── features/
        ├── sidebar/
        ├── attention/
        ├── leader-chat/
        ├── tasks-workers/
        ├── plan-view/
        ├── inspector/
        ├── settings/
        └── command-palette/
```

### 4.2 Tương tác API (100% trên endpoint hiện có)
- **Đọc / Discovery:** `GET /v1/meta`, `GET /v1/runs`, `GET /v1/runs/{id}`, `GET /v1/runs/{id}/chat`, `GET /v1/runs/{id}/logs`, `GET /v1/runs/{id}/artifacts`, `GET /v1/runs/{id}/plans/{hash}`, `GET /v1/runs/{id}/plans/diff`, `GET /v1/profiles`, `GET /app/models`, `GET /app/provider-settings`, `GET /app/runs/{id}/leader-workspace-access`.
- **SSE streaming:** `GET /app/runs/{id}/leader-preview/{attempt}`.
- **Lệnh & Hành động:** `POST /v1/commands`, `POST /app/runs/{id}/leader-chat`, `POST /app/provider-settings`, `POST /v1/runs/{id}/inbox/{approve|decline|answer}`, `POST /v1/runs/{id}/sync`, `POST /v1/runs/{id}/drift/check`, `PUT /v1/runs/{id}/drift-policy`, `POST /v1/runs/{id}/attempts/{aid}/restart`, `POST /v1/runs/{id}/stale/{aid}/{reverify|repair|discard}`.

### 4.3 Quản lý State & Đồng bộ đa-repo
- **Active repo sync:** poll `1.5–2s` cho run đang mở (snapshot + chat + logs khi đang mở Worker Detail + `leader-workspace-access`); tự dừng khi `document.hidden === true`.
- **Background multi-repo sync:** poll `4–5s` cho các repo/run còn lại đã discovered (chỉ fetch snapshot nhẹ để cập nhật chấm trạng thái Sidebar và **Global Attention** toàn cục).
- **Chống ghi đè snapshot cũ:** chỉ chấp nhận snapshot mới khi `instance_epoch` đổi hoặc `(instance_epoch === current.instance_epoch && revision >= current.revision)`. Khi `instance_epoch` đổi (daemon khởi động lại), làm mới danh sách runs & reset cursor/SSE.
- **Per-action pending & lỗi:** bỏ biến `busy` toàn cục; lưu `pendingActions: Map<string, boolean>` theo khoá hành động (ví dụ `restart:<attempt_id>`, `policy:<run_id>`, `chat:<run_id>`) để gửi chat ở `repo-A` không khoá nút bấm ở `repo-B`. Mọi lỗi `4xx`/`5xx` hiển thị trực tiếp `error.message` từ daemon ngay tại khu vực phát sinh.
- **Mute Drift trong session:** `mutedDriftKeys: Set<string>` với khoá `${attempt_id}:${detected_at_world}`, chỉ sống trong RAM phiên hiện tại — reload trang hoặc có drift ở world revision mới sẽ tự hiện lại.

### 4.4 Lưu trữ phiên & Migration dữ liệu
- **Bearer token:** lưu trong `sessionStorage` (`central.session.token.v1`) — bấm F5 reload không bị đăng xuất, nhưng đóng tab là xoá sạch; tuyệt đối không lưu vào `localStorage` hay query string.
- **Preferences (`localStorage` key `central.workspace.preferences.v2`):**
  - `theme`: `'dark' | 'light'` (mặc định `'dark'`)
  - `selectedRepo`: string
  - `sidebarCollapsed`: boolean
  - `repos`: `Record<repoPath, { runIds: string[]; defaultLeaderProfileId?: string; defaultWorkerProfileId?: string; draft?: string; mode?: 'plan' | 'direct'; lastTab?: 'leader' | 'workers' | 'plan' }>`
  - **Auto-migration từ `central.workspace.preferences.v1`:** khi chưa có `v2`, đọc `v1` (`selected`, `projects`), chuyển toàn bộ `repository -> runIds` sang `v2` mà không mất workspace đã mở của người dùng.
- **Secret answers:** khi trả lời câu hỏi mật ở Inbox, giá trị chỉ tồn tại trong state input RAM và bị xoá trắng ngay khi submit xong hoặc đóng Inspector.

## 5. Build, Nhúng vào `central-server` & Bảo mật CSP

- **Vite build cố định:** cấu hình `base: '/app/'`, `build.outDir: '../crates/central-server/web/dist'`, tắt code-splitting và hash tên tệp để xuất đúng 3 tệp xác định:
  - `crates/central-server/web/dist/index.html`
  - `crates/central-server/web/dist/assets/app.js`
  - `crates/central-server/web/dist/assets/app.css`
- **Tích hợp Rust tối thiểu (không thêm Cargo dependency, không cần Node khi chạy `cargo build`):**
  - `crates/central-server/src/http/web.rs` nhúng 3 tệp trong `dist/` bằng `include_str!` và phục vụ tại `/app`, `/app/assets/app.js`, `/app/assets/app.css`.
  - `crates/central-server/src/http/mod.rs` thay các route asset cũ (`/app/design.css`, `/app/workspace.css`, `/app/workspace.js`, `/app/vendor/marked.js`, `/app/vendor/purify.js`, `/app/office.svg`) bằng `/app/assets/app.js` và `/app/assets/app.css`. Toàn bộ route JSON/SSE (`/app/models`, `/app/provider-settings`, `/app/runs/{id}/leader-*`) giữ nguyên 100%.
- **CSP giữ nguyên nguyên văn** trên mọi phản hồi HTML/JS/CSS của `/app`:
  `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'`
  - Không inline `<script>`, không inline `<style>` (CSS từ file `app.css`), không `eval`, không CDN ngoài.
  - Link do `marked` sinh ra đi qua `DOMPurify` với hook bắt buộc `target="_blank" rel="noopener noreferrer"` và chặn mọi scheme khác `http:`, `https:`, `mailto:`.
- **Dev workflow:** `pnpm --dir web dev` proxy `/v1`, `/app/runs`, `/app/models`, `/app/provider-settings` tới `http://127.0.0.1:8765` (cho phép cấu hình qua biến `CENTRAL_DEV_DAEMON`).
- **Dọn legacy:** sau khi bundle mới pass đủ 3 tầng kiểm thử, xoá `crates/central-server/web/{design.css,workspace.css,workspace.js,office.svg,vendor/}` để chỉ duy trì một bộ UI duy nhất.

## 6. Chiến lược kiểm thử (3 tầng)

1. **Tầng 1 — Frontend Unit & Component (`pnpm --dir web test`, Vitest + Testing Library):**
   - `domain/`: kiểm thử 5 tầng ưu tiên **Global Attention**, phân loại 3 nhánh Drift + `HEAD mới` + mute `(attempt_id, detected_at_world)`, migrate `preferences v1 → v2`, lọc XSS cho Markdown (`<script>`, `javascript:`, `onerror`, `data:`).
   - `state/`: chống ghi đè snapshot cũ theo `(instance_epoch, revision)`, tách `pendingActions` độc lập giữa 2 repo.
   - `features/`: chuyển repo/run qua Sidebar & `⌘K`, mở đúng Inspector từ Global Attention, gửi form Drift Policy (`0..=10`), kiểm tra Dark/Light toggle.
2. **Tầng 2 — Rust Server Integration (`cargo test -p central-server`):**
   - Cập nhật `crates/central-server/tests/release_security.rs` kiểm tra `/app` tham chiếu đúng `/app/assets/app.js` và `/app/assets/app.css`, trả `200`, đúng MIME type, giữ nguyên CSP chặt (không `'unsafe-inline'`), không tham chiếu origin ngoài, auth guards trên `/app/models` và `/app/provider-settings` không đổi.
   - Cập nhật `crates/central-server/tests/web_drift_ui.rs` kiểm tra bundle `dist/` tồn tại, không chứa CDN/office.svg và đủ các endpoint drift + hợp đồng bảo mật.
3. **Tầng 3 — Live E2E trên trình duyệt:**
   - Chạy daemon tạm đa-repo (`repo-restart`, `repo-candidate`, `repo-autoblock`), kết nối qua tải tệp `daemon.token`.
   - Kiểm tra đầy đủ: Dark/Light mode, Sidebar đa-repo + lịch sử Run, **Global Attention** nhảy chéo repo, Leader Chat Markdown + `pending_plan`, `Tasks & Workers` + `Drift Inspector` cho cả 3 nhánh drift (1-click restart lên `HEAD mới`, Reverify/Repair/Discard, `drift_blocked` `2/2` unblock), `⌘K` switcher, reload F5 giữ phiên (`sessionStorage`), **0 lỗi console, 0 vi phạm CSP, 0 HTTP 4xx/5xx**.

## 7. Tiêu chí chấp nhận

1. Không còn tab/route/asset `Văn phòng` (`office.svg`).
2. `pnpm --dir web build` tạo đúng `crates/central-server/web/dist/{index.html,assets/app.js,assets/app.css}`; `cargo test --workspace --quiet` xanh mà không cần gọi Node trong lúc build Rust.
3. CSP trên `/app`, `/app/assets/app.js`, `/app/assets/app.css` giữ nguyên chặt như bản cũ; 0 vi phạm CSP trong trình duyệt.
4. Hiển thị đồng thời nhiều repo với **Leader riêng** (model + trạng thái đọc mã ✓), **lịch sử Run**, và **Global Attention** 5 tầng nhảy thẳng tới đúng Inspector.
5. Vùng giữa thích ứng đúng theo pha (`Leader` khi chưa có `active_plan`, `Tasks & Workers` khi đã có `active_plan`) và toàn bộ thao tác Worker/Drift/Inbox/Logs/Plan diff nằm trong Inspector rộng thay vì modal `540px`.
6. Token giữ qua F5 bằng `sessionStorage` và tự mất khi đóng tab; preferences cũ (`v1`) tự migrate sang `v2` mà không mất repo đã mở.
7. Toàn bộ 3 nhánh Drift hoạt động mượt như bản đã kiểm chứng E2E và pass đủ 3 tầng kiểm thử.
