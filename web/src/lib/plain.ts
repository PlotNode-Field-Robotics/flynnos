// A short preview as words only: the Markdown marks a one-line preview cannot
// draw are taken out (FT-2010). Every pattern is bounded.

export function plainPreview(src: string): string {
  return (
    src
      // marks at the start of a line: heading, quote, list, tick box
      .replace(/^[ \t]{0,8}(?:#{1,6}|>|[-*+]|\d{1,3}[.)])[ \t]+/gm, '')
      .replace(/^\[([ xX])\][ \t]+/gm, (_, x) => (x === ' ' ? '☐ ' : '☑ '))
      // a table's rule line, then its bars
      .replace(/^[ \t|:-]{3,200}$/gm, '')
      .replace(/^[ \t]{0,8}\||\|[ \t]{0,8}$/gm, '')
      .replace(/[ \t]\|[ \t]/g, ' · ')
      // bold, code, links
      .replace(/\*\*|__|`/g, '')
      .replace(/!?\[([^[\]]{0,300})\]\([^)\s]{1,500}\)/g, '$1')
      .replace(/\s+/g, ' ')
      .trim()
  );
}
