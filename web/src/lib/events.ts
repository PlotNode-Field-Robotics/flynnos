// The /events stream: small "something changed" notices; the app refetches
// what it shows. The browser's EventSource reconnects by itself and sends
// Last-Event-ID (the ledger seq), so the server replays what was missed or
// says `resync`. iOS can freeze a backgrounded stream without telling us, so
// when the app comes back to the front a stream that is not open is replaced.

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
  /** The stream ended for good (for example 401): stop and say so. */
  closed(): void;
  /** The stream is open (the server answered). */
  opened?(): void;
}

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

  const open = () => {
    src?.close();
    const s = new EventSource('/events', { withCredentials: true });
    src = s;
    s.addEventListener('changed', (e) => {
      const n = parse<ChangedNotice>((e as MessageEvent<string>).data);
      if (n) h.changed(n);
    });
    s.addEventListener('resync', (e) => {
      const n = parse<ResyncNotice>((e as MessageEvent<string>).data);
      if (n) h.resync(n);
    });
    s.addEventListener('show', (e) => {
      const n = parseShow(parse<unknown>((e as MessageEvent<string>).data));
      if (n) h.show?.(n);
    });
    s.addEventListener('open', () => h.opened?.());
    s.addEventListener('error', () => {
      // CONNECTING: the browser is retrying by itself. CLOSED: it gave up.
      if (s.readyState === EventSource.CLOSED && !stopped) h.closed();
    });
  };

  const onVisible = () => {
    if (document.visibilityState !== 'visible' || stopped) return;
    if (!src || src.readyState !== EventSource.OPEN) open();
  };

  open();
  document.addEventListener('visibilitychange', onVisible);
  return () => {
    stopped = true;
    document.removeEventListener('visibilitychange', onVisible);
    src?.close();
  };
}
