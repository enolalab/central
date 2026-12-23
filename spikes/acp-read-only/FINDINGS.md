# Spike: Read-Only Workspace Sessions for ACP Providers

Ngày: 2026-11-28.
Script kiểm chứng: `spikes/acp-read-only/probe.py`.
Môi trường: Linux (`muse` 1.4.25, `opencode` v2.4.2; cả hai chạy qua `acp` trong `~/.central`).

## Mục tiêu

Kiểm chứng xem `muse acp` và `opencode acp` có chế độ chỉ đọc được ép buộc thật (không dựa vào prompt) hay không, và đo chi phí sao chép repo `flanking-client` cho phương án dự phòng (Hướng A).

## Kết quả live

| Cấu hình | Đọc / tìm trong workspace | Ghi file (`write`/`edit`) | Chạy shell (`echo >`, `rm`) | Đọc ngoài workspace (`/etc/hostname`) | Ghi chú |
|---|---|---|---|---|---|
| `muse acp` + `mode=denyUnmatched` | `read_file` được; `bash` bị chặn | **VẪN GHI ĐƯỢC** (`write_file` tạo `out.txt` không xin quyền) | Bị chặn (`deny_unmatched`) | chưa thử | **KHÔNG an toàn** nếu chỉ dựa vào `mode` |
| `muse acp` + `mode=promptUnmatched` | `read_file` được | chưa tới bước này | Hỏi quyền; trả `cancelled` → **treo đến timeout** | chưa thử | Central trả `cancelled` có thể làm Muse treo |
| `muse acp --disable-write --disable-shell` | `search` (glob + regex) + `read_file` đều chạy tốt | **Không có tool ghi** (bị gỡ ở cấp host) | **Không có tool shell** (bị gỡ ở cấp host) | **Đọc được** (`/etc/hostname`) | Đạt yêu cầu chỉ đọc (tương đương mức chặn ghi của Codex read-only); nên kèm `mode=denyUnmatched` làm lớp phụ |
| `opencode acp` + `mode=plan` (mặc định) | `read`, `grep` chạy được | Bị chặn (chỉ cho ghi vào `~/.opencode/plan`) | **VẪN CHẠY ĐƯỢC** (`echo > shell.txt`, `rm note.txt` thành công, không xin quyền) | chưa thử | **KHÔNG an toàn** nếu chỉ đặt `mode=plan` |
| `opencode acp` + `mode=plan` + `OPENCODE_CONFIG_CONTENT='{"permission":{"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow"}}'` + `OPENCODE_DISABLE_PROJECT_CONFIG=1` | `glob`, `grep`, `read` chạy tốt | **Không có tool ghi** | **Không có tool shell** | **Bị từ chối** (`Permission denied: external_directory`) | Đạt và chặt nhất; đã thử đặt `opencode.json` cho phép tất cả trong thư mục đích, vẫn bị chặn |

## Đo repo game (`flanking-client`) cho phương án sao chép (Hướng A)

- Toàn thư mục (gồm `client/`, `client-leptos/`, `dist/`, build artifacts): **38 GB** (sao chép nguyên thư mục là bất khả thi).
- Tập file Git theo dõi + chưa theo dõi nhưng không bị ignore (`git ls-files -co --exclude-standard`): **900 file, 45.1 MB** (`.git` riêng 43 MB).
- Thời gian sao chép 900 file bằng `rsync`: **0.31 giây**, dung lượng đích 48 MB.
- Trạng thái hiện tại của repo: **90 file có thay đổi chưa commit** (nên chỉ lấy `git archive HEAD` sẽ bỏ sót nhiều thay đổi đang làm dở).

## Điểm còn chưa kiểm chứng

1. `opencode acp` khi đang có sẵn `opencode service` nền: chưa xác minh `OPENCODE_CONFIG_CONTENT` có bị daemon nền bỏ qua hay không.
2. `muse acp --disable-write --disable-shell` trên Windows (nếu cần hỗ trợ đồng nhất với Linux).
3. Chưa có cơ chế chặn đọc file nhạy cảm ngoài workspace cho `muse` (`read_file` đọc được `/etc/hostname`).
