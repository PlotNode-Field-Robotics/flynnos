import { readFileSync } from 'node:fs';
import { expect, openShell, test } from './fixtures';
import type { Page } from '@playwright/test';

// The mock's capture route must answer as the real one does. The cases are in
// capture-contract.json, which the Rust route tests read too (find.rs,
// portal.rs), so neither side can change alone. All text is synthetic.

interface Case {
  name: string;
  body: Record<string, unknown>;
  status: number;
  kind?: string;
  fill?: Record<string, number>;
}

const contract = JSON.parse(readFileSync(new URL('./capture-contract.json', import.meta.url), 'utf8')) as {
  first_keys: string[];
  replay_keys: string[];
  cases: Case[];
};

async function post(page: Page, path: string, body?: unknown) {
  return page.evaluate(
    async ({ path, body }) => {
      const res = await fetch(`/api/v1${path}`, body ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {});
      return { status: res.status, body: (await res.json()) as Record<string, unknown> };
    },
    { path, body },
  );
}

test('the mock takes and refuses captures as the server does', async ({ page }) => {
  await openShell(page, '/capture');
  for (const [n, c] of contract.cases.entries()) {
    const body = { ...c.body };
    for (const [field, count] of Object.entries(c.fill ?? {})) body[field] = 'x'.repeat(count);
    // its own key per case; a case about the key keeps the one it names
    if (c.kind !== 'idempotency_key') body.idempotency_key = `contract-key-${n}`;
    const r = await post(page, '/capture', body);
    expect(r.status, c.name).toBe(c.status);
    if (c.kind) expect(r.body, c.name).toMatchObject({ error: 'bad_capture', kind: c.kind });
  }
});

test('the mock answers a replay as the server does, with the id first made', async ({ page }) => {
  await openShell(page, '/capture');
  const body = { subject: 'a synthetic thought', idempotency_key: 'contract-replay-1' };
  const first = await post(page, '/capture', body);
  const again = await post(page, '/capture', body);
  expect(Object.keys(first.body).sort()).toEqual(contract.first_keys);
  expect(Object.keys(again.body).sort()).toEqual(contract.replay_keys);
  expect(again.body.created).toEqual(first.body.created);
  expect((await post(page, '/capture', { ...body, subject: 'other words' })).status).toBe(409);
});

test('the mock shows no devices to someone signed out', async ({ page }) => {
  const state = await openShell(page, '/capture');
  state.signedIn = false;
  expect((await post(page, '/devices')).status).toBe(401);
});
