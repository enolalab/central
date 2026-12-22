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

  it('opens DialogFrame and closes on Escape and close button without injecting <style> tags', async () => {
    const stylesBefore = document.head.querySelectorAll('style').length;
    const onOpenChange = vi.fn();
    render(
      <DialogFrame open onOpenChange={onOpenChange} title="Kết nối Central">
        <p>Nhập khoá truy cập</p>
      </DialogFrame>,
    );
    const dialog = screen.getByRole('dialog');
    expect(dialog).toBeInTheDocument();
    expect(dialog).toHaveAttribute('aria-modal', 'true');
    expect(dialog).not.toHaveAttribute('aria-describedby');
    expect(screen.getByText('Nhập khoá truy cập')).toBeInTheDocument();
    expect(document.head.querySelectorAll('style').length).toBe(stylesBefore);

    await userEvent.keyboard('{Escape}');
    expect(onOpenChange).toHaveBeenCalledWith(false);

    await userEvent.click(screen.getByRole('button', { name: 'Đóng' }));
    expect(onOpenChange).toHaveBeenCalledTimes(2);
    expect(onOpenChange).toHaveBeenLastCalledWith(false);
    expect(document.head.querySelectorAll('style').length).toBe(stylesBefore);
  });

  it('links DialogFrame description via aria-describedby when provided', () => {
    render(
      <DialogFrame open onOpenChange={vi.fn()} title="Tiêu đề" description="Mô tả ngắn">
        <p>Nội dung</p>
      </DialogFrame>,
    );
    const dialog = screen.getByRole('dialog');
    const descId = dialog.getAttribute('aria-describedby');
    expect(descId).toBeTruthy();
    expect(document.getElementById(descId!)).toHaveTextContent('Mô tả ngắn');
  });
});
