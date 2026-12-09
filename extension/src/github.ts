// Sea ticket status on GitHub pull request pages (read-only).

export const GITHUB_ORIGIN_PATTERN = "https://github.com/*";
export const GITHUB_SCRIPT_ID = "flynnos-github-pr";

export interface PrRef {
  repo: string;
  pr: number;
}

const PR_PATH = /^\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/pull\/(\d{1,9})(?:\/|$)/;

/** Parse a github.com pull request URL; null for anything else. */
export function parsePrUrl(url: string): PrRef | null {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return null;
  }
  if (u.origin !== "https://github.com") return null;
  const m = PR_PATH.exec(u.pathname);
  if (!m || !m[1] || !m[2] || !m[3]) return null;
  return { repo: `${m[1]}/${m[2]}`, pr: Number(m[3]) };
}

/** Messages between the GitHub content script and the background worker. */
export interface PrStatusRequest {
  type: "pr-status";
  repo: string;
  pr: number;
}
export type PrStatusReply =
  | { ok: true; tickets: { id: string; title: string; status: string }[] }
  | { ok: false; message: string; retryable?: boolean };
