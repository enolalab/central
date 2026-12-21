# Execution Validity & External Drift — Thiết kế sản phẩm

Trạng thái: **Chờ user duyệt bản spec viết sẵn**.
Ngày: 2026-12-21, múi giờ Asia/Bangkok.

## 1. Bối cảnh và giá trị sản phẩm

Central hiện đã có nền móng hiếm gặp cho việc kiểm soát tính đúng đắn khi **kế hoạch thay đổi**: `assess_impact`, `StaleCandidate` và `assess_reuse` trong `crates/central-domain/src/revision.rs`, cơ chế cô lập `UnknownOutcome` + `blocked_by_unknown` trong `crates/central-application/src/recovery.rs`, và `IntegrationQueue` tuần tự theo run trong `crates/central-application/src/integration.rs`.

Tuy nhiên, vẫn còn một khoảng trống lớn trong trải nghiệm sản phẩm hằng ngày: **khi worker đang chạy dài mà repo local thay đổi từ bên ngoài** (người dùng tự commit/pull/chuyển branch, sửa file trực tiếp trên IDE, hoặc một task khác trong cùng run vừa promote/merge), Central hiện chưa:

- Theo dõi xem công việc đang chạy (`in-flight`) còn hợp lệ trên nền hiện tại hay không (`ExecutionValidity`).
- Chặn ghi đè/công nhận kết quả lỗi thời dựa trên trạng thái thế giới bên ngoài (`world fencing`).
- Phân tầng tái sử dụng kết quả bị drift để tránh phải gọi lại LLM làm lại từ đầu khi phần thay đổi có thể áp sạch lên nền mới.

Thiết kế này giải quyết trực tiếp 3 tình huống người dùng thực tế:

1. **Thay đổi không liên quan:** dev sửa hoặc pull file ngoài phạm vi worker đang làm → worker vẫn **`Valid`**, chạy tiếp không gián đoạn.
2. **Thay đổi chạm config chung hoặc đụng trực tiếp footprint:** Central gắn nhãn **`Uncertain`** (*Cần kiểm lại*) hoặc **`Stale`** (*Lỗi thời*) ngay trong lúc worker chạy, kích hoạt fencing cứng để không bao giờ âm thầm ghi đè repo chính, đồng thời hiển thị nút 1 chạm **"Dừng & chạy lại trên nền mới"**.
3. **Worker làm xong nhưng nền repo đã đổi:** Central thử áp 3-way trong object store của Git; nếu áp sạch → đưa vào `StaleCandidate` với **`VerifyAgain`** để chỉ chạy lại checks tự động trên nền mới (**không gọi lại LLM**); chỉ chuyển sang **`Repair`** kèm handover khi có xung đột thật sự.

## 2. Mục tiêu, ngoài phạm vi và bất biến giữ nguyên

### Mục tiêu

- Theo dõi `WorldRevision` và `ExecutionValidity` tách biệt hoàn toàn với `AttemptStatus`.
- Phát hiện 3 nguồn drift trên Git local: `HEAD` đổi (`commit`/`pull`/`checkout`/`rebase`/`reset`), task khác promote/merge trong cùng run (`SiblingPromotion`), và thay đổi chưa commit (`WorkingTreeDirty`) của dev — có lọc theo footprint và file cấu hình gốc để tránh báo động giả.
- Áp đặt fencing cứng tại 3 điểm: `RecordWorkerResult`, `SubmitVerification`, và `RecordIntegration`.
- Phân tầng tái sử dụng thông minh cho kết quả bị fence (`Valid` / `VerifyAgain` / `Repair` / `Discard`).
- Phơi bày trạng thái validity và các hành động 1 chạm qua Public API v1, SSE, CLI và giao diện `/app`.

### Ngoài phạm vi (tách spec riêng)

