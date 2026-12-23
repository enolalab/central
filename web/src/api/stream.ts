import type { LeaderActivityView, LeaderPreviewState } from './types';

export async function streamLeaderPreview(
  runId: string,
  attemptId: string,
  token: string,
  onChunk: (text: string, state: LeaderPreviewState) => void,
  signal: AbortSignal,
): Promise<void> {
  if (signal.aborted) return;
  const url = `/app/runs/${encodeURIComponent(runId)}/leader-preview/${encodeURIComponent(attemptId)}`;
  let response: Response;
  try {
    response = await fetch(url, {
      headers: { Authorization: 'Bearer ' + token, Accept: 'text/event-stream' },
      cache: 'no-store',
      signal,
    });
  } catch (err) {
    if (signal.aborted) return;
    throw err;
  }
  if (!response.ok || !response.body) {
    await response.body?.cancel().catch(() => undefined);
    return;
  }

  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let accumulated = '';
  let thinking = '';
  let activities: LeaderActivityView[] = [];
  try {
    while (!signal.aborted) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer = (buffer + decoder.decode(value, { stream: true })).replace(/\r\n/g, '\n');
      const frames = buffer.split('\n\n');
      buffer = frames.pop() ?? '';
      for (const frame of frames) {
        if (signal.aborted) return;
        let eventName = '';
        const dataLines: string[] = [];
        for (const line of frame.split('\n')) {
          if (line.startsWith(':')) continue;
          if (line.startsWith('event:')) {
            eventName = line.slice(6).trim();
          } else if (line.startsWith('data:')) {
            dataLines.push(line.slice(5).trimStart());
          }
        }
        if (eventName === 'done') return;
        if (eventName !== 'preview' || !dataLines.length) continue;
        const raw = dataLines.join('\n');
        try {
          const parsed = JSON.parse(raw) as {
            text?: string;
            delta?: string;
            thinking?: string | null;
            activities?: LeaderActivityView[];
            done?: boolean;
          };
          let changed = false;
          if (typeof parsed.text === 'string') {
            accumulated = parsed.text;
            changed = true;
          } else if (typeof parsed.delta === 'string') {
            accumulated += parsed.delta;
            changed = true;
          }
          if (typeof parsed.thinking === 'string') {
            thinking = parsed.thinking;
            changed = true;
          } else if (parsed.thinking === null && thinking !== '') {
            thinking = '';
            changed = true;
          }
          if (Array.isArray(parsed.activities)) {
            activities = parsed.activities;
            changed = true;
          }
          if (changed) {
            onChunk(accumulated, { text: accumulated, thinking, activities });
          }
          if (parsed.done) return;
        } catch {
          // Ignore malformed JSON payloads on preview frames.
        }
      }
    }
  } catch (err) {
    if (signal.aborted) return;
    throw err;
  } finally {
    await reader.cancel().catch(() => undefined);
  }
}
