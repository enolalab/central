# Execution Validity & External Drift — Thiết kế sản phẩm

Trạng thái: **Đã duyệt qua Differential Spec Review (2026-12-21) — sẵn sàng lập kế hoạch triển khai**.
Ngày: 2026-12-21, múi giờ Asia/Bangkok.

## 1. Bối cảnh và giá trị sản phẩm

Central hiện đã có nền móng hiếm gặp cho việc kiểm soát tính đúng đắn khi **kế hoạch thay đổi**: `assess_impact`, `StaleCandidate` và `assess_reuse` trong `crates/central-domain/src/revision.rs`, cơ chế cô lập `UnknownOutcome` + `blocked_by_unknown` trong `crates/central-application/src/recovery.rs`, và `IntegrationQueue` tuần tự theo run trong `crates/central-application/src/integration.rs`.

Tuy nhiên, vẫn còn một khoảng trống lớn trong trải nghiệm sản phẩm hằng ngày: **khi worker đang chạy dài mà repo local thay đổi từ bên ngoài** (người dùng tự commit/pull/chuyển branch, sửa file trực tiếp trên IDE, hoặc một task khác trong cùng run vừa promote/merge), Central hiện chưa:

- Theo dõi xem công việc đang chạy (`in-flight`) còn hợp lệ trên nền hiện tại hay không (`ExecutionValidity`).
- Chặn ghi đè/công nhận kết quả lỗi thời dựa trên trạng thái thế giới bên ngoài (`world fencing`).
- Phân tầng tái sử dụng kết quả bị drift để tránh phải gọi lại LLM làm lại từ đầu khi phần thay đổi có thể áp sạch lên nền mới.

Thiết kế này giải quyết trực tiếp 3 tình huống người dùng thực tế:

1. **Thay đổi không liên quan (kể cả ở chế độ "Chạy ngay" chưa khai báo `scope`):** dev sửa hoặc pull file ngoài phạm vi worker đang làm → worker vẫn **`Valid`** (hoặc tự giải tỏa `UnknownFootprint → Valid` ngay khi có `observed_paths` không giao nhau), chạy tiếp không gián đoạn.
2. **Thay đổi chạm config chung hoặc đụng trực tiếp footprint:** Central gắn nhãn **`Uncertain`** (*Cần kiểm lại*) hoặc **`Stale`** (*Lỗi thời*) ngay trong lúc worker chạy, kích hoạt fencing cứng để không bao giờ âm thầm ghi đè repo chính, đồng thời hiển thị nút 1 chạm **"Dừng & chạy lại trên nền mới"** (và nếu bật opt-in `auto_cancel_on_stale`, tự dừng an toàn qua `Reconciling → Cancelled` rồi tự xếp hàng chạy lại sạch trên nền mới trong giới hạn `max_auto_restarts_per_task`).
3. **Worker làm xong nhưng nền repo đã đổi:** Central thử áp 3-way trong object store của Git; nếu áp sạch → đưa vào `StaleCandidate` với **`VerifyAgain`**:
   - Với task có **`IntegrationSpec`** (có checks máy chạy được): tự áp lên temporary worktree trên nền mới và chạy lại checks tự động (**không gọi lại LLM**).
   - Với task chỉ có **`VerifySpec` văn bản** (mọi task tạo từ `/app` hiện tại): áp diff sạch lên nền mới, cập nhật seal ở `world_revision` hiện tại và giữ task ở `AwaitingVerification` chờ verifier độc lập/người dùng duyệt (**không gọi lại LLM làm lại từ đầu**).
   - Chỉ chuyển sang **`Repair`** kèm handover khi có xung đột thật sự.

## 2. Mục tiêu, ngoài phạm vi và bất biến giữ nguyên

### Mục tiêu

- Theo dõi `WorldRevision` và `ExecutionValidity` tách biệt hoàn toàn với `AttemptStatus` (chỉ áp dụng cho worker implementation/repair attempts — bỏ qua `leader_attempts` và `TaskKind::Integration`).
- Phát hiện 3 nguồn drift trên Git local: `HEAD` đổi (`commit`/`pull`/`checkout`/`rebase`/`reset`), task khác promote/merge trong cùng run (`SiblingPromotion`), và thay đổi chưa commit (`WorkingTreeDirty`) của dev — theo dõi digest nội dung/metadata theo từng file để bắt cả sửa lặp trên file đã dirty, có lọc theo footprint và file cấu hình gốc để tránh báo động giả.
- Áp đặt fencing cứng tại cả 3 điểm: `RecordWorkerResult` (qua mọi đường vào kể cả `/v1/commands`), `SubmitVerification`, và pre-promotion gate + `RecordIntegration` (kể cả `POST /integration/run`).
- Phân tầng tái sử dụng thông minh cho kết quả bị fence (`Valid` / `VerifyAgain` [2 nhánh trung thực] / `Repair` / `Discard`), khép kín hoàn toàn state machine từ `StaleCandidate` về `Valid`/`Succeeded`.
- Phơi bày trạng thái validity và các hành động 1 chạm 1–1 qua Public API v1, SSE, CLI và giao diện `/app`.

### Ngoài phạm vi (tách spec riêng)

- **Evidence-Guided Crash Recovery / Auto-Probe cho `UnknownOutcome`** (tách thành spec tiếp theo).
- **Adapter thực thi cho nguồn sự kiện ngoài Git** (webhook, HTTP API, DB, CI/CD) — spec này chỉ trừu tượng hóa sẵn ở tầng domain (`ChangeSource::External(String)`) và port `WorldObserver`.
- **OS Filesystem Watcher (`notify` crate)** — có thể bổ sung về sau như một nguồn đánh thức `scan_notify` mà không phải sửa domain.
- **Thay đổi schema bắt buộc** của `PlanDocumentV1` hoặc struct `Attempt`.

### Bất biến giữ nguyên

- `central-domain` thuần túy, không I/O, tất định theo đầu vào.
- Giữ nguyên cấu trúc `Attempt`; mọi dữ liệu mới nằm ở các sidecar map/field có `#[serde(default)]` trên `RunState`.
- Tương thích ngược 100% khi decode/replay snapshot và event log cũ.
- Mặc định **không bao giờ** tự hủy worker im lặng khi bị `Stale` (`auto_cancel_on_stale = false`); khi người dùng chủ động bật opt-in, việc hủy vẫn phải tuân thủ bất biến `Reconciling → Cancelled/UnknownOutcome` trước khi giải phóng claims hay chạy lại.
- Mọi thao tác quan sát drift và probe merge đều **chỉ đọc** (argv-only, empty owned hooks dir), tuyệt đối không chạm hay làm bẩn working tree chính của người dùng.
- Không một `StaleCandidate(ExternalDrift)` nào được phép bỏ qua fencing qua `AssessReuse(ReuseUnchangedEvidence)`.

## 3. Quyết định đã chốt với user

