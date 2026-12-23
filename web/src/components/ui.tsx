import { X } from 'lucide-react';
import { useEffect, useId, useRef } from 'react';
import type React from 'react';
import { createPortal } from 'react-dom';

export function cn(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ');
}

export interface ButtonProps extends React.ComponentProps<'button'> {
  variant?: 'primary' | 'secondary' | 'danger' | 'ghost';
  size?: 'sm' | 'md';
}

export function Button({
  variant = 'secondary',
  size = 'md',
  type = 'button',
  className,
  ...rest
}: ButtonProps) {
  const variantClass =
    variant === 'primary'
      ? 'bg-[var(--indigo)] text-white border-transparent shadow-xs hover:bg-[var(--indigo-hover)]'
      : variant === 'danger'
        ? 'bg-[var(--red)] text-white border-transparent shadow-xs hover:brightness-110'
        : variant === 'ghost'
          ? 'bg-transparent text-[var(--muted)] border-transparent hover:bg-[var(--elevated)] hover:text-[var(--ink)]'
          : 'bg-[var(--surface)] text-[var(--ink)] border-[var(--line-strong)] hover:bg-[var(--elevated)]';
  const sizeClass =
    size === 'sm' ? 'h-7 px-2.5 text-xs rounded-md gap-1.5' : 'h-9 px-3.5 text-[13px] rounded-lg gap-2';
  return (
    <button
      type={type}
      className={cn(
        'inline-flex items-center justify-center border font-medium whitespace-nowrap transition duration-100 ease-out cursor-pointer disabled:opacity-50 disabled:cursor-default',
        variantClass,
        sizeClass,
        className,
      )}
      {...rest}
    />
  );
}

export type BadgeTone = 'neutral' | 'indigo' | 'teal' | 'amber' | 'red';

export function Badge({
  tone = 'neutral',
  className,
  title,
  children,
}: {
  tone?: BadgeTone;
  className?: string;
  title?: string;
  children: React.ReactNode;
}) {
  const toneClass =
    tone === 'indigo'
      ? 'border-[var(--indigo-border)] bg-[var(--indigo-soft)] text-[var(--indigo-text)]'
      : tone === 'teal'
        ? 'border-[var(--teal-border)] bg-[var(--teal-soft)] text-[var(--teal-text)]'
        : tone === 'amber'
          ? 'border-[var(--amber-border)] bg-[var(--amber-soft)] text-[var(--amber-text)]'
          : tone === 'red'
            ? 'border-[var(--red-border)] bg-[var(--red-soft)] text-[var(--red-text)]'
            : 'border-[var(--line)] bg-[var(--elevated)] text-[var(--ink-secondary)]';
  return (
    <span
      title={title}
      className={cn(
        'inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium leading-tight tabular-nums max-w-full break-words',
        toneClass,
        className,
      )}
    >
      {children}
    </span>
  );
}

export function StatusDot({
  tone,
  pulse = false,
  className,
  title,
  role,
  'aria-label': ariaLabel,
}: {
  tone: 'teal' | 'indigo' | 'amber' | 'red' | 'muted';
  pulse?: boolean;
  className?: string;
  title?: string;
  role?: React.AriaRole;
  'aria-label'?: string;
}) {
  const color =
    tone === 'teal'
      ? 'bg-[var(--teal)]'
      : tone === 'indigo'
        ? 'bg-[var(--indigo)]'
        : tone === 'amber'
          ? 'bg-[var(--amber)]'
          : tone === 'red'
            ? 'bg-[var(--red)]'
            : 'bg-[var(--muted)]';
  return (
    <span
      title={title}
      role={role}
      aria-label={ariaLabel}
      className={cn(
        'inline-block h-2 w-2 shrink-0 rounded-full',
        color,
        pulse && 'animate-pulse',
        className,
      )}
    />
  );
}

export function Kbd({ children }: { children: React.ReactNode }) {
  return (
    <kbd className="font-mono-code inline-flex items-center rounded border border-[var(--line-strong)] bg-[var(--elevated)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--muted)] tabular-nums">
      {children}
    </kbd>
  );
}

export function EmptyState({
  icon,
  title,
  description,
  action,
}: {
  icon?: React.ReactNode;
  title: string;
  description?: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="mx-auto flex max-w-md flex-col items-center justify-center gap-2.5 rounded-xl border border-dashed border-[var(--line-strong)] bg-[var(--surface)] p-7 text-center">
      {icon ? (
        <div className="flex h-10 w-10 items-center justify-center rounded-lg border border-[var(--line)] bg-[var(--elevated)] text-[var(--muted)]">
          {icon}
        </div>
      ) : null}
      <h3 className="text-[14px] font-semibold tracking-tight text-[var(--ink)]">{title}</h3>
      {description ? <p className="text-[12.5px] leading-relaxed text-[var(--muted)]">{description}</p> : null}
      {action ? <div className="mt-2">{action}</div> : null}
    </div>
  );
}

export function DialogFrame({
  open,
  onOpenChange,
  title,
  description,
  widthClass = 'max-w-lg',
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  widthClass?: string;
  children: React.ReactNode;
}) {
  const titleId = useId();
  const descId = useId();
  const contentRef = useRef<HTMLDivElement>(null);
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;

  useEffect(() => {
    if (!open) return;
    const prevActive = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (contentRef.current && !contentRef.current.contains(document.activeElement)) {
      contentRef.current.focus();
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        onOpenChangeRef.current(false);
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
      if (prevActive && prevActive.isConnected) {
        prevActive.focus();
      }
    };
  }, [open]);

  if (!open) return null;

  return createPortal(
    <>
      <div
        aria-hidden="true"
        onClick={() => onOpenChange(false)}
        className="fixed inset-0 z-40 bg-[var(--backdrop)] backdrop-blur-[2px]"
      />
      <div
        ref={contentRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={description ? descId : undefined}
        tabIndex={-1}
        className={cn(
          'fixed left-1/2 top-1/2 z-50 w-[calc(100%-24px)] -translate-x-1/2 -translate-y-1/2 rounded-xl border border-[var(--line-strong)] bg-[var(--surface)] p-5 shadow-2xl max-h-[88dvh] overflow-y-auto outline-none',
          widthClass,
        )}
      >
        <div className="mb-4 flex items-start justify-between gap-3 border-b border-[var(--line)] pb-3">
          <div className="min-w-0">
            <h2 id={titleId} className="text-[15px] font-semibold tracking-tight text-[var(--ink)]">
              {title}
            </h2>
            {description ? (
              <p id={descId} className="mt-0.5 text-xs text-[var(--muted)]">
                {description}
              </p>
            ) : null}
          </div>
          <Button variant="ghost" size="sm" aria-label="Đóng" onClick={() => onOpenChange(false)}>
            <X className="h-4 w-4" />
          </Button>
        </div>
        {children}
      </div>
    </>,
    document.body,
  );
}
