# Thiết kế Tích hợp Antigravity CLI (`agy`) Harness cho Central

- **Ngày:** 2026-12-22
- **Trạng thái:** Đã chốt hướng thiết kế với người dùng, chờ duyệt tài liệu spec trước khi lập plan
- **Phiên bản `agy` kiểm chứng thực tế:** `1.6.2` (cũng kiểm chứng tương thích trên `1.5.30`; ACP Server `1.6.2`, `protocolVersion: 1`)

---

## 1. Mục tiêu & Ràng buộc

Tích hợp **Google Antigravity CLI (`agy`)** trở thành harness hạng nhất thứ tư trong Central (song hành cùng `codex`, `muse`, `opencode`) với tên provider thống nhất là **`agy`** (tệp cấu hình `agy.json` trong `state_dir`), phục vụ đầy đủ cả **Worker** lẫn **Leader** (kể cả chế độ **Leader đọc mã chỉ đọc** `WORKSPACE_READ_ONLY_FEATURE = true`), kèm đồng bộ danh mục model, Web UI v2 và kiểm thử 3 lớp.

### Ràng buộc bất biến của Central
1. **Fail-closed:** Không bao giờ bịa dữ liệu, không tự động thay thế model khi model yêu cầu không được quảng bá, không mở quyền đọc workspace cho Leader nếu không có rào chặn ghi/shell thực tế ở cấp tiến trình/engine.
2. **Không chạm cấu hình toàn cục của người dùng:** Không ghi hay sửa `~/.gemini/antigravity-cli/settings.json`; mọi chính sách cách ly phải truyền theo từng phiên.
3. **Không thêm Cargo dependency mới và không thêm route `/v1` mới:** Tận dụng tối đa `AcpGateway`, `PipedSpawner`, `ProcessSupervisor`, `ReplyPreview`, và các endpoint `/app/models`, `/app/provider-settings`, `/v1/profiles` hiện hữu.
4. **An toàn với Web UI v2 CSP:** Rebuild bundle `crates/central-server/web/dist/*` giữ nguyên 100% chính sách CSP chặt (`style-src 'self'`, `script-src 'self'`, zero thẻ `<style>` runtime, zero `Văn phòng`).
5. **Tôn trọng WIP có sẵn:** Không hoàn tác hay làm hỏng các thay đổi WIP đang có sẵn trong workspace (`crates/central-infrastructure/src/acp/`, `scripts/refresh-model-catalog.py`, `/mcp/central`).

---

## 2. Kết quả Thực nghiệm Live (Căn cứ Kiến trúc)

Các probe chạy trực tiếp trên `agy` (`1.5.30` → `1.6.2`) theo đúng quy trình `spikes/acp-read-only/probe.py` cho thấy:

| Khả năng / Ranh giới bảo mật | `agy acp` (ACP v1 stdio) | `agy --input-format stream-json --output-format stream-json --settings <json>` |
|---|---|---|
| Giao thức & phiên | ACP v1 (`protocolVersion: 1`), `loadSession: true` | NDJSON 2 chiều trên stdin/stdout (`user` → `init` / `step_update` / `result`), resume qua `--conversation <id>` |
| Streaming `reply_preview` | `session/update` (`agent_message_chunk`) | `step_update` (`step_type: "agent_response"`, `text_delta`) |
| Duyệt quyền tương tác Inbox | `session/request_permission` (`allow_once` / `reject_once`) | Không tương tác (auto-deny mọi hành động chưa allow) |
| Central MCP Streamable HTTP | `agentCapabilities.mcpCapabilities.http: true` | Không nhận `mcpServers` theo phiên trên wire |
| Chọn model & effort | `configOptions`: `model` (base ID) + `thought_level` (tự ẩn với `orchestrator`) + `mode` (`default`, `accept-edits`, `plan`) | `--model <base>` + `--effort <level>` (**lỗi** nếu truyền `--effort` cho `gemini-pro-orchestrator*`) |
| Chặn cứng ghi/shell/ngoài workspace | **KHÔNG đủ cho read-only:** `mode=plan` và `mode=default` vẫn cho `write_file` trong workspace không hỏi quyền; `agy acp` bỏ qua `--settings` | **ĐÃ KIỂM CHỨNG CHẶN CỨNG:** `write_file`, `edit_file`, `run_command` đều bị từ chối bởi `permissions.deny`; đọc `/etc/hostname` bị chặn bởi `allowNonWorkspaceAccess: false`; `read_file` trong workspace hoạt động bình thường |