- **Evidence-Guided Crash Recovery / Auto-Probe cho `UnknownOutcome`** (tách thành spec tiếp theo).
- **Adapter thực thi cho nguồn sự kiện ngoài Git** (webhook, HTTP API, DB, CI/CD) — spec này chỉ trừu tượng hóa sẵn ở tầng domain (`ChangeSource::External(String)`) và port `WorldObserver`.
- **OS Filesystem Watcher (`notify` crate)** — có thể bổ sung về sau như một nguồn đánh thức `scan_notify` mà không phải sửa domain.
- **Thay đổi schema bắt buộc** của `PlanDocumentV1` hoặc struct `Attempt`.

### Bất biến giữ nguyên

- `central-domain` thuần túy, không I/O, tất định theo đầu vào.
- Giữ nguyên cấu trúc `Attempt`; mọi dữ liệu mới nằm ở các sidecar map/field có `#[serde(default)]` trên `RunState`.
- Tương thích ngược 100% khi decode/replay snapshot và event log cũ.
- Mặc định **không bao giờ** tự hủy worker im lặng khi bị `Stale` (chỉ tự hủy khi người dùng bật opt-in `auto_cancel_on_stale`).
- Mọi thao tác quan sát drift và probe merge đều **chỉ đọc** (argv-only, empty owned hooks dir), tuyệt đối không chạm hay làm bẩn working tree chính của người dùng.

## 3. Quyết định đã chốt với user

| # | Câu hỏi | Quyết định |
|---|---|---|
| 1 | Phạm vi spec | Tách riêng: làm **Execution Validity & External Drift** trước; Crash Recovery / Auto-Probe để spec sau. |
| 2 | Biên thế giới bên ngoài | Thực thi trên **Git/Workspace local**, nhưng thiết kế domain và port trung lập để sau cắm thêm nguồn ngoài mà không viết lại domain. |
| 3 | Phản ứng khi in-flight `Stale` | **Cảnh báo tức thì + Fencing cứng + nút 1 chạm "Dừng & chạy lại trên nền mới"**; `auto_cancel_on_stale` mặc định `false` (opt-in). |
| 4 | Nguồn drift trên repo local | Theo dõi **cả 3**: `HEAD` đổi, sibling promote/merge, và dirty edits chưa commit của dev — lọc chặt theo footprint + file cấu hình gốc để tránh báo động giả. |
| 5 | Chính sách tái sử dụng khi bị fence | **Phân tầng thông minh**: ngoài footprint → giữ `Valid`; drift gián tiếp hoặc áp diff sạch lên nền mới → `StaleCandidate(VerifyAgain)` chỉ chạy lại checks (không gọi lại LLM); xung đột thật sự → `Repair` / attempt mới kèm handover. |

## 4. Phương án kiến trúc đã chọn

**Đã chọn — Phương án A: Domain-owned `WorldRevision` + Pure `classify_drift` + `WorldObserver` trong `scan.rs`.**

- `central-domain` sở hữu trạng thái `WorldRevision`, `WorldSnapshot`, `AttemptValidityRecord`, hàm thuần `classify_drift`, và luật fencing trong `decide()`.
- `central-application` khai báo port `WorldObserver` và điều phối luồng phân tầng tái sử dụng (`recommend_drift_reuse`).
- `central-infrastructure` cài đặt `GitWorldObserver` dựa trên wrapper `workspace::git::Git` sẵn có.
- `central-server` gọi observer trong vòng lặp `scan.rs` (mặc định 5s/lần, đánh thức tức thì khi `IntegrationPromoted` hoặc `POST /sync`).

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
  - `head_ref: String` (commit SHA hoặc chuỗi rỗng nếu unborn HEAD)
  - `dirty_fingerprint: String` (SHA-256 của trạng thái dirty chuẩn hóa)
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
  - `Uncertain { reason: DriftReason, drifted_paths: Vec<String>, detected_at_world: WorldRevision }`
  - `Stale { reason: DriftReason, drifted_paths: Vec<String>, detected_at_world: WorldRevision }`
- **`AttemptValidityRecord`**:
  - `base_world: WorldSnapshot`
  - `footprint: ResourceFootprint`
  - `validity: ExecutionValidity`
  - `auto_cancel_requested: bool`
