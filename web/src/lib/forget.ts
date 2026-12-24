// The owner's forget-a-file (FT-1554): what the server knows about one stored
// file before it is forgotten (POST /api/v1/owner/file, a read). The forget
// itself goes through the owner step-up (lib/auth.ts asOwner).
import { getJson, postJson } from './api';

/** One place the file is used, on an item that may be named. */
export interface FilePlace {
  item: string;
  kind: string;
  live: boolean;
  /** An attachment (`LK-n`) ... */
  link?: string;
  /** ... or the field of the item that names the file ... */
  field?: string;
  /** ... or a comment (`cm-n`) on it that does. */
  comment?: string;
}

export interface FileReport {
  blob: string;
  size: number;
  mime: string;
  names: string[];
  /** When the bytes were first sent, and by whom. */
  uploaded: { at: number; by: string };
  /** Said when a hidden item uses the file, or no name is recorded. */
  name_note?: string;
  /** Sent back with the forget: the server refuses if it is no longer so. */
  uses: string[];
  places: FilePlace[];
  /** Uses on records that are never named here: a count. */
  hidden: number;
  /** Why it may not be forgotten now; empty when it may. */
  blockers: string[];
  text_stays_in_history: boolean;
  forgotten?: { at: number };
  /** Codex articles an older version of which names the file. */
  older?: string[];
}

export function readFile(hex: string): Promise<FileReport> {
  return postJson<FileReport>('/owner/file', { blob: `blob:sha256:${hex}` });
}

/** One stored file that is on no item. */
export interface LooseFile {
  blob: string;
  /** Empty: it has none, or (`name_hidden`) it is not said. */
  names: string[];
  /** A record that is never named here once used it: no name, no download. */
  name_hidden: boolean;
  /** Codex articles an older version of which names the file. */
  older?: string[];
  /** It waits for a page: never attached to anything. */
  never_used: boolean;
  /** What it was taken off, when that may be named; `removed_at` when that
   * item was itself removed. */
  from: { item: string; removed_at: number | null } | null;
  mime: string;
  size: number;
  uploaded: { at: number; by: string };
}

export interface LooseList {
  /** The never used first, then newest first; at most 200. */
  files: LooseFile[];
  total: number;
  /** How many of `total` were never attached. */
  never: number;
  /** Files only records that are never named here use: a count. */
  hidden: number;
}

export function listLoose(): Promise<LooseList> {
  return getJson<LooseList>('/owner/files');
}