| # | Câu hỏi | Quyết định |
|---|---|---|
| 1 | Phạm vi spec | Tách riêng: làm **Execution Validity & External Drift** trước; Crash Recovery / Auto-Probe để spec sau. |
| 2 | Biên thế giới bên ngoài | Thực thi trên **Git/Workspace local**, nhưng thiết kế domain và port trung lập để sau cắm thêm nguồn ngoài mà không viết lại domain. |
| 3 | Phản ứng khi in-flight `Stale` | Mặc định: **Cảnh báo tức thì + Fencing cứng + nút 1 chạm "Dừng & chạy lại trên nền mới"**. Opt-in `auto_cancel_on_stale = true`: hủy qua `Reconciling → Cancelled` rồi **tự chuyển task về `Ready` để chạy lại sạch trên nền mới** (có trần `max_auto_restarts_per_task`, mặc định `2`). |
| 4 | Nguồn drift trên repo local | Theo dõi **cả 3**: `HEAD` đổi, sibling promote/merge, và dirty edits chưa commit của dev — lọc chặt theo footprint + file cấu hình gốc để tránh báo động giả. |
| 5 | Chính sách tái sử dụng khi bị fence | **Phân tầng thông minh**: ngoài footprint → giữ `Valid` (và tự giải tỏa `UnknownFootprint` khi `observed_paths` không giao nhau); `ApplyProbe::Clean` → `VerifyAgain` (có `IntegrationSpec` thì tự chạy checks không gọi LLM; chỉ có `VerifySpec` văn bản thì áp diff sạch lên nền mới và giữ `AwaitingVerification` chờ verifier/user duyệt); xung đột thật sự → `Repair` kèm handover. |

## 4. Phương án kiến trúc đã chọn

**Đã chọn — Phương án A: Domain-owned `WorldRevision` + Pure `classify_drift` + `WorldObserver` trong `scan.rs`.**

- `central-domain` sở hữu trạng thái `WorldRevision`, `WorldSnapshot`, `AttemptValidityRecord`, hàm thuần `classify_drift`, và luật fencing trong `decide()`.
- `central-application` khai báo port `WorldObserver` và điều phối luồng phân tầng tái sử dụng (`recommend_drift_reuse`), pre-commit fencing helper cho `RecordWorkerResult`, và pre-promotion gate cho integration.
- `central-infrastructure` cài đặt `GitWorldObserver` dựa trên wrapper `workspace::git::Git` sẵn có.
- `central-server` gọi observer trong vòng lặp `scan.rs` (mặc định 5s/lần; riêng khi đánh thức bởi `scan_notify` sau `SiblingPromotion` hoặc `ManualSync` thì chạy **trước** gate `should_tick` để phát hiện tức thì).

**Lý do loại các phương án khác:**

- **Phương án B (dùng `notify` crate ngay từ v1):** phát hiện <1s nhưng tăng đáng kể độ phức tạp và rủi ro nhiễu đa nền tảng (Windows vs Linux, file tạm của IDE, `target/`/`node_modules/`, event storm khi `cargo build`/`git checkout`), trong khi vẫn cần Git để tính `HEAD` và diff chuẩn. Có thể cắm thêm sau làm bộ đánh thức `scan_notify` trên nền Phương án A.
- **Phương án C (fencing nhẹ ở tầng application, không đưa vào domain):** ít sửa domain nhưng phá vỡ nguyên tắc lõi của Central (domain sở hữu trạng thái & event journal), không replay/audit được lịch sử đổi validity, và khó đẩy trạng thái chuẩn ra API/SSE/UI.

## 5. Thiết kế chi tiết

### 5.1 Mô hình Domain & thuật toán `classify_drift`

Tạo module thuần mới `crates/central-domain/src/validity.rs` và bổ sung các field `#[serde(default)]` vào `RunState` trong `crates/central-domain/src/run.rs`.

#### Các kiểu dữ liệu

- **`WorldRevision(pub u64)`**: bộ đếm đơn điệu (mặc định `0`), tăng thêm `1` mỗi khi có thay đổi thực sự được ghi nhận; đồng thời đóng vai trò fencing token.
- **`WorldSnapshot`**:
  - `revision: WorldRevision`
  - `source_kind: String` (với Git local là `"git"`)
  - `head_ref: String` (commit SHA hoặc chuỗi rỗng nếu unborn HEAD; khi provision worktree từ `latest_synced_commit`, `base_world.head_ref` được neo đúng theo `worktree.base_commit`)
  - `dirty_fingerprint: String` (SHA-256 của bản đồ `dirty_digests` đã sắp xếp ổn định)
  - `#[serde(default)] dirty_digests: BTreeMap<String, String>` (bản đồ `path -> digest` với `digest` là SHA-256 nội dung file hoặc `status:size:mtime`, giúp phát hiện cả chỉnh sửa lặp trên cùng một file đã dirty và giữ nguyên sau restart daemon)
  - `observed_at: Timestamp`
- **`ChangeSource`**:
  - `RepositoryHead` — `HEAD` đổi (commit, pull, checkout, rebase, reset)
  - `WorkingTreeDirty` — dev sửa/thêm/xóa file chưa commit trong working tree chính
  - `SiblingPromotion` — task khác trong cùng run vừa promote/merge thành công
  - `ManualSync` — kích hoạt từ `POST /v1/runs/{id}/sync`
  - `External(String)` — dự phòng cho nguồn ngoài Git sau này
- **`ExternalChange`**:
  - `world_revision: WorldRevision` (do domain gán khi commit `RecordExternalChange`)
  - `source: ChangeSource`
  - `from_fingerprint: String`
  - `to_fingerprint: String`
  - `touched_paths: BTreeSet<String>` (đã chuẩn hóa POSIX `/`, bỏ tiền tố `./`)
  - `at: Timestamp`
- **`ResourceFootprint`**:
  - `declared_scope: Vec<String>` — khởi tạo từ `PlanTaskV1.scope` gộp với `PlanTaskV1.inputs`
  - `observed_paths: BTreeSet<String>` — đường dẫn thực tế attempt đã đọc/ghi (cập nhật từ worktree diff / observations)
- **`DriftReason`**:
  - `DirectPathOverlap`
  - `SiblingPromotionOverlap`
  - `GlobalConfigChanged`
  - `UnknownFootprint`
- **`ExecutionValidity`** (tách biệt hoàn toàn với `AttemptStatus`):
  - `Valid`
  - `Uncertain { reason: DriftReason, source: ChangeSource, drifted_paths: Vec<String>, detected_at_world: WorldRevision }`
  - `Stale { reason: DriftReason, source: ChangeSource, drifted_paths: Vec<String>, detected_at_world: WorldRevision }`
- **`AttemptValidityRecord`** (chỉ tạo cho worker implementation/repair attempts — **không** tạo cho `state.leader_attempts` và `TaskKind::Integration`):
  - `base_world: WorldSnapshot`
  - `footprint: ResourceFootprint`
  - `validity: ExecutionValidity`
  - `auto_cancel_requested: bool`
- **`PendingStaleRestart`** (lưu yêu cầu restart khi attempt cũ đang ở `Reconciling` chờ harness xác nhận hủy):
  - `new_attempt: AttemptId`
  - `handover_input: String`
  - `resources: Vec<String>`
  - `max_parallel: usize`
  - `requested_by: ActorId`
- **`DriftPolicy`**:
  - `auto_cancel_on_stale: bool` (mặc định `false`)
  - `#[serde(default = "default_max_auto_restarts")] max_auto_restarts_per_task: u8` (mặc định `2` — tránh vòng lặp tự hủy vô hạn khi dev sửa file liên tục)
  - `global_config_patterns: Vec<String>` — mặc định gồm:
    `Cargo.toml`, `Cargo.lock`, `package.json`, `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `pyproject.toml`, `poetry.lock`, `go.mod`, `go.sum`, `.env*`.

#### Các field bổ sung trên `RunState` (đều `#[serde(default)]`)

