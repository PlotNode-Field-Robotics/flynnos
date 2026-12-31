import { expect, test } from '@playwright/test';
import { commentParts } from '../src/lib/comment';
import { linkParts } from '../src/lib/linkify';
import { inline } from '../src/lib/markdown';

// What a comment keeps and what becomes a link (FT-2010). Pure code, no page.

const shown = (s: string) => commentParts(s).map((p) => p.text).join('');

test('pasted commands and logs stay as typed', () => {
  for (const s of ['run rm *.log *.tmp now', '# apt update\n    indented line\n\n\nlast', 'ls **/*.log **/*.tmp', '2**8 and 3**2', '- [ ] not a box\n> not a quote', '```\nno closing line']) {
    expect(commentParts(s), s).toEqual([{ t: 'text', text: s }]);
  }
});

test('bold, code, fences and links are read', () => {
  expect(commentParts('**Done**: `ls`\n```sh\nrm *\n```\nsee [FT page](/i/FT-1)')).toEqual([
    { t: 'strong', text: 'Done' },
    { t: 'text', text: ': ' },
    { t: 'code', text: 'ls' },
    { t: 'pre', text: 'rm *' },
    { t: 'text', text: 'see ' },
    { t: 'link', text: 'FT page', href: '/i/FT-1' },
  ]);
});

test('a link cannot read as another site', () => {
  for (const s of ['[https://good.test](https://good.test@evil.test/)', '[a](https://exam\u200Bple.test/)', '[b](javascript:alert(1))']) {
    expect(shown(s), s).toBe(s);
    expect(commentParts(s).some((p) => p.t === 'link'), s).toBe(false);
  }
  expect(commentParts('[https://good.test](https://evil.test/x)')).toEqual([{ t: 'link', text: 'https://good.test', href: 'https://evil.test/x', host: 'evil.test' }]);
  expect(inline('[https://good.test](https://good.test@evil.test/)')).toEqual([{ t: 'text', text: 'https://good.test' }]);
});

test('an id or an address at the 2000th character is read whole', () => {
  for (const at of [1996, 1998, 2000]) {
    for (const [word, found] of [
      ['FT-1234', 'FT-1234'],
      ['https://example.test.other.test/path', 'https://example.test.other.test/path'],
    ] as const) {
      // with spaces before it, and as one run with none
      for (const filler of ['x '.repeat(at / 2), `${'x'.repeat(at - 1)} `]) {
        const text = inline(`${filler}${word} end`)
          .map((s) => ('text' in s ? s.text : ''))
          .join('');
        const links = linkParts(text).flatMap((p) => (p.id || p.href ? [p.id ?? p.href] : []));
        expect(links, `${word} at ${at}`).toEqual([found]);
        expect(inline(`${filler}${word} end`)).toHaveLength(1);
      }
    }
  }
});