Từ kết quả này, kiến trúc **Hybrid `AgyGateway`** là lựa chọn tối ưu: mỗi vai trò chạy đúng transport có năng lực và ranh giới bảo mật mạnh nhất.

---

## 3. Thiết kế Chi tiết

### 3.1. Module `crates/central-infrastructure/src/agy/`

Xuất module `pub mod agy;` trong `crates/central-infrastructure/src/lib.rs`, gồm 4 tệp gọn và tách trách nhiệm rõ:

#### a) `agy/mod.rs`
Re-export công khai:
- `SUPPORTED_CLI_VERSION`, `CLI_VERSION_ALLOWLIST`, `parse_cli_version`, `check_supported_version`, `CliVersion`, `VersionError`
- `AgyConfig`, `AgyGateway`

#### b) `agy/version.rs`
Theo đúng mẫu `codex/version.rs`, `muse/version.rs`, `opencode/version.rs`:
- `pub const SUPPORTED_CLI_VERSION: &str = "1.6.2";`
- `pub const CLI_VERSION_ALLOWLIST: &[&str] = &["1.6.2", "1.5.30"];`
- `parse_cli_version(raw: &str) -> Result<CliVersion, VersionError>` hỗ trợ `major.minor.patch[-pre][+build]`.
- `check_supported_version(version: &CliVersion) -> Result<(), VersionError>` từ chối rõ ràng mọi phiên bản ngoài allowlist.

#### c) `agy/readonly.rs` — `AgyReadOnlyRunner` (Leader chỉ đọc)
Phục vụ mọi phiên `OpenSession` có `workspace_read_only == true` cho provider `agy`.

- **Định danh phiên & epoch:**
  - `epoch`: `format!("agy-ro-v1-{}", uuid::Uuid::new_v4())`.
  - Khi `open(request)` được gọi:
    1. Kiểm tra `request.profile.provider == "agy"`, `request.workspace` là đường dẫn tuyệt đối tới thư mục tồn tại.
    2. Kiểm tra `resume_from` (nếu có): chỉ chấp nhận khi `resume.provider == "agy"` và `resume.instance_epoch.starts_with("agy-ro-v1-")`; mọi resume xuyên transport (ví dụ từ `acp-v1-*`) trả `AppError::Capability` (fail-closed).
    3. Không yêu cầu `mcp_endpoint` (bỏ qua an toàn nếu dispatcher có mint lease; `discussion.rs` đã hỗ trợ sẵn fallback JSON strict cho `LeaderReplyV1` khi không có MCP tool).
    4. Xây dựng `ProcessSpec`:
       - `program`: đường dẫn tuyệt đối binary `agy` đã phân giải lúc boot.
       - `working_dir`: `Some(request.workspace.clone())`.
       - `args`:
         - `--input-format`, `stream-json`
         - `--output-format`, `stream-json`
         - `--disable-slash-commands`
         - `--model`, `<profile.model>`
         - `--effort`, `<profile.effort>` **chỉ khi** `supports_effort(&profile.model, &profile.effort, &model_efforts)` trả `true` (bỏ qua nếu `effort.trim().is_empty()`, nếu map `model_efforts` có khóa cho `profile.model` với danh sách `values` rỗng, hoặc nếu `profile.model.starts_with("gemini-pro-orchestrator")`). Nếu map `model_efforts` có danh sách `values` khác rỗng mà `profile.effort` không nằm trong đó, từ chối bằng `AppError::Capability` (không im lặng thay đổi effort).
         - Nếu có `resume_from`: `--conversation`, `<resume.thread_id>`.
         - `--settings`, `<strict_ro_settings_json>`.
    5. **Strict read-only `--settings` JSON** (xây bằng `serde_json::json!`, tự động escape mọi ký tự đặc biệt trong đường dẫn `workspace`, chuẩn hoá dấu `/` ở cuối để tránh `//**`):
       ```json
       {
         "agentMode": "",
         "toolPermission": "request-review",
         "allowNonWorkspaceAccess": false,
         "enableTerminalSandbox": true,
         "permissions": {
           "allow": [
             "read_file(<workspace>/**)",
             "read_file(<workspace>)"
           ],
           "deny": [
             "write_file(*)",
             "command(*)",
             "read_url(*)",
             "execute_url(*)",
             "mcp(*)"
           ]
         }
       }
       ```
    6. Spawn tiến trình qua `PipedSpawner::spawn_piped(&spec)` ngay trong `open()` để giữ đồng nhất vòng đời sở hữu (`ProcessIdentity`) với `AcpGateway`; gán `thread_id = resume_from.thread_id` hoặc UUID mới cho tới khi sự kiện `init` trả `conversation_id` thực tế (lưu `upstream_conversation_id` nội bộ trong session để không phải block chờ `init` trước `send`, đồng nhất với cách `dispatcher.rs` hiện gọi `open` với `resume_from: None` cho mọi lượt Leader discussion).

