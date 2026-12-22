import * as Dialog from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import type React from 'react';

export function cn(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ');
}

export interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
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
      ? 'bg-[var(--indigo)] text-white border-transparent hover:brightness-110'
      : variant === 'danger'
        ? 'bg-[var(--red)] text-white border-transparent hover:brightness-110'
        : variant === 'ghost'
          ? 'bg-transparent text-[var(--muted)] border-transparent hover:bg-[var(--elevated)] hover:text-[var(--ink)]'
          : 'bg-[var(--surface)] text-[var(--ink)] border-[var(--line-strong)] hover:bg-[var(--elevated)]';
  const sizeClass =
    size === 'sm' ? 'h-7 px-2.5 text-xs rounded-md gap-1.5' : 'h-9 px-3.5 text-[13px] rounded-lg gap-2';
  return (
    <button
      type={type}
      className={cn(
        'inline-flex items-center justify-center border font-semibold whitespace-nowrap transition cursor-pointer disabled:opacity-50 disabled:cursor-default',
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
      ? 'bg-[var(--indigo-soft)] text-[var(--indigo-text)]'
      : tone === 'teal'
        ? 'bg-[var(--teal-soft)] text-[var(--teal-text)]'
        : tone === 'amber'
          ? 'bg-[var(--amber-soft)] text-[var(--amber-text)]'
          : tone === 'red'
            ? 'bg-[var(--red-soft)] text-[var(--red-text)]'
            : 'bg-[var(--elevated)] text-[var(--muted)]';
  return (
    <span
      title={title}
      className={cn(
        'inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-semibold leading-tight max-w-full break-words',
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
  className,
  title,
}: {
  tone: 'teal' | 'indigo' | 'amber' | 'red' | 'muted';
  className?: string;
  title?: string;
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
  return <span title={title} className={cn('inline-block h-2 w-2 shrink-0 rounded-full', color, className)} />;
}

export function Kbd({ children }: { children: React.ReactNode }) {
  return (
    <kbd className="font-mono-code inline-flex items-center rounded border border-[var(--line-strong)] bg-[var(--elevated)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--muted)]">
      {children}
    </kbd>
  );
}

export function EmptyState({
  title,
  description,
  action,
}: {
  title: string;
  description?: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="mx-auto flex max-w-sm flex-col items-center justify-center gap-2 rounded-xl border border-dashed border-[var(--line-strong)] bg-[var(--surface)] p-6 text-center">
      <h3 className="text-sm font-semibold text-[var(--ink)]">{title}</h3>
      {description ? <p className="text-xs text-[var(--muted)]">{description}</p> : null}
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
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-[var(--backdrop)] backdrop-blur-[1px]" />
        <Dialog.Content
          className={cn(
            'fixed left-1/2 top-1/2 z-50 w-[calc(100%-24px)] -translate-x-1/2 -translate-y-1/2 rounded-xl border border-[var(--line-strong)] bg-[var(--surface)] p-5 shadow-2xl max-h-[88dvh] overflow-y-auto',
            widthClass,
          )}
        >
          <div className="mb-4 flex items-start justify-between gap-3">
            <div className="min-w-0">
              <Dialog.Title className="text-[15px] font-semibold text-[var(--ink)]">{title}</Dialog.Title>
              {description ? (
                <Dialog.Description className="mt-0.5 text-xs text-[var(--muted)]">
                  {description}
                </Dialog.Description>
              ) : null}
            </div>
            <Dialog.Close asChild>
              <Button variant="ghost" size="sm" aria-label="Đóng">
                <X className="h-4 w-4" />
              </Button>
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
