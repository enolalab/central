export async function streamLeaderPreview(
  runId: string,
  attemptId: string,
  token: string,
  onChunk: (text: string) => void,
  signal: AbortSignal,
): Promise<void> {
  const url = `/app/runs/${encodeURIComponent(runId)}/leader-preview/${encodeURIComponent(attemptId)}`;
  const response = await fetch(url, {
    headers: { Authorization: 'Bearer ' + token, Accept: 'text/event-stream' },
    cache: 'no-store',
    signal,
  });
  if (!response.ok || !response.body) return;

  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let accumulated = '';
  try {
    while (!signal.aborted) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const frames = buffer.split('\n\n');
      buffer = frames.pop() ?? '';
      for (const frame of frames) {
        const dataLines = frame
          .split('\n')
          .filter((line) => line.startsWith('data:'))
          .map((line) => line.slice(5).trimStart());
        if (!dataLines.length) continue;
        const raw = dataLines.join('\n');
        try {
          const parsed = JSON.parse(raw) as { text?: string; delta?: string; done?: boolean };
          if (typeof parsed.text === 'string') {
            accumulated = parsed.text;
            onChunk(accumulated);
          } else if (typeof parsed.delta === 'string') {
            accumulated += parsed.delta;
            onChunk(accumulated);
          }
          if (parsed.done) return;
        } catch {
          // Non-JSON keepalive or comment frame.
        }
      }
    }
  } finally {
    await reader.cancel().catch(() => undefined);
  }
}