- **Gửi prompt (`send(SendTurn)`):**
  - Từ chối nếu `session.attempt != request.attempt_id` hoặc `request.output_schema.is_some()` hoặc prompt đã gửi trước đó.
  - Ghi 1 dòng NDJSON vào `stdin` (có timeout `WRITE_TIMEOUT = 5s`):
    ```json
    {"event":"user","message":{"content":"<request.input>"}}
    ```
    Sau đó `flush` + `shutdown` / drop `stdin` để `agy` thực thi đúng 1 lượt và tự thoát sạch sau `result` (không bao giờ truyền prompt 48KB lên CLI argv, tránh giới hạn `ARG_MAX` và tránh lộ nội dung trong `ps`).
  - Spawn background task đọc từng dòng NDJSON từ `stdout` (dùng `BufReader::lines` giới hạn kích thước reply tối đa `MAX_REPLY = 256 * 1024` bytes giống `AcpGateway`):
    - `event == "init"`: ghi nhận `conversation_id` nếu có.
    - `event == "step_update"` với `step_update.step_type == "agent_response"` và `step_update.text_delta` là chuỗi:
      - Tích luỹ vào `accumulated` (giới hạn `MAX_REPLY`). Nếu thấy `step_index` mới cho `agent_response`, reset `accumulated` và bắt đầu item mới trong `ReplyPreview` (tránh trộn commentary giữa các bước tool call vào câu trả lời cuối, giống logic `messageId` của `AcpGateway`).
      - Gọi `preview.append(&step_key, delta, true)` khi `ReplyPreview` đang bật.
    - `event == "result"`:
      - Đọc `status = result["status"].as_str()`, `response = result["response"].as_str()`, `error = result["error"].as_str()`, `denied = result["denied_actions"].as_array()`.
      - Ánh xạ trạng thái:
        - `Some("SUCCESS")`: nếu `response` (hoặc `accumulated`) khác rỗng sau `trim()` → `AttemptStatus::Completed`; ngược lại nếu `denied` không rỗng → `AttemptStatus::Failed` kèm detail mô tả quyền bị từ chối; ngược lại → `AttemptStatus::Completed`.
        - `Some("CANCELED" | "INTERRUPTED")` → `AttemptStatus::Cancelled`.
        - `Some("ERROR" | "INVALID" | "WAITING")` → `AttemptStatus::Failed`.
        - Mọi giá trị khác hoặc EOF trước `result` → `AttemptStatus::UnknownOutcome`.
      - Đẩy `Observation`:
        - Khi `Completed` và có văn bản trả lời: `dedup_key = format!("assistant.reply:{turn_id}")`, `detail = sanitize_text(&final_text)`.
        - Khi `outcome != UnknownOutcome`: `dedup_key = format!("{key}:{turn_id}")` (`turn/completed` hoặc `turn/failed`), kèm `error` đã sanitize nếu thất bại.
  - Khi task kết thúc hoặc khi `cancel` được gọi, chấm dứt tiến trình qua `ProcessSupervisor::terminate(&identity)` (tránh tiến trình mồ côi).

- **Các method `AgentGateway` còn lại trên `AgyReadOnlyRunner`:**
  - `enable_reply_preview` / `reply_preview`: dùng `ReplyPreview` giống `AcpGateway`.
  - `observe`: lấy `std::mem::take(&mut progress.observations)`; trả `AppError::Transport("reconcile-required: ...")` nếu `status == UnknownOutcome`.
  - `drain_requests`: luôn trả `Ok(vec![])`.
  - `answer`: trả `Err(DispatchError::Rejected("read-only agy session has no interactive requests"))`.
  - `cancel`: terminate tiến trình sở hữu qua `ProcessSupervisor`, xoá khỏi bảng `sessions`, trả `CancelObservation { cancelled: true, ... }`.
  - `reconcile`: trả `ReconcileEvidence` theo `progress.status` (hoặc `UnknownOutcome` nếu không còn sở hữu).

