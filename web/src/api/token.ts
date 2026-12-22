export const TOKEN_STORAGE_KEY = 'central.session.token.v1';

export function loadSessionToken(): string {
  try {
    return sessionStorage.getItem(TOKEN_STORAGE_KEY)?.trim() ?? '';
  } catch {
    return '';
  }
}

export function saveSessionToken(token: string): void {
  try {
    const trimmed = token.trim();
    if (trimmed) sessionStorage.setItem(TOKEN_STORAGE_KEY, trimmed);
    else sessionStorage.removeItem(TOKEN_STORAGE_KEY);
  } catch {
    // Session storage disabled; caller keeps token in memory.
  }
}

export function clearSessionToken(): void {
  try {
    sessionStorage.removeItem(TOKEN_STORAGE_KEY);
  } catch {
    // Ignore storage errors.
  }
}
