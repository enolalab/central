import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import type { RunSnapshot } from '../../api/types';
import { CentralProvider, shouldAcceptSnapshot, useCentral } from '../store';

function snap(epoch: string, revision: number): RunSnapshot {
  return {
    instance_epoch: epoch,
    revision,
    last_seq: revision,
    state: {
      run_id: 'r1',
      revision,
      created: true,
      goal: 'g',
      repository: '/repo',
      control: 'Running',
      holds: [],
      active_plan: null,
      pending_plan: null,
      worker_profile: null,
      leader_profile: null,
      world_state: null,
      drift_policy: { auto_cancel_on_stale: false, max_auto_restarts_per_task: 2, global_config_patterns: [] },
      leader_discussion: [],
      plans: [],
      tasks: [],
      attempts: [],
      inbox: [],
      artifacts: [],
      usage: {},
      stale_candidates: [],
    },
  };
}

function Probe() {
  const { theme, toggleTheme, runAction, isPending } = useCentral();
  return (
    <div>
      <span data-testid="theme">{theme}</span>
      <span data-testid="pA">{String(isPending('a'))}</span>
      <span data-testid="pB">{String(isPending('b'))}</span>
      <button onClick={toggleTheme}>Toggle</button>
      <button
        onClick={() => {
          void runAction('a', () => new Promise<void>(() => {}));
        }}
      >
        Start A
      </button>
    </div>
  );
}

describe('Central store', () => {
  it('rejects stale revisions inside the same instance_epoch and accepts new epochs', () => {
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-1', 4))).toBe(false);
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-1', 5))).toBe(true);
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-1', 6))).toBe(true);
    expect(shouldAcceptSnapshot(snap('ep-1', 5), snap('ep-2', 1))).toBe(true);
  });

  it('toggles theme and tracks pendingActions independently per action key', async () => {
    render(
      <CentralProvider>
        <Probe />
      </CentralProvider>,
    );
    expect(screen.getByTestId('theme')).toHaveTextContent('dark');
    await userEvent.click(screen.getByText('Toggle'));
    expect(screen.getByTestId('theme')).toHaveTextContent('light');
    expect(document.documentElement.dataset.theme).toBe('light');

    await userEvent.click(screen.getByText('Start A'));
    expect(screen.getByTestId('pA')).toHaveTextContent('true');
    expect(screen.getByTestId('pB')).toHaveTextContent('false');
  });
});
