import { useEffect, useRef, useState } from 'react';
import { Eye, EyeOff, Lock } from 'lucide-react';
import { Badge, Button } from '../../components/ui';
import { useCentral } from '../../state/store';

export function InboxInspector({ inboxKey }: { inboxKey: string }) {
  const { activeRun, client, runAction, isPending, errors, closeInspector, refreshActive } = useCentral();
  const entry = activeRun?.state.inbox.find((e) => e.key === inboxKey);

  const entrySig = entry ? `${inboxKey}:${entry.key}:${entry.preview_hash}:${Boolean(entry.is_secret)}` : inboxKey;
  const [syncedSig, setSyncedSig] = useState(entrySig);
  const [reason, setReason] = useState('');
  const [message, setMessage] = useState('');
  const [secretValue, setSecretValue] = useState('');
  const [showSecret, setShowSecret] = useState(false);
  const [asSecret, setAsSecret] = useState(() => Boolean(entry?.is_secret));

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const targetSig = `${activeRun?.state.run_id ?? ''}:${inboxKey}`;
  const targetSigRef = useRef(targetSig);
  targetSigRef.current = targetSig;

  if (entrySig !== syncedSig) {
    setSyncedSig(entrySig);
    setAsSecret(Boolean(entry?.is_secret));
    setShowSecret(false);
    setReason('');
    setMessage('');
    setSecretValue('');
  }

  useEffect(() => {
    return () => {
      setSecretValue('');
    };
  }, [inboxKey]);

  if (!activeRun || !entry) {
    return <p className="text-xs text-[var(--muted)]">Yêu cầu này đã được xử lý hoặc không còn tồn tại.</p>;
  }

  const key = `inbox:${entry.key}`;
  const isApproval = entry.kind.toLowerCase() === 'approval';
  const trimmedReason = reason.trim();
  const canDecline = trimmedReason.length > 0;
  const canSubmitAnswer = (asSecret ? secretValue : message).trim().length > 0;

  return (
    <div className="flex flex-col gap-3.5 text-xs">
      <div className="flex items-center gap-2">
        <Badge tone="amber">{isApproval ? 'Yêu cầu phê duyệt' : 'Câu hỏi đang chờ'}</Badge>
        {asSecret ? (
          <Badge tone="indigo">
            <Lock className="h-3 w-3" /> Chỉ giữ trong RAM
          </Badge>
        ) : null}
      </div>

      <p className="rounded-lg border border-[var(--line)] bg-[var(--bg-dim)] p-3 text-[13px] leading-relaxed whitespace-pre-wrap text-[var(--ink)]">
        {entry.preview}
      </p>

      <div className="font-mono-code break-all rounded-md border border-[var(--line)] bg-[var(--bg-dim)] px-2.5 py-1.5 text-[10.5px] text-[var(--muted)]">
        preview_hash: {entry.preview_hash}
      </div>

      {isApproval ? (
        <div className="flex flex-col gap-2.5">
          <input
            value={reason}
            onChange={(e) => setReason(e.target.value)}
            placeholder="Lý do từ chối (bắt buộc)"
            aria-label="Lý do từ chối (bắt buộc)"
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] px-3 py-2 text-xs text-[var(--ink)] placeholder:text-[var(--muted)]"
          />
          <div className="flex gap-2">
            <Button
              variant="primary"
              className="flex-1"
              disabled={isPending(key)}
              onClick={() => {
                const runId = activeRun.state.run_id;
                const entryKey = entry.key;
                const previewHash = entry.preview_hash;
                const clickSig = targetSig;
                void runAction(key, async () => {
                  await client.approveInbox(runId, entryKey, previewHash);
                  await refreshActive();
                  if (mountedRef.current && targetSigRef.current === clickSig) {
                    closeInspector();
                  }
                });
              }}
            >
              Chấp thuận
            </Button>
            <Button
              variant="danger"
              className="flex-1"
              disabled={isPending(key) || !canDecline}
              onClick={() => {
                if (!trimmedReason) return;
                const runId = activeRun.state.run_id;
                const entryKey = entry.key;
                const previewHash = entry.preview_hash;
                const clickSig = targetSig;
                void runAction(key, async () => {
                  await client.declineInbox(runId, entryKey, previewHash, trimmedReason);
                  await refreshActive();
                  if (mountedRef.current && targetSigRef.current === clickSig) {
                    closeInspector();
                  }
                });
              }}
            >
              Từ chối
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-2.5">
          <label className="flex cursor-pointer items-center gap-2 text-[var(--ink-secondary)]">
            <input
              type="checkbox"
              checked={asSecret}
              onChange={(e) => {
                setAsSecret(e.target.checked);
                setShowSecret(false);
                setSecretValue('');
                setMessage('');
              }}
            />
            <span>Trả lời bảo mật (chỉ giữ trong RAM, không lưu)</span>
          </label>
          <div className="flex items-center gap-1.5">
            <input
              type={asSecret && !showSecret ? 'password' : 'text'}
              autoComplete="off"
              value={asSecret ? secretValue : message}
              onChange={(e) => (asSecret ? setSecretValue(e.target.value) : setMessage(e.target.value))}
              placeholder={asSecret ? 'Nhập giá trị mật...' : 'Nhập câu trả lời...'}
              className="flex-1 rounded-lg border border-[var(--line-strong)] bg-[var(--bg-dim)] px-3 py-2 text-xs text-[var(--ink)] placeholder:text-[var(--muted)]"
            />
            {asSecret ? (
              <Button
                type="button"
                size="sm"
                variant="secondary"
                aria-label={showSecret ? 'Ẩn giá trị mật' : 'Hiện giá trị mật'}
                onClick={() => setShowSecret((v) => !v)}
              >
                {showSecret ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                <span>{showSecret ? 'Ẩn' : 'Hiện'}</span>
              </Button>
            ) : null}
          </div>
          <Button
            variant="primary"
            disabled={isPending(key) || !canSubmitAnswer}
            onClick={() => {
              if (!canSubmitAnswer) return;
              const runId = activeRun.state.run_id;
              const clickSig = targetSig;
              const payload = asSecret
                ? { key: entry.key, preview_hash: entry.preview_hash, secret: secretValue }
                : { key: entry.key, preview_hash: entry.preview_hash, message: message.trim() };
              setSecretValue('');
              setShowSecret(false);
              setMessage('');
              void runAction(key, async () => {
                await client.answerInbox(runId, payload);
                await refreshActive();
                if (mountedRef.current && targetSigRef.current === clickSig) {
                  closeInspector();
                }
              });
            }}
          >
            Gửi trả lời
          </Button>
        </div>
      )}
      {errors[key] ? <p className="text-xs text-[var(--red-text)]">{errors[key]}</p> : null}
    </div>
  );
}