- **`DriftPolicy`**:
  - `auto_cancel_on_stale: bool` (mặc định `false`)
  - `global_config_patterns: Vec<String>` — mặc định gồm:
    `Cargo.toml`, `Cargo.lock`, `package.json`, `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `pyproject.toml`, `poetry.lock`, `go.mod`, `go.sum`, `.env*`.

#### Các field bổ sung trên `RunState` (đều `#[serde(default)]`)

- `world_state: Option<WorldSnapshot>`
- `world_revision: WorldRevision`
- `drift_policy: DriftPolicy`
- `attempt_validity: BTreeMap<AttemptId, AttemptValidityRecord>`
- `recent_external_changes: Vec<ExternalChange>` (ring-buffer tối đa `64` bản ghi gần nhất để đối chiếu lại khi footprint mở rộng)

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

**Tính đơn điệu (monotonicity):** hàm kết hợp không bao giờ tự hạ cấp từ `Stale` về `Uncertain`/`Valid`, hay từ `Uncertain` về `Valid` — kể cả khi dev revert lại một thay đổi `WorkingTreeDirty`. `Stale` có thể bổ sung thêm `drifted_paths` mới (dedup, sắp xếp ổn định). Việc quay lại `Valid` chỉ xảy ra khi tạo attempt mới hoặc sau khi kết quả được re-verify thành công trên `world_revision` hiện tại.

### 5.2 Commands, Events, Fencing & mở rộng `StaleCandidate`

Cập nhật `crates/central-domain/src/command.rs`, `event.rs`, `decision.rs`, và `revision.rs`.

#### Commands

- **`Command::StartDispatch`** (mở rộng, tương thích ngược):
  - Thêm `#[serde(default)] base_world: Option<WorldSnapshot>`
  - Thêm `#[serde(default)] declared_scope: Vec<String>`
  - Chốt nguyên tử `AttemptValidityRecord` (ở trạng thái `Valid`) ngay trước khi dispatch agent; không phát sinh thêm round-trip commit.
  - Nếu `base_world` là `None` (envelope cũ hoặc repo không phải Git), sử dụng `RunState.world_state` nếu có; nếu cả hai đều `None`, chưa tạo record và bỏ qua fencing ngoài Git cho attempt đó.
- **`Command::RecordExternalChange { snapshot, change }`** *(System actor)*:
  - Tăng `RunState.world_revision` lên `rev + 1`, gán `snapshot.revision = new_rev` và `change.world_revision = new_rev`, cập nhật `RunState.world_state = Some(snapshot)`, và đẩy `change` vào `RunState.recent_external_changes` (giữ tối đa `64` bản ghi gần nhất).
  - Chạy `classify_drift` cho mọi attempt đang ở trạng thái chưa kết thúc (`Queued`, `Dispatching`, `Running`, `WaitingForApproval`, `WaitingForInput`) và mọi attempt gắn với task đang `AwaitingVerification` có entry trong `attempt_validity`.
  - Phát `Event::WorldStateObserved { run_id, world_revision, source_kind, head_ref, dirty_fingerprint, touched_paths_count, at }`.
  - Với mỗi attempt đổi độ hợp lệ, phát `Event::AttemptValidityChanged { run_id, attempt_id, from, to, reason, drifted_paths, world_revision, at }`.
  - Nếu `drift_policy.auto_cancel_on_stale == true`, attempt chuyển sang `Stale`, chưa từng đặt `auto_cancel_requested`, và attempt còn đang chạy/chờ → đẩy cancel intent vào outbox và đặt `auto_cancel_requested = true`.
- **`Command::UpdateAttemptFootprint { attempt, observed_paths }`** *(System actor)*:
  - Hợp append-only `observed_paths` (chuẩn hóa POSIX `/`) vào `attempt_validity[attempt].footprint.observed_paths`.
  - Nếu có đường dẫn mới và `world_revision > base_world.revision`, chạy lại `classify_drift` trên mọi phần tử trong `RunState.recent_external_changes` thỏa `change.world_revision > base_world.revision` để nâng `Uncertain -> Stale` ngay khi phát hiện trùng file.
