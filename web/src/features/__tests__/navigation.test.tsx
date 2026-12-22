import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it } from 'vitest';
import { CentralProvider, useCentral } from '../../state/store';
import { GlobalAttentionFeed } from '../attention/GlobalAttentionFeed';
import { CommandPalette } from '../command-palette/CommandPalette';
import { ContextBar } from '../shell/ContextBar';
import { Sidebar } from '../sidebar/Sidebar';

function ModalProbe() {
  const { modal, inspector, theme } = useCentral();
  return (
    <div data-testid="probe">
      <span data-testid="modal">{modal}</span>
      <span data-testid="inspector">{inspector.kind}</span>
      <span data-testid="theme">{theme}</span>
    </div>
  );
}

describe('Navigation shell', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  it('renders brand, Global Attention entry, ⌘K trigger, and footer controls in Sidebar', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <ContextBar />
        <GlobalAttentionFeed />
        <CommandPalette />
      </CentralProvider>,
    );
    expect(screen.getByText('Central')).toBeInTheDocument();
    expect(screen.getByText('Cần bạn')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /⌘K/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Mở repo/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Agent/i })).toBeInTheDocument();
    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByPlaceholderText(/Tìm repo, run, lệnh/i)).toBeInTheDocument();
  });

  it('switches to GlobalAttentionFeed and updates ContextBar when clicking Cần bạn', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <ContextBar />
        <GlobalAttentionFeed />
        <CommandPalette />
      </CentralProvider>,
    );

    expect(screen.getByText('Chưa chọn repo')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /Cần bạn/i }));
    expect(screen.getByText('Hàng đợi cần bạn xử lý (toàn cục)')).toBeInTheDocument();
    expect(screen.getByText('Không có việc nào đang chờ bạn')).toBeInTheDocument();
  });

  it('filters commands in CommandPalette, closes on action, and keeps agent-settings open', async () => {
    render(
      <CentralProvider>
        <Sidebar />
        <CommandPalette />
        <ModalProbe />
      </CentralProvider>,
    );

    await userEvent.click(screen.getByRole('button', { name: /⌘K/i }));
    const input = screen.getByPlaceholderText(/Tìm repo, run, lệnh/i);
    await userEvent.type(input, 'Drift');
    await userEvent.click(screen.getByRole('button', { name: /Mở Drift & tính hợp lệ lượt chạy/i }));
    expect(screen.getByTestId('inspector')).toHaveTextContent('drift-overview');
    expect(screen.getByTestId('modal')).toHaveTextContent('none');

    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByTestId('modal')).toHaveTextContent('palette');
    await userEvent.click(screen.getByRole('button', { name: /Cài đặt Agent & Provider/i }));
    expect(screen.getByTestId('modal')).toHaveTextContent('agent-settings');

    await userEvent.keyboard('{Control>}k{/Control}');
    expect(screen.getByTestId('modal')).toHaveTextContent('palette');
    await userEvent.click(screen.getByRole('button', { name: /Chuyển giao diện Sáng \/ Tối/i }));
    expect(screen.getByTestId('theme')).toHaveTextContent('light');
    expect(screen.getByTestId('modal')).toHaveTextContent('none');
  });
});