- `world_state: Option<WorldSnapshot>`
- `world_revision: WorldRevision`
- `drift_policy: DriftPolicy`
- `attempt_validity: BTreeMap<AttemptId, AttemptValidityRecord>`
- `recent_external_changes: Vec<ExternalChange>` (ring-buffer tối đa `64` bản ghi gần nhất để đối chiếu lại khi footprint mở rộng)
- `oldest_retained_world_revision: WorldRevision` (cập nhật mỗi khi evict bản ghi cũ khỏi `recent_external_changes`, dùng để nhận biết tràn lịch sử và fail-closed)
- `pending_stale_restarts: BTreeMap<AttemptId, PendingStaleRestart>`
- `auto_restarts_used: BTreeMap<TaskId, u8>`
- `drift_blocked_tasks: BTreeSet<TaskId>` (đánh dấu các task bị đẩy sang `TaskStatus::Blocked` do chạm trần `max_auto_restarts_per_task`, phân biệt rạch ròi với `Blocked` do verification)

#### Thuật toán thuần `classify_drift(record, change, policy) -> ExecutionValidity`

Thứ tự đánh giá cố định (đường dẫn đều được chuẩn hóa POSIX `/`, bỏ `./`, không phân biệt dấu `/` cuối ở prefix thư mục):

1. Nếu `change.touched_paths` rỗng → giữ nguyên `record.validity`.
2. **Giao trực tiếp:** nếu tồn tại `p ∈ change.touched_paths` khớp exact path hoặc nằm dưới directory prefix của bất kỳ mục nào trong `record.footprint.observed_paths` hoặc `record.footprint.declared_scope`:
   - `reason = SiblingPromotionOverlap` nếu `change.source == ChangeSource::SiblingPromotion`, ngược lại `DirectPathOverlap`.
   - Trả về `ExecutionValidity::Stale { reason, drifted_paths: matched, detected_at_world }`.
3. **Chạm file cấu hình gốc:** nếu tồn tại `p ∈ change.touched_paths` khớp `policy.global_config_patterns` (so khớp basename hoặc glob đơn giản như `.env*`):
   - Trả về `ExecutionValidity::Uncertain { reason: GlobalConfigChanged, drifted_paths: matched, detected_at_world }`.
4. **Không rõ footprint:** nếu cả `declared_scope` lẫn `observed_paths` đều rỗng:
   - Trả về `ExecutionValidity::Uncertain { reason: UnknownFootprint, drifted_paths: change.touched_paths (sorted), detected_at_world }`.
5. **Ngoài phạm vi:** giữ nguyên `record.validity` (mặc định `Valid`).

#### Tính đơn điệu và tự giải tỏa `UnknownFootprint` (chống báo động giả ở chế độ "Chạy ngay")

- **`Stale`** và **`Uncertain(GlobalConfigChanged)`** là **đơn điệu cứng**: không bao giờ tự hạ cấp (kể cả khi dev revert lại file dirty); chỉ quay lại `Valid` khi tạo attempt mới hoặc commit `RecordDriftReverification` trên `world_revision` hiện tại.
- **`Uncertain(UnknownFootprint)`** được phép **tự giải tỏa về `Valid`** khi `record.footprint.observed_paths` trở nên khác rỗng (qua `UpdateAttemptFootprint` hoặc bước pre-check ngay trước `RecordWorkerResult`) **nếu và chỉ nếu**:
  1. Ring-buffer **không bị cắt cụt** kể từ `base_world.revision` (`state.oldest_retained_world_revision <= record.base_world.revision`; nếu bị cắt cụt → **fail-closed**, giữ nguyên `Uncertain`).
  2. Không có bất kỳ bản ghi nào trong `recent_external_changes` với `change.world_revision > record.base_world.revision` có `touched_paths` giao với `observed_paths` hoặc khớp `global_config_patterns`.
- Khi tự giải tỏa, domain phát `Event::AttemptValidityChanged { from: Uncertain, to: Valid, reason: UnknownFootprint, ... }`. Nhờ vậy chế độ **"Chạy ngay"** (`scope: []`, `inputs: []`) không bị báo động giả khi dev sửa file không liên quan trên IDE.

### 5.2 Commands, Events, Fencing & mở rộng `StaleCandidate`

Cập nhật `crates/central-domain/src/command.rs`, `event.rs`, `decision.rs`, `error.rs`, và `revision.rs`.

**Quy ước lỗi domain:** bổ sung `DomainError::StaleTarget(String)` trong `crates/central-domain/src/error.rs` và ánh xạ tường minh sang HTTP `409` mã `"stale_target"` trong `crates/central-application/src/contracts.rs` (các lỗi sai trạng thái/cổng tiếp tục dùng `DomainError::InvalidTransition` hoặc `DomainError::QueueConflict` sẵn có).

#### Commands

- **`Command::StartDispatch`** (mở rộng, tương thích ngược):
  - Thêm `#[serde(default)] base_world: Option<WorldSnapshot>`
  - Thêm `#[serde(default)] declared_scope: Vec<String>`
  - **Phạm vi:** chỉ tạo `AttemptValidityRecord` (ban đầu `Valid`) cho worker implementation/repair attempts; **bỏ qua** `state.leader_attempts` và `TaskKind::Integration`.
  - Khi worktree của attempt được provision từ `latest_synced_commit`, `base_world.head_ref` được neo đúng theo `worktree.base_commit`. Nếu `state.world_state` đã tiến vượt `base_world` ngay tại thời điểm dispatch, domain lập tức replay các `recent_external_changes` có `world_revision > base_world.revision` (hoặc đánh dấu `Uncertain` nếu ring-buffer đã tràn).
  - Nếu cả `base_world` lẫn `RunState.world_state` đều `None` (envelope cũ hoặc repo không phải Git), chưa tạo record và bỏ qua fencing ngoài Git cho attempt đó.
- **`Command::RecordExternalChange { snapshot, change }`** *(System-only — bị từ chối `403` trên `POST /v1/commands`)*:
  - Tăng `RunState.world_revision` lên `rev + 1`, gán `snapshot.revision = new_rev` và `change.world_revision = new_rev`, cập nhật `RunState.world_state = Some(snapshot)`, đẩy `change` vào `RunState.recent_external_changes` (giữ tối đa `64` bản ghi; khi evict bản ghi cũ nhất thì cập nhật `oldest_retained_world_revision = first_retained.world_revision`).
  - Chạy `classify_drift` cho mọi worker attempt có entry trong `attempt_validity` và đang chưa kết thúc (`Queued`, `Dispatching`, `Running`, `WaitingForApproval`, `WaitingForInput`) hoặc gắn với task đang `AwaitingVerification`.
  - Phát `Event::WorldStateObserved { run_id, world_revision, source_kind, head_ref, dirty_fingerprint, touched_paths_count, at }`.
  - Với mỗi attempt đổi độ hợp lệ, phát `Event::AttemptValidityChanged { run_id, attempt_id, from, to, reason, drifted_paths, world_revision, at }`.
  - Nếu `drift_policy.auto_cancel_on_stale == true`, attempt vừa chuyển sang `Stale`, chưa đặt `auto_cancel_requested`, và đang sống (`Dispatching`/`Running`/`WaitingForApproval`/`WaitingForInput`): chuyển attempt sang **`AttemptStatus::Reconciling`** (giữ nguyên `resource_claims` cho đến khi xác nhận kill), đặt `auto_cancel_requested = true`, và phát `Effect::CancelAttempt` vào outbox.
  - **Hậu điều kiện khi `CancelAttempt` hoàn tất (thực thi qua `Command::SettleAttemptCancellation`, không dùng `replace_state`):**
    - Xem hợp đồng chi tiết tại `Command::SettleAttemptCancellation` bên dưới.
    - Tóm tắt: khi xác nhận `Cancelled`, nếu `auto_restarts_used[task] < drift_policy.max_auto_restarts_per_task` thì **luôn** chuyển `task.status = TaskStatus::Ready` (kể cả khi run đang `Paused`/hold — scheduler tự chờ `Resume`/unhold) và phát `Event::TaskReopenedForDrift`; **chỉ khi thực sự chạm trần** mới đặt `task.status = TaskStatus::Blocked`, thêm `task` vào `drift_blocked_tasks`, và phát `Event::TaskDriftAutoRestartCapped`.
    - Nếu `CancelAttempt` thất bại/timeout → chuyển `UnknownOutcome` và tuân theo luật `blocked_by_unknown`.
