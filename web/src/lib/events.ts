// The /events stream: small "something changed" notices; the app refetches
// what it shows. The browser's EventSource reconnects by itself and sends
// Last-Event-ID (the ledger seq), so the server replays what was missed or
// says `resync`. It gives up on any answer that is not a stream (502 while the
// server restarts, 429), so then a new one is made here, with backoff. iOS can
// freeze a backgrounded stream without telling us, so when the app comes back
// to the front a stream that is not open is replaced. A new EventSource cannot
// send the header: it says where to resume from in `?after=`. The first one
// asks with `after=0`, which makes the server say `resync` with its head seq,
// so there is an id to resume from before anything has changed.
//
// A stream can be dead and still say it is open (FT-1710). The server's
// heartbeat is an SSE comment, which EventSource never hands to the page, so a
// quiet stream is checked by replacing it: the new one must open. A refused
// replacement is tried again before anything is said, because the server counts
// the old stream against the session's limit for a while after it is closed.
// Whenever no stream opens in time, `closed` is reported.

import { parseShow } from './followAllowed';
import type { ChangedNotice, ResyncNotice, ShowNotice } from './types';

export interface EventHandlers {
  changed(n: ChangedNotice): void;
  resync(n: ResyncNotice): void;
  /**
   * Claude put a page on this device (FT-283). Only a checked, allowed path
   * reaches it; garbage and refused paths are dropped here. The event has no
   * id, so it never moves the Last-Event-ID the change stream resumes from.
   */
  show?(n: ShowNotice): void;
  /**
   * The stream is not answering: the browser gave up on it (a 401, or a 502
   * during a restart), or none has opened in time. It is tried again with
   * backoff until the returned function is called.
   */
  closed(): void;
  /** The stream is open (the server answered); `again`: it replaces an earlier one. */
  opened?(again: boolean): void;
}

/** The wait before each new try, in ms; the last one repeats. */
const RETRY_MS = [1000, 2000, 4000, 8000, 16000, 30000];
/**
 * How long a stream may take to open, or the browser to reconnect it. Longer
 * than the browser's own wait before it retries (a few seconds), so the normal
 * end of a stream shows nothing.
 */
const ANSWER_MS = 10_000;
/** A stream that has said nothing for this long is replaced, to see that the server still answers. */
const QUIET_MS = 60_000;
/** How long a check of a quiet stream may take in all: longer than the server holds a closed stream's place (about 20 s). */
const CHECK_MS = 30_000;
/** The wait before a refused check is tried again. */
const CHECK_RETRY_MS = 5_000;

function parse<T>(data: string): T | null {
  try {
    return JSON.parse(data) as T;
  } catch {
    return null;
  }
}

/** Open the stream; call the returned function to close it. */
export function connectEvents(h: EventHandlers): () => void {
  let src: EventSource | null = null;
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let failures = 0;
  /** The newest ledger seq a notice carried: where a new stream resumes. */
  let lastId = '';
  /** Running while a stream still has to open. */
  let due: ReturnType<typeof setTimeout> | undefined;
  let quiet: ReturnType<typeof setTimeout> | undefined;
  /** When the stream last opened or sent a notice. */
  let heard = 0;
  /** `closed` was reported and no stream has opened since. */
  let lost = false;
  /** A quiet stream is being checked: opening it reloads nothing. */
  let checking = false;

  const retry = () => {
    clearTimeout(timer);
    timer = setTimeout(() => open(), RETRY_MS[Math.min(failures++, RETRY_MS.length - 1)]);
  };
  const answered = () => {
    clearTimeout(due);
    due = undefined;
  };
  const giveUp = () => {
    answered();
    checking = false;
    lost = true;
    retry();
    h.closed();
  };
  // one deadline per outage: the browser's further tries do not move it
  const awaitAnswer = () => {
    due ??= setTimeout(giveUp, checking ? CHECK_MS : ANSWER_MS);
  };
  const check = () => {
    checking = true;
    open();
  };
  const alive = () => {
    heard = Date.now();
    clearTimeout(quiet);
    // a hidden tab is not checked: wake() does it when the tab is shown
    quiet = setTimeout(() => {
      if (document.visibilityState === 'visible') check();
    }, QUIET_MS);
  };

  const open = () => {
    clearTimeout(timer);
    clearTimeout(quiet);
    // a new stream gets its whole time; the tries of one check share theirs
    if (!checking) answered();
    const again = src !== null;
    src?.close();
    const s = new EventSource(`/events?after=${encodeURIComponent(lastId || '0')}`, {
      withCredentials: true,
    });
    src = s;
    const seen = (e: Event) => {
      alive();
      lastId = (e as MessageEvent<string>).lastEventId || lastId;
    };
    s.addEventListener('changed', (e) => {
      seen(e);
      const n = parse<ChangedNotice>((e as MessageEvent<string>).data);
      if (n) h.changed(n);
    });
    s.addEventListener('resync', (e) => {
      seen(e);
      const n = parse<ResyncNotice>((e as MessageEvent<string>).data);
      if (n) h.resync(n);
    });
    s.addEventListener('show', (e) => {
      alive();
      const n = parseShow(parse<unknown>((e as MessageEvent<string>).data));
      if (n) h.show?.(n);
    });
    s.addEventListener('open', () => {
      failures = 0;
      clearTimeout(timer);
      answered();
      alive();
      h.opened?.(lost || (again && !checking));
      lost = false;
      checking = false;
    });
    s.addEventListener('error', () => {
      if (stopped) return;
      clearTimeout(quiet);
      // CONNECTING: the browser is retrying by itself. CLOSED: it gave up.
      if (s.readyState !== EventSource.CLOSED) awaitAnswer();
      else if (checking) timer = setTimeout(open, CHECK_RETRY_MS);
      else giveUp();
    });
    awaitAnswer();
  };

  const wake = () => {
    if (document.visibilityState !== 'visible' || stopped) return;
    if (!src || src.readyState !== EventSource.OPEN) open();
    else if (Date.now() - heard >= ANSWER_MS) check();
  };

  open();
  document.addEventListener('visibilitychange', wake);
  addEventListener('online', wake);
  return () => {
    stopped = true;
    clearTimeout(timer);
    clearTimeout(quiet);
    answered();
    document.removeEventListener('visibilitychange', wake);
    removeEventListener('online', wake);
    src?.close();
  };
}
