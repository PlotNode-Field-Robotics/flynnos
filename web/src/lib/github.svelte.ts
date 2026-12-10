// The GitHub screen's data: the last real answer from GET /api/v1/github and
// whether the next ask worked. Nothing is invented: before the first answer
// there is no data, and when asking fails the last answer stays, marked old.

import { getJson } from './api';
import type { GithubStatus } from './types';

/** How often the screen asks while it is on screen. */
export const POLL_MS = 30_000;

export const github = $state({
  data: null as GithubStatus | null,
  /** Local time (ms) of the last answer that worked. */
  okAt: null as number | null,
  failed: false,
  loading: true,
  /** Local clock, moved on every ask, so "ago" texts stay honest. */
  now: Date.now(),
});

let inflight: AbortController | undefined;

export async function refreshGithub(): Promise<void> {
  inflight?.abort();
  const ac = new AbortController();
  inflight = ac;
  try {
    const d = await getJson<GithubStatus>('/github', ac.signal);
    if (ac.signal.aborted) return;
    github.data = d;
    github.okAt = Date.now();
    github.failed = false;
  } catch {
    if (ac.signal.aborted) return;
    github.failed = true;
  } finally {
    if (!ac.signal.aborted) {
      github.loading = false;
      github.now = Date.now();
    }
  }
}

/** Ask now and then every POLL_MS while the page is visible. Returns the stop. */
export function startGithub(): () => void {
  void refreshGithub();
  const timer = setInterval(() => {
    if (document.visibilityState === 'visible') void refreshGithub();
  }, POLL_MS);
  const onVisible = () => {
    if (document.visibilityState === 'visible') void refreshGithub();
  };
  document.addEventListener('visibilitychange', onVisible);
  addEventListener('online', onVisible);
  return () => {
    clearInterval(timer);
    document.removeEventListener('visibilitychange', onVisible);
    removeEventListener('online', onVisible);
    inflight?.abort();
  };
}

const REPO = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?\/[A-Za-z0-9._-]{1,100}$/;

/**
 * A github.com address built from a repository name and a number only, never
 * from free text. A name that is not a plain owner/name gives no link.
 */
export function githubUrl(repo: string, kind: 'repo' | 'pull' | 'actions', n?: number): string | null {
  if (!REPO.test(repo) || repo.includes('..') || repo.endsWith('/.')) return null;
  const base = `https://github.com/${repo}`;
  if (kind === 'repo') return base;
  if (kind === 'actions') return `${base}/actions`;
  if (typeof n !== 'number' || !Number.isSafeInteger(n) || n < 1) return null;
  return `${base}/pull/${n}`;
}
