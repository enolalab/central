import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Badge, Button, DialogFrame, EmptyState, Kbd, StatusDot } from '../ui';

describe('UI primitives', () => {
  it('renders Button variants and handles clicks', async () => {
    const onClick = vi.fn();
    render(
      <Button variant="danger" size="sm" onClick={onClick}>
        Dừng &amp; chạy lại
      </Button>,
    );
    const btn = screen.getByRole('button', { name: 'Dừng & chạy lại' });
    await userEvent.click(btn);
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(btn.className).toContain('bg-[var(--red)]');
  });

  it('renders Badge, StatusDot, Kbd, and EmptyState', () => {
    render(
      <>
        <Badge tone="red">Lỗi thời · src/auth.rs</Badge>
        <StatusDot tone="teal" title="Đang chạy" />
        <Kbd>⌘K</Kbd>
        <EmptyState title="Chưa có repo" description="Mở một thư mục Git để bắt đầu." />
      </>,
    );
    expect(screen.getByText('Lỗi thời · src/auth.rs')).toBeInTheDocument();
    expect(screen.getByTitle('Đang chạy')).toBeInTheDocument();
    expect(screen.getByText('⌘K')).toBeInTheDocument();
    expect(screen.getByText('Chưa có repo')).toBeInTheDocument();
  });

  it('opens DialogFrame and closes on Escape', async () => {
    const onOpenChange = vi.fn();
    render(
      <DialogFrame open onOpenChange={onOpenChange} title="Kết nối Central">
        <p>Nhập khoá truy cập</p>
      </DialogFrame>,
    );
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.getByText('Nhập khoá truy cập')).toBeInTheDocument();
    await userEvent.keyboard('{Escape}');
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
