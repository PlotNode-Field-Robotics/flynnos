// The FlynnOS wordmark for the load screen, drawn in block characters. The
// letterforms are original (a plain 5 by 5 grid per letter), not taken from
// any film or brand. One string per row; LoadScreen colours each row.
const GLYPHS: Record<string, string[]> = {
  F: ['█████', '█    ', '████ ', '█    ', '█    '],
  L: ['█    ', '█    ', '█    ', '█    ', '█████'],
  Y: ['█   █', ' █ █ ', '  █  ', '  █  ', '  █  '],
  N: ['█   █', '██  █', '█ █ █', '█  ██', '█   █'],
  O: [' ███ ', '█   █', '█   █', '█   █', ' ███ '],
  S: [' ████', '█    ', ' ███ ', '    █', '████ '],
};

export function wordmark(word = 'FLYNNOS'): string[] {
  return Array.from({ length: 5 }, (_, row) =>
    [...word].map((ch) => GLYPHS[ch]?.[row] ?? '     ').join('  '),
  );
}

/** A thin perspective floor under the word: rails and cross lines, in text. */
export function floor(width: number): string[] {
  const rail = (gap: number) => {
    const cells = Array.from({ length: width }, (_, i) => (i % gap === 0 ? '┼' : '─'));
    return cells.join('');
  };
  return [rail(4), rail(6), rail(10)];
}
