import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowUp, Eye, EyeOff, Folder, FolderGit2 } from 'lucide-react';
import { ApiError } from '../../api/client';
import type { FsBrowseResponse, ProviderSettingItem } from '../../api/types';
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
  const [showToken, setShowToken] = useState(false);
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
          setShowToken(false);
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
              setShowToken(false);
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
          <div className="flex items-center gap-1.5">
            <input
              type={showToken ? 'text' : 'password'}
              autoComplete="off"
              value={input}
              onChange={(e) => {
                setInput(e.target.value);
                setErr('');
              }}
              className="font-mono-code min-w-0 flex-1 rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] px-3 py-2 text-sm"
            />
            <Button
              type="button"
              size="sm"
              variant="secondary"
              aria-label={showToken ? 'Ẩn khoá truy cập' : 'Hiện khoá truy cập'}
              onClick={() => setShowToken((v) => !v)}
            >
              {showToken ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
              <span>{showToken ? 'Ẩn' : 'Hiện'}</span>
            </Button>
          </div>
        </label>
        <label className="flex flex-col gap-1 text-xs">
          <span className="text-[var(--muted)]">Chọn tệp khoá (daemon.token)</span>
          <span className="text-[11px] text-[var(--muted)]">
            Khuyên dùng để tránh copy dính ký tự thừa từ terminal (bấm Ctrl+H nếu không thấy thư mục .central).
          </span>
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
  const { modal, setModal, addRepo, client, connected } = useCentral();
  const [path, setPath] = useState('');
  const [err, setErr] = useState('');
  const [browse, setBrowse] = useState<FsBrowseResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [browseErr, setBrowseErr] = useState('');
  const [filter, setFilter] = useState('');
  const [showHidden, setShowHidden] = useState(false);
  const reqGenRef = useRef(0);

  const loadDir = useCallback(
    async (targetPath?: string, hidden = false) => {
      if (!connected) return;
      const gen = ++reqGenRef.current;
      setLoading(true);
      setBrowseErr('');
      try {
        const res = await client.browseFs(targetPath, hidden);
        if (gen !== reqGenRef.current) return;
        setBrowse(res);
        setPath(res.current);
      } catch (e) {
        if (gen !== reqGenRef.current) return;
        setBrowseErr(
          e instanceof ApiError && e.status === 401
            ? 'Phiên kết nối không hợp lệ hoặc đã hết hạn. Vui lòng kết nối lại.'
            : e instanceof Error
              ? e.message
              : 'Không thể duyệt thư mục.',
        );
      } finally {
        if (gen === reqGenRef.current) setLoading(false);
      }
    },
    [client, connected],
  );

  useEffect(() => {
    if (modal !== 'add-repo' || !connected) return;
    void loadDir(undefined, showHidden);
  }, [modal, connected, loadDir, showHidden]);

  const filteredEntries = useMemo(() => {
    if (!browse) return [];
    const q = filter.trim().toLowerCase();
    if (!q) return browse.entries;
    return browse.entries.filter((entry) => entry.name.toLowerCase().includes(q));
  }, [browse, filter]);

  return (
    <DialogFrame
      open={modal === 'add-repo'}
      onOpenChange={(open) => {
        if (!open) {
          setPath('');
          setErr('');
          setFilter('');
          setBrowseErr('');
        }
        setModal(open ? 'add-repo' : 'none');
      }}
      title="Mở repository"
      description="Chọn thư mục dự án trên máy hoặc dán đường dẫn trực tiếp."
      widthClass="max-w-xl"
    >
      <div className="flex flex-col gap-3 text-xs">
        {!connected ? (
          <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--amber-border)] bg-[var(--amber-soft)] px-3 py-2 text-[var(--amber-text)]">
            <span>
              Chưa kết nối với daemon — bấm Kết nối để duyệt thư mục trên máy, hoặc nhập đường dẫn thủ công.
            </span>
            <Button size="sm" onClick={() => setModal('connect')}>
              Kết nối ngay
            </Button>
          </div>
        ) : (
          <div className="flex flex-col gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-2.5">
            <div className="flex flex-wrap items-center gap-1.5">
              {browse?.roots.map((root) => (
                <button
                  key={root.path}
                  type="button"
                  onClick={() => {
                    setFilter('');
                    void loadDir(root.path, showHidden);
                  }}
                  className="cursor-pointer rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2 py-1 text-[11px] font-medium hover:border-[var(--indigo)]"
                >
                  {root.label}
                </button>
              ))}
              {browse?.parent ? (
                <button
                  type="button"
                  onClick={() => {
                    setFilter('');
                    void loadDir(browse.parent!, showHidden);
                  }}
                  className="ml-auto inline-flex cursor-pointer items-center gap-1 rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2 py-1 text-[11px] hover:border-[var(--indigo)]"
                >
                  <ArrowUp className="h-3 w-3" /> Lên cấp trên
                </button>
              ) : null}
            </div>

            <div className="flex items-center gap-2">
              <input
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder="Lọc thư mục..."
                className="min-w-0 flex-1 rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1 text-[11px]"
              />
              <label className="flex shrink-0 cursor-pointer items-center gap-1.5 text-[11px] text-[var(--muted)]">
                <input
                  type="checkbox"
                  checked={showHidden}
                  onChange={(e) => {
                    const next = e.target.checked;
                    setShowHidden(next);
                    if (browse) void loadDir(browse.current, next);
                  }}
                />
                Hiện thư mục ẩn
              </label>
            </div>

            {browseErr ? (
              <div className="flex items-center justify-between gap-2 text-[var(--red-text)]">
                <span>{browseErr}</span>
                {browseErr.includes('kết nối lại') ? (
                  <Button size="sm" onClick={() => setModal('connect')}>
                    Kết nối lại
                  </Button>
                ) : null}
              </div>
            ) : null}

            <div className="max-h-56 overflow-y-auto rounded-md border border-[var(--line)] bg-[var(--surface)]">
              {loading ? (
                <p className="px-3 py-4 text-center text-[var(--muted)]">Đang tải thư mục...</p>
              ) : filteredEntries.length === 0 ? (
                <p className="px-3 py-4 text-center text-[var(--muted)]">Không có thư mục con phù hợp.</p>
              ) : (
                <div className="flex flex-col divide-y divide-[var(--line)]">
                  {filteredEntries.map((entry) => {
                    const selected = path.trim() === entry.path;
                    return (
                      <div
                        key={entry.path}
                        className={`flex items-center justify-between gap-2 px-2.5 py-1.5 ${
                          selected ? 'bg-[var(--indigo-soft)]' : 'hover:bg-[var(--elevated)]'
                        }`}
                      >
                        <button
                          type="button"
                          onClick={() => {
                            setPath(entry.path);
                            setErr('');
                          }}
                          onDoubleClick={() => {
                            setFilter('');
                            void loadDir(entry.path, showHidden);
                          }}
                          className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 text-left"
                        >
                          {entry.is_git ? (
                            <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-[var(--teal-text)]" />
                          ) : (
                            <Folder className="h-3.5 w-3.5 shrink-0 text-[var(--muted)]" />
                          )}
                          <span className="truncate font-medium">{entry.name}</span>
                          {entry.is_git ? <Badge tone="teal">Git</Badge> : null}
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            setFilter('');
                            void loadDir(entry.path, showHidden);
                          }}
                          className="shrink-0 cursor-pointer rounded border border-[var(--line-strong)] px-2 py-0.5 text-[10.5px] text-[var(--muted)] hover:border-[var(--indigo)] hover:text-[var(--ink)]"
                        >
                          Vào
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        )}

        <form
          className="flex flex-col gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            const trimmed = path.trim();
            if (!isAbsoluteRepoPath(trimmed)) {
              setErr('Vui lòng chọn hoặc nhập đường dẫn đầy đủ đến thư mục dự án trên máy.');
              return;
            }
            addRepo(trimmed);
            setPath('');
            setFilter('');
            setModal('none');
          }}
        >
          <div className="flex items-center gap-2">
            <input
              value={path}
              onChange={(e) => {
                setPath(e.target.value);
                setErr('');
              }}
              placeholder="/home/ban/Code/project"
              className="font-mono-code min-w-0 flex-1 rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] px-3 py-2 text-xs"
            />
            <Button type="submit" variant="primary" className="shrink-0">
              Mở repo
            </Button>
          </div>
          {err ? <p className="text-xs text-[var(--red-text)]">{err}</p> : null}
        </form>
      </div>
    </DialogFrame>
  );
}

