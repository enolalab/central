import { useEffect, useRef, useState } from 'react';
import type { ProviderSettingItem } from '../../api/types';
import { Badge, Button, DialogFrame } from '../../components/ui';
import { isAbsoluteRepoPath } from '../../domain/preferences';
import { useCentral } from '../../state/store';

async function readTokenFile(file: File): Promise<string> {
  if (typeof file.text === 'function') {
    return file.text();
  }
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => reject(reader.error ?? new Error('Không thể đọc tệp khoá.'));
    reader.readAsText(file);
  });
}

export function ConnectModal() {
  const { modal, setModal, connect } = useCentral();
  const [input, setInput] = useState('');
  const [err, setErr] = useState('');
  const [submitting, setSubmitting] = useState(false);

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const modalRef = useRef(modal);
  modalRef.current = modal;

  return (
    <DialogFrame
      open={modal === 'connect'}
      onOpenChange={(open) => {
        if (!open) {
          setInput('');
          setErr('');
        }
        setModal(open ? 'connect' : 'none');
      }}
      title="Kết nối Central"
      description="Nhập khoá truy cập hoặc chọn tệp daemon.token. Khoá chỉ giữ trong phiên tab này (sessionStorage)."
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={async (e) => {
          e.preventDefault();
          if (submitting || !input.trim()) return;
          const targetToken = input;
          setSubmitting(true);
          setErr('');
          try {
            await connect(targetToken);
            if (mountedRef.current && modalRef.current === 'connect') {
              setInput('');
              setModal('none');
            }
          } catch (submitErr) {
            if (mountedRef.current && modalRef.current === 'connect') {
              setErr(submitErr instanceof Error ? submitErr.message : 'Không thể kết nối.');
            }
          } finally {
            if (mountedRef.current) {
              setSubmitting(false);
            }
          }
        }}
      >
        <label className="flex flex-col gap-1 text-xs">
          <span className="text-[var(--muted)]">Khoá truy cập</span>
          <input
            type="password"
            autoComplete="off"
            value={input}
            onChange={(e) => {
              setInput(e.target.value);
              setErr('');
            }}
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-3 py-2 text-sm"
          />
        </label>
        <label className="flex flex-col gap-1 text-xs">
          <span className="text-[var(--muted)]">Chọn tệp khoá (daemon.token)</span>
          <input
            type="file"
            onChange={async (e) => {
              const inputEl = e.currentTarget;
              const file = inputEl.files?.[0];
              inputEl.value = '';
              if (!file) return;
              try {
                const text = (await readTokenFile(file)).trim();
                if (mountedRef.current && modalRef.current === 'connect') {
                  setInput(text);
                  setErr('');
                }
              } catch (readErr) {
                if (mountedRef.current && modalRef.current === 'connect') {
                  setErr(readErr instanceof Error ? readErr.message : 'Không thể đọc tệp khoá.');
                }
              }
            }}
            className="text-xs text-[var(--muted)]"
          />
        </label>
        {err ? <p className="text-xs text-[var(--red-text)]">{err}</p> : null}
        <Button type="submit" variant="primary" disabled={submitting || !input.trim()}>
          {submitting ? 'Đang kết nối...' : 'Kết nối'}
        </Button>
      </form>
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
      onOpenChange={(open) => {
        if (!open) {
          setPath('');
          setErr('');
        }
        setModal(open ? 'add-repo' : 'none');
      }}
      title="Mở repository"
      description="Nhập đường dẫn tuyệt đối tới thư mục Git trên máy."
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          const trimmed = path.trim();
          if (!isAbsoluteRepoPath(trimmed)) {
            setErr('Vui lòng nhập đường dẫn đầy đủ đến thư mục Git trên máy.');
            return;
          }
          addRepo(trimmed);
          setPath('');
          setModal('none');
        }}
      >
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
        <Button type="submit" variant="primary">
          Mở repo
        </Button>
      </form>
    </DialogFrame>
  );
}

