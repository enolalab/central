# Plan Review: Execution Validity & External Drift

**Mode:** Focused
**Scope:** Toàn bộ kế hoạch 8 task (Tasks 1–8)
**Plan:** `docs/superpowers/plans/2026-12-21-execution-validity-external-drift.md`
**Spec:** `docs/superpowers/specs/2026-12-21-execution-validity-external-drift-design.md` (`61b707b`)
**Reviewers:** Technical (Senior Rust Engineer), Security (Security Auditor)

## Verdict: Needs Changes

Kế hoạch phân rã sạch theo ranh giới crate (`domain → application → infrastructure → server → cli → web`) và bám sát phạm vi spec `61b707b`. Tuy nhiên, đối chiếu mã nguồn thực tế phát hiện **5 vấn đề chặn đường (4 Critical, 1 Important)** về hợp đồng xuyên crate trên chuỗi `probe/reverify/submit_verdict`, xung đột `Runtime::dispatch_once`, lỗ hổng vượt fencing & giả mạo `candidate_commit`, rò rỉ bí mật trong `build_drift_handover`, và tiêm cờ Git / symlink-FIFO ở `GitWorldObserver`. Cần cập nhật kế hoạch trước khi bắt đầu triển khai.

## Strengths

1. **Ranh giới domain thuần & tương thích ngược sạch (Task 1–2):** Giữ `Attempt`/`PlanDocumentV1` đóng băng, lưu trạng thái mới ở sidecar maps có `#[serde(default)]`, đóng bypass `ReuseUnchangedEvidence` trên `ExternalDrift`, và fail-closed khi tràn ring-buffer 64 bản ghi.
2. **Kế thừa nền tảng Git cô lập & loại bỏ `replace_state` cho hủy (Task 3–4):** Kế thừa `workspace::git::Git` (argv-only, owned empty `core.hooksPath`, `GIT_CONFIG_NOSYSTEM=1`), dùng `git merge-tree --write-tree` trong object store, và chuyển thanh toán hủy sang command domain để có event log kiểm toán được.
3. **Ẩn map nội bộ khỏi read model & giữ gates chặt (Task 6, 8):** Loại trừ `dirty_digests`, `pending_stale_restarts`, `recent_external_changes` khỏi `RunSnapshotV1` và yêu cầu đủ 3 gate chuẩn (`fmt`, `clippy -D warnings`, `test --workspace`).

## Blocking Findings

1. **[B1] Đứt gãy hợp đồng xuyên crate trên chuỗi `StaleCandidate → probe → reverify → submit_verdict`** — Critical — Blocking: yes
   - **Evidence:**
     - Task 1 thêm `last_probe`/`last_probe_world` trên `StaleCandidate` để Task 6 chiếu ra `probe_status`/`conflicting_paths`, nhưng Task 2 không có command nào ghi 2 trường này (cấm `replace_state`, domain không chạy Git).
     - `WorkspaceManager` (`crates/central-application/src/ports/workspace.rs:186–243`) không có phương thức lấy `WorkspaceRef`/đường dẫn worktree sống theo `AttemptId`, nên `commit_worker_result_fenced` (Task 3) và `scan.rs` (Task 5) không gọi được `observed_worktree_paths`.
     - `WorktreeSite::Worktree(String)` (`dispatcher.rs:1157–1205`) làm rơi mất `workspace.base_commit`; `Dispatcher`/`Scheduler` chưa được cấp `world_observer`/`drift_urgent`; nhánh `reverify_stale_candidate` (`has_runnable_checks == true`) chưa định nghĩa cách chạy `CheckRunner` trên temporary detached worktree tạo từ `merged_tree` (vì `auto_integrate` chỉ nhận `CandidateRef` trong `sealed` registry và tự promote ref).
     - Task 3 yêu cầu `quality_loop.rs:455–475` match `Event::DriftReverified { task_id, candidate_hash, .. }` với `.next_back()`, nhưng `submit_verdict` (`quality_loop.rs:455–489`) và `queue_leader_review` (`runtime.rs:212–230`) cần đủ bộ 3 `(input_hash, candidate_hash, criteria_hash)` mà `Event::DriftReverified` ở Task 2 chưa mang theo.
   - **Impact:** Không thể biên dịch `quality_loop.rs`, không thể hiển thị `probe_status`/`conflicting_paths`, không lấy được worktree path để tự giải tỏa `UnknownFootprint`, và bỏ ngỏ cơ chế chạy checks cho `reverify`.
   - **Minimal fix:** (1) Thêm `Command::RecordApplyProbe { attempt, probe, world_revision }` (system-only, chặn `403` trên `/v1/commands`); (2) thêm `WorkspaceManager::live_workspace_ref(&self, attempt) -> Result<Option<WorkspaceRef>, AppError>` (default `Ok(None)`) và đổi `WorktreeSite::Worktree(WorkspaceRef)` trong `dispatcher.rs`; (3) thêm `with_world_observer` + `drift_urgent` cho `Dispatcher`/`Scheduler` và chốt chạy `CheckRunner` trên temporary detached worktree từ `merged_tree` rồi cleanup; (4) bổ sung `#[serde(default)] input_hash` & `criteria_hash` vào `Event::DriftReverified` (hoặc fold cập nhật `candidate_hash` trên seal gốc ở cả `submit_verdict` lẫn `queue_leader_review`).