- **`Command::SetDriftPolicy { policy }`** *(User actor)*:
  - Kiểm tra `global_config_patterns` không chứa pattern rỗng; cập nhật `RunState.drift_policy`; phát `Event::DriftPolicySet { run_id, auto_cancel_on_stale, pattern_count, by, at }`.
- **`Command::RestartStaleAttempt { attempt, new_attempt, handover_input, max_parallel }`** *(User actor)*:
  - Chỉ chấp nhận khi `attempt` tồn tại và `attempt_validity[attempt].validity` là `Stale` hoặc `Uncertain` (nếu đang `Valid` trả `DomainError::Conflict`).
  - Hủy attempt cũ (chuyển sang `Cancelled` và đẩy cancel intent ra outbox nếu còn sống), giải phóng `resource_claims` của attempt cũ.
  - Xếp hàng `new_attempt` cho cùng task với `handover_input`, ghi nhận `attempt_predecessor[new_attempt] = attempt`, và kiểm tra `max_parallel` trên state tươi dưới CAS.
  - Phát `Event::StaleAttemptRestarted { run_id, task, old_attempt, new_attempt, world_revision, by, at }`.

#### Mở rộng `StaleCandidate` (`crates/central-domain/src/revision.rs`)

Thêm enum `StaleReason` và field `#[serde(default)] pub reason: StaleReason` trên `StaleCandidate`:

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
```

Snapshot cũ không có field `reason` sẽ tự động decode thành `StaleReason::PlanSuperseded`.

#### Luật Fencing cứng trong `decide()`

1. **Tại `Command::RecordWorkerResult`:**
   - Kiểm tra `attempt.plan_hash == active_plan` (giữ nguyên) **và** kiểm tra `attempt_validity.get(&attempt)`.
   - Nếu `Valid` (hoặc không có entry vì là snapshot trước tính năng / non-git): đi luồng bình thường (`AwaitingVerification`).
   - Nếu `Uncertain` hoặc `Stale`: **chặn không cho vào luồng sạch**; tự động tạo `StaleCandidate` với `reuse: ReuseDecision::NeedsAssessment` và `reason: StaleReason::ExternalDrift { base_world, detected_at_world, drifted_paths }`, phát `Event::StaleCandidateRecorded`. Attempt kết thúc ở `Completed` nhưng task không nhận candidate này làm bằng chứng sạch cho đến khi qua bước `AssessReuse` / re-verify.
2. **Tại `Command::SubmitVerification`:**
   - Khi `report.outcome == VerificationOutcome::Pass`, kiểm tra lại `attempt_validity.get(&attempt)`.
   - Nếu attempt đang ở `Uncertain` hoặc `Stale` (tức đã bị drift sau khi nộp kết quả nhưng chưa được re-verify trên nền mới): từ chối bằng `DomainError::StaleTarget` (HTTP `409 Conflict`). Không được phép chuyển task sang `Succeeded`.
3. **Tại `Command::RecordIntegration`:**
   - Bên cạnh kiểm tra CAS trên `previous_head`, yêu cầu mọi candidate attempt tham gia promotion đều không ở trạng thái `Stale` hoặc `Uncertain` (trừ khi đã được re-verify trên `world_revision` hiện tại).
   - Ngay sau khi `IntegrationPromoted` commit thành công, tầng application kích hoạt `RecordExternalChange` với `ChangeSource::SiblingPromotion` (đánh thức `scan_notify`) để mọi attempt song song khác trong cùng run được phân loại drift tức thì.

### 5.3 Port `WorldObserver` & phân tầng tái sử dụng

Tạo port `crates/central-application/src/ports/drift.rs` và module logic `crates/central-application/src/validity.rs`.

#### Trait `WorldObserver`

- `observe_snapshot(&self, repo: &Path) -> Result<ObservedWorld, AppError>` — trả về `WorldSnapshot` (chưa gán `revision`) kèm tập `dirty_paths` đã chuẩn hóa.
- `diff_paths(&self, repo: &Path, from_head: &str, to_head: &str, from_dirty: &BTreeSet<String>, to_dirty: &BTreeSet<String>) -> Result<BTreeSet<String>, AppError>` — tính hợp đường dẫn thay đổi giữa hai lần quan sát.
- `observed_worktree_paths(&self, worktree: &Path, base_commit: &str) -> Result<BTreeSet<String>, AppError>` — thu thập danh sách file attempt đã chạm/sửa trong worktree riêng.
- `probe_clean_apply(&self, repo: &Path, base_commit: &str, candidate_commit: &str, target_head: &str) -> Result<ApplyProbe, AppError>` — kiểm tra khả năng áp diff 3-way mà không mutate working tree chính.

```rust
pub enum ApplyProbe {
    Clean { merged_tree: String },
    Conflict { paths: Vec<String> },
    Unavailable { reason: String },
}
```

#### Phân tầng tái sử dụng (`recommend_drift_reuse`)

Khi `StaleCandidate` mang `StaleReason::ExternalDrift`:

- `ApplyProbe::Clean` → đề xuất **`ReuseDecision::VerifyAgain`**: áp diff/commit vào một temporary integration worktree mới trên nền `target_head` hiện tại và chạy lại bộ checks tự động (**không gọi lại LLM**). Nếu toàn bộ checks pass → niêm phong lại bằng chứng và gắn với `world_revision` hiện tại.
- `ApplyProbe::Conflict` → đề xuất **`ReuseDecision::Repair`**: sinh nội dung handover gồm diff cũ của worker + tóm tắt diff mới trên nền chính ở đúng các file xung đột để mở attempt sửa nhanh thay vì làm lại từ số 0.
- `ApplyProbe::Unavailable` → rơi về luồng tạo temporary worktree và chạy checks (an toàn tương đương `VerifyAgain`, nếu apply lỗi thì chuyển sang `Repair`).
- Task đã bị xóa khỏi kế hoạch active hoặc người dùng từ chối → **`ReuseDecision::Discard`**.

### 5.4 `GitWorldObserver`, tích hợp `scan.rs` & chống nhiễu

Tạo `crates/central-infrastructure/src/workspace/git_observer.rs`, xây trực tiếp trên `workspace::git::Git` sẵn có (argv-only, owned empty `core.hooksPath`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0`, timeout 60s, tuyệt đối chỉ đọc).