export function AgentSettingsModal() {
  const { modal, setModal, profiles, models, client, loadCatalog, connected } = useCentral();
  const [providers, setProviders] = useState<ProviderSettingItem[]>([]);
  const [providersErr, setProvidersErr] = useState('');
  const [name, setName] = useState('');
  const [provider, setProvider] = useState('codex');
  const [model, setModel] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [err, setErr] = useState('');

  const suggestedModels = Array.from(
    new Set(
      models
        .filter((item) => item.provider === provider)
        .flatMap((item) => [...item.models, ...(item.discovered ?? [])]),
    ),
  ).sort();

  useEffect(() => {
    if (modal !== 'agent-settings' || !connected) return;
    let cancelled = false;
    setProvidersErr('');
    void client
      .listProviderSettings()
      .then((res) => {
        if (!cancelled) setProviders(res.items);
      })
      .catch((e) => {
        if (!cancelled) {
          setProviders([]);
          setProvidersErr(e instanceof Error ? e.message : 'Không thể tải cấu hình harness.');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [client, connected, modal]);

  return (
    <DialogFrame
      open={modal === 'agent-settings'}
      onOpenChange={(open) => {
        if (!open) setErr('');
        setModal(open ? 'agent-settings' : 'none');
      }}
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

        <form
          className="grid grid-cols-1 gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg)] p-3 sm:grid-cols-3"
          onSubmit={async (e) => {
            e.preventDefault();
            if (submitting) return;
            const trimmedName = name.trim();
            const trimmedModel = model.trim();
            if (!trimmedName || !trimmedModel) {
              setErr('Vui lòng nhập tên profile và model id.');
              return;
            }
            setSubmitting(true);
            setErr('');
            try {
              await client.createProfile({ name: trimmedName, provider, model: trimmedModel });
              setName('');
              setModel('');
              await loadCatalog();
            } catch (submitErr) {
              setErr(submitErr instanceof Error ? submitErr.message : 'Không thể tạo profile.');
            } finally {
              setSubmitting(false);
            }
          }}
        >
          <input
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              setErr('');
            }}
            placeholder="Tên profile"
            className="rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          />
          <select
            value={provider}
            onChange={(e) => {
              setProvider(e.target.value);
              setModel('');
              setErr('');
            }}
            className="rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          >
            <option value="codex">codex</option>
            <option value="muse">muse</option>
            <option value="opencode">opencode</option>
            <option value="agy">agy</option>
          </select>
          <input
            value={model}
            list="central-model-suggestions"
            onChange={(e) => {
              setModel(e.target.value);
              setErr('');
            }}
            placeholder="model id"
            className="font-mono-code rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          />
          <datalist id="central-model-suggestions">
            {suggestedModels.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
          <Button type="submit" size="sm" variant="primary" disabled={submitting} className="sm:col-span-3">
            {submitting ? 'Đang tạo...' : 'Tạo profile'}
          </Button>
          {err ? <p className="text-[var(--red-text)] sm:col-span-3">{err}</p> : null}
        </form>

        {providersErr ? <p className="text-[var(--red-text)]">{providersErr}</p> : null}

        {providers.length > 0 ? (
          <div>
            <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
              Harnesses trên daemon
            </div>
            <div className="flex flex-col gap-1">
              {providers.map((item) => (
                <div
                  key={item.provider}
                  className="flex items-center justify-between gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg)] px-3 py-1.5"
                >
                  <div className="flex items-center gap-2">
                    <span className="font-semibold">{item.provider}</span>
                    {!item.installed ? <Badge tone="red">Chưa cài</Badge> : null}
                    {item.installed && !item.valid_json ? <Badge tone="amber">Lỗi JSON</Badge> : null}
                    {item.installed && item.valid_json && !item.active ? (
                      <Badge tone="amber">Chưa kích hoạt</Badge>
                    ) : null}
                    {item.active ? <Badge tone="teal">Hoạt động</Badge> : null}
                  </div>
                  <span className="font-mono-code text-[var(--muted)]">
                    v{item.cli_version || '—'} · {item.models.length} models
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
  const { modal, setModal, activeRun, client, runAction, isPending, errors, refreshActive } = useCentral();
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const modalRef = useRef(modal);
  modalRef.current = modal;
  const runIdRef = useRef(activeRun?.state.run_id ?? '');
  runIdRef.current = activeRun?.state.run_id ?? '';

  if (!activeRun) return null;
  const key = `stop:${activeRun.state.run_id}`;
  const pending = isPending(key);
  return (
    <DialogFrame
      open={modal === 'stop-confirm'}
      onOpenChange={(open) => {
        if (open || !pending) {
          setModal(open ? 'stop-confirm' : 'none');
        }
      }}
      title="Dừng công việc hiện tại?"
      description="Central sẽ yêu cầu huỷ các attempt đang chạy của run này."
      widthClass="max-w-sm"
    >
      <div className="flex flex-col gap-3">
        {errors[key] ? <p className="text-xs text-[var(--red-text)]">{errors[key]}</p> : null}
        <div className="flex justify-end gap-2">
          <Button disabled={pending} onClick={() => setModal('none')}>
            Huỷ
          </Button>
          <Button
            variant="danger"
            disabled={pending}
            onClick={() => {
              const targetRun = activeRun;
              const targetRunId = targetRun.state.run_id;
              void runAction(key, async () => {
                await client.sendCommand('Stop', targetRun);
                await refreshActive();
                if (mountedRef.current && modalRef.current === 'stop-confirm' && runIdRef.current === targetRunId) {
                  setModal('none');
                }
              });
            }}
          >
            Dừng công việc
          </Button>
        </div>
      </div>
    </DialogFrame>
  );
}
