// What the page can show of a loose or attached file (FT-2010): the pure rule,
// so it can be tried without a page. Nothing from a file is ever run or built
// into the page as HTML: words are drawn as text (or by the safe Markdown
// reader), a picture only as an <img>, a PDF only as the server's page
// pictures. So HTML and SVG files are read as words, and every other type is a
// download.

export type ViewKind = 'picture' | 'pdf' | 'markdown' | 'text';

/** The biggest file read into the page as words, and as a picture. */
export const MAX_TEXT = 1024 * 1024;
export const MAX_PICTURE = 25 * 1024 * 1024;

const PICTURES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];

// A text file with a colour code or another control byte in it (a terminal log)
// is stored as unknown bytes; its name still says it is words.
const TEXT_NAME = /\.(txt|md|markdown|csv|tsv|json|jsonl|ndjson|log|ya?ml|toml|ini|cfg|conf|diff|patch|srt|vtt|gpx|kml|gcode|sh|py|rs)$/i;

/** How to show a file of this stored type, name and size; null: download only. */
export function viewKind(mime: string, name: string, size: number): ViewKind | null {
  const type = mime.split(';')[0]!.trim().toLowerCase();
  if (type === 'application/pdf') return 'pdf';
  if (PICTURES.includes(type)) return size <= MAX_PICTURE ? 'picture' : null;
  const words = type.startsWith('text/') || type === 'application/json' || type === 'image/svg+xml' || type === 'application/xml';
  if (!words && !(type === 'application/octet-stream' && TEXT_NAME.test(name))) return null;
  if (size > MAX_TEXT) return null;
  return /\.(md|markdown)$/i.test(name) ? 'markdown' : 'text';
}
