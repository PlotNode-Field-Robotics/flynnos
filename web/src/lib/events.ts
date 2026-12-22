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
   * The browser gave up on the stream (a 401, or a 502 during a restart). It
   * is tried again with backoff until the returned function is called.
   */
  closed(): void;
  /** The stream is open (the server answered); `again`: it replaces an earlier one. */
  opened?(again: boolean): void;
}

/** The wait before each new try, in ms; the last one repeats. */
const RETRY_MS = [1000, 2000, 4000, 8000, 16000, 30000];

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

  const open = () => {
    clearTimeout(timer);
    const again = src !== null;
    src?.close();
    const s = new EventSource(`/events?after=${encodeURIComponent(lastId || '0')}`, {
      withCredentials: true,
    });
    src = s;
    const seen = (e: Event) => (lastId = (e as MessageEvent<string>).lastEventId || lastId);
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
      const n = parseShow(parse<unknown>((e as MessageEvent<string>).data));
      if (n) h.show?.(n);
    });
    s.addEventListener('open', () => {
      failures = 0;
      h.opened?.(again);
    });
    s.addEventListener('error', () => {
      // CONNECTING: the browser is retrying by itself. CLOSED: it gave up.
      if (s.readyState !== EventSource.CLOSED || stopped) return;
      clearTimeout(timer);
      timer = setTimeout(open, RETRY_MS[Math.min(failures++, RETRY_MS.length - 1)]);
      h.closed();
    });
  };

  const wake = () => {
    if (document.visibilityState !== 'visible' || stopped) return;
    if (!src || src.readyState !== EventSource.OPEN) open();
  };

  open();
  document.addEventListener('visibilitychange', wake);
  addEventListener('online', wake);
  return () => {
    stopped = true;
    clearTimeout(timer);
    document.removeEventListener('visibilitychange', wake);
    removeEventListener('online', wake);
    src?.close();
  };
}
