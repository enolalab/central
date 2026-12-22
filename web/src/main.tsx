import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './app.css';

const root = document.getElementById('root');
if (!root) throw new Error('Missing #root element');
createRoot(root).render(
  <StrictMode>
    <div className="p-6 text-sm text-[var(--muted)]">Central đang khởi tạo...</div>
  </StrictMode>,
);