#### d) `agy/gateway.rs` — `AgyGateway` (Hybrid Router)
- Struct `AgyConfig`:
  - `binary: String` (mặc định `"agy"`)
  - `cli_version: String` (mặc định `SUPPORTED_CLI_VERSION`)
  - `surveyed_models: Vec<String>`
  - `model_efforts: HashMap<String, Vec<String>>` (tùy chọn, đọc từ `agy-model-efforts.json`)
  - `sandbox: bool` (mặc định `false`)
- `AgyGateway::new(config, supervisor, spawner)` dựng:
  - `acp: AcpGateway` với `provider = "agy"`, `ProcessSpec { program: binary, args: ["acp", "--disable-telemetry", (nếu sandbox: "--sandbox")], working_dir: None, env: [] }`.
  - `readonly: AgyReadOnlyRunner` với `binary`, `model_efforts`, `supervisor`, `spawner`.
- **Định tuyến:**
  - `capabilities(profile)`: gọi `self.acp.capabilities(profile).await` rồi bổ sung `WORKSPACE_READ_ONLY_FEATURE` (nếu chưa có). Kết quả quảng bá đủ: `protocol:acp-v1`, `DELIVERY_PULL_FEATURE`, `WORKSPACE_READ_ONLY_FEATURE`, `MCP_STREAMABLE_HTTP_FEATURE` (nếu ACP còn hỗ trợ), và toàn bộ `model:<id>`.
  - `open(request)`:
    - Nếu `request.workspace_read_only` → `self.readonly.open(request).await`.
    - Ngược lại → `self.acp.open(request).await`.
  - Mọi method nhận `SessionRef` (`send`, `observe`, `drain_requests`, `answer`, `cancel`, `reconcile`, `enable_reply_preview`, `reply_preview`):
    - Nếu `session.instance_epoch.starts_with("agy-ro-v1-")` → chuyển sang `self.readonly`.
    - Ngược lại → chuyển sang `self.acp`.

---

### 3.2. Cập nhật `crates/central-infrastructure/src/acp/profile.rs`
- Trong `configure(...)`, thêm nhánh cho `agy`:
  - `("agy", false) => Some("default")`
  - `("agy", true)` rơi vào nhánh `(_, true) => Err(RpcError::Rejected("ACP provider has no verified read-only mode".into()))` (giữ fail-closed tuyệt đối — `supports_read_only("agy")` ở `acp/profile.rs` tiếp tục trả `false`).
- Giữ nguyên cơ chế `if option(&config, "thought_level").is_some()` để các model không có `thought_level` như `gemini-pro-orchestrator-neon` chạy mượt trên `agy acp`.

---

### 3.3. Đấu nối `crates/central-server/`

#### a) `crates/central-server/src/bootstrap.rs`
- Trong `configured_backends(state_dir)`: gọi thêm `load_agy_gateway(state_dir)` và ghi log `agy_config_note(state_dir)`.
- `load_agy_gateway(state_dir)`:
  1. Đọc `state_dir/agy.json` và parse JSON object.
  2. Lấy `binary = value["binary"].as_str().unwrap_or("agy")`, xác thực qua `find_on_path(binary)?` (lấy đường dẫn đầy đủ để truyền cho `ProcessSpec`).
  3. Lấy `cli_version = value["cli_version"].as_str().unwrap_or(agy::SUPPORTED_CLI_VERSION)` và kiểm tra `agy::parse_cli_version` + `agy::check_supported_version`.
  4. Kiểm tra trường tùy chọn `"sandbox"`: nếu có mặt nhưng không phải boolean → từ chối config (fail-closed); mặc định `false`.
  5. Nạp `surveyed_models = enabled_models(state_dir, "agy", &value)`.
  6. Nạp tùy chọn `state_dir/agy-model-efforts.json` (map `model -> { "values": [...] }`) thành `HashMap<String, Vec<String>>`.
  7. Dựng `OwnedProcessSupervisor` và trả `Arc::new(AgyGateway::new(...))`.
