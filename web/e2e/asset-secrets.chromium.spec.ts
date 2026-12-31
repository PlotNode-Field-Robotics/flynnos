import { expect, openShell, test } from './fixtures';
import { newState } from './mockapi';

// Serial, plate and VIN after a passkey check (FT-2012). All data is synthetic;
// the passkey answer is a stand-in that only Chromium takes; the server's check has its own tests.

test('hidden values show only after the passkey check and go when hidden', async ({ page }) => {
  await page.addInitScript(() => {
    const bytes = () => new Uint8Array([1, 2, 3, 4]).buffer;
    const response = Object.create(AuthenticatorAssertionResponse.prototype);
    for (const k of ['authenticatorData', 'clientDataJSON', 'signature']) Object.defineProperty(response, k, { value: bytes() });
    const cred = Object.create(PublicKeyCredential.prototype);
    Object.defineProperty(cred, 'rawId', { value: bytes() });
    Object.defineProperty(cred, 'response', { value: response });
    Object.defineProperty(navigator.credentials, 'get', { value: () => Promise.resolve(cred), configurable: true });
  });
  const detail = structuredClone(newState().detail) as Record<string, unknown>;
  detail['AS-1'] = {
    id: 'AS-1',
    kind: 'asset',
    v: 'v:3',
    title: 'Synthetic truck',
    created: 1_760_000_000_000,
    updated: 1_760_000_000_000,
    closed: null,
    provenance: { by: 'desk-a', prov: 'agent' },
    fields: [{ name: 'name', type: 'text', value: 'Synthetic truck', prov: 'agent' }],
    parent: null,
    children: [],
    links: [],
    link_choices: [],
    attachments: [],
    history: [],
    asset: { meters: [], location: null, log: [], devices: [], waiting: true, unchecked: ['serial'] },
  };
  await openShell(page, '/', { detail } as never);
  const asked: unknown[] = [];
  await page.route('**/api/v1/owner/reveal/begin', (r) => {
    asked.push(r.request().postDataJSON());
    return r.fulfill({ json: { step_up: { challenge_id: 'ch-1', publicKey: { challenge: 'AAAA', rpId: 'localhost', userVerification: 'required', allowCredentials: [] } } } });
  });
  await page.route('**/api/v1/owner/reveal/finish', (r) =>
    r.fulfill({ json: { ok: true, assets: [{ id: 'AS-1', version: 'v:3', serial: 'SYNTH-SERIAL-1', plate: null, vin: 'SYNTH-VIN-3' }] } }),
  );
  await page.goto('/i/AS-1');
  const panel = page.getByTestId('asset-secrets');
  await expect(panel).not.toContainText('SYNTH');
  await panel.getByRole('button', { name: 'Check and confirm' }).click();
  await expect(panel).toContainText('SYNTH-SERIAL-1');
  await expect(panel).toContainText('SYNTH-VIN-3');
  await expect(panel).not.toContainText('Licence plate');
  expect(asked).toEqual([{ assets: [{ id: 'AS-1', version: 'v:3' }] }]);
  const planned: unknown[] = [];
  await page.route('**/api/v1/owner/begin', (r) => {
    planned.push(...(r.request().postDataJSON() as { ops: unknown[] }).ops);
    return r.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], step_up: { challenge_id: 'ch-2', publicKey: { challenge: 'AAAA', rpId: 'localhost', userVerification: 'required', allowCredentials: [] } } } });
  });
  await page.route('**/api/v1/owner/finish', (r) => r.fulfill({ json: { ok: true, receipt: 'rc-1' } }));
  await panel.getByRole('button', { name: 'This is wrong' }).click();
  await expect(page.getByRole('form', { name: 'Edit asset' })).toBeVisible();
  await panel.getByRole('button', { name: 'Confirm', exact: true }).click();
  await expect.poll(() => planned).toEqual([{ op: 'confirm', id: 'AS-1', expected_version: 'v:3' }]);
  await expect(panel).not.toContainText('SYNTH');
  await panel.getByRole('button', { name: 'Check and confirm' }).click();
  await panel.getByRole('button', { name: 'Hide' }).click();
  await expect(panel).not.toContainText('SYNTH');
});

test('values that arrive while the page is hidden are dropped', async ({ page }) => {
  await page.addInitScript(() => {
    const bytes = () => new Uint8Array([1, 2, 3, 4]).buffer;
    const response = Object.create(AuthenticatorAssertionResponse.prototype);
    for (const k of ['authenticatorData', 'clientDataJSON', 'signature']) Object.defineProperty(response, k, { value: bytes() });
    const cred = Object.create(PublicKeyCredential.prototype);
    Object.defineProperty(cred, 'rawId', { value: bytes() });
    Object.defineProperty(cred, 'response', { value: response });
    Object.defineProperty(navigator.credentials, 'get', { value: () => Promise.resolve(cred), configurable: true });
  });
  const detail = structuredClone(newState().detail) as Record<string, unknown>;
  detail['AS-1'] = {
    id: 'AS-1',
    kind: 'asset',
    v: 'v:3',
    title: 'Synthetic truck',
    created: 1_760_000_000_000,
    updated: 1_760_000_000_000,
    closed: null,
    provenance: { by: 'desk-a', prov: 'agent' },
    fields: [{ name: 'name', type: 'text', value: 'Synthetic truck', prov: 'agent' }],
    parent: null,
    children: [],
    links: [],
    link_choices: [],
    attachments: [],
    history: [],
    asset: { meters: [], location: null, log: [], devices: [], waiting: false, unchecked: [] },
  };
  await openShell(page, '/', { detail } as never);
  await page.route('**/api/v1/owner/reveal/begin', (r) =>
    r.fulfill({ json: { step_up: { challenge_id: 'ch-1', publicKey: { challenge: 'AAAA', rpId: 'localhost', userVerification: 'required', allowCredentials: [] } } } }),
  );
  await page.route('**/api/v1/owner/reveal/finish', async (r) => {
    await page.evaluate(() => {
      Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await r.fulfill({ json: { ok: true, assets: [{ id: 'AS-1', version: 'v:3', serial: 'SYNTH-SERIAL-1', plate: null, vin: null }] } });
  });
  await page.goto('/i/AS-1');
  const panel = page.getByTestId('asset-secrets');
  const button = panel.getByRole('button', { name: 'Show serial, plate and VIN' });
  await button.click();
  await expect(button).toBeEnabled();
  await expect(panel).not.toContainText('SYNTH');
});