- **`Command::SettleAttemptCancellation { attempt, cancelled: bool }`** *(System-only — bị từ chối `403` trên `POST /v1/commands`)*:
  - Được `Runtime::dispatch_once` gọi qua `execute()` (thay cho `store.replace_state`) mỗi khi `Effect::CancelAttempt` trả kết quả, để mọi thay đổi trạng thái đều đi qua `central_domain::decide()` và ghi event bền vững + SSE.
  - **Bất biến không rollback việc hủy:** khi `cancelled == true`, domain **luôn** commit `attempt.status = AttemptStatus::Cancelled` và giải phóng `resource_claims` của attempt đó (không bao giờ trả `Err` làm mất trạng thái `Cancelled` hay treo `Reconciling`).
  - Nếu `pending_stale_restarts` có mục cho `attempt`: tiêu thụ mục đó. Nếu toàn bộ scheduling gate đang mở (`state.control == RunControl::Running`, không `holds`/`revision_holds`/`budget_gate`, còn chỗ `max_parallel`) → nguyên tử xếp hàng `new_attempt` với `resources`, `attempt_predecessor[new_attempt] = attempt`, đặt **`task.status = TaskStatus::Running`**, và phát `Event::StaleAttemptRestarted`. Nếu bất kỳ gate nào vừa đóng trong lúc chờ kill (`max_parallel` đầy, `Paused`, `holds`, `budget_gate`) → fallback an toàn đặt `task.status = TaskStatus::Ready` để scheduler tự chạy sau, **tuyệt đối không trả `Err`**.
  - Ngược lại, nếu `attempt_validity[attempt].auto_cancel_requested == true`:
    - Nếu `auto_restarts_used[task] < drift_policy.max_auto_restarts_per_task`: tăng `auto_restarts_used[task]` lên `1`, chuyển **`task.status = TaskStatus::Ready`** (scheduler tự chờ nếu run đang `Paused`/hold), và phát `Event::TaskReopenedForDrift { run_id, task_id, cancelled_attempt, world_revision, drifted_paths, at }`.
    - **Chỉ khi chạm trần** (`auto_restarts_used[task] >= drift_policy.max_auto_restarts_per_task`): đặt `task.status = TaskStatus::Blocked`, thêm `task` vào `drift_blocked_tasks`, và phát `Event::TaskDriftAutoRestartCapped { run_id, task_id, cancelled_attempt, world_revision, at }`.
  - Khi `cancelled == false` (hủy thất bại/timeout): chuyển `attempt` sang `AttemptStatus::UnknownOutcome`, xóa `pending_stale_restarts[attempt]` nếu có, giữ nguyên `resource_claims` (`blocked_by_unknown`).
- **`Command::UpdateAttemptFootprint { attempt, observed_paths }`** *(System-only — bị từ chối `403` trên `POST /v1/commands`)*:
  - Hợp append-only `observed_paths` (chuẩn hóa POSIX `/`) vào `attempt_validity[attempt].footprint.observed_paths`.
  - Nếu có đường dẫn mới và `world_revision > base_world.revision`:
    - Nếu `oldest_retained_world_revision > base_world.revision` → fail-closed (giữ `Uncertain` hoặc nâng lên `Stale` nếu trùng bản ghi còn giữ).
    - Ngược lại, đánh giá lại trên toàn bộ `recent_external_changes` thỏa `change.world_revision > base_world.revision` — có thể nâng `Uncertain → Stale` khi trùng file, **hoặc** tự giải tỏa `Uncertain(UnknownFootprint) → Valid` nếu không trùng và không chạm `global_config_patterns`.
- **`Command::SetDriftPolicy { policy }`** *(User actor)*:
  - Kiểm tra `global_config_patterns` không chứa pattern rỗng và `max_auto_restarts_per_task <= 10`; cập nhật `RunState.drift_policy`; phát `Event::DriftPolicySet { run_id, auto_cancel_on_stale, max_auto_restarts_per_task, pattern_count, by, at }`.
- **`Command::RestartStaleAttempt { attempt, new_attempt, handover_input, resources, max_parallel }`** *(User actor)*:
  - **Gate từ chối bắt buộc:** từ chối nếu `attempt` không tồn tại, `attempt.status` thuộc `{UnknownOutcome, Reconciling, Failed}`, `pending_stale_restarts.contains_key(&attempt)`, `attempt` thuộc `leader_attempts`, `task.kind == TaskKind::Integration`, `task.status` là terminal (`Succeeded`/`Cancelled`), `state.control != RunControl::Running`, bị `holds`/`revision_holds`/`budget_gate`, hoặc `validity == Valid` (chỉ áp dụng khi `Stale` hoặc `Uncertain`). Từ chối `AttemptStatus::Cancelled` **trừ trường hợp** gỡ khóa task chạm trần (`task.status == TaskStatus::Blocked && drift_blocked_tasks.contains(&task) && attempt_validity[attempt].auto_cancel_requested == true`).
  - **Nếu `attempt` đang sống (`Dispatching`/`Running`/`WaitingForApproval`/`WaitingForInput`):** chuyển `attempt` sang **`AttemptStatus::Reconciling`**, giữ nguyên `resource_claims` trên `attempt`, lưu `PendingStaleRestart { new_attempt, handover_input, resources, max_parallel, requested_by }`, phát `Effect::CancelAttempt`. **Chỉ khi** `Command::SettleAttemptCancellation { cancelled: true }` được commit, domain mới giải phóng claim cũ và nguyên tử xếp hàng `new_attempt` (hoặc fallback `Ready` nếu gate vừa đóng).
  - **Nếu `attempt` đã `Completed` (fenced `StaleCandidate(ExternalDrift)`), `Queued` (chưa từng dispatch), hoặc `Cancelled` của task đang `drift_blocked`:** đánh dấu supersede/cancel ngay (nếu có `stale_candidates[attempt]` thì đặt `reuse = ReuseDecision::Discard` để `#need` và `reverify_first` giải tỏa ngay), giải phóng claims nếu có, đặt lại `auto_restarts_used[task] = 0` và xóa `task` khỏi `drift_blocked_tasks` (nếu đang bị chặn trần), nguyên tử xếp hàng `new_attempt` với `resources` + `attempt_predecessor[new_attempt] = attempt`, và đặt trạng thái cuối **`task.status = TaskStatus::Running`** (khớp `decision.rs` / `dispatcher.rs`).
  - Phát `Event::StaleAttemptRestarted { run_id, task, old_attempt, new_attempt, world_revision, by, at }`.
- **`Command::RecordDriftReverification { attempt, world_revision, candidate_hash, candidate_commit, check_evidence }`** *(System-only — chỉ gọi qua endpoint `/stale/{attempt}/reverify`, bị từ chối `403` trên `POST /v1/commands`)*:
  - Từ chối bằng `DomainError::StaleTarget` (`409`) nếu `world_revision != state.world_revision`, hoặc `stale_candidates[attempt]` không tồn tại hay không mang `StaleReason::ExternalDrift`.
  - Cập nhật `attempt_validity[attempt]` về `Valid` và re-anchor `base_world` sang `state.world_state` hiện tại.
  - Cập nhật `stale_candidates[attempt].reuse = ReuseDecision::VerifyAgain`, lưu `verified_against` theo `world_revision` hiện tại và `candidate_commit` mới (nếu có).
  - Giữ `task.status == TaskStatus::AwaitingVerification` để bước `SubmitVerification(Pass)` kế tiếp hoàn tất hợp lệ; `Runtime::submit_verdict` đọc seal mới nhất từ `Event::WorkerResultRecorded` hoặc `Event::DriftReverified` (nếu có) để `candidate_hash` sau re-verify luôn đối chiếu khớp `verdict.subject_hash`.
  - Phát `Event::DriftReverified { run_id, task_id, attempt_id, world_revision, candidate_hash, check_evidence, at }`.

