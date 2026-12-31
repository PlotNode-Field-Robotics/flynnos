// Adding files to a ticket (FT-676): the ticket page's Files tab and the New
// ticket form share this. One file is two steps: its bytes go to
// POST /api/v1/upload (crates/flynnos-portal-api/src/upload.rs), which stores
// them attached to nothing, then one `attach` command links them to the
// ticket. A step that worked is not done again when the person tries again.

import type { Attachment } from 'svelte/attachments';
import { ApiFailure, BUILD_HEADER, BUILD_ID, failure } from './api';
import { forget, newKey } from './bulk';
import { getItem } from './item';
import { saveOp } from './ticketEdit';

/** The largest file the server takes (MAX_UPLOAD_BYTES in upload.rs). */
export const MAX_FILE_MB = 25;
const MAX_FILE_BYTES = MAX_FILE_MB * 1024 * 1024;

/** What the server stored: the blob id `attach` takes and the name it kept. */
interface Stored {
  blob: string;
  filename: string;
}

/** One picked file and how far it has got. */
export interface Picked {
  /** Also the upload's idempotency key: trying again can never store it twice. */
  key: string;
  file: File;
  state: 'waiting' | 'sending' | 'failed' | 'done';
  /** How much of it has been sent, 0 to 100. */
  percent: number;
  /** Why it failed, in plain words. */
  error: string;
  /** Trying again cannot help (too big, empty). */
  hopeless: boolean;
  stored: Stored | null;
}

/** A picked file, refused at once when the server would refuse it anyway. */
export function pick(file: File): Picked {
  const error = file.size === 0 ? 'It is empty.' : file.size > MAX_FILE_BYTES ? `It is over ${MAX_FILE_MB} MB, the most a file can be.` : '';
  return { key: newKey(), file, state: error ? 'failed' : 'waiting', percent: 0, error, hopeless: error !== '', stored: null };
}

/** The browser could not read the file (a folder, or it was moved). */
class Unreadable extends Error {}

/**
 * Send the bytes. XMLHttpRequest, because fetch cannot say how much was sent.
 * With `expect`, the server stores the file only if its bytes are of that sort.
 */
export async function send(p: Picked, expect?: 'picture'): Promise<Stored> {
  const bytes = await p.file.arrayBuffer().catch(() => {
    throw new Unreadable();
  });
  const res = await new Promise<Response>((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open('POST', '/api/v1/upload');
    x.setRequestHeader('Accept', 'application/json');
    x.setRequestHeader('Content-Type', 'application/octet-stream');
    x.setRequestHeader(BUILD_HEADER, BUILD_ID);
    // half of a surrogate pair cannot be encoded: it becomes _
    x.setRequestHeader('X-Flynn-Filename', encodeURIComponent(p.file.name.replace(/[\uD800-\uDFFF]/gu, '_')));
    x.setRequestHeader('X-Flynn-Key', p.key);
    if (expect) x.setRequestHeader('X-Flynn-Expect', expect);
    x.upload.onprogress = (e) => {
      if (e.lengthComputable && e.total > 0) p.percent = Math.round((e.loaded / e.total) * 100);
    };
    x.onload = () => resolve(new Response(x.responseText, { status: x.status }));
    x.onerror = () => reject(new Error('no answer'));
    x.onabort = x.onerror;
    x.send(bytes);
  });
  if (!res.ok) throw await failure(res);
  const r = (await res.json()) as Partial<Stored>;
  if (typeof r.blob !== 'string' || typeof r.filename !== 'string') throw new Error('not an upload answer');
  return { blob: r.blob, filename: r.filename };
}