#### Triển khai các lệnh Git

- **`observe_snapshot(repo)`:**
  - `git rev-parse HEAD` → `head_ref` (nếu repo unborn chưa có commit, trả `head_ref = ""` thay vì lỗi).
  - `git status --porcelain=v1 -z --untracked-files=normal` → tách danh sách đường dẫn (xử lý chuẩn bản ghi rename `R`/`C` có 2 đường dẫn trong định dạng `-z`), chuẩn hóa POSIX `/`, băm SHA-256 chuỗi đã sắp xếp ổn định thành `dirty_fingerprint`.
- **`diff_paths(repo, from_head, to_head, from_dirty, to_dirty)`:**
  - Nếu `from_head != to_head` và cả hai không rỗng: chạy `git diff --name-only -z <from_head> <to_head>` (so sánh trực tiếp hai tree nên đúng cho cả `pull`, `rebase`, `reset`, `checkout`).
  - Gộp thêm symmetric difference / đường dẫn mới thay đổi giữa `from_dirty` và `to_dirty` (những file có trong `to_dirty` hoặc bị thay đổi trạng thái).
  - Chuẩn hóa toàn bộ đường dẫn (POSIX `/`, bỏ `./`).
- **`observed_worktree_paths(worktree, base_commit)`:**
  - Chạy `git diff --name-only -z <base_commit>` (nếu `base_commit` không rỗng) và `git status --porcelain=v1 -z --untracked-files=normal` trong worktree riêng của attempt; trả về hợp đường dẫn.