#### Mở rộng `StaleCandidate` (`crates/central-domain/src/revision.rs`)

Thêm `StaleReason`, `ApplyProbeSummary`, và các field `#[serde(default)]` trên `StaleCandidate`:

```rust
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StaleReason {
    #[default]
    PlanSuperseded,
    ExternalDrift {
        base_world: WorldRevision,
        detected_at_world: WorldRevision,
        drifted_paths: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApplyProbeSummary {
    Clean { merged_tree: String },
    Conflict { paths: Vec<String> },
    Unavailable { reason: String },
}
```

Các field bổ sung trên `StaleCandidate` (đều `#[serde(default)]`):
- `pub reason: StaleReason` (mặc định `PlanSuperseded` cho snapshot cũ)
- `pub candidate_commit: Option<String>`
- `pub last_probe: Option<ApplyProbeSummary>`
- `pub last_probe_world: Option<WorldRevision>`

**Đóng đường bypass `AssessReuse(ReuseUnchangedEvidence)`:** trong `decide()` tại `Command::AssessReuse`, **từ chối** `ReuseDecision::ReuseUnchangedEvidence` bằng `DomainError::InvalidTransition` (`409`) nếu `candidate.reason` là `StaleReason::ExternalDrift`. Kết quả bị drift chỉ có thể đi qua `VerifyAgain` (`RecordDriftReverification`), `Repair`, hoặc `Discard`.

#### Luật Fencing cứng trong `decide()` và tầng Application

1. **Tại `Command::RecordWorkerResult` (qua MỌI đường vào: `/results`, MCP `report_result`, và `POST /v1/commands`):**
   - Tất cả đi qua **một helper chung ở tầng application** trước khi vào `decide()`: (a) gọi `observe_snapshot` + `RecordExternalChange` nếu repo có drift mới, (b) gọi `observed_worktree_paths` + `UpdateAttemptFootprint` để `UnknownFootprint` có đủ dữ liệu tự giải tỏa hoặc nâng `Stale`, và (c) gọi `WorkspaceManager::seal_live(attempt)` (khi attempt có Git worktree; scratch không có worktree → `None`) để lấy `candidate_commit`.
   - Trong `decide()`: kiểm tra cả `attempt.plan_hash == active_plan` và `attempt_validity.get(&attempt)`.
     - Nếu `Valid` (hoặc không có entry vì snapshot cũ / non-git): đi luồng bình thường (`Completed`, `task.status = AwaitingVerification`, phát `WorkerResultRecorded`).
     - Nếu `Uncertain` hoặc `Stale`: chuyển `attempt.status = Completed`, **vẫn đặt `task.status = TaskStatus::AwaitingVerification` và phát `WorkerResultRecorded`** (giữ tương thích cho `submit_verdict`, `AssessReuse(Repair|Discard)`, `reverify_first`), **đồng thời** tạo `StaleCandidate` (`reuse: NeedsAssessment`, `reason: StaleReason::ExternalDrift`, `candidate_commit`) và phát `Event::StaleCandidateRecorded`. Nhờ đó `SubmitVerification(Pass)` và `RecordIntegration` bị khóa cứng cho đến khi `RecordDriftReverification` xác nhận trên `world_revision` hiện tại.
2. **Tại `Command::SubmitVerification`:**
   - Khi `report.outcome == VerificationOutcome::Pass`, kiểm tra lại `attempt_validity.get(&attempt)`.
   - Nếu attempt đang ở `Uncertain` hoặc `Stale`: từ chối bằng `DomainError::StaleTarget` (HTTP `409 stale_target`). Không bao giờ cho phép chuyển task sang `Succeeded`.
3. **Tại `Command::RecordIntegration` và pre-promotion gate:**
   - Thêm `#[serde(default)] candidate_attempts: Vec<AttemptId>` vào `Command::RecordIntegration` để `decide()` kiểm tra không có candidate attempt nào đang `Uncertain` hoặc `Stale` (từ chối bằng `DomainError::StaleTarget`).
   - Quan trọng hơn: đặt **pre-promotion validity gate TRƯỚC `manager.auto_integrate()` (`git update-ref`)** ở **cả hai** nơi: `Dispatcher::dispatch_integration` và `POST /v1/runs/{id}/integration/run`. Nếu bất kỳ candidate attempt nào đang `Uncertain` hoặc `Stale`, trả `409 stale_target` **trước khi chạm bất kỳ Git ref nào**.
   - Ngay sau khi `IntegrationPromoted` commit thành công, tầng application đẩy `RecordExternalChange` với `ChangeSource::SiblingPromotion` (đánh thức sớm qua `scan_notify`) để mọi attempt song song khác trong cùng run được phân loại drift tức thì.
4. **Khóa `authorize_command` (`crates/central-server/src/http/commands.rs`):**
   - Liệt kê tường minh `RecordExternalChange`, `UpdateAttemptFootprint`, `RecordDriftReverification`, và `SettleAttemptCancellation` vào danh sách **system-only trả `403 Forbidden`** (tuyệt đối không rơi xuống nhánh mặc định `_ => auth.require_control()`).

### 5.3 Port `WorldObserver` & 2 nhánh `VerifyAgain`

Tạo port `crates/central-application/src/ports/drift.rs` và module logic `crates/central-application/src/validity.rs`.

#### Trait `WorldObserver`

- `observe_snapshot(&self, repo: &Path) -> Result<ObservedWorld, AppError>` — trả về `ObservedWorld { snapshot: WorldSnapshot (chưa gán revision), dirty_digests: BTreeMap<String, String> }`.
- `diff_paths(&self, repo: &Path, from_head: &str, to_head: &str, from_dirty: &BTreeMap<String, String>, to_dirty: &BTreeMap<String, String>) -> Result<BTreeSet<String>, AppError>` — hợp các file đổi giữa hai commit `HEAD` và mọi file có mặt/biến mất/đổi digest giữa `from_dirty` và `to_dirty`.
- `observed_worktree_paths(&self, worktree: &Path, base_commit: &str) -> Result<BTreeSet<String>, AppError>` — thu thập danh sách file attempt đã chạm/sửa trong worktree riêng.
- `probe_clean_apply(&self, repo: &Path, base_commit: &str, candidate_commit: &str, target_head: &str) -> Result<ApplyProbe, AppError>` — kiểm tra khả năng áp diff 3-way mà không mutate working tree chính.

```rust
pub enum ApplyProbe {
    Clean { merged_tree: String },
    Conflict { paths: Vec<String> },
    Unavailable { reason: String },
}
```

#### Thời điểm chạy `probe_clean_apply`

- Tự động chạy **ngay khi ghi nhận `StaleCandidate(ExternalDrift)`** (nếu `candidate_commit` là `Some`; attempt chạy scratch không có worktree → lưu `ApplyProbeSummary::Unavailable { reason: "no_git_worktree" }`) và cache vào `last_probe` + `last_probe_world`.
- Tự động chạy lại khi mở `POST /v1/runs/{id}/stale/{attempt}/reverify` (hoặc khi `world_revision` đã thay đổi so với `last_probe_world`) để đảm bảo kết quả probe luôn tươi.