2. **[B2] `Runtime::dispatch_once` tham chiếu `system_actor_id` không tồn tại, xung đột `StaleRevision` với `replace_state`, và thiếu guard `is_confirmed_terminal`** — Critical — Blocking: yes
   - **Evidence:**
     - `struct Runtime` (`crates/central-application/src/runtime.rs:21–28`) không có field `system_actor_id`.
     - Trong `Runtime::dispatch_once` (`runtime.rs:412–611`), nhánh lỗi `Effect::RespondToRequest` sửa `next_state` và cuối hàm gọi `store.replace_state(&next_state, state.revision)`. Gọi `self.execute(SettleAttemptCancellation)` giữa vòng lặp sẽ tăng `revision` trong store → `replace_state` cuối hàm lỗi `StaleRevision` (mất cập nhật hoặc ghi đè ngược kết quả settle).
     - `runtime.rs:569–574, 596–601` hiện giữ guard `!central_domain::is_confirmed_terminal(attempt.status)` để không hạ cấp attempt đã kịp `Completed`/`Failed` khi cancel race, nhưng Task 2 Step 3 chưa ghi rõ guard này trong `SettleAttemptCancellation`.
   - **Impact:** Không biên dịch được `central-application`; lỗi `StaleRevision` khi outbox batch có cả `RespondToRequest` lỗi và `CancelAttempt`; nguy cơ ghi đè `Completed` thành `Cancelled`.
   - **Minimal fix:** Dùng `system_actor_id: ActorId` mặc định (`ActorId::from_u128(0)`, có `with_system_actor`) trên `Runtime`; trong `dispatch_once`, gom kết quả cancel `(attempt_id, cancelled)` và chỉ chạy `self.execute(SettleAttemptCancellation)` **sau khi** flush `replace_state` cho các lỗi `RespondToRequest`; thêm guard `!is_confirmed_terminal(attempt.status)` vào `SettleAttemptCancellation` (Task 2).

