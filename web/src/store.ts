// What the app keeps on the phone between opens: the workspace chosen, what
// you were typing, and the last answers the server gave, so it shows a pool at
// once and still shows something when the server drops out of reach. Storage
// can be missing or full, as in a private tab, so every call is allowed to fail.

const PREFIX = "treetop:";

/** Keeps something of the user's own, such as a choice or a draft, across releases. */
export function remember(key: string, value: unknown): void {
  try {
    localStorage.setItem(PREFIX + key, JSON.stringify(value));
  } catch {
    // Not kept; the next open asks the server instead.
  }
}

export function recall<T>(key: string): T | null {
  try {
    const raw = localStorage.getItem(PREFIX + key);
    return raw === null ? null : (JSON.parse(raw) as T);
  } catch {
    return null;
  }
}

// The built script's own path, which carries a hash of its contents, so it
// changes with every release whose app changes. An answer kept by another
// build may be in a shape this one does not read, as a pool saved before
// cards had a row was, which stopped the app from starting.
const BUILD = new URL(import.meta.url).pathname;

interface Kept<T> {
  build: string;
  value: T;
}

/** Keeps a copy of the server's answer, for this build only. */
export function cache(key: string, value: unknown): void {
  remember(key, { build: BUILD, value } satisfies Kept<unknown>);
}

/** The copy this build kept, or null when there is none or another build kept it. */
export function cached<T>(key: string): T | null {
  const kept = recall<Partial<Kept<T>>>(key);
  return kept?.build === BUILD ? (kept.value ?? null) : null;
}
