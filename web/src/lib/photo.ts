// Codex C8 (FT-1035): a photo taken on the phone, added to an article. The
// file gets a dated name (an iPhone calls every shot image.jpg, and the same
// name again is a new version of the old file), then one plan attaches it
// with its caption and, when a section was picked, puts a figure line at the
// end of that section, pinned to the version on screen.

/** A photo's name: `photo-2026-12-16-213005.jpg`, from the time it was taken. */
export function photoName(type: string, at: Date): string {
  const ext = ({ 'image/jpeg': 'jpg', 'image/png': 'png', 'image/webp': 'webp', 'image/heic': 'heic', 'image/heif': 'heif', 'image/gif': 'gif' } as Record<string, string>)[type.toLowerCase()] ?? 'jpg';
  const two = (n: number) => String(n).padStart(2, '0');
  const d = `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
  return `photo-${d}-${two(at.getHours())}${two(at.getMinutes())}${two(at.getSeconds())}.${ext}`;
}

/** A caption as one line of figure text: no line breaks, no brackets that would end it. */
export function captionLine(caption: string): string {
  return caption.replace(/\s+/g, ' ').replace(/[[\]]/g, '').trim();
}

/** The body's sections a photo can go in: its `#` and `##` headings, in order. */
export function bodySections(body: string): { line: number; label: string }[] {
  const out: { line: number; label: string }[] = [];
  let fence = false;
  body.split('\n').forEach((l, i) => {
    if (/^\s*(```|~~~)/.test(l)) fence = !fence;
    const m = fence ? null : /^(#{1,2})\s+(.+?)\s*#*\s*$/.exec(l);
    if (m) out.push({ line: i, label: m[2] ?? '' });
  });
  return out;
}

/**
 * The body with a figure line for `file` added at the end of the section
 * whose heading is on line `line` (before the next heading of the same or a
 * higher level, or at the end). Nothing else in the text changes.
 */
export function withFigure(body: string, line: number, file: string, caption: string): string {
  const lines = body.split('\n');
  const head = /^(#{1,6})\s/.exec(lines[line] ?? '');
  const level = head ? (head[1] ?? '#').length : 6;
  let end = lines.length;
  let fence = false;
  for (let i = line + 1; i < lines.length; i++) {
    const l = lines[i] ?? '';
    if (/^\s*(```|~~~)/.test(l)) fence = !fence;
    const h = fence ? null : /^(#{1,6})\s/.exec(l);
    if (h && (h[1] ?? '').length <= level) {
      end = i;
      break;
    }
  }
  // back over the blank lines that end the section, so the figure sits with it
  let at = end;
  while (at > line + 1 && (lines[at - 1] ?? '').trim() === '') at--;
  const figure = `![${captionLine(caption)}](file:${file})`;
  const before = lines.slice(0, at);
  const after = lines.slice(at);
  // one blank line before the figure; after it, the blank lines that were there, or one
  const gap = after.length && (after[0] ?? '').trim() !== '' ? [''] : [];
  return [...before, '', figure, ...gap, ...after].join('\n');
}