3. **[B3] Lỗ hổng vượt fencing & giả mạo `candidate_commit` qua `POST /v1/commands` và `POST /integration/run`** — Critical — Blocking: yes
   - **Evidence:**
     - `Command::RecordIntegration` không nằm trong `forbidden_system()` (`http/commands.rs:61–95`), và Task 2 chỉ kiểm tra `candidate_attempts` do caller truyền (`#[serde(default)]` rỗng `[]`), cho phép client `Control` gọi `POST /v1/commands` bỏ qua fencing.
     - `AuthScope::Bridge` gọi `POST /v1/commands` với `Command::RecordWorkerResult` có thể truyền `candidate_commit` giả mạo (đặc biệt với attempt scratch) vì Task 6 chưa bắt buộc ghi đè trường này từ `seal_live` của daemon và chưa nêu rõ dùng `Actor::system(...)` cho các pre-check commands.
     - `http/integration.rs:110–129, 163–183` không xác minh `attempt` thuộc `run_state.attempts` của `run_id`, và cả `http/integration.rs` lẫn `Dispatcher::dispatch_integration` chạy `pre_promotion_validity_gate` trên state cũ mà chưa quét tươi `observe_snapshot` + `UpdateAttemptFootprint`.
   - **Impact:** Phá vỡ bảo đảm fencing cứng: client/worker có thể vượt kiểm tra drift để promote ref hoặc bơm OID/flag giả vào `StaleCandidate.candidate_commit`.
   - **Minimal fix:** Thêm `Command::RecordIntegration` vào `forbidden_system()` (`403`) và tự kiểm tra thêm completed attempts của `task.depends_on`/`data_depends_on` trong `decide()`; trong `http/commands.rs` luôn ghi đè `RecordWorkerResult.candidate_commit` từ `seal_live` của daemon (`None` với scratch) và chạy pre-check bằng `Actor::system(...)`; trong `http/integration.rs` xác minh `run_state.attempts.contains_key(&attempt)` (`404` nếu không thuộc run) và chạy tươi `record_external_change_if_drifted` + `UpdateAttemptFootprint` trước `pre_promotion_validity_gate` ở cả `http/integration.rs` lẫn `Dispatcher::dispatch_integration`.

4. **[B4] Rò rỉ bí mật (`.env*`, token, key) vào DuckDB bền vững và prompt LLM qua `build_drift_handover`** — Critical — Blocking: yes
   - **Evidence:** Task 3 (`build_drift_handover`) nhúng diff của worker và diff thay đổi trên repo chính vào `handover_input`, lưu bền vững trong `RunState.pending_stale_restarts`/`attempt_inputs` (DuckDB) và gửi thẳng tới LLM (`dispatcher.rs:441–445, 595–601`). Hiện `redact_text` chỉ nằm ở `central-server/src/api/read_models.rs`, `.env*` nằm ngay trong `default_global_config_patterns()` (Task 1), và `RestartStaleAttempt` không giới hạn kích thước `handover_input`.
   - **Impact:** Khi dev sửa `.env`/file nhạy cảm rồi bấm restart/repair với handover, bí mật bị ghi xuống DuckDB (vi phạm bất biến không lưu secret xuống đĩa) và rò rỉ ra provider LLM; diff lớn có thể làm phình snapshot.
   - **Minimal fix:** Đưa hàm `redact_text` (bổ sung pattern `*_KEY=`, `*_SECRET=`, `*_TOKEN=`, `PRIVATE KEY`) xuống `central-application` và bắt buộc scrub toàn bộ đầu ra `build_drift_handover`; loại trừ nội dung diff cho file nhạy cảm (`.env*`, `*.pem`, `*.key`, `id_rsa*`, `*.p12`, `*.pfx`, `credentials*` — chỉ ghi `[diff withheld: sensitive file]`); áp trần kích thước cứng (`<= 32 KiB` khi sinh, `<= 100 KiB` trong `decide()`).

5. **[B5] Tiêm cờ Git (flag injection) & vượt biên symlink / treo scan loop trên FIFO trong `GitWorldObserver`** — Important — Blocking: yes
   - **Evidence:** Task 4 truyền trực tiếp `from_head`, `to_head`, `base_commit`, `target_head`, `candidate_commit`, `merged_tree` vào `git diff`/`git merge-tree`/`git commit-tree` mà không kiểm chứng định dạng OID hex (khác với chuẩn `git.rs:100–111`) và không chèn `"--"`. Ngoài ra `observe_snapshot` đọc file `<= 4 MB` mà không kiểm tra `symlink_metadata` + `contained_path` (`workspace/paths.rs:41–109`) + `Read::take`, dễ đọc tệp ngoài repo qua symlink hoặc treo vô hạn vòng `scan.rs` khi gặp FIFO/named pipe.
   - **Impact:** Nguy cơ flag injection nếu OID bắt đầu bằng `-`, vượt biên `contained_path` đọc tệp nhạy cảm ngoài repo, và DoS treo scan loop trên FIFO.
   - **Minimal fix:** Thêm `validate_git_oid` (chỉ nhận 40 hoặc 64 ký tự ASCII hex, từ chối chuỗi bắt đầu bằng `-`) cho toàn bộ OID trước khi gọi Git và luôn đặt `"--"` trong `git diff`; trong `observe_snapshot` kiểm tra `symlink_metadata` (`is_file()`) + `contained_path` + `File::open(...).take(MAX_HASH_BYTES + 1)` và fallback về digest metadata (`"{status}:special:{len}:{mtime_ns}"`) cho symlink/FIFO/device.

