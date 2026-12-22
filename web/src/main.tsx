import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import './app.css';
import { CentralProvider } from './state/store';

const root = document.getElementById('root');
if (!root) throw new Error('Missing #root element');
createRoot(root).render(
  <StrictMode>
    <CentralProvider>
      <App />
    </CentralProvider>
  </StrictMode>,
);