#### Phân tầng tái sử dụng (`recommend_drift_reuse`) — 2 nhánh `VerifyAgain` trung thực

Khi `StaleCandidate` mang `StaleReason::ExternalDrift`:

- **`ApplyProbe::Clean` → `ReuseDecision::VerifyAgain`:**
  1. **Task có `IntegrationSpec` (checks máy chạy được):** áp `merged_tree`/candidate lên một temporary integration worktree trên `target_head` hiện tại → chạy lại bộ checks đã duyệt (**không gọi lại LLM**) → nếu pass toàn bộ, commit `RecordDriftReverification` (kèm `check_evidence`) đưa validity về `Valid`; nếu check fail → chuyển khuyến nghị sang `Repair`.
  2. **Task chỉ có `VerifySpec` văn bản (mọi task tạo từ `/app` hiện tại):** áp diff sạch lên nền mới để tạo commit/candidate trên `target_head` → commit `RecordDriftReverification` (cập nhật binding sang `world_revision` hiện tại, đưa validity về `Valid`) → giữ task ở `AwaitingVerification` chờ verifier độc lập hoặc người dùng chấm verdict (**không gọi lại LLM để làm lại từ đầu**).
- **`ApplyProbe::Conflict` → `ReuseDecision::Repair`:** sinh handover gồm diff cũ của worker + tóm tắt diff mới trên nền chính ở đúng các file xung đột để mở attempt sửa nhanh.
- **`ApplyProbe::Unavailable`:** fallback sang tạo temporary worktree và áp diff/checks (nếu apply lỗi hoặc không có worktree thì khuyến nghị `Repair` / chạy lại kèm handover).
- **Task đã bị xóa hoặc người dùng từ chối → `ReuseDecision::Discard`.**

### 5.4 `GitWorldObserver`, tích hợp `scan.rs` & chống nhiễu