## Follow-ups

1. **[F1] Bổ sung `Git::run_raw` cho `porcelain -z` và `merge-tree --write-tree` (Minor, Blocking: no):** `Git::run` hiện gọi `.trim()` (làm cắt khoảng trắng đầu trong `" M path\0"`, hỏng tên file đầu tiên) và vứt bỏ `stdout` khi exit code ≠ 0 (mất các dòng `CONFLICT (...)` của `merge-tree`). Cần thêm `Git::run_raw` trong `crates/central-infrastructure/src/workspace/git.rs` giữ nguyên raw bytes `stdout`, `stderr`, và `exit_code`.
2. **[F2] Đồng bộ compile call-sites ở Task 1–2, sửa actor test snippet, và nối `http/sync.rs` (Minor, Blocking: no):** Thêm `decision.rs:2186` vào Task 1 khi mở rộng `StaleCandidate`; cập nhật các call-site workspace khi mở rộng `Command::*` ở Task 2 (kèm `Event::run_id()`/`Event::at()`); đổi `actor_sys()` thành `ActorKind::Worker`/`User` trong test snippet `RecordWorkerResult` ở Task 2 Step 1; bổ sung `crates/central-server/src/http/sync.rs` bật `drift_urgent` khi gọi `POST /v1/runs/{id}/sync`.
3. **[F3] Hỗ trợ `PUT` trong CORS preflight (`http/origin.rs`) & `workspace.js` `api()`, và chuẩn hóa `Unavailable.reason` (Minor, Blocking: no):** Thêm `PUT` vào `ACCESS_CONTROL_ALLOW_METHODS` (`origin.rs:99`), thêm tham số `method` cho `api()` trong `workspace.js` (và lưu ý đảo `pending_plan` lên trước `Paused`/`AwaitingResume` trong `actionFor`), và giới hạn/scrub `ApplyProbeSummary::Unavailable.reason` để không lộ stderr/đường dẫn thô.
4. **[F4] Khóa chống HTML injection trong `/app` (`workspace.js`) (Minor, Blocking: no):** Ghi rõ trong Task 8 Step 3 cấm `innerHTML` (chỉ dùng `node()`/`textContent`) khi render `drifted_paths`, `conflicting_paths`, `drift_source`, kèm 1 test case với đường dẫn `<img src=x onerror=alert(1)>`.

## Coverage and Resolution

- §5.1 Mô hình domain & `classify_drift` / self-clear `UnknownFootprint` → Task 1 → covered (minor F2)
- §5.2 Commands, Events, Fencing & `SettleAttemptCancellation` → Task 2, Task 3, Task 6 → open (blocked by B1, B2, B3, B4)
- §5.3 Port `WorldObserver` & 2 nhánh `VerifyAgain` → Task 3 → open (blocked by B1, B4)
- §5.4 `GitWorldObserver` & `scan.rs` → Task 4, Task 5 → open (blocked by B5; minor F1, F2)
- §5.5 Public API v1, Auth, SSE, OpenAPI & CLI → Task 6, Task 7 → open (blocked by B3; minor F3)
- §5.6 Giao diện `/app` → Task 8 → covered (minor F3, F4)
- §6–§7 Replay-compat, biên & gates → Task 1–8 → covered

---

## Differential Re-Review (2026-12-21)

**Mode:** Differential
**Base:** báo cáo Focused Plan Review ở trên & Spec `61b707b`
**Reviewers:** Technical (Senior Rust Engineer), Security (Security Auditor)

