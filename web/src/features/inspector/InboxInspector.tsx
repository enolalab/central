import { useEffect, useState } from 'react';
import { Badge, Button } from '../../components/ui';
import { useCentral } from '../../state/store';

export function InboxInspector({ inboxKey }: { inboxKey: string }) {
  const { activeRun, client, runAction, isPending, errors, closeInspector, refreshActive } = useCentral();
  const entry = activeRun?.state.inbox.find((e) => e.key === inboxKey);

  const entrySig = entry ? `${inboxKey}:${entry.key}:${Boolean(entry.is_secret)}` : inboxKey;
  const [syncedSig, setSyncedSig] = useState(entrySig);
  const [reason, setReason] = useState('');
  const [message, setMessage] = useState('');
  const [secretValue, setSecretValue] = useState('');
  const [asSecret, setAsSecret] = useState(() => Boolean(entry?.is_secret));

  if (entrySig !== syncedSig) {
    setSyncedSig(entrySig);
    setAsSecret(Boolean(entry?.is_secret));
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
  const isApproval = entry.kind === 'approval';
  const canSubmitAnswer = (asSecret ? secretValue : message).trim().length > 0;

  return (
    <div className="flex flex-col gap-3 text-xs">
      <Badge tone="amber">{isApproval ? 'Yêu cầu phê duyệt' : 'Câu hỏi đang chờ'}</Badge>
      <p className="rounded-lg border border-[var(--line)] bg-[var(--bg)] p-3 whitespace-pre-wrap text-[var(--ink)]">
        {entry.preview}
      </p>
      <div className="font-mono-code break-all text-[10px] text-[var(--muted)]">
        preview_hash: {entry.preview_hash}
      </div>

      {isApproval ? (
        <div className="flex flex-col gap-2">
          <input
            value={reason}
            onChange={(e) => setReason(e.target.value)}
            placeholder="Lý do từ chối (tuỳ chọn)"
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
          />
          <div className="flex gap-2">
            <Button
              variant="primary"
              className="flex-1"
              disabled={isPending(key)}
              onClick={() =>
                void runAction(key, async () => {
                  await client.approveInbox(activeRun.state.run_id, entry.key, entry.preview_hash);
                  await refreshActive();
                  closeInspector();
                })
              }
            >
              Chấp thuận
            </Button>
            <Button
              variant="danger"
              className="flex-1"
              disabled={isPending(key)}
              onClick={() =>
                void runAction(key, async () => {
                  await client.declineInbox(activeRun.state.run_id, entry.key, entry.preview_hash, reason || undefined);
                  await refreshActive();
                  closeInspector();
                })
              }
            >
              Từ chối
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-2">
          <label className="flex cursor-pointer items-center gap-2">
            <input
              type="checkbox"
              checked={asSecret}
              onChange={(e) => {
                setAsSecret(e.target.checked);
                setSecretValue('');
                setMessage('');
              }}
            />
            <span>Trả lời bảo mật (chỉ giữ trong RAM, không lưu)</span>
          </label>
          <input
            type={asSecret ? 'password' : 'text'}
            autoComplete="off"
            value={asSecret ? secretValue : message}
            onChange={(e) => (asSecret ? setSecretValue(e.target.value) : setMessage(e.target.value))}
            placeholder={asSecret ? 'Nhập giá trị mật...' : 'Nhập câu trả lời...'}
            className="rounded-lg border border-[var(--line-strong)] bg-[var(--bg)] px-2.5 py-1.5"
          />
          <Button
            variant="primary"
            disabled={isPending(key) || !canSubmitAnswer}
            onClick={() => {
              if (!canSubmitAnswer) return;
              const payload = asSecret
                ? { key: entry.key, preview_hash: entry.preview_hash, secret: secretValue }
                : { key: entry.key, preview_hash: entry.preview_hash, message: message.trim() };
              setSecretValue('');
              setMessage('');
              void runAction(key, async () => {
                await client.answerInbox(activeRun.state.run_id, payload);
                await refreshActive();
                closeInspector();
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