- Định dạng tệp `state_dir/agy.json`:
  ```json
  {
    "binary": "agy",
    "cli_version": "1.6.2",
    "surveyed_models": ["gemini-4-neon", "gemini-4-carbon", "gemini-4-hydrogen"],
    "enable_catalog_models": true,
    "sandbox": false
  }
  ```

#### b) `crates/central-server/src/http/web_providers.rs`
- Thêm `Provider::Agy`:
  - `Provider::ALL: [Self; 4] = [Self::Codex, Self::Muse, Self::Opencode, Self::Agy]`
  - `name()` → `"agy"`
  - `versions()` → `central_infrastructure::agy::version::CLI_VERSION_ALLOWLIST`
  - `default_version()` → `central_infrastructure::agy::SUPPORTED_CLI_VERSION`
- Trong `models(...)` (`GET /app/models`):
  - Đọc thêm `state_dir/agy-model-efforts.json` (tương tự `codex-model-efforts.json`).
  - Khi `provider == "agy"` và map khác rỗng, gắn `"reasoning_efforts": agy_efforts` vào item trả về.
- `list(...)` (`GET /app/provider-settings`) và `save(...)` (`POST /app/provider-settings`) tự động hoạt động cho `provider: "agy"`, giữ nguyên quy tắc `revision` CAS, allowlist version, kiểm tra `find_on_path`, và atomic temp-file write `0600`.

---

### 3.4. Cập nhật `scripts/refresh-model-catalog.py`

- Thêm `'agy'` vào danh sách `('codex', 'muse', 'opencode', 'agy')`.
- Hàm `agy_acp_models(binary)`:
  1. Spawn `[binary, 'acp', '--disable-telemetry']` với `cwd` là `TemporaryDirectory`, `start_new_session=True` (trên Unix), timeout tổng 25 giây.
  2. Gửi JSON-RPC `initialize` (`protocolVersion: 1`) → `session/new` (`cwd: scratch, mcpServers: []`).
  3. Đọc `configOptions` tìm mục `category == "model"` (lấy toàn bộ `options[].value` — đây là danh sách **base model ID** chuẩn như `gemini-4-neon`, `gemini-4-carbon`, `gemini-helium`, `gemini-4-hydrogen`, `gemini-pro-orchestrator-neon`, `gemini-pro-orchestrator`, `claude-opus-5-5`, `claude-sonnet-5-5`).
  4. Với mỗi model trong danh sách, gửi `session/set_config_option` (`configId: "model", value: model`) và đọc mục `category == "thought_level"` trong `configOptions` trả về:
     - Nếu có: `efforts[model] = { "values": [...], "default": currentValue }`.
     - Nếu không có (như `gemini-pro-orchestrator*`): `efforts[model] = { "values": [], "default": None }`.
  5. Đóng stdin và chấm dứt nhóm tiến trình sạch (tương tự `app_server_models`).
- Lưu `catalogs['agy'] = sorted(models)` vào `model-catalog.json` và `efforts` vào `agy-model-efforts.json`.

---

### 3.5. Cập nhật Web UI v2 (`web/` & bundle nhúng)

- `web/src/api/types.ts`:
  - `ProviderSettingItem.provider`: `'codex' | 'muse' | 'opencode' | 'agy'`.
- `web/src/api/client.ts`:
  - `saveProviderSetting` `body.provider`: `'codex' | 'muse' | 'opencode' | 'agy'`.
- `web/src/features/settings/Modals.tsx` (`AgentSettingsModal`):
  - Thêm `<option value="agy">agy</option>` trong dropdown chọn provider của form tạo profile.
  - Gắn `<datalist>` gợi ý danh sách model từ `models` catalog (cả `models` active lẫn `discovered`) tương ứng với `provider` đang chọn, để người dùng chọn nhanh `gemini-4-neon` / `gemini-4-hydrogen` / `claude-opus-5-5` mà vẫn nhập tay tự do được.
  - Hiển thị trạng thái rõ ràng cho từng harness trong mục **Harnesses trên daemon** (cả 4 provider `codex`, `muse`, `opencode`, `agy`).
- Rebuild `pnpm --dir web build` để cập nhật `crates/central-server/web/dist/{index.html,assets/app.js,assets/app.css}` (giữ nguyên toàn bộ ràng buộc CSP & `web_drift_ui.rs`).