- **`probe_clean_apply(repo, base_commit, candidate_commit, target_head)`:**
  - Chạy `git merge-tree --write-tree --merge-base=<base_commit> <target_head> <candidate_commit>` (yêu cầu Git ≥ 2.38, chạy hoàn toàn trong object store, không checkout).
  - Exit `0`: đọc dòng đầu stdout làm `merged_tree` → `ApplyProbe::Clean`.
  - Exit `1`: parse danh sách đường dẫn conflict từ stdout (các dòng `CONFLICT (...)` hoặc phần file conflicted) → `ApplyProbe::Conflict { paths }`.
  - Nếu lỗi cú pháp cờ `--write-tree` / phiên bản Git cũ hơn 2.38 → `ApplyProbe::Unavailable { reason }` để fallback sang temporary worktree check.

#### Tích hợp trong `crates/central-server/src/scan.rs`

1. **Chỉ quét khi có việc:** bỏ qua các run không ở trạng thái `Running`, hoặc không có attempt sống (`Queued`/`Dispatching`/`Running`/`WaitingForApproval`/`WaitingForInput`) lẫn task `AwaitingVerification`.
2. **Gom theo repo trong mỗi tick:** nhiều run cùng trỏ một `repository` chỉ gọi `observe_snapshot` 1 lần mỗi tick.
3. **Fast-path không spam event:** nếu `(head_ref, dirty_fingerprint)` trùng với `RunState.world_state` → bỏ qua ngay, không commit command, không tăng `world_revision`.
4. **Phân biệt độ trễ theo nguồn:**
   - `RepositoryHead` và `SiblingPromotion`: commit `RecordExternalChange` **ngay lập tức** (đồng thời đánh thức sớm qua `scan_notify` sau `RecordIntegration` hoặc `POST /sync`).
   - `WorkingTreeDirty`: áp dụng **debounce nhẹ** (lưu `pending_dirty: HashMap<PathBuf, (ObservedWorld, Instant)>` trong bộ nhớ của scan loop; chỉ commit khi cùng một `dirty_fingerprint` giữ ổn định tối thiểu `2s` để tránh spam event lúc dev bấm lưu dồn dập trong IDE).
5. **Tolerate lỗi tạm thời:** nếu gặp `.git/index.lock` hoặc timeout ngắn hạn khi dev đang chạy `git commit/rebase`, chỉ ghi log debug và bỏ qua tick đó để thử lại ở tick kế tiếp; không bao giờ đánh hỏng run hay chặn scheduler.

### 5.5 Public API v1, SSE & CLI

Tương thích ngược hoàn toàn với OpenAPI v1 (`contracts/openapi-v1.yaml` và `openapi-v1.json` sẽ được cập nhật đồng bộ).

#### Mở rộng `RunSnapshotV1` (additive)

- Ở cấp run:
  - `world_state`: `{ revision, source_kind, head_ref, dirty_fingerprint, observed_at } | null`
  - `drift_policy`: `{ auto_cancel_on_stale, global_config_patterns }`
- Ở từng item trong `attempts`:
  - `validity`: `"valid" | "uncertain" | "stale"`
  - `drift_reason`: string | null
  - `drifted_paths`: string[]
  - `base_world_revision`: number | null
  - `recommended_action`: `"continue" | "verify_again" | "restart_with_handover" | "repair"`
- Ở từng item trong `stale_candidates`:
  - `reason`: `"plan_superseded" | "external_drift"`
  - `drifted_paths`: string[]
  - `base_world_revision`: number | null
  - `detected_at_world_revision`: number | null
  - `recommended_action`: `"verify_again" | "repair" | "discard"`

#### Endpoints mới

Tất cả yêu cầu Bearer auth với quyền **Owner** hoặc **Client `control`**; token `read` hoặc `bridge` nhận `403 Forbidden`:

- `POST /v1/runs/{id}/drift/check` — ép quét `WorldObserver` ngay lập tức cho run (bỏ qua debounce dirty), trả về `{ world_state, changes_recorded, impacted_attempts }`.
- `PUT /v1/runs/{id}/drift-policy` — body `{ auto_cancel_on_stale, global_config_patterns? }` (bỏ qua `global_config_patterns` thì giữ nguyên danh sách hiện tại), gọi `Command::SetDriftPolicy`, trả về receipt + policy mới.
- `POST /v1/runs/{id}/attempts/{attempt}/restart` — tự tạo handover gồm diff hiện có của attempt (nếu có) và danh sách file đổi ở repo chính, gọi `Command::RestartStaleAttempt`, trả về `{ receipt, new_attempt }`.
- `POST /v1/runs/{id}/stale/{attempt}/reverify` — chạy `probe_clean_apply` + kiểm chứng lại candidate trên nền mới (`VerifyAgain`, không gọi lại LLM); trả về `{ probe, decision, receipt }`.

#### SSE

`/v1/runs/{id}/events/stream` tự động phát thêm hai loại sự kiện mới từ durable journal theo đúng cơ chế `seq` và `instance_epoch` hiện có: `WorldStateObserved` và `AttemptValidityChanged`.

#### CLI (`crates/central-cli`)

- `central drift check --run <id>`
- `central drift policy --run <id> [--auto-cancel true|false]`
- `central attempt restart --run <id> --attempt <aid>`

### 5.6 Giao diện `/app` (`crates/central-server/web/`)

- **Badge kép trên mỗi Worker card:** tách biệt trạng thái chạy (`Đang chạy` / `Chờ kiểm chứng` / `Xong`) với badge độ hợp lệ:
  - `Valid`: không thêm badge nhiễu (chỉ hiện trạng thái chạy gọn gàng).
  - `Uncertain` (màu vàng): **`Cần kiểm lại`** + tóm tắt ngắn (ví dụ: *"`Cargo.toml` vừa thay đổi"*).
  - `Stale` (màu đỏ): **`Lỗi thời`** + đường dẫn xung đột rút gọn (ví dụ: *"`auth.rs` vừa đổi trên main"*).
- **Thanh "Cần bạn" (`#need` / `#attention`):** khi có ít nhất 1 attempt đang sống ở trạng thái `Stale`, hiển thị thông báo nổi bật kèm nút **`Xem drift`** để mở modal chi tiết.
- **Modal chi tiết Drift:**
  - Hiển thị danh sách file thay đổi trên repo chính (kèm nguồn: `HEAD đổi` / `Task khác vừa merge` / `Thay đổi chưa commit`) và footprint của worker.
  - Nút hành động 1 chạm theo tình huống:
    - *Attempt đang chạy:* **`Dừng & chạy lại trên nền mới`** (nút chính) | **`Để chạy tiếp (sẽ chặn merge)`**.
    - *Kết quả đã xong và bị fence (`StaleCandidate`):*
      - Khi `ApplyProbe::Clean`: **`Áp lên nền mới & kiểm chứng lại (không gọi lại LLM)`** (nút chính) | **`Chạy lại từ đầu`**.
      - Khi `ApplyProbe::Conflict`: **`Sửa xung đột với handover mới`** (nút chính) | **`Hủy kết quả này`**.
- **Cài đặt drift của run:** thêm toggle opt-in *"Tự dừng worker khi phát hiện xung đột trực tiếp"* (mặc định tắt).

## 6. Xử lý lỗi, tương thích ngược và rủi ro biên

- **Replay compatibility:** mọi field mới trên `RunState`, `StaleCandidate`, `Command::StartDispatch` đều gắn `#[serde(default)]`. Event log và snapshot cũ decode không cần migration phá hủy.
- **Repo đặc biệt (non-git, unborn HEAD, detached HEAD):**
  - Thư mục không phải Git repo: observer ghi log một lần và trả `None` (không crash daemon, run vẫn hoạt động như cũ).
  - Unborn HEAD (repo mới `git init`, chưa có commit nào): dùng `head_ref = ""`, chỉ tính drift theo `dirty_paths`.
  - Detached HEAD: `git rev-parse HEAD` vẫn trả commit SHA hợp lệ nên hoạt động bình thường.
