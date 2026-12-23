# Spec Review: Execution Validity & External Drift

**Mode:** Focused
**Scope:** Toàn bộ spec (§1–§7)
**Spec:** `docs/superpowers/specs/2026-12-21-execution-validity-external-drift-design.md`
**Base:** commit `c0999c0`
**Reviewers:** Technical (Senior Rust Architect), Product (Product & UX)

## Verdict: Needs Changes

Spec định vị đúng nỗi đau thực tế, giữ trọn nguyên tắc `central-domain` thuần túy + tương thích replay `#[serde(default)]`, và chọn cơ chế `GitWorldObserver` chỉ đọc hợp lý. Tuy nhiên đối chiếu trực tiếp với mã nguồn cho thấy **5 vấn đề chặn đường (3 Critical, 2 Important)** ở vòng đời `VerifyAgain`/re-verify, lỗ hổng fencing tại integration & `POST /v1/commands`, báo động giả `UnknownFootprint` ở chế độ "Chạy ngay", hợp đồng `RestartStaleAttempt`, và vòng đời task khi bật `auto_cancel_on_stale`. Cần chốt và cập nhật spec trước khi viết implementation plan.

## Strengths

1. **Tương thích kiến trúc & replay sạch (§2, §5.1–§5.2, §6):** Tách bạch `ExecutionValidity` khỏi `AttemptStatus`, giữ nguyên struct `Attempt` và `PlanDocumentV1`, đặt toàn bộ trạng thái mới vào sidecar fields có `#[serde(default)]` trên `RunState`.
2. **Kỷ luật phạm vi & quan sát Git an toàn (§2, §4, §5.4):** Tách Crash Recovery (`UnknownOutcome`) và non-Git adapters sang spec sau; kế thừa `workspace::git::Git` (argv-only, owned empty `core.hooksPath`, read-only), dùng `git merge-tree --write-tree` kèm fallback Git < 2.38 và chịu lỗi `.git/index.lock`.
3. **Mặc định bảo vệ công sức người dùng (§2, §3 #3, §5.6):** Mặc định `auto_cancel_on_stale = false` giúp tránh tự hủy worker im lặng.

## Blocking Findings

1. **[B1] Luồng `ExternalDrift` → `StaleCandidate(VerifyAgain)` → `Valid`/`Succeeded` bị đứt mạch cả ở Domain lẫn mô hình task của `/app`** — Critical — Blocking: yes
   - **Evidence:**
     - §5.1 (dòng 143) nêu kết quả quay lại `Valid` sau khi re-verify trên `world_revision` hiện tại, còn §5.2 (dòng 198–200) bắt `SubmitVerification(Pass)` trả `409` khi attempt đang `Uncertain`/`Stale`, nhưng §5.2 không định nghĩa command/transition nào để cập nhật `attempt_validity` về `Valid` (nhánh `VerifyAgain` ở `crates/central-domain/src/decision.rs:2014-2029, 2205-2228` chỉ chạy khi `attempt.plan_hash != active_plan`, không khớp `ExternalDrift`).
     - §5.2 (dòng 197) chặn `RecordWorkerResult` bị fence vào luồng sạch, trong khi `AssessReuse(Repair|Discard)` (`decision.rs:1939-1946`), `reverify_first` (`revisions.rs:120`), và `SubmitVerification` (`decision.rs:2033-2036`) đều đòi `task.status == AwaitingVerification`, và `submit_verdict` (`quality_loop.rs:455-475`) dựng seal từ `Event::WorkerResultRecorded`. Ngược lại, `AssessReuse(ReuseUnchangedEvidence)` (`decision.rs:1904-1930`) không kiểm tra `world_revision`, hở đường bypass fencing qua `POST /v1/commands`.
     - §1 (dòng 20), §5.3 (dòng 228), §5.5 (dòng 293) giả định `reverify` có `candidate_commit` và chạy được checks tự động (không gọi LLM). Thực tế `PlanTaskV1` của `Implementation` chỉ có `VerifySpec` văn bản tự do (`plan.rs:41-44, 101-108`), toàn bộ run từ `/app` không có `IntegrationSpec` (`workspace.js:555-564`, `discussion.rs:93,117` cấm `"integration"`), và `commit_worker_result` (`http/results.rs:64-96`) chưa gọi `WorkspaceManager::seal_live` để tạo `candidate_commit`. Ngoài ra §5.5 thiếu endpoint/CLI cho 3 nút `StaleCandidate` khác trong modal (§5.6:316–318) và chưa chốt thời điểm chạy `probe_clean_apply`.
   - **Impact:** Giá trị cốt lõi #3 của spec không thể chạy check tự động cho 100% run từ `/app`, domain không thể khép kín vòng `reverify → Succeeded`, hở đường bypass fencing qua `ReuseUnchangedEvidence`, và 3 nút modal + CLI thành ngõ cụt.
   - **Minimal fix:** (1) Thêm command domain tường minh (ví dụ `RecordDriftReverification` với kiểm tra `world_revision == state.world_revision`) để chuyển validity về `Valid`, đồng thời cấm `AssessReuse(ReuseUnchangedEvidence)` khi `reason == ExternalDrift`; (2) chốt `RecordWorkerResult` bị fence vẫn park task ở `AwaitingVerification` và đồng bộ nguồn seal; (3) chốt gọi `seal_live(attempt)` lấy `candidate_commit` (scratch không có worktree → `ApplyProbe::Unavailable`), tách rõ 2 nhánh `VerifyAgain` (có `IntegrationSpec`/checks máy chạy được vs chỉ có `VerifySpec` văn bản → áp lên nền mới rồi chuyển verifier/user duyệt), chốt thời điểm chạy `probe_clean_apply`, và ánh xạ 1–1 toàn bộ 4 nút modal + CLI (`reverify`, `repair`, `discard`).

2. **[B2] Lỗ hổng Fencing & Trust Boundary tại `RecordIntegration`, `POST /integration/run`, và `POST /v1/commands`** — Critical — Blocking: yes
   - **Evidence:**
     - `Command::RecordIntegration` (`command.rs:276-283`, `decision.rs:1501-1578`) chỉ nhận `attempt` của task `Integration` và merge SHA, không có danh sách `candidate_attempts` để kiểm tra `attempt_validity` như §5.2 (dòng 201–203) yêu cầu. Nghiêm trọng hơn, `Dispatcher::dispatch_integration` (`dispatcher.rs:731-775`) gọi `manager.auto_integrate()` (`git update-ref`) **trước** khi commit `RecordIntegration`, và `POST /v1/runs/{id}/integration/run` (`http/integration.rs:163-184`) gọi thẳng `auto_integrate()` bỏ qua domain.
     - `POST /v1/commands` (`http/commands.rs:75-88, 126-130`) cho phép gửi thẳng `RecordWorkerResult` tới `runtime.execute()`, bỏ qua pre-commit `observe_snapshot` (§6 dòng 328). Nhánh mặc định `_ => auth.require_control()` ở `authorize_command` (`http/commands.rs:61-95`) sẽ cho phép client `control` gửi lệnh system-only nếu `RecordExternalChange` và `UpdateAttemptFootprint` không được chặn tường minh bằng `403`.
   - **Impact:** Phá vỡ cam kết fencing cứng ("không bao giờ âm thầm ghi đè repo chính"): candidate bị drift vẫn có thể bị promote lên good ref, worker có thể lách race-check qua `/v1/commands`, và hở đặc quyền lệnh system.
   - **Minimal fix:** Thêm `#[serde(default)] candidate_attempts: Vec<AttemptId>` vào `Command::RecordIntegration`, đặt pre-promotion validity gate **trước** `auto_integrate()` ở cả `Dispatcher::dispatch_integration` và `POST /integration/run` (trả `409` nếu có candidate `Uncertain`/`Stale`); chặn `RecordExternalChange` và `UpdateAttemptFootprint` với `403` trong `authorize_command`; và bắt buộc chạy pre-commit `observe_snapshot` trên mọi đường vào `RecordWorkerResult` (hoặc chặn gửi `RecordWorkerResult` trực tiếp qua `/v1/commands`).

3. **[B3] Quy tắc `UnknownFootprint` + tính đơn điệu cứng của `Uncertain` gây báo động giả hàng loạt ở chế độ "Chạy ngay" (`/app`)** — Critical — Blocking: yes
   - **Evidence:** `singleTaskPlan()` (`crates/central-server/web/workspace.js:555-564`) luôn tạo task với `scope: []`, `inputs: []`; `validate_plan` (`plan.rs:127-199`) không bắt buộc điền `scope`. Theo §5.1 (dòng 139–143), khi cả `declared_scope` và `observed_paths` rỗng, mọi dirty edit không liên quan trên IDE lập tức gán `Uncertain(UnknownFootprint)`, không bao giờ hạ về `Valid` kể cả khi worker sau đó chỉ sửa thư mục hoàn toàn khác, và bị fencing cứng ngang `Stale` (§5.2:197–202).
   - **Impact:** Phá vỡ tình huống cốt lõi #1 ở §1 (*"dev sửa file ngoài phạm vi → worker vẫn `Valid`, chạy tiếp không gián đoạn"*), khiến người dùng chế độ "Chạy ngay" bị chặn kết quả liên tục bởi báo động giả.
   - **Minimal fix:** Bổ sung quy tắc trong §5.1: cho phép `Uncertain(UnknownFootprint)` tự giải tỏa về `Valid` khi `observed_paths` xuất hiện (hoặc lúc nộp kết quả) và hoàn toàn không giao với các `touched_paths` đã lưu lẫn `global_config_patterns` (chỉ áp đơn điệu cứng không tự hạ cho `Stale` và `Uncertain(GlobalConfigChanged)`).

4. **[B4] Hợp đồng `Command::RestartStaleAttempt` gây deadlock `resource_claims`, phá vỡ bất biến `CancelAttempt`/`UnknownOutcome`, và thiếu scheduling gates** — Important — Blocking: yes
   - **Evidence:**
     - §5.2 (dòng 167–170) giải phóng `resource_claims` cũ nhưng không có trường `resources: Vec<String>` để claim cho `new_attempt`; `Dispatcher::dispatch_one` (`dispatcher.rs:433-440`) sẽ defer vô hạn mọi task có exclusive resources nếu claim không trỏ về `attempt_id` mới.
     - Chuyển ngay attempt cũ sang `AttemptStatus::Cancelled` trước khi harness xác nhận kill trái với `Command::Stop` (`decision.rs:303`, dùng `Reconciling`) và `Runtime::dispatch_once` (`runtime.rs:569-601`, chỉ ghi `UnknownOutcome` khi `!is_confirmed_terminal`). Nếu lệnh kill thất bại/timeout, hai worker cho cùng task/resource có thể chạy song song mà không bị phát hiện.
     - Thiếu gate cấm restart đối với `UnknownOutcome` (mâu thuẫn §6 dòng 331), `leader_attempts`, run không `Running`, `holds`/`revision_holds`/`budget_gate`, hoặc task đã `Succeeded`.
   - **Impact:** Treo vĩnh viễn các task dùng exclusive resources sau khi bấm nút 1 chạm, và nguy cơ chạy trùng worker khi kill thất bại.
   - **Minimal fix:** Thêm `resources: Vec<String>` vào `RestartStaleAttempt`; bổ sung đủ gate từ chối (`UnknownOutcome`, `leader_attempts`, run không `Running`, `holds`/`revision_holds`/`budget_gate`, task terminal); giữ attempt cũ ở `Reconciling` khi chờ kill xác nhận và chỉ mở dispatch/chuyển claim cho `new_attempt` khi attempt cũ đã `Cancelled` (nếu kill ra `UnknownOutcome` thì giữ nguyên luật cô lập nhánh).

5. **[B5] Bật `auto_cancel_on_stale = true` làm task bị treo vĩnh viễn ở `Running` và mất dấu trên thanh "Cần bạn"** — Important — Blocking: yes
   - **Evidence:** §5.2 (dòng 161) chỉ đẩy `Effect::CancelAttempt` vào outbox. Trong `crates/central-application/src/runtime.rs:569-581`, `CancelAttempt` chỉ đặt `attempt.status = Cancelled` và nhả claims, **không đổi `task.status`**. Trong khi đó `scheduling.rs:164-167` chỉ lập lịch task ở `Pending`/`Ready`, nên task kẹt ở `Running` mãi mãi. Đồng thời §5.6 (dòng 311) chỉ bật thanh `#need` cho attempt **đang sống** bị `Stale`, nên cảnh báo biến mất ngay sau khi bị tự hủy.
   - **Impact:** Tính năng opt-in có hẳn toggle trên `/app` dẫn đến ngõ cụt: worker bị tắt nhưng task treo vô thời hạn, người dùng không thấy cảnh báo lẫn nút chạy lại.
   - **Minimal fix:** Chốt rõ hậu điều kiện khi `auto_cancel_on_stale` hủy xong một attempt (chuyển `Cancelled`): hoặc (a) tự chuyển task về `Ready` để chạy lại sạch trên nền mới (kèm banner/log giải thích lý do drift), hoặc (b) đặt trạng thái rõ ràng chờ người dùng và giữ hiển thị cảnh báo *"Đã tự dừng do drift"* + nút **"Chạy lại trên nền mới"** trên `#need` và Worker card.

## Follow-ups

1. **[F1] Độ chính xác `WorkingTreeDirty`, mốc `base_world`, và tràn ring-buffer 64 (Minor, Blocking: no):** §5.4 so sánh dirty bằng `BTreeSet<String>` sẽ bỏ sót chỉnh sửa lặp trên file đã dirty từ trước và mất `from_dirty` sau restart; nên dùng `BTreeMap<String, String>` (`path -> content_hash/mtime+size`). Khi provision worktree từ `latest_synced_commit` (`dispatcher.rs:1180-1208`), `base_world.head_ref` cần neo đúng theo `worktree.base_commit`. Nếu `recent_external_changes` (64 bản ghi) bị cắt cụt trước `base_world.revision`, `UpdateAttemptFootprint` nên fail-closed sang `Uncertain` thay vì bỏ sót.
2. **[F2] Đánh thức tức thì trên `scan.rs`, phạm vi `attempt_validity`, và tên `DomainError` (Minor, Blocking: no):** `scan.rs:202-218` đang chặn theo `should_tick` 5s nên cần chạy `WorldObserver` trước gate này khi có `scan_notify` từ promotion/sync; bỏ qua `leader_attempts` và `TaskKind::Integration` khi tạo `attempt_validity` để tránh hủy nhầm leader chat; dùng tên `DomainError` khớp `crates/central-domain/src/error.rs` (`InvalidTransition`/`QueueConflict` hoặc định nghĩa variant mới kèm mapping `contracts.rs`).
3. **[F3] Hoàn thiện chi tiết UX `/app` (Minor, Blocking: no):** Bổ sung thứ tự ưu tiên của `#need` (`actionFor` hiện chỉ hiển thị 1 mục — cần bao gồm `StaleCandidate(ExternalDrift)` đang `NeedsAssessment`), hành vi mute tạm lời nhắc `#need` theo `(attempt, detected_at_world)` khi bấm *"Để chạy tiếp"* (vẫn giữ badge đỏ trên card), và vị trí neo cụ thể của toggle `auto_cancel_on_stale` (trong modal Drift hoặc header panel Worker).
4. **[F4] Bổ sung kiểm chứng `/app` và CLI `StaleCandidate` vào §7 (Minor, Blocking: no):** Thêm tiêu chí kiểm tra các luồng UI `/app` ở §5.6 và parity các lệnh CLI `StaleCandidate` sau khi chốt B1.

## Coverage and Resolution

- Theo dõi `WorldRevision` & `ExecutionValidity` tách khỏi `AttemptStatus` → §5.1 → covered
- Phát hiện 3 nguồn drift Git local không báo động giả → §5.1, §5.4 → open (blocked by B3; minor F1, F2)
- Fencing cứng không âm thầm ghi đè repo chính → §5.2, §6 → open (blocked by B2)
- Phân tầng tái sử dụng `VerifyAgain` / `Repair` / `Discard` → §5.2, §5.3, §5.5, §5.6 → open (blocked by B1)
- Nút 1 chạm `RestartStaleAttempt` & opt-in `auto_cancel_on_stale` → §5.2, §5.5, §5.6 → open (blocked by B4, B5)
- Giao diện `/app` và tiêu chí nghiệm thu → §5.6, §7 → partially covered (follow-ups F3, F4)

---

## Differential Re-Review (2026-12-21)

**Mode:** Differential
**Base:** commit `c0999c0` + báo cáo Focused Review ở trên
**Reviewers:** Technical (Senior Rust Architect), Product (Product & UX)

### Verdict: Approved

Toàn bộ 5 Blocking Findings (`B1–B5`) và 4 Follow-ups (`F1–F4`) đã được giải quyết trọn vẹn. Spec khép kín state machine từ `ExternalDrift` đến `Valid`/`Succeeded`, đóng lỗ hổng fencing & trust boundary, loại bỏ báo động giả `UnknownFootprint` ở chế độ "Chạy ngay", thanh toán `Effect::CancelAttempt` an toàn qua `Command::SettleAttemptCancellation`, và có lối thoát rõ ràng khi `auto_cancel_on_stale` chạm trần.

### Resolution Table

- **[B1]** → §1, §5.2, §5.3, §5.5, §5.6 → **resolved** (`RecordDriftReverification`, chặn `ReuseUnchangedEvidence` khi `ExternalDrift`, `seal_live`, 2 nhánh `VerifyAgain`, 1–1 modal/API/CLI, đọc seal mới nhất từ `WorkerResultRecorded` hoặc `DriftReverified`)
- **[B2]** → §5.2, §6, §7.3 → **resolved** (`candidate_attempts` + pre-promotion gate trước `auto_integrate` ở cả dispatcher lẫn `POST /integration/run`, shared pre-commit fencing helper cho mọi đường vào `RecordWorkerResult`, `403` cho các system-only commands)
- **[B3]** → §5.1, §5.2, §7.1, §7.4 → **resolved** (tự giải tỏa `UnknownFootprint → Valid` khi `observed_paths` không giao và ring-buffer nguyên vẹn, fail-closed khi tràn)
- **[B4]** → §5.2, §5.5, §7.1 → **resolved** (thêm `resources`, `PendingStaleRestart`, `Command::SettleAttemptCancellation` qua `execute()` với bất biến không rollback `Cancelled`, fallback an toàn về `Ready`, bổ sung gate `Reconciling`/`Failed`/`pending_stale_restarts`, trạng thái cuối `TaskStatus::Running`)
- **[B5]** → §5.1, §5.2, §5.5, §5.6, §7.1 → **resolved** (chỉ đặt `Blocked` + `drift_blocked_tasks` khi chạm trần `max_auto_restarts_per_task`, `Paused`/hold giữ `Ready`, `RestartStaleAttempt` mở khóa attempt `Cancelled` và reset `auto_restarts_used = 0`, bổ sung `auto_restarts_used`/`drift_blocked`/`drift_source` vào `RunSnapshotV1` và nhánh thứ 3 trong Modal Drift)
- **[F1–F4]** → §5.1, §5.2, §5.4, §5.5, §5.6, §6, §7 → **resolved**