### Verdict: Approved with Follow-ups

Không còn bất kỳ blocking finding nào. Toàn bộ hợp đồng xuyên crate, settlement của `Runtime::dispatch_once`, fencing/auth guards, redaction cho handover, và an toàn Git/filesystem đã được chốt đủ rõ để bắt đầu triển khai an toàn.

### Resolution Table

- **[B1]** → Task 1–3, 5, 6 → **resolved** (`RecordApplyProbe`, `WorkspaceManager::live_workspace_ref`, `WorktreeSite::Worktree(WorkspaceRef)`, `Dispatcher`/`Scheduler` builders, temporary detached worktree + `CheckRunner` cho `reverify`, `Event::DriftReverified` mang `input_hash` & `criteria_hash` + fold ở `submit_verdict` & `queue_leader_review`; lưu ý non-blocking bên dưới về `Default` cho `ContentHash`)
- **[B2]** → Task 2–3 → **resolved** (`Runtime.system_actor_id`, flush `replace_state` lỗi `RespondToRequest` trước vòng `pending_cancel_settlements`, guard `!is_confirmed_terminal(attempt.status)` trong `SettleAttemptCancellation`)
- **[B3]** → Task 2–3, 6 → **resolved** (`RecordIntegration` & `RecordApplyProbe` vào `forbidden_system()` `403`, kiểm tra completed attempts của `depends_on`/`data_depends_on`, ghi đè `candidate_commit` từ `seal_live` + `Actor::system`, check sở hữu `attempt` `404` & quét tươi trước `pre_promotion_validity_gate`)
- **[B4]** → Task 1–3, 6 → **resolved** (`central_application::redaction::{redact_text, is_sensitive_path}`, ẩn diff file nhạy cảm, trần `32 KiB` khi sinh / `100 KiB` trong `decide()`)
- **[B5]** → Task 4 → **resolved** (`validate_git_oid` 40/64 hex không dấu `-` + `--` trong `git diff`, `symlink_metadata` `is_file()` + `contained_path` + `File::take` + metadata fallback)
- **[F1–F4]** → Task 1–2, 4–6, 8 → **resolved**

### Implementation Follow-ups (non-blocking — xử lý trực tiếp khi code)

1. **`ContentHash` thiếu `Default` cho `Event::DriftReverified` (`ids.rs:92–94`):** dùng `#[serde(default = "default_content_hash")]` hoặc derive `Default` trên `ContentHash` ở Task 2.
2. **`scrub_after_marker` trong `redaction.rs` (`read_models.rs:27–42`):** vòng lặp hiện gán `rest = ""` nên chỉ scrub token `Bearer ` đầu tiên; sửa để lặp qua toàn bộ chuỗi khi chuyển xuống `central-application/src/redaction.rs` (Task 3).
3. **`reverify_stale_candidate` detached worktree (Task 3–4):** không gọi `GitWorkspaceManager::create` với `attempt_id` đang sống (`workspace/mod.rs:369–375`); tạo temporary detached worktree riêng qua `Git::add_worktree_detached` + truyền `CheckRunner` rồi cleanup sau khi chạy checks.
4. **Phòng thủ chiều sâu nhỏ khi code:**
   - `runtime.rs`: chỉ gọi `store.replace_state` trước vòng `pending_cancel_settlements` khi `state_changed == true`.
   - `http/integration.rs`: reload `run_state` sau khi chạy `record_external_change_if_drifted` / `UpdateAttemptFootprint` trước khi gọi `pre_promotion_validity_gate`.
   - `git_observer.rs`: gọi `paths::contained_path` trước `symlink_metadata`, và bỏ qua `git diff` nếu `base_commit` rỗng.
   - `workspace.js`: nhớ truyền `method` từ `api()` sang `request(path, body, method)`.
   - Cập nhật nhỏ khi commit: thêm `redaction.rs` vào `git add` của Task 3, cập nhật constructor test `StaleCandidate` tại `revision.rs:489` ở Task 1, sửa text "6/7" commands/events ở File Structure.