- **Race condition lúc worker nộp kết quả:** trước khi commit `RecordWorkerResult`, tầng application gọi nhanh `observe_snapshot` (nếu repo là Git và có observer). Nếu phát hiện drift chưa được ghi nhận, commit `RecordExternalChange` trước rồi mới commit `RecordWorkerResult` để bảo đảm không có khe hở fencing.
- **Phiên bản Git cũ (< 2.38):** `probe_clean_apply` trả `ApplyProbe::Unavailable` và fallback sang kiểm tra trên temporary worktree sẵn có.
- **`.git/index.lock` và lỗi I/O thoáng qua:** bỏ qua tick hiện tại, ghi log debug, thử lại ở tick kế tiếp; không bao giờ đánh hỏng run.
- **Ranh giới với Crash Recovery:** attempt đang `UnknownOutcome` vẫn tuân theo luật `blocked_by_unknown` hiện hành; spec này không tự chạy probe phục hồi crash cho `UnknownOutcome`.

## 7. Chiến lược kiểm thử và tiêu chí nghiệm thu

1. **Unit tests thuần (`central-domain`):**
   - Toàn bộ bảng quyết định `classify_drift`: khớp exact path, khớp directory prefix (cả đường dẫn Windows `\` sau chuẩn hóa), chạm `global_config_patterns`, cả hai footprint rỗng (`UnknownFootprint`), thay đổi ngoài phạm vi (giữ `Valid`), và tính đơn điệu `Valid → Uncertain → Stale` (không tự hạ cấp khi revert dirty).
   - Fencing tại `RecordWorkerResult` (tự tạo `StaleCandidate` với `StaleReason::ExternalDrift`), `SubmitVerification` (từ chối `Pass` bằng `StaleTarget` / 409 khi bị drift), và `RecordIntegration`.
   - `RestartStaleAttempt` (từ chối nếu `Valid`, hủy cũ + giải phóng `resource_claims` + xếp hàng mới có `attempt_predecessor` nếu `Stale`/`Uncertain`).
   - `auto_cancel_on_stale`: mặc định `false` không sinh cancel intent; `true` sinh đúng 1 cancel intent duy nhất.
   - Replay-compat: deserialize thành công snapshot và event JSON cũ không chứa các field mới.
2. **Integration tests trên Git repo tạm thật (`central-infrastructure` + `central-application`):**
   - Mô phỏng commit mới trên `HEAD`, `git rebase`/`reset`, dirty edit chưa commit (kể cả rename/untracked) + hành vi debounce 2s, và `SiblingPromotion`.
   - Xác nhận `GitWorldObserver` tuyệt đối không sửa working tree chính hay kích hoạt git hook.
   - Kiểm tra `probe_clean_apply` trả `Clean` với thay đổi không xung đột và `Conflict` (kèm đúng danh sách đường dẫn) với xung đột cùng dòng.
   - Kiểm tra race fencing khi nộp kết quả đúng lúc repo vừa có commit mới.
3. **API, Auth, CLI parity & Gates (`central-server` + `central-cli`):**
   - Kiểm tra read model mở rộng trên `GET /v1/runs/{id}`, các endpoint mới (`drift/check`, `drift-policy`, `attempts/{attempt}/restart`, `stale/{attempt}/reverify`), sự kiện SSE (`WorldStateObserved`, `AttemptValidityChanged`), và phân quyền (`read`/`bridge` nhận `403`).
   - Kiểm tra parity các lệnh CLI mới (`central drift check`, `central drift policy`, `central attempt restart`).
   - Vượt qua toàn bộ gate chuẩn của repository:
     - `cargo fmt --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo test --workspace`
