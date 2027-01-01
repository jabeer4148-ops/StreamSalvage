import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { installFakeNetwork, fakeResponse } from './helpers.mjs';

process.env.STRIPE_PRICE_ID = 'price_dummy';
const { default: handler } = await import('../pages/api/create-checkout.js');

// Delete this file when checkout is switched back on (CHECKOUT_PAUSED).
test('refuses new checkouts while sales are paused', async () => {
  const net = installFakeNetwork();
  const res = fakeResponse();

  await handler({ method: 'POST', headers: {} }, res);

  assert.equal(res.statusCode, 503);
  assert.equal(res.body.url, undefined);
  assert.match(res.body.error, /temporarily unavailable/);
  assert.deepEqual(net.redisCommands, []);
});

test('the home page shows the unavailable note instead of a Buy button', () => {
  const html = fs.readFileSync(new URL('../public/index.html', import.meta.url), 'utf8');

  assert.doesNotMatch(html, /handleBuyClick|create-checkout/);
  assert.match(html, /Purchases are temporarily unavailable/);
});