---

## 4. Chiến lược Kiểm thử & Tiêu chí Nghiệm thu

### Lớp 1 — Unit & Mock Integration Tests (offline, chạy trong `cargo test`)
1. `crates/central-infrastructure/src/agy/version.rs`:
   - Parse & chấp nhận `1.6.2`, `1.5.30`; từ chối bản ngoài allowlist, chuỗi rỗng, sai định dạng.
2. `crates/central-infrastructure/src/acp/profile.rs`:
   - `("agy", false)` chọn `mode="default"`, `model`, và `thought_level` (hoặc bỏ qua `thought_level` khi model không quảng bá như `gemini-pro-orchestrator-neon`).
   - `("agy", true)` bị từ chối fail-closed.
3. `crates/central-infrastructure/tests/agy_gateway.rs`:
   - Mock `PipedSpawner` + `ProcessSupervisor`:
     - Kiểm tra `AgyReadOnlyRunner` sinh đúng argv (`--input-format stream-json`, `--output-format stream-json`, `--disable-slash-commands`, `--model`, có `--effort` với `gemini-4-neon`, **bỏ** `--effort` với `gemini-pro-orchestrator-neon`, có `--conversation` khi resume trên cùng epoch `agy-ro-v1-*`, từ chối resume xuyên epoch, và `--settings` chứa đầy đủ `allowNonWorkspaceAccess: false`, `allow` theo `workspace`, `deny` đủ 5 nhóm).
     - Kiểm tra gửi prompt qua `stdin` NDJSON (`{"event":"user","message":{"content":...}}`), streaming `text_delta` → `reply_preview`, reset preview giữa các `step_index` khác nhau, `result` `SUCCESS` → `assistant.reply` + `turn/completed`, `denied_actions` khi `response` rỗng → `turn/failed`, `ERROR`/`CANCELED` → `Failed`/`Cancelled`, `cancel` → terminate tiến trình.
     - Kiểm tra `AgyGateway` định tuyến `workspace_read_only = false` sang ACP (`agy acp --disable-telemetry`, có `--sandbox` khi `sandbox: true`) và `workspace_read_only = true` sang `AgyReadOnlyRunner`, quảng bá đủ `WORKSPACE_READ_ONLY_FEATURE` + `MCP_STREAMABLE_HTTP_FEATURE` + `model:*`.
4. `crates/central-server`:
   - Test `load_agy_gateway` (hợp lệ, thiếu binary, sai version, sai kiểu `sandbox`).
   - Test `GET /app/provider-settings` liệt kê `agy`, `POST /app/provider-settings` lưu `agy.json` khi binary tồn tại và từ chối version ngoài allowlist.
   - Test `GET /app/models` trả `reasoning_efforts` từ `agy-model-efforts.json`.
   - Pass toàn bộ `release_security` và `web_drift_ui`.

### Lớp 2 — Frontend Tests
- Cập nhật `web/src/api/__tests__/client.test.ts` và `web/src/features/__tests__/inspector.test.tsx` kiểm tra provider `agy` và gợi ý model trong `AgentSettingsModal`.
- `pnpm --dir web typecheck && pnpm --dir web test && pnpm --dir web build` pass 100%.

### Lớp 3 — Live Smoke Verification với `agy 1.6.2` thật
1. Chạy `python3 scripts/refresh-model-catalog.py --state-dir <tmp>` xác nhận phát hiện đủ base model ID và `agy-model-efforts.json` (gồm `gemini-pro-orchestrator-neon` với `values: []`).
2. Chạy daemon `central-server` tạm có `agy.json` thật trên 1 repo Git tạm:
   - Xác nhận `GET /app/runs/{id}/leader-workspace-access` trả `readable: true` (`đọc mã ✓`).
   - Chạy 1 lượt **Leader discussion đọc mã chỉ đọc** (đọc tệp thật trong repo tạm, xác nhận có SSE preview + trả lời chính xác + repo sạch không bị ghi).
   - Chạy 1 lượt **Worker ACP** (`agy acp`, xác nhận mở phiên thành công, negotiate `model` + `thought_level` + `mode=default`).
   - Kiểm tra nhanh Web UI `/app` hiển thị `agy` trong **Agent Settings** và không có lỗi console/CSP/HTTP.