const CUSTOM_MODEL_VALUE = '__custom__';
const DEFAULT_EFFORTS = ['low', 'medium', 'high'];

export function AgentSettingsModal() {
  const { modal, setModal, profiles, models, client, loadCatalog, connected } = useCentral();
  const [providers, setProviders] = useState<ProviderSettingItem[]>([]);
  const [providersErr, setProvidersErr] = useState('');
  const [authRequiredErr, setAuthRequiredErr] = useState(false);
  const [name, setName] = useState('');
  const [provider, setProvider] = useState('codex');
  const [selectedModel, setSelectedModel] = useState('');
  const [customModel, setCustomModel] = useState('');
  const [selectedEffort, setSelectedEffort] = useState('medium');
  const [submitting, setSubmitting] = useState(false);
  const [err, setErr] = useState('');
  const [activatingProvider, setActivatingProvider] = useState<string | null>(null);
  const [providerNotice, setProviderNotice] = useState('');

  const availableModels = useMemo(() => {
    const fromCatalog = models
      .filter((item) => item.provider === provider)
      .flatMap((item) => [...item.models, ...(item.discovered ?? [])]);
    const fromSettings = providers
      .filter((item) => item.provider === provider)
      .flatMap((item) => item.models);
    return Array.from(new Set([...fromCatalog, ...fromSettings])).sort();
  }, [models, provider, providers]);

  const effectiveModel =
    selectedModel === CUSTOM_MODEL_VALUE || availableModels.length === 0
      ? customModel.trim()
      : selectedModel.trim();

  const effortEntry = useMemo(() => {
    const catalog = models.find((item) => item.provider === provider);
    return catalog?.reasoning_efforts?.[effectiveModel];
  }, [models, provider, effectiveModel]);

  const hasExplicitNoEffort = Array.isArray(effortEntry?.values) && effortEntry.values.length === 0;
  const effortOptions = hasExplicitNoEffort
    ? []
    : effortEntry?.values && effortEntry.values.length > 0
      ? effortEntry.values
      : DEFAULT_EFFORTS;

  useEffect(() => {
    if (selectedModel === CUSTOM_MODEL_VALUE) return;
    if (availableModels.length === 0) {
      if (selectedModel !== '') setSelectedModel('');
      return;
    }
    if (!availableModels.includes(selectedModel)) {
      setSelectedModel(availableModels[0]);
    }
  }, [availableModels, selectedModel]);

  useEffect(() => {
    if (hasExplicitNoEffort) {
      if (selectedEffort !== '') setSelectedEffort('');
      return;
    }
    if (!effortOptions.includes(selectedEffort)) {
      const preferred =
        (effortEntry?.default && effortOptions.includes(effortEntry.default)
          ? effortEntry.default
          : null) ??
        (effortOptions.includes('medium') ? 'medium' : effortOptions[0] ?? 'low');
      setSelectedEffort(preferred);
    }
  }, [effortEntry?.default, effortOptions, hasExplicitNoEffort, selectedEffort]);

  useEffect(() => {
    if (modal !== 'agent-settings' || !connected) return;
    let cancelled = false;
    setProvidersErr('');
    setAuthRequiredErr(false);
    void loadCatalog();
    void client
      .listProviderSettings()
      .then((res) => {
        if (!cancelled) setProviders(res.items);
      })
      .catch((e) => {
        if (!cancelled) {
          setProviders([]);
          if (e instanceof ApiError && e.status === 401) {
            setAuthRequiredErr(true);
            setProvidersErr(
              'Phiên kết nối không hợp lệ hoặc đã hết hạn. Vui lòng kết nối lại bằng khoá trong ~/.central/daemon.token.',
            );
          } else {
            setProvidersErr(e instanceof Error ? e.message : 'Không thể tải cấu hình harness.');
          }
        }
      });
    return () => {
      cancelled = true;
    };
  }, [client, connected, loadCatalog, modal]);

  return (
    <DialogFrame
      open={modal === 'agent-settings'}
      onOpenChange={(open) => {
        if (!open) {
          setErr('');
          setAuthRequiredErr(false);
          setProviderNotice('');
        }
        setModal(open ? 'agent-settings' : 'none');
      }}
      title="Cài đặt Agent & Profiles"
      widthClass="max-w-xl"
    >
      <div className="flex flex-col gap-4 text-xs">
        {!connected || authRequiredErr ? (
          <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--amber-border)] bg-[var(--amber-soft)] px-3 py-2 text-[var(--amber-text)]">
            <span>
              {!connected
                ? 'Bạn chưa kết nối với daemon Central. Hãy kết nối bằng khoá trong ~/.central/daemon.token trước khi tạo profile.'
                : 'Phiên kết nối không hợp lệ hoặc đã hết hạn. Vui lòng kết nối lại bằng khoá trong ~/.central/daemon.token.'}
            </span>
            <Button size="sm" onClick={() => setModal('connect')}>
              {!connected ? 'Kết nối ngay' : 'Kết nối lại'}
            </Button>
          </div>
        ) : null}

        <div>
          <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
            Profiles ({profiles.length})
          </div>
          <div className="flex max-h-40 flex-col gap-1 overflow-y-auto">
            {profiles.map((p) => (
              <div
                key={p.profile_id}
                className="flex items-center justify-between rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] px-3 py-1.5"
              >
                <span className="font-semibold">{p.name}</span>
                <div className="flex items-center gap-2">
                  {p.capability?.status === 'unsupported' ? (
                    <Badge tone="amber">Chưa khả dụng</Badge>
                  ) : null}
                  <span className="font-mono-code text-[var(--muted)]">
                    {p.provider} · {p.model}
                    {p.effort ? ` · ${p.effort}` : ''}
                  </span>
                </div>
              </div>
            ))}
          </div>
        </div>

        <form
          className="grid grid-cols-1 gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-3 sm:grid-cols-2"
          onSubmit={async (e) => {
            e.preventDefault();
            if (submitting || !connected) return;
            const trimmedName = name.trim();
            const trimmedModel = effectiveModel;
            if (!trimmedName || !trimmedModel) {
              setErr('Vui lòng nhập tên profile và chọn model.');
              return;
            }
            setSubmitting(true);
            setErr('');
            try {
              await client.createProfile({
                name: trimmedName,
                provider,
                model: trimmedModel,
                ...(hasExplicitNoEffort || !selectedEffort ? {} : { effort: selectedEffort }),
              });
              setName('');
              setCustomModel('');
              await loadCatalog();
            } catch (submitErr) {
              if (submitErr instanceof ApiError && submitErr.status === 401) {
                setAuthRequiredErr(true);
                setErr(
                  'Phiên kết nối không hợp lệ hoặc đã hết hạn. Vui lòng kết nối lại bằng khoá trong ~/.central/daemon.token.',
                );
              } else {
                setErr(submitErr instanceof Error ? submitErr.message : 'Không thể tạo profile.');
              }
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
            aria-label="Chọn provider"
            value={provider}
            onChange={(e) => {
              setProvider(e.target.value);
              setSelectedModel('');
              setCustomModel('');
              setErr('');
            }}
            className="rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          >
            <option value="codex">codex</option>
            <option value="muse">muse</option>
            <option value="opencode">opencode</option>
            <option value="agy">agy</option>
          </select>

          <select
            aria-label="Chọn model"
            value={availableModels.length === 0 ? CUSTOM_MODEL_VALUE : selectedModel}
            onChange={(e) => {
              setSelectedModel(e.target.value);
              setErr('');
            }}
            className="font-mono-code rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5"
          >
            {availableModels.map((m) => (
              <option key={m} value={m}>
                {m}
              </option>
            ))}
            <option value={CUSTOM_MODEL_VALUE}>Nhập model khác...</option>
          </select>

          <select
            aria-label="Mức suy luận"
            value={hasExplicitNoEffort ? '' : selectedEffort}
            disabled={hasExplicitNoEffort}
            onChange={(e) => setSelectedEffort(e.target.value)}
            className="rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5 disabled:opacity-60"
          >
            {hasExplicitNoEffort ? (
              <option value="">Mặc định (không hỗ trợ effort)</option>
            ) : (
              effortOptions.map((eff) => (
                <option key={eff} value={eff}>
                  effort: {eff}
                </option>
              ))
            )}
          </select>

          {selectedModel === CUSTOM_MODEL_VALUE || availableModels.length === 0 ? (
            <input
              value={customModel}
              onChange={(e) => {
                setCustomModel(e.target.value);
                setErr('');
              }}
              placeholder="Nhập model id..."
              className="font-mono-code rounded-md border border-[var(--line-strong)] bg-[var(--surface)] px-2.5 py-1.5 sm:col-span-2"
            />
          ) : null}

          <Button
            type="submit"
            size="sm"
            variant="primary"
            disabled={submitting || !connected}
            className="sm:col-span-2"
          >
            {submitting ? 'Đang tạo...' : 'Tạo profile'}
          </Button>
          {err ? (
            <div className="flex items-center justify-between gap-2 text-[var(--red-text)] sm:col-span-2">
              <span>{err}</span>
              {authRequiredErr ? (
                <Button type="button" size="sm" onClick={() => setModal('connect')}>
                  Kết nối lại
                </Button>
              ) : null}
            </div>
          ) : null}
        </form>

        {providersErr && !authRequiredErr ? <p className="text-[var(--red-text)]">{providersErr}</p> : null}
        {providerNotice ? (
          <div className="rounded-lg border border-[var(--teal-border)] bg-[var(--teal-soft)] px-3 py-2 text-[var(--teal-text)]">
            {providerNotice}
          </div>
        ) : null}

        {providers.length > 0 ? (
          <div>
            <div className="mb-1.5 text-[10px] font-bold uppercase tracking-wider text-[var(--muted)]">
              Harnesses trên daemon
            </div>
            <div className="flex flex-col gap-1">
              {providers.map((item) => {
                const canActivate = item.installed && item.valid_json && !item.active && !item.configured;
                const awaitingRestart = item.installed && item.valid_json && !item.active && item.configured;
                return (
                  <div
                    key={item.provider}
                    className="flex items-center justify-between gap-2 rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] px-3 py-1.5"
                  >
                    <div className="flex items-center gap-2">
                      <span className="font-semibold">{item.provider}</span>
                      {!item.installed ? <Badge tone="red">Chưa cài</Badge> : null}
                      {item.installed && !item.valid_json ? <Badge tone="amber">Lỗi JSON</Badge> : null}
                      {awaitingRestart ? <Badge tone="amber">Chờ khởi động lại</Badge> : null}
                      {canActivate ? <Badge tone="amber">Chưa kích hoạt</Badge> : null}
                      {item.active ? <Badge tone="teal">Hoạt động</Badge> : null}
                    </div>
                    <div className="flex items-center gap-2">
                      <span className="font-mono-code text-[var(--muted)]">
                        v{item.cli_version || '—'} · {item.models.length} models
                      </span>
                      {canActivate ? (
                        <Button
                          size="sm"
                          disabled={activatingProvider === item.provider || !connected}
                          onClick={async () => {
                            if (activatingProvider || !connected) return;
                            setActivatingProvider(item.provider);
                            setProvidersErr('');
                            setProviderNotice('');
                            try {
                              const fromCatalog = models
                                .filter((m) => m.provider === item.provider)
                                .flatMap((m) => [...m.models, ...(m.discovered ?? [])]);
                              const mergedModels = Array.from(
                                new Set([...item.models, ...fromCatalog]),
                              ).slice(0, 100);
                              await client.saveProviderSetting({
                                provider: item.provider,
                                cli_version: item.cli_version || item.supported_versions[0] || '',
                                models: mergedModels,
                                enable_catalog_models: true,
                                revision: item.revision ?? null,
                              });
                              const refreshed = await client.listProviderSettings();
                              setProviders(refreshed.items);
                              await loadCatalog();
                              setProviderNotice(
                                `Đã lưu cấu hình ${item.provider} vào ~/.central/${item.provider}.json. Hãy khởi động lại daemon Central để kích hoạt.`,
                              );
                            } catch (actErr) {
                              if (actErr instanceof ApiError && actErr.status === 401) {
                                setAuthRequiredErr(true);
                                setProvidersErr(
                                  'Phiên kết nối không hợp lệ hoặc đã hết hạn. Vui lòng kết nối lại bằng khoá trong ~/.central/daemon.token.',
                                );
                              } else {
                                setProvidersErr(
                                  actErr instanceof Error ? actErr.message : 'Không thể kích hoạt harness.',
                                );
                              }
                            } finally {
                              setActivatingProvider(null);
                            }
                          }}
                        >
                          {activatingProvider === item.provider ? 'Đang kích hoạt...' : 'Kích hoạt'}
                        </Button>
                      ) : null}
                    </div>
                  </div>
                );
              })}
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