/** Why a file was not added, in plain words. */
export function uploadText(e: unknown): string {
  if (e instanceof Unreadable) return 'This device could not read it. Is it a folder, or was it moved?';
  if (!(e instanceof ApiFailure)) return 'Could not reach the server.';
  switch (e.code) {
    case 'sign_in_required':
      return 'You are signed out.';
    case 'too_large':
      return `It is over ${MAX_FILE_MB} MB, the most a file can be.`;
    case 'not_a_picture':
      return 'It is not a JPEG, PNG, GIF or WebP picture.';
    case 'store_full':
      return 'The file store is full.';
    case 'bad_name':
      return 'The server does not take its name. Rename the file and add it again.';
    case 'busy':
      return 'The server is busy with other files.';
    case 'stalled':
    case 'cut_off':
      return 'The upload stopped part way.';
    default:
      return `The server said no (${e.status}).`;
  }
}

/** Is this very file (the same bytes under the same name) on ticket `id` now? */
async function isOn(id: string, s: Stored): Promise<boolean> {
  const it = await getItem(id);
  return (it.attachments ?? []).some((a) => `blob:sha256:${a.hash}` === s.blob && a.filename === s.filename);
}

/** Upload one file and attach it to ticket `id`. False: `p.error` says why. */
async function add(id: string, p: Picked, where: string): Promise<boolean> {
  p.state = 'sending';
  p.error = '';
  try {
    // stored by an earlier try: its attach may be in though the answer was lost
    const again = p.stored !== null;
    p.stored ??= await send(p);
    const op = { op: 'attach', id, blob: p.stored.blob, filename: p.stored.filename };
    if (again && (await isOn(id, p.stored))) forget([op]);
    else await saveOp(op, `added a file ${where}`);
    p.state = 'done';
    return true;
  } catch (e) {
    p.state = 'failed';
    p.error = uploadText(e);
    return false;
  }
}

/** The end of the line: every batch of this page waits for the one before it. */
let line: Promise<unknown> = Promise.resolve();

/**
 * Add the waiting files to ticket `id`, one after the other (the server takes
 * few at once). One that fails never stops the rest, and this never throws.
 * Resolves with how many were added. `where` ends the recorded reason ("on the
 * ticket page").
 */
export function addAll(id: string, files: Picked[], where: string): Promise<number> {
  const run = line.then(async () => {
    let added = 0;
    for (const p of files) if (p.state === 'waiting' && (await add(id, p, where))) added += 1;
    return added;
  });
  line = run;
  return run;
}

// Files a new ticket was made without, by ticket id: its page takes them over
// so the person can try again there.
const held = new Map<string, Picked[]>();

export function holdFor(id: string, files: Picked[]) {
  if (files.length > 0) held.set(id, files);
}

export function takeHeld(id: string): Picked[] {
  const files = held.get(id) ?? [];
  held.delete(id);
  return files;
}

/**
 * Let files be dropped on an element. `over` says whether a drag with files is
 * above it. A file dropped beside it does nothing: without this the browser
 * would leave the page to open the file, and what was typed would be lost.
 */
export function dropZone(onfiles: (files: File[]) => void, over: (on: boolean) => void): Attachment<HTMLElement> {
  return (el) => {
    // enter and leave also fire for every child, so they are counted
    let depth = 0;
    const withFiles = (e: DragEvent) => !!e.dataTransfer?.types.includes('Files');
    const end = () => {
      depth = 0;
      over(false);
    };
    const on = new AbortController();
    const opt = { signal: on.signal };
    el.addEventListener('dragenter', (e) => {
      if (withFiles(e) && ++depth === 1) over(true);
    }, opt);
    el.addEventListener('dragleave', (e) => {
      if (withFiles(e) && --depth <= 0) end();
    }, opt);
    el.addEventListener('drop', (e) => {
      if (!withFiles(e)) return;
      e.preventDefault();
      end();
      onfiles([...(e.dataTransfer?.files ?? [])]);
    }, opt);
    const stay = (e: DragEvent) => {
      if (withFiles(e)) e.preventDefault();
    };
    addEventListener('dragover', stay, opt);
    addEventListener('drop', stay, opt);
    return () => on.abort();
  };
}