Tạo `crates/central-infrastructure/src/workspace/git_observer.rs`, xây trực tiếp trên `workspace::git::Git` sẵn có (argv-only, owned empty `core.hooksPath`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0`, timeout 60s, tuyệt đối chỉ đọc).

#### Triển khai các lệnh Git

- **`observe_snapshot(repo)`:**
  - `git rev-parse HEAD` → `head_ref` (nếu repo unborn chưa có commit, trả `head_ref = ""` thay vì lỗi).
  - `git status --porcelain=v1 -z --untracked-files=normal` → tách danh sách đường dẫn (xử lý chuẩn bản ghi rename `R`/`C` có 2 đường dẫn trong định dạng `-z`), chuẩn hóa POSIX `/`. Với từng file dirty/untracked còn tồn tại (file không quá ngưỡng kích thước an toàn, ví dụ 4 MB), tính SHA-256 nội dung; nếu vượt ngưỡng hoặc không đọc được (symlink/binary đặc biệt), dùng digest `status:size:mtime_ns`. Ghi vào `dirty_digests` (`BTreeMap<String, String>`) và băm toàn map thành `dirty_fingerprint`.
- **`diff_paths(repo, from_head, to_head, from_dirty, to_dirty)`:**
  - Nếu `from_head != to_head` và cả hai không rỗng: chạy `git diff --name-only -z <from_head> <to_head>` (so sánh trực tiếp hai tree nên đúng cho cả `pull`, `rebase`, `reset`, `checkout`).
  - Gộp mọi key có mặt ở đúng một bên hoặc có value digest khác nhau giữa `from_dirty` và `to_dirty`.
  - Chuẩn hóa toàn bộ đường dẫn (POSIX `/`, bỏ `./`).
- **`observed_worktree_paths(worktree, base_commit)`:**
  - Chạy `git diff --name-only -z <base_commit>` (nếu `base_commit` không rỗng) và `git status --porcelain=v1 -z --untracked-files=normal` trong worktree riêng của attempt; trả về hợp đường dẫn.
- **`probe_clean_apply(repo, base_commit, candidate_commit, target_head)`:**
  - Chạy `git merge-tree --write-tree --merge-base=<base_commit> <target_head> <candidate_commit>` (yêu cầu Git ≥ 2.38, chạy hoàn toàn trong object store, không checkout).
  - Exit `0`: đọc dòng đầu stdout làm `merged_tree` → `ApplyProbe::Clean`.
  - Exit `1`: parse danh sách đường dẫn conflict từ stdout (các dòng `CONFLICT (...)` hoặc phần file conflicted) → `ApplyProbe::Conflict { paths }`.
  - Nếu lỗi cú pháp cờ `--write-tree` / phiên bản Git cũ hơn 2.38 → `ApplyProbe::Unavailable { reason }` để fallback sang temporary worktree check.

#### Tích hợp trong `crates/central-server/src/scan.rs`

1. **Chạy observer trước gate `should_tick` khi được đánh thức:** khi `scan_notify` thức dậy vì `SiblingPromotion` hoặc `ManualSync`, chạy `WorldObserver` **ngay lập tức trước gate `should_tick` 5s** để độ trễ phát hiện thực sự tức thì.
2. **Chỉ quét khi có việc:** bỏ qua các run không ở trạng thái `Running`, hoặc không có worker attempt sống (`Queued`/`Dispatching`/`Running`/`WaitingForApproval`/`WaitingForInput`) lẫn task `AwaitingVerification`.
3. **Gom theo repo trong mỗi tick:** nhiều run cùng trỏ một `repository` chỉ gọi `observe_snapshot` 1 lần mỗi tick.
4. **Fast-path không spam event:** nếu `(head_ref, dirty_fingerprint)` trùng với `RunState.world_state` → bỏ qua ngay, không commit command, không tăng `world_revision`.
5. **Phân biệt độ trễ theo nguồn:**
   - `RepositoryHead` và `SiblingPromotion`: commit `RecordExternalChange` **ngay lập tức**.
   - `WorkingTreeDirty`: áp dụng **debounce nhẹ** (`pending_dirty: HashMap<PathBuf, (ObservedWorld, Instant)>` trong bộ nhớ scan loop; chỉ commit khi cùng một `dirty_fingerprint` giữ ổn định tối thiểu `2s` để tránh spam event lúc dev bấm lưu dồn dập trong IDE).
6. **Tolerate lỗi tạm thời:** nếu gặp `.git/index.lock` hoặc timeout ngắn hạn khi dev đang chạy `git commit/rebase`, chỉ ghi log debug và bỏ qua tick đó để thử lại ở tick kế tiếp; không bao giờ đánh hỏng run hay chặn scheduler.

### 5.5 Public API v1, SSE & CLI

Tương thích ngược hoàn toàn với OpenAPI v1 (`contracts/openapi-v1.yaml` và `openapi-v1.json` sẽ được cập nhật đồng bộ).

#### Mở rộng `RunSnapshotV1` (additive)

- Ở cấp run:
  - `world_state`: `{ revision, source_kind, head_ref, dirty_fingerprint, observed_at } | null`
  - `drift_policy`: `{ auto_cancel_on_stale, max_auto_restarts_per_task, global_config_patterns }`
- Ở từng item trong `tasks`:
  - `auto_restarts_used`: number
  - `drift_blocked`: boolean
- Ở từng item trong `attempts`:
  - `validity`: `"valid" | "uncertain" | "stale"`
  - `drift_reason`: string | null
  - `drift_source`: string | null
  - `drifted_paths`: string[]
  - `base_world_revision`: number | null
  - `auto_cancel_requested`: boolean
  - `recommended_action`: `"continue" | "verify_again" | "restart_with_handover" | "repair"`
- Ở từng item trong `stale_candidates`:
  - `reason`: `"plan_superseded" | "external_drift"`
  - `drift_source`: string | null
  - `drifted_paths`: string[]
  - `base_world_revision`: number | null
  - `detected_at_world_revision`: number | null
  - `probe_status`: `"clean" | "conflict" | "unavailable" | "pending"`
  - `conflicting_paths`: string[]
  - `has_runnable_checks`: boolean
  - `recommended_action`: `"verify_again" | "repair" | "discard"`

#### Endpoints mới (ánh xạ 1–1 toàn bộ hành động)

Tất cả yêu cầu Bearer auth với quyền **Owner** hoặc **Client `control`**; token `read` hoặc `bridge` nhận `403 Forbidden`:

- `POST /v1/runs/{id}/drift/check` — ép quét `WorldObserver` ngay lập tức cho run (bỏ qua debounce dirty), trả về `{ world_state, changes_recorded, impacted_attempts }`.
- `PUT /v1/runs/{id}/drift-policy` — body `{ auto_cancel_on_stale, max_auto_restarts_per_task?, global_config_patterns? }` (bỏ qua field tùy chọn thì giữ nguyên giá trị hiện tại), gọi `Command::SetDriftPolicy`, trả về receipt + policy mới.
- `POST /v1/runs/{id}/attempts/{attempt}/restart` — body `{ mode?: "handover" | "fresh" }` (mặc định `"handover"`). Tự tạo handover gồm diff hiện có (nếu có) và danh sách file đổi ở repo chính khi `"handover"`, gọi `Command::RestartStaleAttempt`, trả về `{ receipt, new_attempt, awaiting_cancel }`.
- `POST /v1/runs/{id}/stale/{attempt}/reverify` — chạy/làm mới `probe_clean_apply`, áp lên nền mới theo đúng nhánh (`has_runnable_checks == true` → chạy checks tự động không gọi LLM; `false` → re-seal trên nền mới giữ `AwaitingVerification` chờ verifier/user duyệt), gọi `RecordDriftReverification`; trả về `{ probe, has_runnable_checks, receipt }`.
- `POST /v1/runs/{id}/stale/{attempt}/repair` — tạo handover (diff cũ + phần xung đột trên main) và gọi `AssessReuse(Repair)` + xếp hàng repair attempt trên nền mới; trả về `{ receipt, new_attempt }`.
- `POST /v1/runs/{id}/stale/{attempt}/discard` — gọi `AssessReuse(Discard)` để loại bỏ kết quả cũ và mở lại task về `Ready` để chạy lại từ đầu; trả về `{ receipt }`.

#### SSE

`/v1/runs/{id}/events/stream` tự động phát thêm các sự kiện mới từ durable journal theo đúng cơ chế `seq` và `instance_epoch` hiện có: `WorldStateObserved`, `AttemptValidityChanged`, `TaskReopenedForDrift`, `TaskDriftAutoRestartCapped`, `DriftReverified`, `StaleAttemptRestarted`, `DriftPolicySet`.

#### CLI (`crates/central-cli`)

- `central drift check --run <id>`
- `central drift policy --run <id> [--auto-cancel true|false] [--max-auto-restarts <n>]`
- `central attempt restart --run <id> --attempt <aid> [--fresh]`
- `central stale reverify --run <id> --attempt <aid>`
- `central stale repair --run <id> --attempt <aid>`
- `central stale discard --run <id> --attempt <aid>`

### 5.6 Giao diện `/app` (`crates/central-server/web/`)

- **Badge kép trên mỗi Worker card:** tách biệt trạng thái chạy (`Đang chạy` / `Đang dừng để đồng bộ` / `Chờ kiểm chứng` / `Xong`) với badge độ hợp lệ:
  - `Valid`: không thêm badge nhiễu.
  - `Uncertain` (màu vàng): **`Cần kiểm lại`** + tóm tắt ngắn (ví dụ: *"`Cargo.toml` vừa thay đổi"*).
  - `Stale` (màu đỏ): **`Lỗi thời`** + đường dẫn xung đột rút gọn (ví dụ: *"`auth.rs` vừa đổi trên main"*).
  - Khi attempt mới được mở tự động do `auto_cancel_on_stale`, hiển thị banner ngắn trên card: *"Đã tự dừng attempt cũ do drift và chạy lại trên nền mới (X/Y)"*.
- **Thứ tự ưu tiên thanh "Cần bạn" (`#need` / `actionFor`):**
  1. `inbox` đang chờ duyệt/trả lời.
  2. `pending_plan` chờ duyệt.
  3. Run đang `Paused` / `AwaitingResume` (hoặc task bị `Blocked` do chạm trần `max_auto_restarts_per_task`).
  4. Attempt đang sống bị `Stale` (chưa bị mute tạm cho `(attempt_id, detected_at_world)`).
  5. `StaleCandidate(ExternalDrift)` ở trạng thái `NeedsAssessment` đang chờ xử lý.
- **Modal chi tiết Drift:**
  - Hiển thị danh sách file thay đổi trên repo chính (kèm nguồn: `HEAD đổi` / `Task khác vừa merge` / `Thay đổi chưa commit`), footprint của worker, và `probe_status`.
  - **Attempt đang chạy:** **`Dừng & chạy lại trên nền mới`** (`POST .../restart`, nút chính) | **`Để chạy tiếp (sẽ chặn merge)`** (ẩn lời nhắc trên `#need` trong phiên trình duyệt theo khóa `(attempt_id, detected_at_world)`, **vẫn giữ nguyên badge đỏ `Lỗi thời`** trên Worker card).
  - **Kết quả đã xong và bị fence (`StaleCandidate`):**
    - Khi `probe_status == "clean"`:
      - Nếu `has_runnable_checks == true`: **`Áp lên nền mới & chạy checks (không gọi lại LLM)`** (`POST .../reverify`, nút chính).
      - Nếu `has_runnable_checks == false`: **`Áp lên nền mới & chuyển chờ duyệt (không gọi lại LLM)`** (`POST .../reverify`, nút chính).
      - Nút phụ: **`Chạy lại từ đầu`** (`POST .../attempts/{attempt}/restart` với `mode: "fresh"`).
    - Khi `probe_status == "conflict"` (hoặc `"unavailable"`):
      - Nút chính: **`Sửa xung đột với handover mới`** (`POST .../stale/{attempt}/repair`).
      - Nút phụ: **`Bỏ kết quả này & chạy lại từ đầu`** (`POST .../stale/{attempt}/discard`).
  - **Task đang `Blocked` do chạm trần `max_auto_restarts_per_task` (`drift_blocked == true`):**
    - Nút chính: **`Chạy lại trên nền mới (đặt lại bộ đếm)`** (`POST /v1/runs/{id}/attempts/{attempt}/restart`).
    - Nút phụ: **`Tắt tự dừng cho run này`** (`PUT /v1/runs/{id}/drift-policy` với `auto_cancel_on_stale: false`).
- **Điểm neo UI cho cài đặt drift của run:** toggle opt-in *"Tự dừng & chạy lại khi phát hiện xung đột trực tiếp"* (kèm ô chỉnh `max_auto_restarts_per_task`, mặc định tắt / `2`) đặt **ở cả hai nơi**: ngay trong **header panel Worker** (cạnh `#worker-count`, biểu tượng/nút gọn *"Drift"*) và trong phần cuối của **Modal chi tiết Drift**.

## 6. Xử lý lỗi, tương thích ngược và rủi ro biên

- **Replay compatibility:** mọi field mới trên `RunState`, `WorldSnapshot`, `StaleCandidate`, `DriftPolicy`, `Command::StartDispatch`, `Command::RecordWorkerResult` (`#[serde(default)] candidate_commit: Option<String>`), và `Command::RecordIntegration` đều gắn `#[serde(default)]`. Event log và snapshot cũ decode không cần migration phá hủy.
- **Tràn ring-buffer `recent_external_changes` (64 bản ghi):** nếu `oldest_retained_world_revision > base_world.revision`, `UpdateAttemptFootprint` **fail-closed** (không tự giải tỏa `UnknownFootprint` về `Valid`, giữ `Uncertain` cho đến khi tạo attempt mới hoặc re-verify).
- **Repo đặc biệt (non-git, unborn HEAD, detached HEAD):**
  - Thư mục không phải Git repo: observer ghi log một lần và trả `None` (không crash daemon, run vẫn hoạt động như cũ).
  - Unborn HEAD (repo mới `git init`, chưa có commit nào): dùng `head_ref = ""`, chỉ tính drift theo `dirty_digests`.
  - Detached HEAD: `git rev-parse HEAD` vẫn trả commit SHA hợp lệ nên hoạt động bình thường.
- **Race condition lúc worker nộp kết quả:** helper chung ở tầng application (được dùng bởi `/results`, MCP `report_result`, và `POST /v1/commands`) luôn chạy `observe_snapshot` + `UpdateAttemptFootprint` + `seal_live` trước khi commit `RecordWorkerResult`, đảm bảo không có khe hở fencing nào.
- **Phiên bản Git cũ (< 2.38):** `probe_clean_apply` trả `ApplyProbe::Unavailable` và fallback sang kiểm tra trên temporary worktree sẵn có.
- **`.git/index.lock` và lỗi I/O thoáng qua:** bỏ qua tick hiện tại, ghi log debug, thử lại ở tick kế tiếp; không bao giờ đánh hỏng run.
- **Ranh giới với Crash Recovery:** attempt đang `UnknownOutcome` vẫn tuân theo luật `blocked_by_unknown` hiện hành và bị cấm restart qua `RestartStaleAttempt`; spec này không tự chạy probe phục hồi crash cho `UnknownOutcome`.

## 7. Chiến lược kiểm thử và tiêu chí nghiệm thu

1. **Unit tests thuần (`central-domain`):**
   - Toàn bộ bảng quyết định `classify_drift`: khớp exact path, khớp directory prefix (cả đường dẫn Windows `\` sau chuẩn hóa), chạm `global_config_patterns`, cả hai footprint rỗng (`UnknownFootprint`), thay đổi ngoài phạm vi (giữ `Valid`), và tính đơn điệu cứng của `Stale`/`GlobalConfigChanged`.
   - Tự giải tỏa `UnknownFootprint → Valid` khi `observed_paths` xuất hiện không giao nhau; fail-closed giữ `Uncertain` khi `oldest_retained_world_revision > base_world.revision`.
   - Fencing tại `RecordWorkerResult` (vẫn giữ `AwaitingVerification` + tạo `StaleCandidate(ExternalDrift)`), `SubmitVerification` (từ chối `Pass` bằng `StaleTarget` / 409), `AssessReuse(ReuseUnchangedEvidence)` (từ chối khi `ExternalDrift`), và `RecordIntegration` (kiểm tra `candidate_attempts`).
   - `RecordDriftReverification` (chỉ đưa về `Valid` khi `world_revision == state.world_revision`, sai revision trả `StaleTarget`).
   - `RestartStaleAttempt` (kiểm tra toàn bộ gate từ chối gồm `Reconciling`/`Failed`/`pending_stale_restarts`, giữ `Reconciling` + `resource_claims` khi attempt cũ đang sống, chỉ xếp hàng `new_attempt` khi `SettleAttemptCancellation { cancelled: true }`, đặt trạng thái cuối `task.status = Running`, đặt `stale_candidates[attempt].reuse = Discard` khi restart từ `Completed`, mở khóa task `drift_blocked` và reset `auto_restarts_used = 0`).
   - `SettleAttemptCancellation`: bất biến không bao giờ rollback `Cancelled` (khi `max_parallel` đầy/hold đột ngột đóng thì fallback an toàn về `Ready`); hủy thất bại (`cancelled: false`) chuyển `UnknownOutcome` và xóa `pending_stale_restarts`.
   - `auto_cancel_on_stale`: mặc định `false` không hủy; `true` đi qua `Reconciling → Cancelled → Ready` + phát `TaskReopenedForDrift` (kể cả khi `Paused` trước trần) cho tới khi thực sự chạm trần `max_auto_restarts_per_task` mới chuyển `Blocked` + thêm vào `drift_blocked_tasks` + phát `TaskDriftAutoRestartCapped`.
   - Loại trừ `leader_attempts` và `TaskKind::Integration` khỏi `attempt_validity`.
   - Replay-compat: deserialize thành công snapshot và event JSON cũ không chứa các field mới.
2. **Integration tests trên Git repo tạm thật (`central-infrastructure` + `central-application`):**
   - Mô phỏng commit mới trên `HEAD`, `git rebase`/`reset`, sửa lặp cùng một file dirty (kiểm tra `dirty_digests` + debounce 2s), và `SiblingPromotion` (kiểm tra `scan_notify` bỏ qua gate `should_tick` 5s).
   - Neo đúng `base_world.head_ref` theo `worktree.base_commit` khi `latest_synced_commit` khác `HEAD`.
   - Xác nhận `GitWorldObserver` tuyệt đối không sửa working tree chính hay kích hoạt git hook.
   - Kiểm tra `probe_clean_apply` trả `Clean` với thay đổi không xung đột, `Conflict` (kèm đúng danh sách đường dẫn) với xung đột cùng dòng, và `Unavailable` khi không có worktree / Git cũ.
   - Kiểm tra pre-promotion gate chặn `auto_integrate()` **trước khi `git update-ref` chạy** ở cả `Dispatcher::dispatch_integration` và `POST /integration/run`.
   - Kiểm tra race fencing qua cả `/results`, MCP, và `POST /v1/commands`.
3. **API, Auth & CLI parity (`central-server` + `central-cli`):**
   - Kiểm tra read model mở rộng trên `GET /v1/runs/{id}` (gồm `probe_status`, `conflicting_paths`, `has_runnable_checks`), toàn bộ 6 endpoint mới (`drift/check`, `drift-policy`, `attempts/{attempt}/restart`, `stale/{attempt}/reverify|repair|discard`), và SSE events mới.
   - Kiểm tra phân quyền: `read`/`bridge` nhận `403` ở 6 endpoint mới; `control`/`owner` nhận `403` nếu gửi `RecordExternalChange`, `UpdateAttemptFootprint`, `RecordDriftReverification`, hoặc `SettleAttemptCancellation` qua `POST /v1/commands`.
   - Kiểm tra parity toàn bộ 6 lệnh CLI (`central drift check`, `central drift policy`, `central attempt restart`, `central stale reverify`, `central stale repair`, `central stale discard`).
4. **Kiểm chứng luồng `/app` & Gates chuẩn repo:**
   - Kiểm chứng UI `/app`: badge kép `Uncertain`/`Stale`, không báo động giả trong chế độ "Chạy ngay" khi dev sửa file không liên quan, thứ tự ưu tiên thanh `#need` + mute tạm khi bấm *"Để chạy tiếp"*, hiển thị đúng nhãn & nút cho cả 2 nhánh `VerifyAgain` (`has_runnable_checks` true/false), banner + trần của `auto_cancel_on_stale`, và vị trí toggle drift.
   - Vượt qua toàn bộ gate chuẩn của repository:
     - `cargo fmt --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo test --workspace`
