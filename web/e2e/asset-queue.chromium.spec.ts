import { expect, openShell, test } from './fixtures';

// Many waiting assets on one passkey check (FT-2012). All data is synthetic;
// the passkey answer is a stand-in that only Chromium takes; the server's check has its own tests.

const row = (n: number) => ({
  id: `AS-${n}`,
  name: `Synthetic tool ${n}`,
  type: 'tool',
  lifecycle: 'in_service',
  confirm: 'unconfirmed',
  waiting: true,
  unchecked: ['serial'],
  v: 'v:1',
  make: null,
  model: null,
  tags: [],
  place: null,
  picture: null,
  updated: 1_760_000_000_000,
});

const stepUp = { challenge_id: 'ch-1', publicKey: { challenge: 'AAAA', rpId: 'localhost', userVerification: 'required', allowCredentials: [] } };

test('only ticked, shown assets are sent and left out ones are named', async ({ page }) => {
  await page.addInitScript(() => {
    const bytes = () => new Uint8Array([1, 2, 3, 4]).buffer;
    const response = Object.create(AuthenticatorAssertionResponse.prototype);
    for (const k of ['authenticatorData', 'clientDataJSON', 'signature']) Object.defineProperty(response, k, { value: bytes() });
    const cred = Object.create(PublicKeyCredential.prototype);
    Object.defineProperty(cred, 'rawId', { value: bytes() });
    Object.defineProperty(cred, 'response', { value: response });
    Object.defineProperty(navigator.credentials, 'get', { value: () => Promise.resolve(cred), configurable: true });
  });
  await openShell(page, '/');
  await page.route('**/api/v1/assets', (r) =>
    r.fulfill({ json: { total: 3, assets: [row(1), row(2), row(3)], places: [], types: ['tool'], lifecycles: ['in_service'], place_types: [] } }),
  );
  await page.route('**/api/v1/owner/reveal/begin', (r) => r.fulfill({ json: { step_up: stepUp } }));
  await page.route('**/api/v1/owner/reveal/finish', (r) =>
    r.fulfill({ json: { ok: true, assets: [1, 2, 3].map((n) => ({ id: `AS-${n}`, version: 'v:1', serial: `SYNTH-${n}`, plate: null, vin: null })) } }),
  );
  const planned: unknown[] = [];
  await page.route('**/api/v1/owner/begin', (r) => {
    planned.push(...(r.request().postDataJSON() as { ops: unknown[] }).ops);
    return r.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], dropped: ['AS-2'], step_up: stepUp } });
  });
  await page.route('**/api/v1/owner/finish', (r) => r.fulfill({ json: { ok: true, receipt: 'rc-1' } }));
  await page.goto('/assets');

  const queue = page.getByRole('region', { name: 'Waiting for your confirm' });
  await expect(queue.getByRole('checkbox')).toHaveCount(0);
  await expect(queue.getByRole('button', { name: 'Confirm 0' })).toBeDisabled();
  await queue.getByRole('button', { name: 'Show serial, plate and VIN' }).click();
  await expect(queue).toContainText('SYNTH-3');
  await queue.getByRole('checkbox', { name: 'Right: Synthetic tool 1' }).check();
  await queue.getByRole('checkbox', { name: 'Right: Synthetic tool 2' }).check();
  await queue.getByRole('button', { name: 'Confirm 2' }).click();
  await expect(queue).toContainText('Left out: AS-2');
  expect(planned).toEqual([
    { op: 'confirm', id: 'AS-1', expected_version: 'v:1' },
    { op: 'confirm', id: 'AS-2', expected_version: 'v:1' },
  ]);
  await expect(queue).not.toContainText('SYNTH');
});

const passkey = () => {
  const bytes = () => new Uint8Array([1, 2, 3, 4]).buffer;
  const response = Object.create(AuthenticatorAssertionResponse.prototype);
  for (const k of ['authenticatorData', 'clientDataJSON', 'signature']) Object.defineProperty(response, k, { value: bytes() });
  const cred = Object.create(PublicKeyCredential.prototype);
  Object.defineProperty(cred, 'rawId', { value: bytes() });
  Object.defineProperty(cred, 'response', { value: response });
  // the first touch (to show) works, the second (to confirm) is cancelled
  let touches = 0;
  Object.defineProperty(navigator.credentials, 'get', {
    value: () => (++touches === 1 ? Promise.resolve(cred) : Promise.reject(new DOMException('cancelled', 'NotAllowedError'))),
    configurable: true,
  });
};

test('a cancelled touch says that the corrections were saved', async ({ page }) => {
  await page.addInitScript(passkey);
  await openShell(page, '/');
  await page.route('**/api/v1/assets', (r) =>
    r.fulfill({ json: { total: 1, assets: [row(1)], places: [], types: ['tool'], lifecycles: ['in_service'], place_types: [] } }),
  );
  await page.route('**/api/v1/owner/reveal/begin', (r) => r.fulfill({ json: { step_up: stepUp } }));
  await page.route('**/api/v1/owner/reveal/finish', (r) =>
    r.fulfill({ json: { ok: true, assets: [{ id: 'AS-1', version: 'v:1', serial: 'SYNTH-1', plate: null, vin: null }] } }),
  );
  await page.route('**/api/v1/command', (r) => {
    const { mode } = r.request().postDataJSON() as { mode: string };
    return r.fulfill({ json: mode === 'plan' ? { ok: true, plan_id: 'pl-9', preview: [], warnings: [] } : { ok: true, receipt: 'rc-9' } });
  });
  // the asset as it is right after the correction
  await page.route('**/api/v1/items/AS-1*', (r) => r.fulfill({ json: { id: 'AS-1', kind: 'asset', v: 'v:2' } }));
  await page.route('**/api/v1/owner/begin', (r) => r.fulfill({ json: { ok: true, plan_id: 'pl-1', preview: [], step_up: stepUp } }));
  await page.goto('/assets');
  const queue = page.getByRole('region', { name: 'Waiting for your confirm' });
  await queue.getByRole('button', { name: 'Show serial, plate and VIN' }).click();
  await queue.getByRole('button', { name: 'This is wrong' }).click();
  await queue.getByLabel('Right serial number').fill('SYNTH-RIGHT');
  await queue.getByRole('button', { name: 'Confirm 1' }).click();
  await expect(queue.getByRole('alert')).toContainText('corrections to AS-1 were saved');
});
